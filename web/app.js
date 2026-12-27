import { createMap } from "/map.js";
import { createLiveTelemetry } from "/live-telemetry.js";
import { cargoClauses, normalizeLocation, parseCargoDetails, parseDeliveryLocations, parsePickupLocations } from "/mission-objective.js";
import { cargoWaypoints } from "/cargo-route.js";
import { cargoForStop, cargoLots } from "/mission-cargo.js";
import { buildLoadingPlan, loadingForAction, loadingLayoutForAction } from "/loading-plan.js";
import { createCrateEditor, describeBoxes } from "/crate-editor.js";
import { createCargoDiagram } from "/cargo-diagram.js";
import { createCargoScenePanel } from "/cargo-scene-panel.js";
import { resolveGameLocation } from "/game-location.js";
import { createLocationPicker } from "/location-picker.js";
import { bindPhoneSharing, pairedView, planStorageKey } from "/mobile-share.js";

const $ = (id) => document.getElementById(id);
const SYSTEMS = ["Stanton", "Pyro", "Nyx"];
const CARGO_ROLES = ["pickup", "delivery"];
const replayView = !pairedView && new URLSearchParams(location.search).get("queue") === "recent";
const replayStorageKey = planStorageKey + "-recent";
const state = {
  start: "everus", end: "", ship: "", placements: {}, missions: [],
  view: "all", selected: null, plan: null, followGame: true,
};
let catalog;
let locations;
let cargoLocations;
let ships;
let requestNumber = 0;
let snapshot;
let gameLocationId = null;
let editingMission;
let telemetryPhase = "idle";
let currentContract;
let dismissedContract;
let loggedHauls = [];
let gameLogRequest;
let loadPreview;
let diagramRequest;
const dismissedHauls = new Set();

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text) node.textContent = text;
  if (className) node.className = className;
  return node;
}

function button(text, handler) {
  const node = element("button", text, "button");
  node.type = "button";
  node.addEventListener("click", handler);
  return node;
}

function missionId() {
  return [...crypto.getRandomValues(new Uint32Array(4))].map((word) => word.toString(16).padStart(8, "0")).join("");
}

function savedPlan(replay = false) {
  try {
    return JSON.parse(replay ? sessionStorage.getItem(replayStorageKey) : localStorage.getItem(planStorageKey));
  } catch {
    return null;
  }
}

function restore(saved) {
  try {
    if (!saved || !locations.has(saved.start) || !Array.isArray(saved.missions)) return;
    state.start = saved.start;
    state.end = cargoLocations.some(({ id }) => id === saved.end) ? saved.end : "";
    state.ship = ships.has(saved.ship) ? saved.ship : "";
    if (saved.placements && typeof saved.placements === "object") state.placements = saved.placements;
    state.followGame = saved.followGame !== false;
    state.missions = saved.missions.filter((mission) => mission && typeof mission.title === "string")
      .map(({ pickup, picked_up, delivery, delivered, ...mission }) => ({
        ...mission,
        id: typeof mission.id === "string" ? mission.id : missionId(),
        pickups: mission.pickups ?? (pickup ? [{ location: pickup, completed: !!picked_up }] : []),
        deliveries: mission.deliveries ?? (delivery ? [{ location: delivery, completed: !!delivered }] : []),
      }))
      .filter((mission) => (hasStops(mission) || mission.log?.id || typeof mission.telemetry?.key === "string") &&
        [...mission.pickups, ...mission.deliveries].every(({ location }) => locations.has(location)));
  } catch {
    // Planning still works in browsers with local storage disabled.
  }
}

function persist() {
  const { start, end, ship, placements, missions, followGame } = state;
  try {
    const storage = replayView ? sessionStorage : localStorage;
    storage.setItem(replayView ? replayStorageKey : planStorageKey,
      JSON.stringify({ start, end, ship, placements, missions, followGame }));
  } catch {
    // Keep the current plan in this tab.
  }
}

function fillSelect(select, placeholder, places = cargoLocations) {
  if (placeholder) select.append(new Option(placeholder, ""));
  for (const system of SYSTEMS) {
    const group = document.createElement("optgroup");
    group.label = system;
    const systemLocations = places.filter((location) => location.system === system)
      .sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
    for (const location of systemLocations) {
      group.append(new Option(location.name, location.id));
    }
    select.append(group);
  }
}

function name(id) {
  return locations.get(id)?.name ?? "";
}

function hasStops(mission) {
  return Boolean(mission.pickups.length || mission.deliveries.length);
}

function cargoKey(role) {
  return role === "pickup" ? "pickups" : "deliveries";
}

function parseCargoLocations(role, text, title) {
  const parse = role === "pickup" ? parsePickupLocations : parseDeliveryLocations;
  return parse(text ?? "", cargoLocations, { title });
}

function cargoAtLocation(role, location, text) {
  return cargoClauses(text).flatMap((clause) => {
    const matched = parseCargoLocations(role, clause);
    const cargo = matched.length === 1 && matched[0] === location ? parseCargoDetails(clause) : null;
    return cargo ? [cargo] : [];
  });
}

function canRoute(mission) {
  return hasStops(mission) && !mission.log?.needsReview;
}

function included(mission) {
  return canRoute(mission) && mission.included !== false;
}

const draw = createMap($("map"), (id) => {
  state.selected = id;
  renderMap();
});

function renderMap() {
  for (const control of document.querySelectorAll("[data-view]")) {
    control.setAttribute("aria-pressed", String(control.dataset.view === state.view));
  }
  $("selection").hidden = !state.selected;
  $("selected-name").textContent = name(state.selected);
  draw({
    view: state.view,
    locations: catalog.locations,
    edges: catalog.edges,
    start: state.start,
    stops: state.plan?.visits.map(({ location, number, mapPath }) => ({ location, number, path: mapPath })) ?? [],
    nextVisit: nextDisplayVisit(state.plan?.visits ?? [])?.number,
    selected: state.selected,
  });
}

async function post(path, data) {
  const response = await fetch(path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(data),
  });
  const result = await response.json().catch(() => null);
  if (!response.ok) throw new Error(result?.error ?? "The companion could not process the request.");
  if (!result) throw new Error("The companion returned an empty response.");
  return result;
}

async function replan() {
  persist();
  const request = ++requestNumber;
  state.plan = null;
  $("route-status").textContent = "Calculating route…";
  renderRoute();
  try {
    const selected = state.missions.flatMap((mission, index) => included(mission) ? [{ mission, index }] : []);
    const stopsForRoute = (stops) => stops.map(({ location, completed }) => ({ location, completed }));
    const missions = selected.map(({ mission }) => ({
      pickups: stopsForRoute(mission.pickups), deliveries: stopsForRoute(mission.deliveries),
    }));
    const plan = await post("/api/plan", { start: state.start, end_location: state.end || null, missions });
    if (request !== requestNumber) return;
    for (const stop of plan.stops) stop.mission = selected[stop.mission].index;
    plan.visits = groupVisits(plan.stops, plan.end);
    state.plan = plan;
    $("route-status").textContent = plan.visits.length ? "" : plan.end ?
      "Final destination reached at " + name(plan.end.location) + "." :
      selected.length ? "All selected mission stops are complete." :
      state.missions.length ? "Select missions to plot a route." : "Add a mission to plot a route.";
  } catch (error) {
    if (request !== requestNumber) return;
    $("route-status").textContent = error.message;
  }
  renderRoute();
}

function groupVisits(stops, end) {
  const visits = [];
  for (const stop of stops) {
    const previous = visits.at(-1);
    if (previous?.location === stop.location) {
      previous.actions.push(stop);
    } else {
      visits.push({
        location: stop.location,
        number: visits.length + 1,
        path: stop.path,
        approach: stop.approach,
        mapPath: cargoWaypoints(stop.path, locations, stop.approach),
        actions: [stop],
      });
    }
  }
  for (const visit of visits) {
    const collecting = new Set(visit.actions.filter(({ action }) => action === "pickup").map(({ mission }) => mission));
    const unloadFirst = ({ action, mission }) => action === "delivery" && !collecting.has(mission);
    visit.actions.sort((a, b) => Number(unloadFirst(b)) - Number(unloadFirst(a)));
  }
  if (end) {
    const last = visits.at(-1);
    if (last?.location === end.location) last.final = true;
    else if (end.path.length > 1) visits.push({
      ...end, final: true, actions: [], number: visits.length + 1,
      mapPath: cargoWaypoints(end.path, locations, end.approach),
    });
  }
  return visits;
}

function plural(count, singular) {
  return count + " " + singular + (count === 1 ? "" : "s");
}

function jumpLegs(path) {
  return path.slice(1).flatMap((arrival, index) => {
    const departure = path[index];
    return locations.get(departure).system === locations.get(arrival).system ? [] : [{ departure, arrival }];
  });
}

function nextNavigation(visit) {
  if (!visit) return null;
  const jump = jumpLegs(visit.path)[0];
  if (jump) return { kind: "jump", waypoint: jump.departure, arrival: jump.arrival };
  if (visit.approach) return { kind: "approach", waypoint: visit.approach, arrival: visit.approach };
  return null;
}

function atCargoStop(visit) {
  return Boolean(state.followGame && visit?.actions.length && gameLocationId === visit.location);
}

function nextDisplayVisit(visits) {
  return (atCargoStop(visits[0]) && visits[1]) || visits[0];
}

function finishCargo(visit, actions = visit.actions) {
  if (state.plan?.visits[0] !== visit || nextNavigation(visit)) return;
  if (!actions.length && visit.final) {
    setStart(visit.location);
    return;
  }
  for (const action of actions) {
    const mission = state.missions[action.mission];
    if (action.action === "pickup") {
      mission.pickups.find((pickup) => pickup.location === action.location).completed = true;
    } else if (mission.pickups.every((pickup) => pickup.completed)) {
      mission.deliveries.find((delivery) => delivery.location === action.location).completed = true;
    }
  }
  renderMissions();
  setStart(state.followGame && gameLocationId ? gameLocationId : visit.location);
}

function describeCargo({ commodity, amount, unit }) {
  const quantity = amount == null ? "" : [amount, unit].filter(Boolean).join(" ");
  if (quantity && commodity) return quantity + " of " + commodity;
  return quantity || commodity || "Cargo details unavailable";
}

function boxSizes(placements) {
  const counts = new Map();
  for (const { dimensions: { width, height, length } } of placements) {
    const size = width * height * length;
    counts.set(size, (counts.get(size) ?? 0) + 1);
  }
  return [...counts].sort(([a], [b]) => b - a).map(([size, count]) => ({ size, count }));
}

function describeBay(ship, { bay, amount, placements }) {
  const label = ship.bays.find(({ id }) => id === bay).name;
  return label + " · " + (placements?.length ? describeBoxes(boxSizes(placements)) : amount + " SCU");
}

const cargoDiagram = createCargoDiagram({
  missionName: (index) => state.missions[index]?.title ?? "",
  locationName: name,
  onClose() { diagramRequest = null; },
});

const cargoScene = createCargoScenePanel({
  missionName: (index) => state.missions[index]?.title ?? "",
  locationName: name,
});

function onboardLayout(loading) {
  const target = [];
  const unpositioned = new Map();
  for (const { id: bay, loads } of loading.onboard) {
    for (const { lot, amount, placements } of loads) {
      if (placements?.length) {
        for (const placement of placements) target.push({ lot, bay, placement });
      } else {
        const row = unpositioned.get(lot.id) ?? { lot, spaces: [] };
        row.spaces.push({ bay, amount });
        unpositioned.set(lot.id, row);
      }
    }
  }
  return { target, context: [], unpositioned: [...unpositioned.values()] };
}

function updateCargoDiagram(loading, preferredBay, opening = false) {
  if (!diagramRequest || !loading) return;
  const ship = ships.get(state.ship);
  if (!ship) return cargoDiagram.close();
  const { purpose } = diagramRequest;
  let model;
  if (purpose === "aboard") {
    model = { ship, purpose, title: "Cargo aboard", subtitle: "Assigned box positions", layout: onboardLayout(loading) };
  } else {
    const { missionId, location } = diagramRequest;
    const index = state.missions.findIndex(({ id }) => id === missionId);
    const visit = state.plan.visits.find((visit) => visit.actions.some((action) =>
      action.mission === index && action.action === purpose && action.location === location));
    if (!visit) return cargoDiagram.close();
    model = {
      ship, purpose,
      title: (purpose === "pickup" ? "Load at " : "Unload at ") + name(location),
      subtitle: "Stop " + visit.number + " · " + state.missions[index].title,
      layout: loadingLayoutForAction(loading, { mission: index, action: purpose, location }),
    };
  }
  if (opening) cargoDiagram.open(model, preferredBay);
  else if (cargoDiagram.isOpen) cargoDiagram.update(model);
}

function missionResources(mission) {
  const choices = new Map();
  const collect = (commodity) => {
    if (commodity) choices.set(commodity.toLocaleLowerCase(), commodity);
  };
  for (const role of CARGO_ROLES) {
    for (const stop of mission[cargoKey(role)]) {
      for (const { commodity } of cargoForStop(mission, role, stop.location)) collect(commodity);
    }
  }
  for (const text of [mission.log?.objective, mission.telemetry?.objective]) {
    for (const clause of cargoClauses(text)) collect(parseCargoDetails(clause)?.commodity);
  }
  return [...choices.values()].sort((left, right) => left.localeCompare(right));
}

const editBoxes = createCrateEditor({
  locationName: name,
  resources: missionResources,
  recommend(mission, location, entry) {
    const ship = ships.get(state.ship);
    if (!ship) return "Choose a ship in Cargo loading to get a bay assignment.";
    if (!included(mission)) return "Include this mission in the route to get a bay assignment.";
    if (!state.plan || loadPreview?.ship !== ship.id) return "Waiting for the flight plan.";
    const destination = entry.delivery || (mission.deliveries.length === 1 ? mission.deliveries[0].location : null);
    const lot = loadPreview.lots.find((candidate) => candidate.boxes?.length &&
      candidate.mission === state.missions.indexOf(mission) && candidate.pickup === location &&
      candidate.commodity.toLocaleLowerCase() === entry.commodity.toLocaleLowerCase() && candidate.delivery === destination);
    const spaces = lot && loadPreview.loading.assignments.get(lot.id);
    if (spaces?.length) return spaces.map((space) => describeBay(ship, space)).join(" / ");
    const failure = lot && loadPreview.loading.unassigned.find((problem) => problem.lot.id === lot.id);
    return failure?.reason ?? (failure ? "Needs " + failure.shortfall + " SCU more free space." : "No pending bay assignment.");
  },
  save(mission, location, boxes) {
    const pickup = state.missions.includes(mission) && mission.pickups.find((stop) => stop.location === location);
    if (!pickup) return false;
    pickup.boxes = boxes;
    persist();
    renderMissions();
    renderRoute();
    return true;
  },
});

function renderLoading(visits) {
  const ship = ships.get(state.ship);
  const sceneLocation = { locationId: gameLocationId, followGame: state.followGame };
  const status = $("loading-status");
  const bays = $("loading-bays");
  const warnings = $("loading-warnings");
  if (!ship || !state.plan) {
    cargoScene.update(ship, null, visits, sceneLocation);
    status.textContent = ship ? "Waiting for the flight plan." : "";
    bays.replaceChildren();
    warnings.replaceChildren();
    return null;
  }
  const { lots, unresolved } = cargoLots(state.missions.map((mission) => included(mission) ? mission : null));
  const stored = state.placements[ship.id] ?? {};
  const prior = loadPreview?.ship === ship.id ? loadPreview.loading.assignments : null;
  const aboard = lots.filter((lot) => lot.aboard);
  const previous = Object.fromEntries(aboard.flatMap(({ id }) => {
    const spaces = stored[id] ?? prior?.get(id);
    return spaces ? [[id, spaces]] : [];
  }));
  const loading = buildLoadingPlan(ship, lots, visits, previous);
  loadPreview = { ship: ship.id, lots, loading };
  cargoScene.update(ship, loading, visits, sceneLocation, lots);
  const placements = Object.fromEntries(aboard.flatMap(({ id }) => {
    const spaces = loading.assignments.get(id);
    return spaces ? [[id, spaces]] : [];
  }));
  if (JSON.stringify(stored) !== JSON.stringify(placements)) {
    state.placements[ship.id] = placements;
    persist();
  }
  const total = loading.onboard.reduce((sum, bay) => sum + bay.used, 0);
  status.textContent = total + " SCU assigned aboard · Peak " + loading.peak + " / " + ship.capacity +
    " SCU. " + ship.orientation + " Enter box sizes for grid-fit checks.";
  bays.replaceChildren(...ship.bays.map((bay, index) => {
    const { used, loads } = loading.onboard[index];
    const card = element("article", "", "loading-bay");
    const meter = element("progress");
    meter.max = bay.capacity;
    meter.value = used;
    meter.setAttribute("aria-label", bay.name + " assigned cargo aboard");
    const contents = element("ul");
    for (const { lot, amount, placements: boxes } of loads) {
      const quantity = boxes?.length ? describeBoxes(boxSizes(boxes)) : amount + " SCU";
      contents.append(element("li", quantity + " of " + lot.commodity + " · " +
        state.missions[lot.mission].title + (lot.delivery ? " → " + name(lot.delivery) : "")));
    }
    card.append(element("h3", bay.name), element("p", used + " / " + bay.capacity + " SCU aboard"), meter);
    if (bay.max_container_scu) card.append(element("p", "Max container " + bay.max_container_scu + " SCU"));
    if (loads.length) card.append(contents);
    const layout = button("View bay", () => {
      diagramRequest = { purpose: "aboard" };
      updateCargoDiagram(loading, bay.id, true);
    });
    layout.setAttribute("aria-label", "View " + bay.name + " cargo grid");
    card.append(layout);
    return card;
  }));
  warnings.replaceChildren(
    ...unresolved.map(({ mission, location, reason }) => element("li",
      [state.missions[mission].title, location && name(location), reason].filter(Boolean).join(" · "))),
    ...loading.unassigned.map(({ lot, visit, shortfall, reason }) => element("li",
      (visit ? "Stop " + visit : "Aboard") + " · " + state.missions[lot.mission].title +
      " · " + (reason ? lot.commodity + " · " + reason :
        lot.amount + " SCU of " + lot.commodity + " needs " + shortfall + " SCU more free space."))),
  );
  return loading;
}

function renderRoute() {
  const visits = state.plan?.visits ?? [];
  const loading = renderLoading(visits);
  const first = visits[0];
  const atStop = atCargoStop(first);
  const displayVisit = nextDisplayVisit(visits);
  const preview = first !== displayVisit;
  $("route-count").textContent = state.plan ?
    plural(visits.length, "visit") + " · " + plural(state.plan.stops.length, "action") : "—";
  $("route-cost").textContent = state.plan ? state.plan.total_cost + " estimated route points" +
    (state.plan.total_jumps ? " · " + plural(state.plan.total_jumps, "jump") : "") +
    (state.plan.exact === false ? " · Approximate order" : "") : "";
  $("next-step").hidden = !first;
  const navigation = nextNavigation(first);
  const previewNavigation = preview ? nextNavigation(displayVisit) : null;
  const waypoint = preview ? displayVisit.location : navigation?.waypoint ?? first?.location;
  const isJump = navigation?.kind === "jump";
  const isApproach = navigation?.kind === "approach";
  $("arrival-status").hidden = !atStop;
  $("arrival-status").textContent = atStop ? "At " + name(first.location) + " · Cargo actions pending" : "";
  $("waypoint-label").textContent = preview ? (displayVisit.actions.length ? "Next cargo stop after this visit" : "Final destination after this visit") :
    isJump ? "Next jump gate" : isApproach ? "Next approach waypoint" : atStop ? "Current cargo stop" :
    first?.actions.length ? "Next cargo stop" : "Final destination";
  $("waypoint-name").textContent = name(waypoint);
  $("goal-name").textContent = preview ?
    (previewNavigation ? "Via " + name(previewNavigation.waypoint) : "") : isJump ?
    locations.get(navigation.waypoint).system + " → " + locations.get(navigation.arrival).system +
    (first.actions.length ? " · Cargo stop at " : " · Final destination ") + name(first.location) :
    isApproach ? "Then continue to " + name(first.location) :
    first?.actions.length > 1 ? plural(first.actions.length, "cargo action") + " at this stop" : "";
  $("complete-jump").hidden = !isJump;
  $("complete-approach").hidden = !isApproach;
  $("complete-stop").hidden = Boolean(navigation);
  $("complete-stop").textContent = atStop ? "Complete current stop" :
    first?.actions.length > 1 ? "Complete visit" : first?.actions.length ? "Mark stop complete" : "Confirm arrival";
  $("waypoint-feedback").textContent = "";
  const entries = visits.map((visit) => {
    const row = element("li", "", "stop");
    const detail = element("div", "", "stop-detail");
    const site = locations.get(visit.location);
    const heading = element("div", "", "visit-heading");
    const show = button("Locate", () => {
      state.view = site.system;
      state.selected = visit.location;
      renderMap();
      draw.focus(visit.location);
    });
    show.setAttribute("aria-label", "Show " + site.name + " on map");
    heading.append(element("strong", site.name), show);
    detail.append(heading);
    if (visit.final) detail.append(element("p", "Final destination", "visit-finish"));
    for (const { departure, arrival } of jumpLegs(visit.path)) {
      detail.append(element("p", "Jump via " + name(departure) + " → " + locations.get(arrival).system, "visit-jump"));
    }
    if (visit.approach) {
      detail.append(element("p", "Approach via " + name(visit.approach), "visit-approach"));
    }
    const checklist = element("ul", "", "visit-actions");
    for (const action of visit.actions) {
      const task = element("li", "", "visit-task");
      const mission = state.missions[action.mission];
      const isPickup = action.action === "pickup";
      const actionName = isPickup ? "Pick up" : "Deliver";
      const description = element("div", "", "task-title");
      description.append(element("span", mission.title));
      const cargo = cargoForStop(mission, action.action, action.location);
      description.append(element("p", cargo.length ? cargo.map(describeCargo).join(" · ") :
        "Cargo details unavailable", "task-cargo"));
      const ship = ships.get(state.ship);
      for (const { lot, spaces, drop } of loadingForAction(loading, action)) {
        const labels = spaces.map((space) => describeBay(ship, space)).join(" / ");
        const destination = isPickup && lot.delivery ? " → " + (drop ? "Stop " + drop + " · " : "") + name(lot.delivery) : "";
        description.append(element("p", lot.commodity + " · " + (labels || "No bay assigned") + destination, "task-bays"));
      }
      const cargoControls = element("div", "", "cargo-task-controls");
      if (isPickup) {
        const pickup = mission.pickups.find(({ location }) => location === action.location);
        const boxes = button(pickup.boxes?.length ? "Edit boxes" : "Enter boxes", () => editBoxes(mission, pickup));
        boxes.classList.add("pickup-boxes-action");
        boxes.setAttribute("aria-label", boxes.textContent + " at " + name(action.location) + " for " + mission.title);
        cargoControls.append(boxes);
      }
      if (loading) {
        const layout = button(isPickup ? "Show load map" : "Show unload map", () => {
          diagramRequest = { purpose: action.action, missionId: mission.id, location: action.location };
          updateCargoDiagram(loading, undefined, true);
        });
        layout.setAttribute("aria-label", layout.textContent + " at " + name(action.location) + " for " + mission.title);
        cargoControls.append(layout);
      }
      if (cargoControls.childElementCount) description.append(cargoControls);
      task.append(element("span", actionName, "task-kind " + action.action), description);
      if (visit === first && !navigation && visit.actions.length > 1) {
        const done = button("Done", () => finishCargo(visit, [action]));
        done.disabled = !isPickup && mission.pickups.some(({ completed }) => !completed);
        done.setAttribute("aria-label", "Complete " + actionName.toLowerCase() + " for " + mission.title);
        task.append(done);
      }
      checklist.append(task);
    }
    detail.append(checklist);
    row.append(element("span", String(visit.number), "stop-number"), detail);
    return row;
  });
  $("stops").replaceChildren(...entries);
  renderMap();
  updateCargoDiagram(loading);
}

function renderSelection() {
  const selectable = state.missions.filter(canRoute);
  const count = selectable.filter(included).length;
  $("mission-count").textContent = count + " selected";
  $("select-missions").disabled = count === selectable.length;
  $("clear-missions").disabled = count === 0 && !state.missions.some((mission) => mission.included === true);
}

function renderMissions() {
  const entries = state.missions.map((mission, index) => {
    const row = element("li", "", "mission");
    const check = element("input", "", "mission-check");
    check.type = "checkbox";
    check.checked = included(mission);
    check.disabled = !canRoute(mission);
    check.setAttribute("aria-label", "Include " + mission.title + " in route");
    check.addEventListener("change", () => {
      mission.included = check.checked;
      renderSelection();
      replan();
    });
    const detail = element("div", "", "mission-detail");
    detail.append(element("strong", mission.title));
    if (mission.telemetry?.objective) {
      detail.append(element("p", mission.telemetry.objective + progressText(mission.telemetry)));
    } else if (mission.log?.objective) {
      detail.append(element("p", mission.log.objective));
    }
    if (mission.log?.needsReview) {
      const missing = [
        [mission.log.unresolvedPickups ?? mission.log.unresolved, "pickup"],
        [mission.log.unresolvedDeliveries, "delivery"],
      ].filter(([count]) => count).map(([count, role]) => count + " unmapped " +
        (role === "delivery" && count !== 1 ? "deliveries" : role === "pickup" && count !== 1 ? "pickups" : role));
      detail.append(element("p", (missing.length ? "Game.log has " + missing.join(" and ") + ". " : "") +
        "Review the stops to include this haul."));
    } else if (!hasStops(mission) && replayView) {
      detail.append(element("p", "No cargo stops could be recovered. Use Edit stops to add them for the test."));
    } else if (!hasStops(mission)) {
      detail.append(element("p", "Use Edit stops to choose the station or outpost in the correct system."));
    } else if (mission.followObjective && !mission.pickups.length) {
      detail.append(element("p", "Pickup location missing. Use Edit stops if the cargo still needs collecting."));
    }
    for (const pickup of mission.pickups) {
      const cargo = cargoForStop(mission, "pickup", pickup.location).map(describeCargo);
      const line = element("p", [pickup.completed ? "Picked up" : "Pickup", name(pickup.location), ...cargo].join(" · "));
      const boxes = button(pickup.boxes?.length ? "Edit boxes" : "Enter boxes", () => editBoxes(mission, pickup));
      boxes.classList.add("pickup-boxes-action");
      boxes.setAttribute("aria-label", boxes.textContent + " at " + name(pickup.location) + " for " + mission.title);
      line.append(boxes);
      detail.append(line);
    }
    for (const delivery of mission.deliveries) {
      const cargo = cargoForStop(mission, "delivery", delivery.location).map(describeCargo);
      detail.append(element("p", [delivery.completed ? "Delivered" : "Delivery", name(delivery.location), ...cargo].join(" · ")));
    }
    const actions = element("div", "", "buttons");
    actions.append(button(mission.log?.needsReview ? "Review stops" : "Edit stops", () => editMission(mission)));
    const completedStop = mission.deliveries.findLast(({ completed }) => completed) ??
      mission.pickups.findLast(({ completed }) => completed);
    if (completedStop) {
      actions.append(button("Undo stop", () => {
        completedStop.completed = false;
        renderMissions();
        replan();
      }));
    }
    const remove = button("Remove", () => {
      if (mission === editingMission) resetMissionForm();
      if (mission.telemetry?.key === currentContract) dismissedContract = currentContract;
      if (mission.log?.id) dismissedHauls.add(mission.log.id);
      state.missions.splice(index, 1);
      renderMissions();
      replan();
    });
    remove.setAttribute("aria-label", "Remove " + mission.title);
    actions.append(remove);
    row.append(check, detail, actions);
    return row;
  });
  $("missions").replaceChildren(...entries);
  renderSelection();
}

function setStart(id) {
  if (!locations.has(id)) return;
  state.start = id;
  $("start").value = id;
  replan();
}

function setManualStart(id) {
  if (!locations.has(id)) return;
  state.followGame = false;
  renderLocationFollow();
  setStart(id);
}

function followGameLocation() {
  if (!state.followGame || !gameLocationId || gameLocationId === state.start) return false;
  if (state.view === locations.get(state.start).system) state.view = locations.get(gameLocationId).system;
  setStart(gameLocationId);
  return true;
}

function renderLocationFollow() {
  $("follow-game-location").checked = state.followGame;
  $("follow-game-location").disabled = false;
  const status = $("location-follow-status");
  status.hidden = !state.followGame || (!gameLocationId && telemetryPhase === "idle");
  const message = gameLocationId ? "Live location · " + name(gameLocationId) :
    "Waiting for a mapped game location.";
  if (status.textContent !== message) status.textContent = message;
}

function progressText({ total, completed }) {
  return total ? " (" + completed + "/" + total + " complete)" : "";
}

function cleanTitle(title) {
  return normalizeLocation((title ?? "").replace(/\[[^\]]*\]/g, ""));
}

function matchingHauls(definition, title) {
  const byDefinition = definition && loggedHauls.filter((haul) =>
    haul.definition.toLowerCase() === definition.toLowerCase());
  if (byDefinition?.length) return byDefinition;
  return title ? loggedHauls.filter((haul) => haul.title && cleanTitle(haul.title) === cleanTitle(title)) : [];
}

function loggedStops(haul, mission, role) {
  const known = new Map();
  const missing = [];
  const add = (location, completed, objective) => {
    const data = known.get(location) ?? { location, completed: true, cargo: [] };
    data.completed &&= completed;
    const cargo = parseCargoDetails(objective);
    if (cargo) data.cargo.push(cargo);
    known.set(location, data);
  };
  for (const marker of haul[cargoKey(role)]) {
    const parsed = parseCargoLocations(role, marker.objective);
    const location = marker.location ?? (parsed.length === 1 ? parsed[0] : null);
    if (location && locations.has(location)) add(location, marker.completed, marker.objective);
    else missing.push(marker);
  }
  const observed = [...new Set([
    ...parseCargoLocations(role, haul.objective, haul.title),
    ...parseCargoLocations(role, mission.telemetry?.objective, mission.telemetry?.title),
  ])].filter((id) => !known.has(id));
  if (missing.length === 1 && observed.length === 1) {
    const marker = missing.pop();
    add(observed[0], marker.completed, marker.objective);
  }
  if (!haul[cargoKey(role)].length) {
    for (const id of observed) add(id, false);
  }
  for (const stop of known.values()) {
    if (stop.cargo.length) continue;
    const line = cargoAtLocation(role, stop.location, mission.telemetry?.objective);
    stop.cargo = line.length ? line : cargoAtLocation(role, stop.location, haul.objective);
  }
  return { stops: [...known.values()], missing: missing.length };
}

function applyLoggedHaul(mission, haul) {
  const reviewed = mission.log?.reviewed === true || mission.followObjective === false;
  const log = { id: haul.id, objective: haul.objective, reviewed, needsReview: false };
  for (const role of CARGO_ROLES) {
    const key = cargoKey(role);
    const { stops, missing } = loggedStops(haul, mission, role);
    const minimum = stops.length + missing;
    const previous = mission[key];
    const keepPrevious = reviewed || missing > 0 || !stops.length;
    const combined = new Map(keepPrevious ? previous.map((stop) => [stop.location, stop]) : []);
    for (const stop of stops) {
      const prior = previous.find(({ location }) => location === stop.location);
      if (reviewed && previous.length >= minimum && !prior) continue;
      combined.set(stop.location, {
        ...prior, ...stop,
        completed: !!(stop.completed || prior?.completed),
        cargo: prior?.cargoEdited || !stop.cargo.length ? prior?.cargo : stop.cargo,
      });
    }
    mission[key] = [...combined.values()];
    const unresolved = reviewed ? Math.max(0, minimum - mission[key].length) : missing;
    if (role === "pickup") {
      log.unresolvedPickups = unresolved;
      log.minimumPickups = minimum;
    } else {
      log.unresolvedDeliveries = unresolved;
      log.minimumDeliveries = minimum;
    }
    if (unresolved) log.needsReview = true;
  }
  mission.log = log;
}

function describeReplayQueue() {
  const total = state.missions.length;
  const routable = state.missions.filter(canRoute).length;
  $("recent-mission-status").textContent = total ?
    "Test queue · " + plural(total, "mission") + " · " + routable + " ready to route." :
    "No recent contract acceptances were found in Game.log.";
}

async function loadRecentMissions() {
  const reload = $("reload-recent-missions");
  reload.disabled = true;
  const status = $("recent-mission-status");
  status.textContent = "Reading recent accepted contracts from Game.log…";
  try {
    const response = await fetch("/api/recent-missions");
    const hauls = await response.json();
    if (!response.ok) throw new Error(hauls.error ?? "Could not read recent missions.");
    resetMissionForm();
    state.placements = {};
    let availableStops = 128;
    state.missions = hauls.map((haul) => {
      const mission = { id: missionId(), title: haul.title || "Accepted contract", pickups: [], deliveries: [] };
      applyLoggedHaul(mission, haul);
      for (const stop of [...mission.pickups, ...mission.deliveries]) {
        if (stop.cargo) stop.cargo = stop.cargo.map(({ commodity, amount, unit }) => ({ commodity, amount, unit }));
      }
      const count = mission.pickups.length + mission.deliveries.length;
      mission.included = canRoute(mission) && count <= availableStops;
      if (mission.included) availableStops -= count;
      return mission;
    });
    renderMissions();
    describeReplayQueue();
    replan();
  } catch (error) {
    status.textContent = error.message || "Could not read recent missions.";
  } finally {
    reload.disabled = false;
  }
}

async function syncGameLog(refresh = false) {
  if (gameLogRequest && !refresh) return;
  gameLogRequest?.abort();
  if (refresh) {
    loggedHauls = [];
    $("log-mission-status").hidden = true;
  }
  const request = new AbortController();
  gameLogRequest = request;
  try {
    const response = await fetch("/api/logged-hauls", { signal: request.signal });
    if (!response.ok) return;
    const hauls = await response.json();
    if (request.signal.aborted) return;
    loggedHauls = hauls;
    const logStatus = $("log-mission-status");
    const statusText = loggedHauls.length ?
      plural(loggedHauls.length, "hauling contract") + " found in Game.log. Import updates automatically." :
      "Watching Game.log for hauling contracts.";
    if (logStatus.textContent !== statusText) logStatus.textContent = statusText;
    logStatus.hidden = false;
    const queue = state.missions;
    let changed = false;
    for (const haul of loggedHauls) {
      if (dismissedHauls.has(haul.id)) continue;
      const trackedMatches = queue.filter((mission) => {
        if (!mission.telemetry || mission.log) return false;
        const matches = matchingHauls(mission.telemetry.definition, mission.telemetry.title ?? mission.title);
        return matches.length === 1 && matches[0].id === haul.id;
      });
      let mission = queue.find((entry) => entry.log?.id === haul.id) ??
        (trackedMatches.length === 1 ? trackedMatches[0] : null);
      if (!mission) {
        mission = { id: missionId(), title: haul.title || "Game haul", pickups: [], deliveries: [], included: false };
        queue.push(mission);
      }
      const before = JSON.stringify(mission);
      applyLoggedHaul(mission, haul);
      changed ||= before !== JSON.stringify(mission);
    }
    if (changed) {
      persist();
      renderMissions();
      replan();
    }
  } catch {
    // Telemetry and manual planning remain available without the game log.
  } finally {
    if (gameLogRequest === request) gameLogRequest = null;
  }
}

function syncTrackedMission() {
  if (!snapshot.title && !snapshot.contract_id && !snapshot.objective) {
    currentContract = null;
    dismissedContract = null;
    return;
  }
  const key = JSON.stringify([snapshot.contract_id, snapshot.title, snapshot.giver, snapshot.ends_at]);
  currentContract = key;
  if (key === dismissedContract) return;
  dismissedContract = null;
  const { objective, completed, total } = snapshot;
  const metadata = { key, objective, completed, total, definition: snapshot.contract_id, title: snapshot.title };
  const queue = state.missions;
  const logMatches = matchingHauls(snapshot.contract_id, snapshot.title);
  let mission = queue.find((item) => item.telemetry?.key === key) ??
    (logMatches.length === 1 ? queue.find((item) => item.log?.id === logMatches[0].id && !item.telemetry) : null);
  const previous = mission && JSON.stringify(mission);
  if (!mission) {
    mission = {
      id: missionId(),
      title: (snapshot.title || "Tracked game mission").slice(0, 100),
      pickups: [],
      deliveries: [],
      included: false,
      followObjective: true,
    };
    queue.push(mission);
  }
  mission.telemetry = metadata;
  const haul = mission.log ? loggedHauls.find(({ id }) => id === mission.log.id) : logMatches.length === 1 ? logMatches[0] : null;
  const oldStops = JSON.stringify([mission.pickups, mission.deliveries, canRoute(mission)]);
  if (haul && !dismissedHauls.has(haul.id)) {
    applyLoggedHaul(mission, haul);
  } else if (!mission.log && mission.followObjective) {
    for (const role of CARGO_ROLES) {
      const stops = mission[cargoKey(role)];
      const observed = parseCargoLocations(role, objective, snapshot.title);
      for (const id of observed) {
        let stop = stops.find(({ location }) => location === id);
        if (!stop) {
          stop = { location: id, completed: false };
          stops.push(stop);
        }
        const cargo = cargoAtLocation(role, id, objective);
        if (!stop.cargoEdited && cargo.length) stop.cargo = cargo;
      }
    }
  }
  if (previous === JSON.stringify(mission)) return;
  const routeChanged = oldStops !== JSON.stringify([mission.pickups, mission.deliveries, canRoute(mission)]);
  persist();
  renderMissions();
  if (!previous || (routeChanged && mission.included !== false)) replan();
}

function renderSnapshot() {
  $("snapshot").hidden = !snapshot;
  if (!snapshot) return;
  $("game-location").textContent = snapshot.location.join(" / ") || "Location unavailable";
  $("use-game-start").disabled = !gameLocationId;
  $("game-contract").textContent = snapshot.title || "No tracked contract details";
  $("game-objective").textContent = (snapshot.objective || "No visible current objective") + progressText(snapshot);
  $("prefill-objective").disabled = !currentContract;
}

const live = createLiveTelemetry({
  shared: pairedView,
  onSnapshot(frame) {
    const previousId = gameLocationId;
    snapshot = frame;
    gameLocationId = resolveGameLocation(frame.location, catalog.locations);
    if (!followGameLocation() && previousId !== gameLocationId && state.plan) renderRoute();
    syncTrackedMission();
    renderSnapshot();
    renderLocationFollow();
  },
  onStatus(message, phase) {
    telemetryPhase = phase;
    if (["idle", "blocked", "retry"].includes(phase) && gameLocationId) {
      gameLocationId = null;
      renderRoute();
      renderSnapshot();
    }
    renderTelemetryControls(message);
    renderLocationFollow();
  },
});

function renderTelemetryControls(message) {
  const { configured, remembered } = live.settings();
  const active = ["polling", "connected", "retry"].includes(telemetryPhase);
  $("pause-telemetry").hidden = pairedView || !active;
  $("resume-telemetry").hidden = pairedView || active || !configured || telemetryPhase === "blocked";
  $("forget-telemetry").hidden = pairedView || (!configured && !remembered);
  if (message) $("telemetry-feedback").textContent = message;
  const liveStatus = $("live-mission-status");
  liveStatus.hidden = !active;
  liveStatus.textContent = telemetryPhase === "connected" ?
    "Telemetry connected. It adds details for the currently tracked contract." : message;
}

function renderGameInstallSettings(result, confirmation = "") {
  const status = $("game-install-status");
  $("game-install-path").value = result.configured_path ?? "";
  const source = result.source === "configured" ? "Using the saved location" :
    result.source === "environment" ? "Using STAR_MAP_GAME_LOG" : "Using automatic detection";
  const log = result.log_path ? "Game.log at " + result.log_path + "." : "";
  status.textContent = [confirmation, source + ".", log, result.error].filter(Boolean).join(" ");
}

async function loadGameInstallSettings() {
  const status = $("game-install-status");
  try {
    const response = await fetch("/api/game-install");
    const result = await response.json();
    if (!response.ok) throw new Error(result.error || "Could not load the Star Citizen installation setting.");
    renderGameInstallSettings(result);
  } catch (error) {
    status.textContent = error.message;
  }
}

async function saveGameInstallSettings(path) {
  const status = $("game-install-status");
  const save = $("game-install-form").querySelector('[type="submit"]');
  const reset = $("game-install-auto");
  if (save.disabled) return;
  save.disabled = true;
  reset.disabled = true;
  status.textContent = "Checking the Star Citizen log location…";
  try {
    const response = path === null ? await fetch("/api/game-install", { method: "DELETE" }) :
      await fetch("/api/game-install", {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ path }),
      });
    const result = await response.json();
    if (!response.ok) throw new Error(result.error || "Could not update the Star Citizen installation location.");
    renderGameInstallSettings(result, path === null ? "Automatic detection restored." : "Location saved.");
    await syncGameLog(true);
  } catch (error) {
    status.textContent = error.message;
  } finally {
    save.disabled = false;
    reset.disabled = false;
  }
}

function resetMissionForm() {
  editingMission = null;
  $("mission-form").reset();
  for (const role of CARGO_ROLES) setCargoField($(role).locationPicker);
  for (const role of CARGO_ROLES) $("additional-" + cargoKey(role)).replaceChildren();
  $("add-mission").textContent = "Add mission";
  $("cancel-edit").hidden = true;
  $("contract-text").value = "";
  $("contract-import").open = false;
  $("mission-feedback").textContent = "";
}

function attachCargoEditor(picker, role) {
  const label = element("label", role === "pickup" ? "Cargo to collect" : "Cargo to deliver", "field cargo-field");
  const field = element("textarea");
  field.rows = 1;
  field.maxLength = 1000;
  field.placeholder = "24 SCU of Carbon";
  label.append(field);
  picker.root.parentElement.after(label);
  picker.cargoField = field;
  picker.initialCargo = "";
}

function setCargoField(picker, stop) {
  picker.value = stop?.location ?? "";
  picker.initialCargo = (stop?.cargo ?? []).map(describeCargo).join("\n");
  picker.cargoField.value = picker.initialCargo;
}

function manualCargo(text) {
  return text.split(/[\n;]+/).map((line) => line.trim()).filter(Boolean).map((line) => {
    const stated = parseCargoDetails(line) ?? parseCargoDetails(line.replace(/^(\d[\d,.]*\s*SCU)\s+(?!of\b)/i, "$1 of "));
    if (stated?.amount > 0) return stated;
    if (!/^\d/.test(line)) return { commodity: line, amount: null, unit: null };
    throw new Error("Enter cargo as a name or an amount such as 24 SCU of Carbon, one item per line.");
  });
}

function addCargoField(role, stop) {
  const row = element("div", "", "pickup-row");
  const fields = element("div", "", "stop-entry-fields");
  const label = element("label", "Additional " + role, "field");
  const mount = element("div");
  const picker = createLocationPicker(mount, cargoLocations, {
    label: "Additional " + role + " location",
    placeholder: "Search locations",
  });
  picker.root.locationPicker = picker;
  label.append(picker.root);
  fields.append(label);
  row.append(fields, button("Remove", () => row.remove()));
  $("additional-" + cargoKey(role)).append(row);
  attachCargoEditor(picker, role);
  setCargoField(picker, stop);
  return picker;
}

function cargoFields(role) {
  return [$(role), ...$("additional-" + cargoKey(role)).querySelectorAll(".location-picker")]
    .map((mount) => mount.locationPicker);
}

function editMission(mission) {
  editingMission = mission;
  $("mission-title").value = mission.title;
  for (const role of CARGO_ROLES) {
    const key = cargoKey(role);
    const stops = mission[key];
    setCargoField($(role).locationPicker, stops[0]);
    $("additional-" + key).replaceChildren();
    for (const stop of stops.slice(1)) addCargoField(role, stop);
    const minimum = role === "pickup" ? mission.log?.minimumPickups : mission.log?.minimumDeliveries;
    if (mission.log?.needsReview) {
      for (let index = Math.max(1, stops.length); index < minimum; index += 1) addCargoField(role);
    }
  }
  $("add-mission").textContent = "Save mission";
  $("cancel-edit").hidden = false;
  $("contract-text").value = "";
  $("contract-import").open = Boolean(mission.telemetry && !mission.pickups.length);
  $("mission-feedback").textContent = mission.log?.needsReview ?
    "Compare the stops with the mobiGlas itinerary and fill in any missing sites." : mission.telemetry ?
    "Saving these stops keeps your route choices when the game objective changes." : "";
  $("mission-title").focus();
}

function bind() {
  $("open-recent-missions").hidden = pairedView || replayView;
  $("return-live-missions").hidden = !replayView;
  $("reload-recent-missions").hidden = !replayView;
  $("recent-mission-status").hidden = !replayView;
  if (replayView) {
    $("reload-recent-missions").addEventListener("click", loadRecentMissions);
    $("open-mobile").hidden = true;
    $("open-telemetry").hidden = true;
    document.querySelector(".follow-location").hidden = true;
  } else bindPhoneSharing();
  $("zoom-in").addEventListener("click", () => draw.zoom(1.2));
  $("zoom-out").addEventListener("click", () => draw.zoom(1 / 1.2));
  $("fit-map").addEventListener("click", () => draw.resetView());
  for (const control of document.querySelectorAll("[data-view]")) {
    control.addEventListener("click", () => {
      state.view = control.dataset.view;
      if (state.view !== "all" && state.view !== locations.get(state.selected)?.system) state.selected = null;
      renderMap();
    });
  }
  $("start").addEventListener("change", () => setManualStart($("start").value));
  $("end-location").addEventListener("change", () => {
    state.end = $("end-location").value;
    replan();
  });
  $("cargo-ship").addEventListener("change", () => {
    state.ship = $("cargo-ship").value;
    persist();
    renderRoute();
  });
  $("use-selected").addEventListener("click", () => setManualStart(state.selected));
  $("follow-game-location").addEventListener("change", () => {
    state.followGame = $("follow-game-location").checked;
    renderLocationFollow();
    if (!followGameLocation()) {
      persist();
      renderRoute();
    }
  });
  $("cancel-edit").addEventListener("click", resetMissionForm);
  for (const role of CARGO_ROLES) {
    $("add-" + role).addEventListener("click", () => addCargoField(role).focus());
  }
  $("apply-contract-text").addEventListener("click", () => {
    const text = $("contract-text").value;
    let found = false;
    for (const role of CARGO_ROLES) {
      for (const id of parseCargoLocations(role, text, $("mission-title").value)) {
        found = true;
        const fields = cargoFields(role);
        const picker = fields.find((field) => field.value === id) ??
          fields.find((field) => !field.value && !field.cargoField.value.trim()) ?? addCargoField(role);
        picker.value = id;
        const cargo = cargoAtLocation(role, id, text);
        if (cargo.length && !picker.cargoField.value.trim()) picker.cargoField.value = cargo.map(describeCargo).join("\n");
      }
    }
    $("mission-feedback").textContent = found ?
      "Review the suggested stops, then save the mission." :
      "No pickup or delivery matched the map. Choose the locations from the menus.";
  });
  function selectMissions(selected) {
    for (const mission of state.missions) {
      if (!selected || canRoute(mission)) mission.included = selected;
    }
    renderMissions();
    replan();
  }
  $("select-missions").addEventListener("click", () => selectMissions(true));
  $("clear-missions").addEventListener("click", () => selectMissions(false));
  $("mission-form").addEventListener("submit", (event) => {
    event.preventDefault();
    const title = $("mission-title").value.trim();
    let pickups;
    let deliveries;
    try {
      [pickups, deliveries] = CARGO_ROLES.map((role) => {
        const stops = new Map();
        for (const field of cargoFields(role)) {
          const location = field.value;
          const text = field.cargoField.value.trim();
          if (!location) {
            if (text) throw new Error("Choose a " + role + " location for the cargo you entered.");
            continue;
          }
          if (stops.has(location)) throw new Error("Combine cargo for the same " + role + " into one stop, one item per line.");
          const prior = editingMission?.[cargoKey(role)].find((stop) => stop.location === location);
          const updated = { ...prior, location, completed: prior?.completed ?? false };
          if (text !== field.initialCargo || (!prior && text)) {
            updated.cargo = manualCargo(text);
            updated.cargoEdited = true;
          }
          stops.set(location, updated);
        }
        return [...stops.values()];
      });
    } catch (error) {
      $("mission-feedback").textContent = error.message;
      return;
    }
    if (!title || (!pickups.length && !deliveries.length)) {
      $("mission-feedback").textContent = "Enter a mission name and choose a pickup or delivery.";
      return;
    }
    if (editingMission?.log?.needsReview &&
        (pickups.length < editingMission.log.minimumPickups || deliveries.length < editingMission.log.minimumDeliveries)) {
      $("mission-feedback").textContent = "Choose every pickup and delivery listed in the contract before saving this haul.";
      return;
    }
    if (editingMission) {
      Object.assign(editingMission, { title, pickups, deliveries, followObjective: false });
      if (editingMission.log) {
        editingMission.log.reviewed = true;
        editingMission.log.needsReview = false;
      }
    } else {
      state.missions.push({ id: missionId(), title, pickups, deliveries });
    }
    resetMissionForm();
    renderMissions();
    replan();
  });
  $("copy-waypoint").addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText($("waypoint-name").textContent);
      $("waypoint-feedback").textContent = "Copied for the in-game map search.";
    } catch {
      $("waypoint-feedback").textContent = "Clipboard unavailable. Use the waypoint name in the game map search.";
    }
  });
  $("complete-stop").addEventListener("click", () => {
    const visit = state.plan?.visits[0];
    if (visit) finishCargo(visit);
  });
  function confirmNavigation(kind) {
    const navigation = nextNavigation(state.plan?.visits[0]);
    if (navigation?.kind !== kind) return;
    if (state.view !== "all") state.view = locations.get(navigation.arrival).system;
    setStart(navigation.arrival);
  }
  $("complete-jump").addEventListener("click", () => confirmNavigation("jump"));
  $("complete-approach").addEventListener("click", () => confirmNavigation("approach"));

  const dialog = $("telemetry-dialog");
  if (pairedView) {
    $("telemetry-form").hidden = true;
    $("game-install-settings").hidden = true;
    $("telemetry-instructions").textContent = "This device follows the telemetry connection on your computer.";
  } else if (!replayView) {
    $("game-install-settings").hidden = false;
    loadGameInstallSettings();
  }
  $("open-telemetry").addEventListener("click", () => dialog.showModal());
  $("close-telemetry").addEventListener("click", () => dialog.close());
  dialog.addEventListener("close", () => { $("passphrase").value = ""; });
  $("telemetry-form").addEventListener("submit", (event) => {
    event.preventDefault();
    live.start($("passphrase").value, $("remember-passphrase").checked);
    $("passphrase").value = "";
  });
  $("pause-telemetry").addEventListener("click", () => live.stop());
  $("resume-telemetry").addEventListener("click", () => live.resume(true));
  $("forget-telemetry").addEventListener("click", () => {
    live.forget();
    $("remember-passphrase").checked = false;
  });
  $("game-install-form").addEventListener("submit", (event) => {
    event.preventDefault();
    const path = $("game-install-path").value.trim();
    if (!path) {
      $("game-install-status").textContent = "Enter a game folder, channel folder, or full Game.log path.";
      return;
    }
    void saveGameInstallSettings(path);
  });
  $("game-install-auto").addEventListener("click", () => void saveGameInstallSettings(null));
  $("use-game-start").addEventListener("click", () => {
    if (gameLocationId) setStart(gameLocationId);
    dialog.close();
  });
  $("prefill-objective").addEventListener("click", () => {
    dismissedContract = null;
    syncTrackedMission();
    const mission = state.missions.find((item) => item.telemetry?.key === currentContract);
    if (!mission) return;
    dialog.close();
    editMission(mission);
  });
}

try {
  const responses = await Promise.all([fetch("/api/map"), fetch("/api/cargo-ships")]);
  if (responses.some((response) => !response.ok)) throw new Error();
  const [mapData, shipData] = await Promise.all(responses.map((response) => response.json()));
  catalog = mapData;
  ships = new Map(shipData.ships.map((ship) => [ship.id, ship]));
  locations = new Map(catalog.locations.map((location) => [location.id, location]));
  cargoLocations = catalog.locations.filter(({ kind }) => kind !== "body");
  fillSelect($("start"), "", catalog.locations);
  fillSelect($("end-location"), "Finish at the last cargo stop");
  for (const ship of ships.values()) $("cargo-ship").append(new Option(ship.name, ship.id));
  for (const role of CARGO_ROLES) {
    const picker = createLocationPicker($(role), cargoLocations, {
      label: role === "pickup" ? "Pickup location" : "Drop-off location",
      placeholder: "Search locations",
    });
    picker.root.locationPicker = picker;
    attachCargoEditor(picker, role);
  }
  const stored = savedPlan(replayView);
  const initialPlan = pairedView && !stored ? await fetch("/api/mobile-plan")
    .then((response) => response.ok ? response.json() : null).catch(() => null) : null;
  restore(stored ?? (replayView ? { start: state.start, ...savedPlan(), missions: [], placements: {}, followGame: false } : initialPlan));
  $("start").value = state.start;
  $("end-location").value = state.end;
  $("cargo-ship").value = state.ship;
  bind();
  renderMissions();
  renderLocationFollow();
  renderTelemetryControls();
  if (replayView && !stored) await loadRecentMissions();
  else {
    replan();
    if (replayView) describeReplayQueue();
    else {
      live.resume();
      void syncGameLog();
      setInterval(syncGameLog, 6000);
    }
  }
} catch {
  $("route-status").textContent = "Could not load the location catalog. Restart the companion and refresh this page.";
}

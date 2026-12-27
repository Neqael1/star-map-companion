import { createMap } from "/map.js";
import { createLiveTelemetry } from "/live-telemetry.js";
import { cargoClauses, parseCargoDetails } from "/mission-objective.js";
import { CARGO_ROLES, canRoute, cargoKey, createMissionSync, hasStops, matchingHauls } from "/mission-sync.js";
import { cargoWaypoints } from "/cargo-route.js";
import { cargoForStop, cargoLots } from "/mission-cargo.js";
import { buildLoadingPlan, loadingForAction, loadingLayoutForAction } from "/loading-plan.js";
import { createCrateEditor, describeBoxes } from "/crate-editor.js";
import { containerLimit, createCargoDiagram, shipGroups } from "/cargo-diagram.js";
import { createCargoScenePanel, nameList } from "/cargo-scene-panel.js";
import { resolveGameLocation } from "/game-location.js";
import { createLocationPicker } from "/location-picker.js";
import { bindPhoneSharing, pairedView, planStorageKey, sharePlan } from "/mobile-share.js";

const $ = (id) => document.getElementById(id);
const SYSTEMS = ["Stanton", "Pyro", "Nyx"];
const replayView = !pairedView && new URLSearchParams(location.search).get("queue") === "recent";
const replayStorageKey = planStorageKey + "-recent";
const state = {
  start: "everus", end: "", ship: "", placements: {}, missions: [],
  view: "all", selected: null, plan: null, followGame: true,
  // Contracts the player removed while the game still lists them.
  dismissedHauls: new Set(), dismissedContract: null,
};
const MAX_DISMISSED = 200;
let catalog;
let locations;
let cargoLocations;
let missionSync;
let ships;
let requestNumber = 0;
let snapshot;
let gameLocationId = null;
let editingMission;
let missionEntriesAtOpen;
let discardWarned = false;
let telemetryPhase = "idle";
let currentContract;
let loggedHauls = [];
let gameLogRequest;
let loadPreview;
let diagramRequest;
let viewChosen = false;
let planProblem = "";
let waypointToCopy = "";
// Stops the player opened or closed in the flight plan, by location and visit order.
const stopToggles = new Map();
// Where cargo was last stowed this session, by ship, so that undoing an action puts it back in the same bay.
const stowed = new Map();

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text) node.textContent = text;
  if (className) node.className = className;
  return node;
}

function icon(id) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("class", "icon");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
  use.setAttribute("href", "#i-" + id);
  svg.append(use);
  return svg;
}

function button(text, handler, style = "") {
  const node = element("button", text, ("button " + style).trim());
  node.type = "button";
  node.addEventListener("click", handler);
  return node;
}

function iconButton(id, label, handler) {
  const node = element("button", "", "icon-button");
  node.type = "button";
  node.title = label;
  node.setAttribute("aria-label", label);
  node.append(icon(id));
  node.addEventListener("click", handler);
  return node;
}

const CONTROLS = "button, input, summary";
const LISTS = ["stops", "mission-list", "loading-bays"];
let heldFocus = null;

const controlName = (node) => node.dataset.control ?? node.getAttribute("aria-label") ?? node.textContent;

/** Remember which control of a list has the focus, in terms that survive drawing the list again. */
function holdFocus(node) {
  const list = LISTS.map($).find((item) => item.contains(node));
  const row = list && [...list.children].find((item) => item.contains(node));
  heldFocus = row ? { list, key: row.dataset.key, index: [...list.children].indexOf(row), name: controlName(node) } : null;
}

/** Give the focus back to the same control, or to its row or neighbor when the control is gone. */
function returnFocus() {
  if (!heldFocus?.list.childElementCount || document.activeElement !== document.body) return;
  const rows = [...heldFocus.list.children];
  const own = rows.find(({ dataset }) => dataset.key === heldFocus.key);
  const controls = [...(own ?? rows[Math.min(heldFocus.index, rows.length - 1)]).querySelectorAll(CONTROLS)];
  const same = own && controls.find((node) => controlName(node) === heldFocus.name && !node.disabled);
  (same ?? controls.find((node) => !node.disabled))?.focus({ preventScroll: true });
}

/** Replace the rows of a list without taking the focus away from someone using the keyboard. */
function updateList(id, rows) {
  const list = $(id);
  if (list.contains(document.activeElement)) holdFocus(document.activeElement);
  const held = heldFocus?.list === list;
  list.replaceChildren(...rows);
  if (held) returnFocus();
}

document.addEventListener("focusin", ({ target }) => {
  if (!target.closest("dialog, .toast")) holdFocus(target);
});
document.addEventListener("pointerdown", ({ target }) => {
  if (!target.closest("dialog, .toast") && !target.closest(CONTROLS)) heldFocus = null;
});
// A dialog returns the focus to the button that opened it, which may have been drawn again since.
document.addEventListener("close", returnFocus, true);

const VIEWS = ["plan", "map", "cargo", "missions"];
const wideLayout = matchMedia("(min-width: 1200px)");

/** Show the view named in the address. The flight plan is always open beside the others on wide screens. */
function showView() {
  const requested = VIEWS.find((view) => "#" + view === location.hash);
  const view = wideLayout.matches && (!requested || requested === "plan") ? "map" : requested ?? "plan";
  if (document.body.dataset.view === view) return;
  const apply = () => {
    document.body.dataset.view = view;
    for (const link of document.querySelectorAll("[data-nav]")) {
      if (link.dataset.nav === view) link.setAttribute("aria-current", "page");
      else link.removeAttribute("aria-current");
    }
  };
  const animate = document.body.dataset.view && document.startViewTransition &&
    !matchMedia("(prefers-reduced-motion: reduce)").matches;
  // A quick second switch cancels the first animation, which is fine.
  if (animate) document.startViewTransition(apply).ready.catch(() => {});
  else apply();
}

let toastTimer;
let toastUndo = null;

function hideToast() {
  clearTimeout(toastTimer);
  toastUndo = null;
  $("toast").hidden = true;
  returnFocus();
}

function undoLast() {
  const undo = toastUndo;
  hideToast();
  undo?.();
}

/** Confirm an action briefly, with a way to take it back where there is one. */
function toast(message, undo) {
  toastUndo = undo ?? null;
  $("toast-text").textContent = message;
  $("toast-action").hidden = !undo;
  $("toast").hidden = false;
  startToastTimer();
}

/** Hide the message after a while, but not while someone is about to use it. */
function startToastTimer() {
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    if ($("toast").matches(":hover, :focus-within")) startToastTimer();
    else hideToast();
  }, toastUndo ? 9000 : 4000);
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
    if (Array.isArray(saved.dismissedHauls)) state.dismissedHauls = new Set(saved.dismissedHauls);
    state.dismissedContract = saved.dismissedContract ?? null;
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
  const { start, end, ship, placements, missions, followGame, dismissedContract } = state;
  const dismissedHauls = [...state.dismissedHauls].slice(-MAX_DISMISSED);
  try {
    const storage = replayView ? sessionStorage : localStorage;
    storage.setItem(replayView ? replayStorageKey : planStorageKey,
      JSON.stringify({ start, end, ship, placements, missions, followGame, dismissedHauls, dismissedContract }));
    if (!pairedView && !replayView) sharePlan();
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

function included(mission) {
  return canRoute(mission) && mission.included !== false;
}

const draw = createMap($("star-map"), (id) => {
  state.selected = id;
  renderMap();
});

draw.setInsets({ top: 60, bottom: 60, left: 12, right: 12 });

function renderMap() {
  for (const control of document.querySelectorAll("[data-system]")) {
    control.setAttribute("aria-pressed", String(control.dataset.system === state.view));
  }
  $("selection").hidden = !state.selected;
  $("selected-name").textContent = name(state.selected);
  $("selected-system").textContent = locations.get(state.selected)?.system ?? "";
  $("finish-selected").hidden = !cargoLocations.some(({ id }) => id === state.selected);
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

/** Open the chart of the route's system, or all systems when it crosses between them. */
function chooseMapView() {
  if (viewChosen || !state.plan) return;
  const systems = new Set([state.start, ...state.plan.visits.flatMap(({ path }) => path)]
    .map((id) => locations.get(id).system));
  state.view = systems.size === 1 ? [...systems][0] : "all";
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
  // Keep the last route on screen unless the new one takes long enough to notice.
  const waiting = setTimeout(() => {
    $("route-status").textContent = "Calculating route…";
    renderRoute();
  }, 300);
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
    planProblem = "";
    chooseMapView();
    $("route-status").textContent = plan.visits.length ? "" : plan.end ?
      "You've arrived at " + name(plan.end.location) + "." :
      selected.length ? "Every stop on this route is complete." :
      state.missions.length ? "Tick the missions you want to fly and the route appears here." :
      "Add a mission and the route appears here.";
  } catch (error) {
    if (request !== requestNumber) return;
    planProblem = error.message;
    $("route-status").textContent = planProblem;
  } finally {
    clearTimeout(waiting);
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
  const { start } = state;
  const finished = [];
  for (const action of actions) {
    const mission = state.missions[action.mission];
    if (action.action === "delivery" && !mission.pickups.every((pickup) => pickup.completed)) continue;
    const key = cargoKey(action.action);
    mission[key].find((stop) => stop.location === action.location).completed = true;
    finished.push({ id: mission.id, key, location: action.location });
  }
  renderMissions();
  setStart(state.followGame && gameLocationId ? gameLocationId : visit.location);
  toast(name(visit.location) + (finished.length === visit.actions.length ? " complete" : " updated"), () => {
    for (const { id, key, location } of finished) {
      const stop = state.missions.find((mission) => mission.id === id)?.[key].find((stop) => stop.location === location);
      if (stop) stop.completed = false;
    }
    renderMissions();
    setStart(state.followGame && gameLocationId ? gameLocationId : start);
  });
}

function describeCargo({ commodity, amount, unit }) {
  const quantity = amount == null ? "" : [amount, unit].filter(Boolean).join(" ");
  if (quantity && commodity) return quantity + " of " + commodity;
  return quantity || commodity || "Cargo not listed";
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
  return label + " (" + (placements?.length ? describeBoxes(boxSizes(placements)) : amount + " SCU") + ")";
}

const cargoDiagram = createCargoDiagram({
  missionName: (index) => state.missions[index]?.title ?? "",
  locationName: name,
  onClose() { diagramRequest = null; },
});

const cargoScene = createCargoScenePanel({
  onFocus: markFocusedBay,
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
  if (!diagramRequest || !loading || !state.plan) return;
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
      subtitle: "Stop " + visit.number + ", " + state.missions[index].title,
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
    if (!ship) return "Choose your ship in Cargo to get a bay.";
    if (!included(mission)) return "Tick this mission to get a bay.";
    if (!state.plan || loadPreview?.ship !== ship.id) return "Waiting for the flight plan.";
    const destination = entry.delivery || (mission.deliveries.length === 1 ? mission.deliveries[0].location : null);
    const lot = loadPreview.lots.find((candidate) => candidate.boxes?.length &&
      candidate.mission === state.missions.indexOf(mission) && candidate.pickup === location &&
      candidate.commodity.toLocaleLowerCase() === entry.commodity.toLocaleLowerCase() && candidate.delivery === destination);
    const spaces = lot && loadPreview.loading.assignments.get(lot.id);
    if (spaces?.length) return spaces.map((space) => describeBay(ship, space)).join(", ");
    const failure = lot && loadPreview.loading.unassigned.find((problem) => problem.lot.id === lot.id);
    return failure?.reason ?? (failure ? "Needs " + failure.shortfall + " SCU more free space." : "No bay needed yet.");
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

/** One line per mission and reason, however many of its stops are affected. */
function missionProblems(unresolved) {
  const groups = new Map();
  for (const { mission, location, reason } of unresolved) {
    const key = mission + "/" + reason;
    if (!groups.has(key)) groups.set(key, { mission, reason, places: [] });
    if (location) groups.get(key).places.push(name(location));
  }
  return [...groups.values()].map(({ mission, reason, places }) => state.missions[mission].title +
    (places.length ? " (" + nameList([...new Set(places)]) + ")" : "") + ": " + reason);
}

function markFocusedBay() {
  for (const row of $("loading-bays").querySelectorAll(".bay")) {
    row.setAttribute("aria-pressed", String(row.dataset.bay === cargoScene.focusedBay));
  }
}

function renderLoading(visits) {
  const ship = ships.get(state.ship);
  const sceneLocation = { locationId: gameLocationId, followGame: state.followGame };
  const status = $("loading-status");
  const bays = $("loading-bays");
  const warnings = $("loading-warnings");
  $("cargo-empty").hidden = Boolean(ship);
  $("bay-panel").hidden = !ship;
  $("ship-load").hidden = !ship;
  if (!ship || !state.plan) {
    cargoScene.update(ship, null, visits, { ...sceneLocation, problem: planProblem });
    status.textContent = ship ? planProblem || "Waiting for the flight plan." : "";
    if (loadPreview?.ship !== ship?.id) {
      loadPreview = null;
      $("ship-load-bar").value = 0;
      bays.replaceChildren();
      warnings.replaceChildren();
    }
    return null;
  }
  const { lots, unresolved } = cargoLots(state.missions.map((mission) => included(mission) ? mission : null));
  const stored = state.placements[ship.id] ?? {};
  const prior = loadPreview?.ship === ship.id ? loadPreview.loading.assignments : null;
  const aboard = lots.filter((lot) => lot.aboard);
  if (!stowed.has(ship.id)) stowed.set(ship.id, new Map());
  const seen = stowed.get(ship.id);
  const previous = Object.fromEntries(aboard.flatMap(({ id }) => {
    const spaces = stored[id] ?? prior?.get(id) ?? seen.get(id);
    return spaces ? [[id, spaces]] : [];
  }));
  const loading = buildLoadingPlan(ship, lots, visits, previous);
  loadPreview = { ship: ship.id, lots, loading };
  cargoScene.update(ship, loading, visits, sceneLocation, lots);
  const placements = Object.fromEntries(aboard.flatMap(({ id }) => {
    const spaces = loading.assignments.get(id);
    return spaces ? [[id, spaces]] : [];
  }));
  for (const [id, spaces] of Object.entries(placements)) seen.set(id, spaces);
  if (JSON.stringify(stored) !== JSON.stringify(placements)) {
    state.placements[ship.id] = placements;
    persist();
  }
  const total = loading.onboard.reduce((sum, bay) => sum + bay.used, 0);
  $("ship-load-bar").max = ship.capacity;
  $("ship-load-bar").value = loading.peak;
  $("ship-load-bar").setAttribute("aria-label", "Fullest point of the route");
  status.textContent = total + " of " + ship.capacity + " SCU aboard now, " + loading.peak + " at the fullest point";
  $("bays-title").textContent = ship.bays.length > 1 ? "Bays" : "Cargo grid";
  $("bay-orientation").textContent = ship.orientation ?? "";
  const changes = new Map();
  for (const action of visits[0]?.actions ?? []) {
    for (const { spaces } of loadingForAction(loading, action)) {
      for (const { bay, amount } of spaces) {
        const change = changes.get(bay) ?? { pickup: 0, delivery: 0 };
        change[action.action] += amount;
        changes.set(bay, change);
      }
    }
  }
  const rows = ship.bays.map((bay, index) => {
    const { used, loads } = loading.onboard[index];
    const row = element("li");
    row.dataset.key = bay.id;
    const focus = element("button", "", "bay");
    focus.type = "button";
    focus.dataset.bay = focus.dataset.control = bay.id;
    focus.addEventListener("click", () => cargoScene.focusBay(cargoScene.focusedBay === bay.id ? "" : bay.id));
    const meter = element("progress");
    meter.max = bay.capacity;
    meter.value = used;
    meter.setAttribute("aria-label", bay.name + " cargo aboard");
    focus.append(element("strong", bay.name), element("span", used + " / " + bay.capacity + " SCU", "bay-amount"), meter);
    const { pickup, delivery } = changes.get(bay.id) ?? {};
    if (delivery) focus.append(element("span", "Unload " + delivery + " SCU next", "bay-change delivery"));
    if (pickup) focus.append(element("span", "Load " + pickup + " SCU next", "bay-change pickup"));
    const limit = containerLimit(bay);
    if (limit) focus.append(element("span", limit, "bay-limit"));
    const layout = iconButton("grid", "Show the grid of " + bay.name, () => {
      diagramRequest = { purpose: "aboard" };
      updateCargoDiagram(loading, bay.id, true);
    });
    row.append(focus, layout);
    if (loads.length) {
      const contents = element("ul", "", "bay-contents");
      for (const { lot, amount, placements: boxes } of loads) {
        const quantity = boxes?.length ? describeBoxes(boxSizes(boxes)) : amount + " SCU";
        const item = element("li", quantity + " " + lot.commodity);
        item.append(element("span", state.missions[lot.mission].title + (lot.delivery ? ", to " + name(lot.delivery) : "")));
        contents.append(item);
      }
      row.append(contents);
    }
    return row;
  });
  updateList("loading-bays", rows);
  markFocusedBay();
  warnings.replaceChildren(
    ...missionProblems(unresolved).map((problem) => element("li", problem)),
    ...loading.unassigned.map(({ lot, visit, shortfall, reason }) => element("li",
      state.missions[lot.mission].title + (visit ? ", stop " + visit : ", aboard") + ", " + lot.amount + " SCU " + lot.commodity +
      ": " + (reason || "needs " + shortfall + " SCU more free space."))),
  );
  return loading;
}

/** What one stop moves in a direction, such as "Load 184 SCU", with the amount left out when it isn't known. */
function stopTotal(visit, loading, kind) {
  const actions = visit.actions.filter(({ action }) => action === kind);
  if (!actions.length) return null;
  let total = 0;
  for (const action of actions) {
    const lots = loadingForAction(loading, action);
    const cargo = cargoForStop(state.missions[action.mission], action.action, action.location);
    const amount = lots.length ? lots.reduce((sum, { lot }) => sum + lot.amount, 0) :
      cargo.length && cargo.every(({ amount, unit }) => amount && unit === "SCU") ?
        cargo.reduce((sum, item) => sum + item.amount, 0) : NaN;
    total += amount;
  }
  return element("span", (kind === "pickup" ? "Load" : "Unload") + (total ? " " + total + " SCU" : ""), "amount " + kind);
}

function renderTask(visit, action, loading, canFinish) {
  const task = element("li", "", "task " + action.action);
  const mission = state.missions[action.mission];
  const isPickup = action.action === "pickup";
  const ship = ships.get(state.ship);
  const lots = loadingForAction(loading, action);
  const listed = new Set(lots.map(({ lot }) => lot.commodity.toLocaleLowerCase()));
  const cargo = cargoForStop(mission, action.action, action.location)
    .filter(({ commodity }) => !commodity || !listed.has(commodity.toLocaleLowerCase()));
  const body = element("div", "", "task-body");
  body.append(element("p", (isPickup ? "Load for " : "Unload for ") + mission.title, "task-title"));
  for (const { lot, spaces, drop } of lots) {
    const line = element("p", "", "task-cargo");
    line.append(element("strong", lot.amount + " SCU " + lot.commodity));
    line.append(element("span", spaces.length ? (isPickup ? "into " : "from ") +
      spaces.map((space) => describeBay(ship, space)).join(", ") : "No bay assigned", spaces.length ? "" : "warning"));
    if (isPickup && lot.delivery) line.append(element("span", "for " + (drop ? "stop " + drop + ", " : "") + name(lot.delivery)));
    body.append(line);
  }
  for (const item of cargo) {
    const line = element("p", "", "task-cargo");
    line.append(element("strong", describeCargo(item)));
    body.append(line);
  }
  if (!lots.length && !cargo.length) {
    body.append(element("p", isPickup ? "Cargo not listed. Enter its boxes to plan where they go." : "Cargo not listed.", "task-cargo note"));
  }
  const controls = element("div", "", "task-controls");
  if (canFinish) {
    const done = button("Done", () => finishCargo(visit, [action]));
    done.disabled = !isPickup && mission.pickups.some(({ completed }) => !completed);
    done.setAttribute("aria-label", (isPickup ? "Loading" : "Unloading") + " done for " + mission.title);
    controls.append(done);
  }
  if (loading) {
    const layout = button("Box layout", () => {
      diagramRequest = { purpose: action.action, missionId: mission.id, location: action.location };
      updateCargoDiagram(loading, undefined, true);
    }, "quiet");
    layout.setAttribute("aria-label", "Box layout at " + name(action.location) + " for " + mission.title);
    controls.append(layout);
  }
  if (isPickup) {
    const pickup = mission.pickups.find(({ location }) => location === action.location);
    controls.append(boxesButton(mission, pickup));
  }
  if (controls.childElementCount) body.append(controls);
  task.append(body);
  return task;
}

function boxesButton(mission, pickup) {
  const boxes = button(pickup.boxes?.length ? "Edit boxes" : "Enter boxes", () => editBoxes(mission, pickup), "quiet");
  boxes.dataset.control = "boxes/" + mission.id + "/" + pickup.location;
  boxes.setAttribute("aria-label", boxes.textContent + " at " + name(pickup.location) + " for " + mission.title);
  return boxes;
}

function renderStop(visit, first, loading, navigation) {
  const row = element("li", "", "stop" + (visit === first ? " next" : ""));
  row.dataset.key = visit.location;
  const site = locations.get(visit.location);
  const details = element("details");
  const key = visit.location + "/" + visit.actions.map(({ mission, action }) => state.missions[mission].id + action).join();
  details.open = stopToggles.get(key) ?? visit === first;
  const summary = element("summary");
  summary.dataset.control = "stop";
  const totals = element("span", "", "stop-totals");
  totals.append(...["delivery", "pickup"].map((kind) => stopTotal(visit, loading, kind)).filter(Boolean));
  if (visit.final) totals.append(element("span", "Final destination"));
  summary.append(element("span", String(visit.number), "stop-number"), element("strong", site.name), icon("chevron"), totals);
  // The browser opens the row after this event, so its state is about to flip.
  summary.addEventListener("click", () => stopToggles.set(key, !details.open));
  const body = element("div", "", "stop-body");
  for (const { departure, arrival } of jumpLegs(visit.path)) {
    body.append(element("p", "Jump to " + locations.get(arrival).system + " through " + name(departure), "via jump"));
  }
  if (visit.approach) body.append(element("p", "Approach from " + name(visit.approach), "via"));
  if (visit.actions.length) {
    const tasks = element("ul", "", "tasks");
    tasks.append(...visit.actions.map((action) =>
      renderTask(visit, action, loading, visit === first && !navigation && visit.actions.length > 1)));
    body.append(tasks);
  }
  const show = button("Show on map", () => {
    viewChosen = true;
    state.view = site.system;
    state.selected = visit.location;
    location.hash = "map";
    showView();
    renderMap();
    draw.focus(visit.location);
  }, "quiet");
  show.setAttribute("aria-label", "Show " + site.name + " on the map");
  body.append(show);
  details.append(summary, body);
  row.append(details);
  return row;
}

function renderRoute() {
  const visits = state.plan?.visits ?? [];
  const loading = renderLoading(visits);
  const first = visits[0];
  const atStop = atCargoStop(first);
  const navigation = nextNavigation(first);
  const following = atStop ? visits[1] : null;
  const onward = nextNavigation(following);
  const isJump = navigation?.kind === "jump";
  const isApproach = navigation?.kind === "approach";
  $("route-count").textContent = visits.length ? plural(visits.length, "stop") : "";
  $("route-cost").textContent = visits.length ? [
    state.plan.total_jumps && plural(state.plan.total_jumps, "jump"),
    state.plan.total_cost + " route points",
    state.plan.exact === false && "approximate order",
  ].filter(Boolean).join(", ") : "";
  $("next-step").hidden = !first;
  $("next-step").dataset.kind = navigation?.kind ?? (atStop ? "here" : "stop");
  $("waypoint-label").textContent = atStop ? "You're at" : isJump ? "Next, jump from" : isApproach ? "Next, fly to" :
    first?.actions.length ? "Next stop" : "Final destination";
  $("waypoint-name").textContent = name(navigation?.waypoint ?? first?.location);
  $("goal-name").textContent = following ? onward ? (onward.kind === "jump" ? "Then jump from " : "Then fly to ") + name(onward.waypoint) +
      ", on the way to " + name(following.location) : "Then on to " + name(following.location) :
    isJump ? "To " + locations.get(navigation.arrival).system + ", on the way to " + name(first.location) :
    isApproach ? "On the way to " + name(first.location) :
    first?.actions.length > 1 ? plural(first.actions.length, "cargo job") + " here" : "";
  // Once there, the place to search for in game is the one after this.
  waypointToCopy = atStop ? name(onward?.waypoint ?? following?.location) : name(navigation?.waypoint ?? first?.location);
  $("copy-waypoint").hidden = !waypointToCopy;
  $("copy-waypoint").textContent = atStop ? "Copy next name" : "Copy name";
  $("complete-jump").hidden = !isJump;
  $("complete-approach").hidden = !isApproach;
  $("complete-stop").hidden = Boolean(navigation);
  $("complete-stop").textContent = first && !first.actions.length ? "Confirm arrival" : "Mark stop complete";
  $("plan-empty").hidden = Boolean(first);
  $("plan-empty-action").hidden = !state.plan || Boolean(state.plan.end);
  $("plan-empty-action").textContent = state.missions.length ? "Choose missions" : "Add a mission";
  updateList("stops", visits.map((visit) => renderStop(visit, first, loading, navigation)));
  renderMap();
  updateCargoDiagram(loading);
}

function renderSelection() {
  const selectable = state.missions.filter(canRoute);
  const count = selectable.filter(included).length;
  const all = $("select-missions");
  $("select-all-row").hidden = !state.missions.length;
  $("missions-empty").hidden = Boolean(state.missions.length);
  $("mission-count").textContent = count + " of " + plural(state.missions.length, "mission") + " on the route";
  all.checked = count > 0 && count === selectable.length;
  all.indeterminate = count > 0 && count < selectable.length;
  all.disabled = !selectable.length;
  $("mission-badge").hidden = !state.missions.length;
  $("mission-badge").textContent = state.missions.length;
  const removed = loggedHauls.filter(({ id }) => state.dismissedHauls.has(id)).length;
  $("restore-hauls").hidden = !removed;
  $("restore-hauls").textContent = "Restore " + plural(removed, "removed mission");
  $("mission-menu-button").hidden = !removed && $("open-recent-missions").hidden;
}

/** What still needs the player's attention on a mission, if anything. */
function missionNote(mission) {
  if (mission.log?.ended) return mission.log.ended === "complete" ? "Completed in game." :
    "This contract ended in game before it was finished. Remove it when you no longer need it.";
  if (mission.log?.needsReview) {
    const missing = [
      [mission.log.unresolvedPickups ?? mission.log.unresolved, "pickup", "pickups"],
      [mission.log.unresolvedDeliveries, "delivery", "deliveries"],
    ].filter(([count]) => count).map(([count, one, many]) => count + " " + (count === 1 ? one : many));
    return (missing.length ? "The planner couldn't place " + missing.join(" and ") + ". " : "") +
      "Review the stops to put this mission on the route.";
  }
  if (!hasStops(mission)) return replayView ? "No stops were found in the log. Edit the stops to add them." :
    "The planner doesn't know where this goes yet. Edit the stops to add them.";
  if (mission.followObjective && !mission.pickups.length) {
    return "Pickup location missing. Edit the stops if you still need to collect the cargo.";
  }
  return "";
}

function removeMission(mission) {
  if (mission === editingMission) $("mission-dialog").close();
  const index = state.missions.indexOf(mission);
  if (index < 0) return;
  const { dismissedContract } = state;
  const tracked = mission.telemetry?.key;
  if (tracked && (currentContract === undefined || tracked === currentContract)) state.dismissedContract = tracked;
  const logged = mission.log?.id && !mission.log.ended ? mission.log.id : null;
  if (logged) state.dismissedHauls.add(logged);
  state.missions.splice(index, 1);
  renderMissions();
  replan();
  toast(mission.title + " removed", () => {
    if (logged) state.dismissedHauls.delete(logged);
    if (state.dismissedContract === tracked) state.dismissedContract = dismissedContract;
    // The game log may already have brought it back.
    const returned = state.missions.some((other) => other.id === mission.id || (logged && other.log?.id === logged));
    if (!returned) state.missions.splice(Math.min(index, state.missions.length), 0, mission);
    renderMissions();
    replan();
  });
}

function renderMissions() {
  const entries = state.missions.map((mission) => {
    const row = element("li", "", "mission");
    row.dataset.key = mission.id;
    const check = element("input");
    check.type = "checkbox";
    check.checked = included(mission);
    check.disabled = !canRoute(mission);
    check.id = "route-" + mission.id;
    check.dataset.control = "route";
    check.setAttribute("aria-label", "Put " + mission.title + " on the route");
    const target = element("label", "", "mission-check");
    target.append(check);
    check.addEventListener("change", () => {
      mission.included = check.checked;
      renderSelection();
      replan();
    });
    const detail = element("div", "", "mission-detail");
    const heading = element("h3");
    const title = element("label", mission.title);
    title.htmlFor = check.id;
    heading.append(title);
    detail.append(heading);
    const objective = mission.telemetry?.objective ? mission.telemetry.objective + progressText(mission.telemetry) :
      mission.log?.objective;
    if (objective) detail.append(element("p", objective, "note"));
    const note = missionNote(mission);
    if (note) detail.append(element("p", note, mission.log?.ended ? "note" : "warning"));
    const legs = element("ul", "", "legs");
    for (const role of CARGO_ROLES) {
      for (const stop of mission[cargoKey(role)]) {
        const leg = element("li", "", role + (stop.completed ? " done" : ""));
        const place = element("p");
        place.append(element("span", stop.completed ? role === "pickup" ? "Picked up" : "Delivered" :
          role === "pickup" ? "Pick up" : "Deliver", "leg-kind"), element("strong", name(stop.location)));
        leg.append(place);
        const cargo = cargoForStop(mission, role, stop.location).map(describeCargo).join(", ");
        if (cargo) leg.append(element("p", cargo, "note"));
        if (role === "pickup") leg.append(boxesButton(mission, stop));
        legs.append(leg);
      }
    }
    if (legs.childElementCount) detail.append(legs);
    const actions = element("div", "", "mission-actions");
    const completedStop = mission.deliveries.findLast(({ completed }) => completed) ??
      mission.pickups.findLast(({ completed }) => completed);
    if (completedStop && !mission.log?.ended) {
      actions.append(button("Undo stop", () => {
        completedStop.completed = false;
        renderMissions();
        replan();
      }, "quiet"));
    }
    const edit = button(mission.log?.needsReview ? "Review stops" : "Edit stops", () => editMission(mission));
    edit.dataset.control = "edit";
    actions.append(edit,
      iconButton("trash", "Remove " + mission.title, () => removeMission(mission)));
    row.append(target, detail, actions);
    return row;
  });
  updateList("mission-list", entries);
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
  const message = gameLocationId ? "You're at " + name(gameLocationId) + "." : "Waiting for your location in game.";
  if (status.textContent !== message) status.textContent = message;
}

function progressText({ total, completed }) {
  return total ? " (" + completed + "/" + total + " complete)" : "";
}

function describeReplayQueue() {
  const total = state.missions.length;
  const routable = state.missions.filter(canRoute).length;
  $("recent-mission-status").textContent = total ?
    "Trying out " + plural(total, "recent mission") + ", " + routable + " ready to route. Your own missions are untouched." :
    "No recently accepted contracts were found in Game.log.";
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
      missionSync.applyLoggedHaul(mission, haul);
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

function showLogStatus(message, missing = false) {
  const status = $("log-mission-status");
  if (status.textContent !== message) status.textContent = message;
  $("log-set-location").hidden = !missing || pairedView;
  $("log-banner").dataset.missing = String(missing);
  $("log-banner").hidden = false;
}

function applyGameLog(log) {
  if (missionSync.importHauls(state.missions, log, state.dismissedHauls)) {
    renderMissions();
    replan();
  } else {
    renderSelection();
  }
}

async function syncGameLog(refresh = false) {
  if (gameLogRequest && !refresh) return;
  gameLogRequest?.abort();
  if (refresh) {
    loggedHauls = [];
    $("log-banner").hidden = true;
  }
  const request = new AbortController();
  gameLogRequest = request;
  try {
    const response = await fetch("/api/logged-hauls", { signal: request.signal });
    if (response.status === 404) {
      showLogStatus(pairedView ? "Game.log wasn't found on your computer, so contracts aren't added automatically." :
        "Game.log wasn't found, so contracts aren't added automatically. Start Star Citizen once, or set its location.", true);
      return;
    }
    if (!response.ok) return;
    const log = await response.json();
    if (request.signal.aborted) return;
    loggedHauls = log.hauls;
    showLogStatus(loggedHauls.length ?
      plural(loggedHauls.length, "hauling contract") + " found in game. New ones appear here automatically." :
      "Watching for hauling contracts. New ones appear here automatically.");
    applyGameLog(log);
  } catch {
    // Telemetry and manual planning remain available without the game log.
  } finally {
    if (gameLogRequest === request) gameLogRequest = null;
  }
}

function restoreRemovedHauls() {
  for (const { id } of loggedHauls) state.dismissedHauls.delete(id);
  state.dismissedContract = null;
  persist();
  applyGameLog({ hauls: loggedHauls, ended: [] });
}

function dismissContract(key) {
  if (state.dismissedContract === key) return;
  state.dismissedContract = key;
  persist();
}

function syncTrackedMission() {
  if (!snapshot.title && !snapshot.contract_id && !snapshot.objective) {
    currentContract = null;
    dismissContract(null);
    return;
  }
  const key = JSON.stringify([snapshot.contract_id, snapshot.title, snapshot.giver, snapshot.ends_at]);
  currentContract = key;
  if (key === state.dismissedContract) return;
  dismissContract(null);
  const change = missionSync.trackContract(state.missions, key, snapshot, loggedHauls, state.dismissedHauls);
  if (!change) return;
  persist();
  renderMissions();
  if (change.replan) replan();
}

function renderSnapshot() {
  $("snapshot").hidden = !snapshot;
  if (!snapshot) return;
  $("game-location").textContent = snapshot.location.join(", ") || "Location not available";
  $("use-game-start").disabled = !gameLocationId;
  $("game-contract").textContent = snapshot.title || "No contract tracked";
  $("game-objective").textContent = (snapshot.objective || "No objective showing") + progressText(snapshot);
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
    if (["idle", "blocked", "retry", "offline", "ended"].includes(phase) && gameLocationId) {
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
  const active = ["polling", "connected", "retry", "offline"].includes(telemetryPhase);
  $("pause-telemetry").hidden = pairedView || !active;
  $("resume-telemetry").hidden = pairedView || active || !configured || telemetryPhase === "blocked";
  $("forget-telemetry").hidden = pairedView || (!configured && !remembered);
  if (message) $("telemetry-feedback").textContent = message;
  $("telemetry-feedback").dataset.phase = telemetryPhase;
  $("open-telemetry").dataset.phase = telemetryPhase;
  $("connection-label").textContent = {
    connected: "Game connected", polling: "Connecting to game", retry: "Waiting for game", restoring: "Connecting to game",
    blocked: "Connection problem", offline: pairedView ? "Computer not reachable" : "App not running", ended: "Sharing ended",
  }[telemetryPhase] ?? (pairedView ? "Follows computer" : configured ? "Updates paused" : "Connect game");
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
  discardWarned = false;
  $("mission-form").reset();
  for (const role of CARGO_ROLES) setCargoField($(role).locationPicker);
  for (const role of CARGO_ROLES) $("additional-" + cargoKey(role)).replaceChildren();
  $("mission-dialog-title").textContent = "Add mission";
  $("add-mission").textContent = "Add mission";
  $("contract-text").value = "";
  $("contract-import").open = false;
  $("mission-feedback").textContent = "";
}

function attachCargoEditor(picker, role) {
  const label = element("label", "Cargo, if you know it", "field cargo-field");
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
  const row = element("div", "", "leg-row");
  const field = element("div", "", "field");
  const mount = element("div");
  field.append(mount);
  const picker = createLocationPicker(mount, cargoLocations, {
    label: "Additional " + role + " location",
    placeholder: "Search locations",
  });
  picker.root.locationPicker = picker;
  row.append(field, iconButton("close", "Remove this " + role, () => row.remove()));
  $("additional-" + cargoKey(role)).append(row);
  attachCargoEditor(picker, role);
  setCargoField(picker, stop);
  return picker;
}

function cargoFields(role) {
  return [$(role), ...$("additional-" + cargoKey(role)).querySelectorAll(".location-picker")]
    .map((mount) => mount.locationPicker);
}

/** Everything entered in the mission form, to tell whether closing it would lose something. */
function missionEntries() {
  return JSON.stringify([$("mission-title").value, $("contract-text").value,
    ...CARGO_ROLES.map((role) => cargoFields(role).map(({ root, cargoField }) => [root.querySelector("input").value, cargoField.value]))]);
}

function openMissionDialog() {
  missionEntriesAtOpen = missionEntries();
  $("mission-dialog").showModal();
  $("mission-title").focus();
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
  $("mission-dialog-title").textContent = "Edit stops";
  $("add-mission").textContent = "Save mission";
  $("contract-text").value = "";
  $("contract-import").open = Boolean(mission.telemetry && !mission.pickups.length);
  $("mission-feedback").textContent = mission.log?.needsReview ?
    "Compare these with the itinerary in mobiGlas and fill in what's missing." : mission.telemetry ?
    "Once saved, these stops stay as you set them when the game's objective changes." : "";
  openMissionDialog();
}

function bind() {
  $("toast-action").addEventListener("click", undoLast);
  document.addEventListener("keydown", (event) => {
    if (!toastUndo || event.key.toLowerCase() !== "z" || !(event.ctrlKey || event.metaKey) || event.shiftKey) return;
    if (event.target.closest("dialog, textarea, input:not([type=checkbox])")) return;
    event.preventDefault();
    undoLast();
  });
  const menu = $("mission-menu");
  if (!CSS.supports("top: anchor(bottom)")) menu.addEventListener("beforetoggle", () => {
    const { bottom, right } = $("mission-menu-button").getBoundingClientRect();
    menu.style.top = bottom + 6 + "px";
    menu.style.right = document.documentElement.clientWidth - right + "px";
  });
  $("open-recent-missions").hidden = pairedView || replayView;
  $("replay-banner").hidden = !replayView;
  if (replayView) {
    $("reload-recent-missions").addEventListener("click", loadRecentMissions);
    $("open-mobile").hidden = true;
    $("open-telemetry").hidden = true;
    document.querySelector(".follow-location").hidden = true;
  } else bindPhoneSharing();
  $("zoom-in").addEventListener("click", () => draw.zoom(1.2));
  $("zoom-out").addEventListener("click", () => draw.zoom(1 / 1.2));
  $("fit-map").addEventListener("click", () => draw.resetView());
  for (const control of document.querySelectorAll("[data-system]")) {
    control.addEventListener("click", () => {
      viewChosen = true;
      state.view = control.dataset.system;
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
  $("choose-ship").addEventListener("click", () => {
    $("cargo-ship").focus();
    try {
      $("cargo-ship").showPicker();
    } catch {
      // Older browsers can't open the list from here, but the field has focus.
    }
  });
  $("use-selected").addEventListener("click", () => setManualStart(state.selected));
  $("finish-selected").addEventListener("click", () => {
    state.end = $("end-location").value = state.selected;
    replan();
  });
  $("follow-game-location").addEventListener("change", () => {
    state.followGame = $("follow-game-location").checked;
    renderLocationFollow();
    if (!followGameLocation()) {
      persist();
      renderRoute();
    }
  });
  const missionDialog = $("mission-dialog");
  $("new-mission").addEventListener("click", () => {
    resetMissionForm();
    openMissionDialog();
  });
  for (const id of ["cancel-edit", "close-mission"]) $(id).addEventListener("click", () => missionDialog.close());
  missionDialog.addEventListener("close", resetMissionForm);
  missionDialog.addEventListener("cancel", (event) => {
    if (discardWarned || missionEntries() === missionEntriesAtOpen) return;
    event.preventDefault();
    discardWarned = true;
    $("mission-feedback").textContent = "This isn't saved yet. Press Esc again to discard it.";
  });
  missionDialog.addEventListener("input", () => {
    if (discardWarned) $("mission-feedback").textContent = "";
    discardWarned = false;
  });
  for (const role of CARGO_ROLES) {
    $("add-" + role).addEventListener("click", () => addCargoField(role).focus());
  }
  $("apply-contract-text").addEventListener("click", () => {
    const text = $("contract-text").value;
    let found = false;
    for (const role of CARGO_ROLES) {
      for (const id of missionSync.parseCargoLocations(role, text, $("mission-title").value)) {
        found = true;
        const fields = cargoFields(role);
        const picker = fields.find((field) => field.value === id) ??
          fields.find((field) => !field.value && !field.cargoField.value.trim()) ?? addCargoField(role);
        picker.value = id;
        const cargo = missionSync.cargoAtLocation(role, id, text);
        if (cargo.length && !picker.cargoField.value.trim()) picker.cargoField.value = cargo.map(describeCargo).join("\n");
      }
    }
    $("mission-feedback").textContent = found ?
      "Check the stops below, then save the mission." :
      "Nothing in that text matched a place on the map. Search for the locations below.";
  });
  function selectMissions(selected) {
    for (const mission of state.missions) {
      if (!selected || canRoute(mission)) mission.included = selected;
    }
    renderMissions();
    replan();
  }
  $("select-missions").addEventListener("change", () => selectMissions($("select-missions").checked));
  $("restore-hauls").addEventListener("click", () => {
    $("mission-menu").hidePopover();
    restoreRemovedHauls();
  });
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
    toast(title + (editingMission ? " saved" : " added"));
    missionDialog.close();
    renderMissions();
    replan();
  });
  $("copy-waypoint").addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(waypointToCopy);
      toast("Copied. Paste it into the map search in game.");
    } catch {
      toast("The browser blocked copying. Type the name into the map search in game.");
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
    $("telemetry-instructions").textContent = "This device follows the game connection on your computer.";
  } else if (!replayView) {
    $("game-install-settings").hidden = false;
    loadGameInstallSettings();
  }
  for (const id of ["open-telemetry", "log-set-location"]) $(id).addEventListener("click", () => dialog.showModal());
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
    if (!snapshot) return;
    // Reviewing the tracked contract brings it back if it was removed.
    state.dismissedContract = null;
    for (const { id } of matchingHauls(loggedHauls, snapshot.contract_id, snapshot.title)) state.dismissedHauls.delete(id);
    syncTrackedMission();
    const mission = state.missions.find((item) => item.telemetry?.key === currentContract);
    if (!mission) return;
    dialog.close();
    editMission(mission);
  });
}

window.addEventListener("hashchange", showView);
wideLayout.addEventListener("change", showView);

try {
  const responses = await Promise.all([fetch("/api/map"), fetch("/api/cargo-ships")]);
  if (responses.some((response) => !response.ok)) throw new Error();
  const [mapData, shipData] = await Promise.all(responses.map((response) => response.json()));
  catalog = mapData;
  ships = new Map(shipData.ships.map((ship) => [ship.id, ship]));
  locations = new Map(catalog.locations.map((location) => [location.id, location]));
  cargoLocations = catalog.locations.filter(({ kind }) => kind !== "body");
  missionSync = createMissionSync({ cargoLocations, newId: missionId });
  fillSelect($("start"), "", catalog.locations);
  fillSelect($("end-location"), "At the last cargo stop");
  for (const { manufacturer, options } of shipGroups(ships.values())) {
    const group = document.createElement("optgroup");
    group.label = manufacturer;
    group.append(...options.map(({ id, label }) => new Option(label, id)));
    $("cargo-ship").append(group);
  }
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
  showView();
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
} catch (error) {
  console.error(error);
  if (!wideLayout.matches) history.replaceState(null, "", "#plan");
  showView();
  $("plan-empty").hidden = false;
  $("plan-empty-action").hidden = true;
  $("route-status").textContent = "The planner couldn't load its map. Restart Star Map Companion, then refresh this page.";
}

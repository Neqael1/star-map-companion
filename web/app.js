import { createMap } from "/map.js";
import { createLiveTelemetry } from "/live-telemetry.js";
import { normalizeLocation, parseDeliveryLocations, parsePickupLocations } from "/mission-objective.js";
import { cargoWaypoints } from "/cargo-route.js";
import { resolveGameLocation } from "/game-location.js";
import { createLocationPicker } from "/location-picker.js";
import { bindPhoneSharing, pairedView, planStorageKey } from "/mobile-share.js";

const $ = (id) => document.getElementById(id);
const SYSTEMS = ["Stanton", "Pyro", "Nyx"];
const CARGO_ROLES = ["pickup", "delivery"];
const state = { start: "everus", missions: [], view: "all", selected: null, plan: null, followGame: true };
let catalog;
let locations;
let cargoLocations;
let requestNumber = 0;
let snapshot;
let gameLocationId = null;
let editingMission;
let telemetryPhase = "idle";
let currentContract;
let dismissedContract;
let loggedHauls = [];
let gameLogRequest;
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

function restore(initialPlan) {
  try {
    const saved = JSON.parse(localStorage.getItem(planStorageKey)) ?? initialPlan;
    if (!saved || !locations.has(saved.start) || !Array.isArray(saved.missions)) return;
    state.start = saved.start;
    state.followGame = saved.followGame !== false;
    state.missions = saved.missions.filter((mission) => mission && typeof mission.title === "string")
      .map(({ pickup, picked_up, delivery, delivered, ...mission }) => ({
        ...mission,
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
  const { start, missions } = state;
  try {
    localStorage.setItem(planStorageKey, JSON.stringify({ start, missions, followGame: state.followGame }));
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
    const missions = selected.map(({ mission: { pickups, deliveries } }) => ({ pickups, deliveries }));
    const plan = await post("/api/plan", { start: state.start, missions });
    if (request !== requestNumber) return;
    for (const stop of plan.stops) stop.mission = selected[stop.mission].index;
    plan.visits = groupVisits(plan.stops);
    state.plan = plan;
    $("route-status").textContent = plan.stops.length ? "" :
      selected.length ? "All selected mission stops are complete." :
      state.missions.length ? "Select missions to plot a route." : "Add a mission to plot a route.";
  } catch (error) {
    if (request !== requestNumber) return;
    $("route-status").textContent = error.message;
  }
  renderRoute();
}

function groupVisits(stops) {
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
  return Boolean(state.followGame && visit && gameLocationId === visit.location);
}

function nextDisplayVisit(visits) {
  return (atCargoStop(visits[0]) && visits[1]) || visits[0];
}

function finishCargo(visit, actions = visit.actions) {
  if (state.plan?.visits[0] !== visit || nextNavigation(visit)) return;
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

function renderRoute() {
  const visits = state.plan?.visits ?? [];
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
  $("waypoint-label").textContent = preview ? "Next cargo stop after this visit" :
    isJump ? "Next jump gate" : isApproach ? "Next approach waypoint" : atStop ? "Current cargo stop" : "Next cargo stop";
  $("waypoint-name").textContent = name(waypoint);
  $("goal-name").textContent = preview ?
    (previewNavigation ? "Via " + name(previewNavigation.waypoint) : "") : isJump ?
    locations.get(navigation.waypoint).system + " → " + locations.get(navigation.arrival).system +
    " · Cargo stop at " + name(first.location) :
    isApproach ? "Then continue to " + name(first.location) :
    first?.actions.length > 1 ? plural(first.actions.length, "cargo action") + " at this stop" : "";
  $("complete-jump").hidden = !isJump;
  $("complete-approach").hidden = !isApproach;
  $("complete-stop").hidden = Boolean(navigation);
  $("complete-stop").textContent = atStop ? "Complete current stop" :
    first?.actions.length > 1 ? "Complete visit" : "Mark stop complete";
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
      task.append(element("span", actionName, "task-kind " + action.action),
        element("span", mission.title, "task-title"));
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
    } else if (!hasStops(mission)) {
      detail.append(element("p", "Use Edit stops to choose the station or outpost in the correct system."));
    } else if (mission.followObjective && !mission.pickups.length) {
      detail.append(element("p", "Pickup location missing. Use Edit stops if the cargo still needs collecting."));
    }
    for (const pickup of mission.pickups) {
      detail.append(element("p", (pickup.completed ? "Picked up · " : "Pickup · ") + name(pickup.location)));
    }
    for (const delivery of mission.deliveries) {
      detail.append(element("p", (delivery.completed ? "Delivered · " : "Delivery · ") + name(delivery.location)));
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
  const add = (id, completed) => known.set(id, known.has(id) ? known.get(id) && completed : completed);
  for (const marker of haul[cargoKey(role)]) {
    const parsed = parseCargoLocations(role, marker.objective);
    const location = marker.location ?? (parsed.length === 1 ? parsed[0] : null);
    if (location && locations.has(location)) add(location, marker.completed);
    else missing.push(marker);
  }
  const observed = [...new Set([
    ...parseCargoLocations(role, haul.objective, haul.title),
    ...parseCargoLocations(role, mission.telemetry?.objective, mission.telemetry?.title),
  ])].filter((id) => !known.has(id));
  if (missing.length === 1 && observed.length === 1) add(observed[0], missing.pop().completed);
  if (!haul[cargoKey(role)].length) {
    for (const id of observed) add(id, false);
  }
  return { stops: [...known].map(([location, completed]) => ({ location, completed })), missing: missing.length };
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
      combined.set(stop.location, { ...stop, completed: !!(stop.completed || prior?.completed) });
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
        mission = { title: haul.title || "Game haul", pickups: [], deliveries: [], included: false };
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
        if (!stops.some(({ location }) => location === id)) stops.push({ location: id, completed: false });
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
  for (const role of CARGO_ROLES) cargoFields(role).forEach((field) => { field.value = ""; });
  for (const role of CARGO_ROLES) $("additional-" + cargoKey(role)).replaceChildren();
  $("add-mission").textContent = "Add mission";
  $("cancel-edit").hidden = true;
  $("contract-text").value = "";
  $("contract-import").open = false;
  $("mission-feedback").textContent = "";
}

function addCargoField(role, value = "") {
  const row = element("div", "", "pickup-row");
  const label = element("label", "Additional " + role, "field");
  const mount = element("div");
  const picker = createLocationPicker(mount, cargoLocations, {
    label: "Additional " + role + " location",
    placeholder: "Search locations",
  });
  picker.value = value;
  picker.root.locationPicker = picker;
  label.append(picker.root);
  row.append(label, button("Remove", () => row.remove()));
  $("additional-" + cargoKey(role)).append(row);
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
    $(role).locationPicker.value = stops[0]?.location ?? "";
    $("additional-" + key).replaceChildren();
    for (const { location } of stops.slice(1)) addCargoField(role, location);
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
  bindPhoneSharing();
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
        if (fields.some((field) => field.value === id)) continue;
        const empty = fields.find((field) => !field.value);
        if (empty) empty.value = id;
        else addCargoField(role, id);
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
    const [pickups, deliveries] = CARGO_ROLES.map((role) => {
      const ids = new Set(cargoFields(role).map((field) => field.value).filter(Boolean));
      return [...ids].map((location) =>
        editingMission?.[cargoKey(role)].find((stop) => stop.location === location) ?? { location, completed: false });
    });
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
      state.missions.push({ title, pickups, deliveries });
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
  } else {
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
  const response = await fetch("/api/map");
  if (!response.ok) throw new Error();
  catalog = await response.json();
  locations = new Map(catalog.locations.map((location) => [location.id, location]));
  cargoLocations = catalog.locations.filter(({ kind }) => kind !== "body");
  fillSelect($("start"), "", catalog.locations);
  for (const role of CARGO_ROLES) {
    const picker = createLocationPicker($(role), cargoLocations, {
      label: role === "pickup" ? "Pickup location" : "Drop-off location",
      placeholder: "Search locations",
    });
    picker.root.locationPicker = picker;
  }
  const initialPlan = pairedView ? await fetch("/api/mobile-plan")
    .then((response) => response.ok ? response.json() : null).catch(() => null) : null;
  restore(initialPlan);
  $("start").value = state.start;
  bind();
  renderMissions();
  renderLocationFollow();
  replan();
  renderTelemetryControls();
  live.resume();
  void syncGameLog();
  setInterval(syncGameLog, 6000);
} catch {
  $("route-status").textContent = "Could not load the location catalog. Restart the companion and refresh this page.";
}

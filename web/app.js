import { createMap } from "/map.js";
import { createLiveTelemetry } from "/live-telemetry.js";
import { cargoClauses, parseCargoDetails } from "/mission-objective.js";
import { CARGO_ROLES, canRoute, cargoKey, createMissionSync, hasStops, matchingHauls } from "/mission-sync.js";
import { cargoWaypoints } from "/cargo-route.js";
import { cargoForStop, cargoLots } from "/mission-cargo.js";
import { buildLoadingPlan, loadingForAction, loadingLayoutForAction, pinOptions } from "/loading-plan.js";
import { activeRun, assignRuns, clearRuns, followContract, joinParts, routeLoads, runGroups, splitMission, verifyRuns } from "/runs.js";
import { formatAmount, parseAmount, removeEntry, setAmount, summarize } from "/earnings.js";
import { flownShip, followShip } from "/flown-ship.js";
import { createCrateEditor, describeBoxes } from "/crate-editor.js";
import { containerLimit, createCargoDiagram, shipGroups } from "/cargo-diagram.js";
import { createCargoScenePanel, nameList } from "/cargo-scene-panel.js";
import { resolveGameLocation } from "/game-location.js";
import { createLocationPicker } from "/location-picker.js";
import { bindPhoneSharing, pairedView, planStorageKey } from "/mobile-share.js";
import { browserStorage, createPlanSync } from "/plan-sync.js";
import { bindCommunity } from "/community.js";
import { createNewsQueue, crewWarning, ignoreHeldKeys } from "/community-hauls.js";
import { changePage, createAside, createBoard } from "/board.js";
import { describePlanner, rememberError, reportProblem, updateProblem } from "/feedback.js";
import { updateNews } from "/update-news.js";
import {
  aboardText, answerWhole, coveredContracts, coversTracked, dropPart, fitProblem, followLog, isAlong, linkState, loggedDefinition, partNote, partOf, payDelivered, payEnded, payFinished, payMarked, postKey, postReason, rewardText, stopsFromPart, tidyHauls, wholeQuestion,
} from "/hauls.js";

const $ = (id) => document.getElementById(id);
const SYSTEMS = ["Stanton", "Pyro", "Nyx"];
const replayView = !pairedView && new URLSearchParams(location.search).get("queue") === "recent";
const replayStorageKey = planStorageKey + "-recent";
const state = {
  start: "everus", end: "", ship: "", placements: {}, missions: [],
  view: "all", selected: null, plan: null, followGame: true,
  // Contracts the player removed while the game still lists them.
  dismissedHauls: new Set(), dismissedContract: null,
  // Bays the player chose for their cargo, by ship and lot.
  pins: {},
  // Whether to use the ship being flown, and the last one that was applied.
  autoShip: true, boarded: null,
  // The start and the ship, if the player chose them by hand and not the game. Only those may be in a report.
  chosenStart: null, chosenShip: null,
  earnings: [],
  // Contracts divided over several trips, as they were before, by mission id.
  splits: {},
  // What the plan has to know of community hauls, by their ID, once there are any.
  hauls: undefined,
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
let planSync = null;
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
// The hauls of the community, where this page has them.
let hauls = null;
// The status board, once the page has started.
let board = null;
// The claims of parts with a stop that was marked as done on another device.
const markedElsewhere = new Set();
// The mission whose removal is being asked about, since it is a part that others wait for.
let givingBack = null;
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
const LISTS = ["stops", "mission-list", "loading-bays", "earnings-list"];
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
  if (!heldFocus || document.activeElement !== document.body) return;
  if (!heldFocus.list.childElementCount) {
    // The last mission is gone, such as one that was posted. This is beside the message that can undo it.
    if (heldFocus.list.id === "mission-list") $("missions-title").focus({ preventScroll: true });
    return;
  }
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

const VIEWS = ["plan", "map", "cargo", "missions", "earnings", "status"];
const wideLayout = matchMedia("(min-width: 1200px)");

// The view that is shown or about to be, and when that is done.
let shownView;
let viewChanged = Promise.resolve();

/**
 * Show the view named in the address. The flight plan is always open beside the others on wide screens. Resolves once
 * it is on the page, which an animation does later.
 */
function showView() {
  const requested = VIEWS.find((view) => "#" + view === location.hash);
  const view = wideLayout.matches && (!requested || requested === "plan") ? "map" : requested ?? "plan";
  if (shownView === view) return viewChanged;
  shownView = view;
  const apply = () => {
    document.body.dataset.view = view;
    for (const link of document.querySelectorAll("[data-nav]")) {
      if (link.dataset.nav === view) link.setAttribute("aria-current", "page");
      else link.removeAttribute("aria-current");
    }
  };
  viewChanged = changePage(apply, document.body.dataset.view && !matchMedia("(prefers-reduced-motion: reduce)").matches);
  board?.show(view === "status");
  return viewChanged;
}

let toastTimer;
let toastUndo = null;

// What others in the community did never takes away an "Undo". It waits, also for a window in front of it to close.
const communityNews = createNewsQueue({
  free: () => $("toast").hidden && !document.querySelector("dialog[open]"),
  show: showToast,
  hide: hideToast,
});

function hideToast() {
  clearTimeout(toastTimer);
  toastUndo = null;
  $("toast").hidden = true;
  communityNews.closed();
  returnFocus();
  // What was just pressed may have something to say first.
  setTimeout(communityNews.next);
}

function undoLast() {
  const undo = toastUndo;
  hideToast();
  undo?.();
}

/** Confirm an action briefly, with a way to take it back, or another next step, where there is one. */
function toast(message, undo, label) {
  communityNews.replaced();
  showToast(message, undo, label);
}

function showToast(message, undo, label = "Undo") {
  toastUndo = undo ?? null;
  $("toast-text").textContent = message;
  $("toast-action").hidden = !undo;
  $("toast-action").textContent = label;
  $("toast").hidden = false;
  startToastTimer();
}

/** Hide the message after a while, but not while someone is about to use it. */
function startToastTimer() {
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    if ($("toast").matches(":hover, :focus-within")) startToastTimer();
    else hideToast();
  }, toastUndo ? $("toast-action").textContent === "Undo" ? 9000 : 20000 : 4000);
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
    state.pins = saved.pins && typeof saved.pins === "object" ? saved.pins : {};
    state.splits = saved.splits && typeof saved.splits === "object" ? saved.splits : {};
    // Trying the planner has nothing to do with the player's own missions, so it knows of no hauls either.
    state.hauls = !replayView && saved.hauls && typeof saved.hauls === "object" ? saved.hauls : undefined;
    state.earnings = Array.isArray(saved.earnings) ? saved.earnings : [];
    state.autoShip = saved.autoShip !== false;
    state.boarded = saved.boarded ?? null;
    state.chosenStart = saved.chosenStart ?? null;
    state.chosenShip = saved.chosenShip ?? null;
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

/** Everything about the plan that is saved and shared between devices. */
function planData() {
  const { start, end, ship, placements, missions, followGame, dismissedContract, pins, autoShip, boarded, chosenStart, chosenShip, earnings, splits, hauls } = state;
  return {
    start, end, ship, placements, missions, followGame, dismissedContract, pins, autoShip, boarded, chosenStart, chosenShip, earnings, splits,
    ...(hauls && { hauls }),
    dismissedHauls: [...state.dismissedHauls].slice(-MAX_DISMISSED),
  };
}

function persist() {
  try {
    const storage = replayView ? sessionStorage : localStorage;
    storage.setItem(replayView ? replayStorageKey : planStorageKey,
      JSON.stringify(planData()));
  } catch {
    // Keep the current plan in this tab.
  }
  planSync?.push();
}

/** The mission with this ID stays open in "Edit stops" after its object was replaced, or the window closes and says why. */
function editSameMission(id, gone = "This mission isn't in your plan any more, so your changes to it weren't saved.") {
  if (!id) return;
  editingMission = state.missions.find((mission) => mission.id === id) ?? null;
  if (editingMission) return;
  $("mission-dialog").close();
  toast(gone);
}

/** Show a plan that changed on another device, without disturbing what is being looked at here. */
function showPlan(plan) {
  const editing = editingMission?.id;
  restore(plan);
  $("start").value = state.start;
  $("end-location").value = state.end;
  $("cargo-ship").value = state.ship;
  $("auto-ship").checked = state.autoShip;
  editSameMission(editing, "This mission was removed on another device.");
  takePay(payMarked(haulPlan(), state.earnings, markedElsewhere, Date.now()));
  renderMissions();
  renderLocationFollow();
  replan();
}

function renderSync({ phase, message }) {
  const quiet = phase === "live" || phase === "connecting";
  $("sync-status").hidden = quiet;
  $("sync-status").textContent = quiet ? "" : message;
}

/** Share one plan with every open device. */
async function startPlanSync() {
  planSync = createPlanSync({ paired: pairedView, read: planData, apply: showPlan, onStatus: renderSync });
  document.addEventListener("visibilitychange", () => document.hidden ? planSync.hide() : planSync.show());
  window.addEventListener("pagehide", () => planSync.hide());
  window.addEventListener("pageshow", () => planSync.show());
  window.addEventListener("online", () => planSync.show());
  if (document.hidden) planSync.hide();
  await planSync.start();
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

/** The parts of the plan that community hauls change, as hauls.js has them. */
function haulPlan() {
  return { missions: state.missions, splits: state.splits, hauls: state.hauls ?? {}, dismissed: [...state.dismissedHauls] };
}

function takeHaulPlan({ missions, splits, hauls, dismissed }) {
  const editing = editingMission?.id;
  Object.assign(state, { missions, splits, dismissedHauls: new Set(dismissed) });
  if (state.hauls || Object.keys(hauls).length) state.hauls = hauls;
  editSameMission(editing);
}

function changeHaulPlan(next) {
  takeHaulPlan(next);
  renderMissions();
  replan();
}

/** The game's ID for this kind of contract, as far as its log has it. */
const definitionOf = (mission) => loggedDefinition(mission, loggedHauls);

/** What has to be answered first about a mission that may be the whole of a haul the plan has parts of. */
function haulQuestion(mission) {
  return state.hauls || state.missions.some(partOf) ? wholeQuestion(haulPlan(), mission, definitionOf(mission)) : null;
}

const canFly = (mission) => canRoute(mission) && !haulQuestion(mission);

function included(mission) {
  return mission.included !== false && canFly(mission);
}

/**
 * The missions to fly now: those ticked, and of the current run when they are split into runs.
 * A later mission joins once its cargo is aboard, since that takes space and can be delivered.
 */
function onRoute() {
  const run = activeRun(state.missions);
  const collected = (mission) => mission.pickups.some(({ completed }) => completed) && !stopsDone(mission);
  return state.missions.map((mission) => included(mission) &&
    (run === null || mission.run == null || mission.run === run || collected(mission)) ? mission : null);
}

/** What a route request says about missions: their stops, and the cargo moved at each when a ship is chosen. */
function routeRequest(missions, extra = {}) {
  const ship = ships.get(state.ship);
  const loads = routeLoads(missions, cargoLots(missions).lots);
  return {
    start: state.start, end_location: state.end || null, ...(ship && { capacity: ship.capacity }),
    missions: loads.filter(Boolean), ...extra,
  };
}

/** Where the others in the player's party are, as far as they share it. */
let partyMembers = [];
const knownPlaces = new Map();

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
  const there = partyMembers.filter(({ location }) => location === state.selected).map(({ name }) => name);
  $("selected-party").hidden = !there.length;
  $("selected-party").textContent = "Party: " + there.join(", ");
  $("finish-selected").hidden = !cargoLocations.some(({ id }) => id === state.selected);
  draw({
    view: state.view,
    locations: catalog.locations,
    edges: catalog.edges,
    start: state.start,
    stops: state.plan?.visits.map(({ location, number, mapPath }) => ({ location, number, path: mapPath })) ?? [],
    nextVisit: nextDisplayVisit(state.plan?.visits ?? [])?.number,
    selected: state.selected,
    members: partyMembers,
  });
}

/** Go to a place on the map, in the chart of its system. */
function showOnMap(id) {
  viewChosen = true;
  state.view = locations.get(id).system;
  state.selected = id;
  location.hash = "map";
  showView();
  renderMap();
  draw.focus(id);
}

/** The place on the map for the names the game gave. It is asked for again with every check, so answers are kept. */
function placeOnMap(names) {
  const key = names.join("\n");
  if (!knownPlaces.has(key)) {
    if (knownPlaces.size > 500) knownPlaces.clear();
    knownPlaces.set(key, locations.get(resolveGameLocation(names, catalog.locations)) ?? null);
  }
  return knownPlaces.get(key);
}

/** Ask the app for something, and throw what to say if it refuses. */
async function askApp(path, { method = "GET", body, signal } = {}) {
  const response = await fetch(path, { method, signal, ...body && { headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) } });
  const answer = response.status === 204 ? null : await response.json().catch(() => null);
  signal?.throwIfAborted(); // It may have been given up in the middle of the answer.
  if (!response.ok) throw Object.assign(new Error(answer?.error || "That didn't work. Try again."), { code: answer?.code, status: response.status });
  return answer;
}

/** What this tab keeps for itself, also after a reload. */
function tabStorage() {
  try {
    return sessionStorage;
  } catch {
    return null;
  }
}

/** How many of the party need the others, beside the way to the board. */
function showTrouble(number) {
  $("board-badge").hidden = !number;
  $("board-badge").textContent = number || "";
  $("board-badge").setAttribute("aria-label", number + (number === 1 ? " member needs" : " members need") + " the party");
}

function showPartyMembers(members) {
  if (JSON.stringify(members) === JSON.stringify(partyMembers)) return;
  partyMembers = members;
  renderMap();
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

/** Whether an error of the planner is worth a report. Too many stops are the player's own choice. */
const isFault = (message) => Boolean(message) && !/^at most /i.test(message);

async function replan() {
  persist();
  hauls?.routeChanged();
  const request = ++requestNumber;
  state.plan = null;
  // Keep the last route on screen unless the new one takes long enough to notice.
  const waiting = setTimeout(() => {
    $("route-status").textContent = "Calculating route…";
    renderRoute();
  }, 300);
  try {
    const flying = onRoute();
    const selected = flying.flatMap((mission, index) => mission ? [index] : []);
    const plan = await post("/api/plan", routeRequest(flying));
    if (request !== requestNumber) return;
    for (const stop of plan.stops) stop.mission = selected[stop.mission];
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
    rememberError("Route: " + planProblem);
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
  const { start, earnings } = state;
  const run = activeRun(state.missions);
  const finished = [];
  for (const action of actions) {
    const mission = state.missions[action.mission];
    if (action.action === "delivery" && !mission.pickups.every((pickup) => pickup.completed)) continue;
    const key = cargoKey(action.action);
    const stop = mission[key].find((stop) => stop.location === action.location);
    stop.completed = true;
    // What the game's log says is no longer needed for that, see followMarks.
    delete stop.tickAgain;
    finished.push({ id: mission.id, key, location: action.location });
  }
  const paid = payFinished(haulPlan(), earnings, finished.map(({ id }) => id), Date.now());
  takePay(paid);
  renderMissions();
  setStart(state.followGame && gameLocationId ? gameLocationId : visit.location);
  const next = activeRun(state.missions);
  toast(next !== run && next !== null ? "Run " + run + " complete. Run " + next + " is next" :
    name(visit.location) + (finished.length === visit.actions.length ? " complete" : " updated"), () => {
    for (const { id, key, location } of finished) {
      const stop = state.missions.find((mission) => mission.id === id)?.[key].find((stop) => stop.location === location);
      if (stop) stop.completed = false;
    }
    paid.missions.forEach((id, index) => {
      const mission = state.missions.find((mission) => mission.id === id);
      if (!mission) return;
      delete mission.paid;
      const entry = paid.entries[index];
      if (!earnings.some(({ id }) => id === entry)) state.earnings = removeEntry(state.earnings, entry);
    });
    renderMissions();
    setStart(state.followGame && gameLocationId ? gameLocationId : start);
  });
}

function stopsDone({ pickups, deliveries }) {
  return [...pickups, ...deliveries].every(({ completed }) => completed);
}

/** Take over what missions or hauls have earned, and don't count them again. Returns whether there was anything. */
function takePay({ earnings, missions, hauls }) {
  const changed = earnings !== state.earnings;
  state.earnings = earnings;
  for (const mission of state.missions) if (missions.includes(mission.id)) mission.paid = true;
  if (hauls.length) state.hauls = { ...state.hauls, ...Object.fromEntries(hauls.map((id) => [id, { ...state.hauls[id], paid: true }])) };
  return changed;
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
  recommend({ id }, location, entry) {
    const index = state.missions.findIndex((mission) => mission.id === id);
    if (index < 0) return "This mission was removed.";
    const mission = state.missions[index];
    const ship = ships.get(state.ship);
    if (!ship) return "Choose your ship in Cargo to get a bay.";
    if (!included(mission)) return "Tick this mission to get a bay.";
    if (!state.plan || loadPreview?.ship !== ship.id) return "Waiting for the flight plan.";
    const destination = entry.delivery || (mission.deliveries.length === 1 ? mission.deliveries[0].location : null);
    const lot = loadPreview.lots.find((candidate) => candidate.boxes?.length &&
      candidate.mission === index && candidate.pickup === location &&
      candidate.commodity.toLocaleLowerCase() === entry.commodity.toLocaleLowerCase() && candidate.delivery === destination);
    const spaces = lot && loadPreview.loading.assignments.get(lot.id);
    if (spaces?.length) return spaces.map((space) => describeBay(ship, space)).join(", ");
    const failure = lot && loadPreview.loading.unassigned.find((problem) => problem.lot.id === lot.id);
    return failure?.reason ?? (failure ? "Needs " + failure.shortfall + " SCU more free space." : "No bay needed yet.");
  },
  save({ id }, location, boxes) {
    // A change on another device replaces the mission objects, so find it again.
    const mission = state.missions.find((mission) => mission.id === id);
    const pickup = mission?.pickups.find((stop) => stop.location === location);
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
  const { lots, unresolved } = cargoLots(onRoute());
  const stored = state.placements[ship.id] ?? {};
  const prior = loadPreview?.ship === ship.id ? loadPreview.loading.assignments : null;
  const aboard = lots.filter((lot) => lot.aboard);
  if (!stowed.has(ship.id)) stowed.set(ship.id, new Map());
  const seen = stowed.get(ship.id);
  const previous = Object.fromEntries(aboard.flatMap(({ id }) => {
    const spaces = stored[id] ?? prior?.get(id) ?? seen.get(id);
    return spaces ? [[id, spaces]] : [];
  }));
  const pins = state.pins[ship.id] ?? {};
  const loading = buildLoadingPlan(ship, lots, visits, previous, pins);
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
        if (ship.bays.length > 1) item.append(moveButton(lot, "Move"));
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
    ...loading.ignoredPins.map(({ lot, reason }) => element("li",
      state.missions[lot.mission].title + ", " + lot.amount + " SCU " + lot.commodity + ": " + reason)),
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
  const controls = element("div", "", "task-controls");
  const unlisted = !lots.length && !cargo.length;
  if (unlisted) {
    body.append(element("p", isPickup ? "Cargo not listed. Enter its boxes to plan where they go." : "Cargo not listed.", "task-cargo note"));
  }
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
  if (ship?.bays.length > 1) {
    for (const { lot } of lots) controls.append(moveButton(lot, lots.length > 1 ? "Change bay of " + lot.commodity : "Change bay"));
  }
  // What the player typed in themselves isn't the app's mistake.
  if (unlisted && fromGame(mission)) {
    // The place may only be known from telemetry, which isn't filled in for others.
    const place = mission.telemetry ? "" : " " + (isPickup ? "Pick up at " : "Deliver to ") + name(action.location) + ".";
    controls.append(reportButton(mission, "cargo", "The cargo isn't listed." + place));
  }
  if (controls.childElementCount) body.append(controls);
  task.append(body);
  return task;
}

const fromGame = (mission) => Boolean(mission.log?.id || mission.telemetry);

/** Reports what the planner got wrong about a mission, with that filled in. */
function reportButton(mission, kind, what) {
  const report = button("Report this", () => reportProblem({ kind, mission: mission.id, what }), "quiet");
  report.dataset.control = "report-" + kind;
  report.setAttribute("aria-label", "Report a problem with " + mission.title);
  return report;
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
  const show = button("Show on map", () => showOnMap(visit.location), "quiet");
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
  const run = activeRun(state.missions);
  const last = Math.max(0, ...state.missions.map(({ run }) => run ?? 0));
  $("route-title").textContent = run && last > 1 ? "Run " + run + " of " + last : "Flight plan";
  renderRunBanner(loading);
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
  $("route-report").hidden = !isFault(planProblem);
  updateList("stops", visits.map((visit) => renderStop(visit, first, loading, navigation)));
  renderMap();
  updateCargoDiagram(loading);
}

function renderSelection() {
  const selectable = state.missions.filter(canFly);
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
  const removed = removedHauls().length;
  $("restore-hauls").hidden = !removed;
  $("restore-hauls").textContent = "Restore " + plural(removed, "removed mission");
  const split = state.missions.some(({ run }) => run != null);
  $("menu-runs").hidden = !ships.has(state.ship) || count < (state.missions.some(({ part }) => part) ? 1 : 2);
  $("menu-runs").textContent = split ? "Split into runs again" : "Split into runs";
  $("clear-runs").hidden = !split;
  $("mission-menu-button").hidden = [...$("mission-menu").children].every(({ hidden }) => hidden);
}

/** What still needs the player's attention on a mission, if anything. */
function missionNote(mission) {
  const aboutHaul = partNote(mission);
  if (aboutHaul && !mission.log?.ended) return aboutHaul;
  if (mission.log?.ended) return mission.log.ended === "complete" ? "Completed in game." :
    "This contract ended in game before it was finished. Remove it when you no longer need it.";
  if (mission.log?.needsReview) {
    const missing = [
      [mission.log.unresolvedPickups ?? mission.log.unresolved, "pickup", "pickups"],
      [mission.log.unresolvedDeliveries, "delivery", "deliveries"],
    ].filter(([count]) => count).map(([count, one, many]) => count + " " + (count === 1 ? one : many));
    const unplaced = (mission.log.unresolvedPickups ?? 0) + (mission.log.unresolvedDeliveries ?? 0);
    if (mission.log.choices?.length === unplaced) return "The game log leaves " + missing.join(" and ") + " open. Look in the contract and choose the station.";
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

/** What to report about places of a mission that the planner couldn't find, or "" if it found them or leaves a choice. */
function placeProblem(mission) {
  if (!fromGame(mission) || mission.log?.ended || partNote(mission)) return "";
  if (mission.log?.needsReview) {
    const { unresolvedPickups: pickups = 0, unresolvedDeliveries: deliveries = 0, choices = [] } = mission.log;
    if (choices.length === pickups + deliveries && choices.length) return "";
    const missing = [pickups && plural(pickups, "pickup"), deliveries && (deliveries === 1 ? "1 delivery" : deliveries + " deliveries")].filter(Boolean);
    return "The planner couldn't place " + (missing.join(" and ") || "a stop") + " of this mission.";
  }
  return hasStops(mission) ? "" : "The planner found no stops for this mission.";
}

/** Buttons for the few places a stop can be at. */
function placeChoice(mission, choice) {
  const group = element("div", "", "place-choice");
  const label = element("span", choice.role === "pickup" ? "Pick up at" : "Deliver to", "leg-kind");
  label.id = "choice-" + mission.id + "-" + choice.key;
  group.setAttribute("role", "group");
  group.setAttribute("aria-labelledby", label.id);
  group.append(label, ...choice.options.map((id) => {
    const place = button(name(id), () => {
      missionSync.chooseStop(mission, choice, id);
      if (canRoute(mission)) mission.included = true;
      renderMissions();
      replan();
      toast(name(id) + " added");
    });
    place.dataset.control = choice.key + "/" + id;
    return place;
  }));
  return group;
}

/** Take a part of a haul out of the plan, with all of its trips. */
function removePart(mission, said) {
  if (mission === editingMission) $("mission-dialog").close();
  const before = haulPlan();
  const { id, part, claim } = partOf(mission);
  // It may still be the player's in the community, but they have just taken it out.
  hauls?.leave(claim);
  const isGone = (other) => partOf(other)?.id === id && partOf(other).part === part;
  changeHaulPlan(dropPart(before, id, part));
  toast(said, () => {
    if (state.missions.some(isGone)) return;
    const missions = [...state.missions];
    before.missions.forEach((other, index) => { if (isGone(other)) missions.splice(Math.min(index, missions.length), 0, other); });
    const splits = { ...state.splits };
    for (const [key, original] of Object.entries(before.splits)) if (isGone(original)) splits[key] = original;
    const now = haulPlan();
    changeHaulPlan(tidyHauls({ ...now, missions, splits, hauls: { ...now.hauls, ...(before.hauls[id] && { [id]: before.hauls[id] }) } }));
  });
}

/**
 * What to ask before this part leaves the plan: "back" while the community counts on the player for it, "sent" while
 * it may not know that the part is done, or null.
 */
function removalQuestion(mission) {
  if (!mission.haul || linkState(mission) || mission.log?.ended) return null;
  // Trips count together, so the last one that is done doesn't finish the part by itself.
  if (!tripsOfPart(mission).every(stopsDone)) return "back";
  // Only the computer knows what was sent.
  return !hauls || hauls.isBehind() ? "sent" : null;
}

const tripsOfPart = (mission) => state.missions.filter((other) => partOf(other)?.id === partOf(mission).id && partOf(other).part === partOf(mission).part);

function removeMission(mission) {
  if (partOf(mission)) {
    if (removalQuestion(mission)) {
      givingBack = mission.id;
      renderMissions();
      document.querySelector('[data-control="giveback-no"]')?.focus();
    } else removePart(mission, mission.title + " removed");
    return;
  }
  if (mission === editingMission) $("mission-dialog").close();
  const index = state.missions.indexOf(mission);
  if (index < 0) return;
  const { dismissedContract } = state;
  // Removing the last trip of a divided contract removes the contract.
  const whole = mission.part?.of;
  const original = whole && !state.missions.some((other) => other !== mission && other.part?.of === whole) ?
    state.splits[whole] : null;
  if (original) {
    const { [whole]: dropped, ...splits } = state.splits;
    state.splits = splits;
  }
  const tracked = (original ?? mission).telemetry?.key;
  if (tracked && (currentContract === undefined || tracked === currentContract)) state.dismissedContract = tracked;
  const logged = !mission.log?.ended && (original ?? mission).log?.id || null;
  if (logged) state.dismissedHauls.add(logged);
  state.missions.splice(index, 1);
  renderMissions();
  replan();
  toast(mission.title + " removed", () => {
    if (logged) state.dismissedHauls.delete(logged);
    if (state.dismissedContract === tracked) state.dismissedContract = dismissedContract;
    // The game log may already have brought it back.
    const returned = state.missions.some((other) => other.id === mission.id || (logged && other.log?.id === logged));
    if (!returned) {
      state.missions.splice(Math.min(index, state.missions.length), 0, mission);
      if (original) state.splits = { ...state.splits, [whole]: original };
    }
    renderMissions();
    replan();
  });
}

/** The missions under a heading for each run, or as one list when there are no runs. */
function byRun(rows) {
  if (!state.missions.some(({ run }) => run > 1)) return rows;
  return runGroups(state.missions).flatMap(({ run, indices, summary }) => {
    const title = element("li", "", "run-title");
    const progress = !run ? "" : !summary ? "Nothing ticked" : summary.finished === summary.count ? "Finished" :
      [summary.active && "Flying now", plural(summary.count, "mission"), summary.scu && summary.scu + " SCU"].filter(Boolean).join(", ");
    title.append(element("h3", run ? "Run " + run : "Not in a run"), element("span", progress));
    return [title, ...indices.map((index) => rows[index])];
  });
}

function controlButton(text, control, handler, style = "") {
  const node = button(text, handler, style);
  node.dataset.control = control;
  return node;
}

/** A question about a mission, in its row. */
function rowQuestion(text, ...answers) {
  const box = element("div", "", "community-confirm");
  box.setAttribute("role", "group");
  box.setAttribute("aria-label", text);
  const actions = element("div", "", "community-row-actions");
  actions.append(...answers);
  box.append(element("p", text), actions);
  return box;
}

/** Whether the mission is the whole of a haul that the plan has parts of. */
function wholeChoice(mission, { haul, title, stray }) {
  const answer = (same) => () => {
    const before = haulPlan();
    changeHaulPlan(answerWhole(before, mission, haul, same));
    toast(same ? "Your plan has only your parts of it now" : "Both stay in your plan");
  };
  if (stray.length) {
    return rowQuestion("Your plan has parts of the haul " + title + ", which is this contract. But cargo from " + nameList(stray.map(name)) +
      " is marked as aboard here and is in none of your parts, so this stays off your route.",
    controlButton("Keep only my parts", "whole-yes", answer(true), "primary"));
  }
  return rowQuestion("Is this the same contract as the haul " + title + "? Your plan has parts of that one. Until you answer, this stays off your route.",
    controlButton("Yes, keep only my parts", "whole-yes", answer(true), "primary"), controlButton("No, it's another one", "whole-no", answer(false)));
}

/** What to do with a part that isn't the player's any more. */
function lostChoice(mission) {
  const { id, part } = mission.haul;
  const actions = element("div", "", "place-choice");
  if (["again", "joined"].includes(linkState(mission))) {
    if (hauls?.isMine(mission.haul)) actions.append(controlButton("Go on with it", "goon", () => {
      hauls.goOn(mission.haul).then(() => toast("The community sees your progress again"), (error) => toast(error.message));
    }));
  } else {
    actions.append(controlButton("Keep it", "keep", () => {
      changeHaulPlan(dropPart(haulPlan(), id, part, { keep: true }));
      toast(mission.title + " is a mission of your own now");
    }));
  }
  actions.append(controlButton("Remove it", "drop", () => removePart(mission, mission.title + " removed")));
  return actions;
}

/** Asked before a part leaves the plan that others wait for, or whose end they may not know of yet. */
function giveBackChoice(mission, kind) {
  const close = () => {
    givingBack = null;
    renderMissions();
    // Back to where the question came from, if the mission is still there.
    [...document.querySelectorAll('[data-control="trash"]')].find((node) => node.closest(".mission")?.dataset.key === mission.id)?.focus();
  };
  const trips = tripsOfPart(mission);
  const all = trips.length > 1 ? " All " + trips.length + " trips of this part leave your plan together." : "";
  const drop = (text, style) => controlButton(text, "giveback-drop", () => {
    givingBack = null;
    removePart(mission, mission.title + " removed" + (kind !== "back" ? "" : mission.haul.crew ? ". You're still in its crew" : ". It is still yours in the community"));
  }, style);
  const cancel = controlButton("Cancel", "giveback-no", close);
  if (kind === "sent") {
    return rowQuestion((hauls ? "The community doesn't know yet that you finished this part." : "This part is finished, but this device can't see whether the community knows that yet.") +
      " If you remove it now, it may stay open there." + all, drop("Remove it anyway", "primary"), cancel);
  }
  const { crew } = mission.haul;
  const crewed = crew ? 0 : hauls?.crewOf(mission.haul);
  const loaded = trips.some(({ pickups }) => pickups.some(({ completed }) => completed)) ?
    " " + aboardText(crew || crewed > 0) + "." + (crew ? "" : " Whoever claims it next starts from the beginning.") : "";
  if (!hauls?.isMine(mission.haul)) {
    if (crew) return rowQuestion("You're in the crew of this part in your community. If you remove it here, you keep your seat there until you leave the crew in the Community window on your computer." + loaded + all,
      drop("Remove it", "primary"), cancel);
    return rowQuestion("You claimed this part in your community. If you remove it here, it stays yours there, and nobody else can claim it until you give it back in the Community window on your computer." + all,
      drop("Remove it", "primary"), cancel);
  }
  return rowQuestion(crew ? "Leave the crew of this part as well? Your seat is open again then." + loaded + all :
    "Give this part back, so that somebody else can claim it?" + crewWarning(crewed) + loaded + all,
    controlButton(crew ? "Leave the crew" : "Give it back", "giveback-yes", ({ currentTarget }) => {
      currentTarget.disabled = true;
      hauls.giveBack(mission.haul).then(() => {
        close();
        toast((crew ? "You left the crew of " : "You gave back ") + mission.title);
      }, (error) => {
        close();
        toast(error.message);
      });
    }, "primary"),
    drop("Only remove it from my plan"), cancel);
}

function renderMissions() {
  if (givingBack && !state.missions.some((mission) => mission.id === givingBack && removalQuestion(mission))) givingBack = null;
  const entries = state.missions.map((mission) => {
    const row = element("li", "", "mission");
    row.dataset.key = mission.id;
    const check = element("input");
    check.type = "checkbox";
    const question = haulQuestion(mission);
    check.checked = !question && included(mission);
    check.disabled = !canRoute(mission) || Boolean(question);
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
    if (mission.reward) detail.append(element("p", rewardText(mission), "note"));
    const note = missionNote(mission);
    if (note) detail.append(element("p", note, mission.log?.ended ? "note" : "warning"));
    for (const choice of mission.log?.needsReview ? mission.log.choices ?? [] : []) detail.append(placeChoice(mission, choice));
    // Trips are one thing here, so only the first of them asks.
    const isFirst = !mission.part || state.missions.find(({ part }) => part?.of === mission.part.of) === mission;
    if (question && isFirst) detail.append(wholeChoice(mission, question));
    if (partNote(mission) && !mission.log?.ended && isFirst) detail.append(lostChoice(mission));
    if (givingBack === mission.id) detail.append(giveBackChoice(mission, removalQuestion(mission)));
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
    if (mission.part && state.splits[mission.part.of] && !mission.log?.ended) {
      actions.append(button("Join trips", () => joinTrips(mission.part.of), "quiet"));
    }
    if (partOf(mission) && hauls?.knows(partOf(mission).server, partOf(mission).id)) {
      actions.append(controlButton("Show haul", "haul", () => hauls.open(partOf(mission).id), "quiet"));
    }
    if (hauls?.canPost() && !question && postReason(mission) !== null) {
      actions.append(controlButton("Post to community", "post", () => hauls.post(mission.id), "quiet"));
    }
    const edit = button(mission.log?.needsReview ? "Review stops" : "Edit stops", () => editMission(mission));
    edit.dataset.control = "edit";
    const trash = iconButton("trash", "Remove " + mission.title, () => removeMission(mission));
    trash.dataset.control = "trash";
    const lost = placeProblem(mission);
    if (lost) actions.append(reportButton(mission, "mission", lost));
    actions.append(edit,
      trash);
    row.append(target, detail, actions);
    return row;
  });
  updateList("mission-list", byRun(entries));
  hauls?.planChanged();
  renderEarnings();
  renderSelection();
}

function setStart(id, byHand = false) {
  if (!locations.has(id)) return;
  state.start = id;
  state.chosenStart = byHand ? id : null;
  $("start").value = id;
  replan();
}

function setManualStart(id) {
  if (!locations.has(id)) return;
  state.followGame = false;
  renderLocationFollow();
  setStart(id, true);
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

/** Contracts that the player removed and the game still has. One that is in the plan as parts of a haul isn't removed. */
function removedHauls() {
  const covered = coveredContracts(haulPlan());
  return loggedHauls.filter(({ id }) => state.dismissedHauls.has(id) && !covered.has(id));
}

/** Contracts not to import again: those the player removed, those divided into trips, and those in parts of a haul. */
function skippedHauls() {
  return new Set([...state.dismissedHauls, ...coveredContracts(haulPlan()), ...Object.values(state.splits).map(({ log }) => log?.id).filter(Boolean)]);
}

function applyGameLog(log) {
  const imported = missionSync.importHauls(state.missions, log, skippedHauls());
  for (const { id } of log.ended) state.dismissedHauls.delete(id);
  const parts = followLog(haulPlan(), log);
  if (parts.changed) takeHaulPlan(parts.plan);
  const trips = followContract(state.missions, log.ended);
  if (trips.changed) {
    const editing = editingMission?.id;
    state.missions = trips.missions;
    editSameMission(editing);
  }
  const paid = takePay(payEnded(haulPlan(), state.earnings, log.ended, Date.now()));
  if (imported || trips.changed || parts.changed) {
    renderMissions();
    replan();
  } else {
    if (paid) {
      persist();
      renderEarnings();
    }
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
  for (const { id } of removedHauls()) state.dismissedHauls.delete(id);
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
  if (Object.values(state.splits).some(({ telemetry }) => telemetry?.key === key) || coversTracked(haulPlan(), key)) return;
  const change = missionSync.trackContract(state.missions, key, snapshot, loggedHauls, skippedHauls());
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
    useFlownShip(frame.vehicle);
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
  $("mission-reward-field").hidden = false;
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
  return JSON.stringify([$("mission-title").value, $("mission-reward").value, $("contract-text").value,
    ...CARGO_ROLES.map((role) => cargoFields(role).map(({ root, cargoField }) => [root.querySelector("input").value, cargoField.value]))]);
}

function openMissionDialog() {
  missionEntriesAtOpen = missionEntries();
  $("mission-dialog").showModal();
  $("mission-title").focus();
}

function editMission(mission) {
  editingMission = mission;
  // What the contract pays isn't the crew's.
  $("mission-reward-field").hidden = isAlong(mission);
  $("mission-title").value = mission.title;
  $("mission-reward").value = formatAmount(mission.reward ?? null);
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
    "Once saved, these stops stay as you set them when the game's objective changes." : mission.haul ?
    "This changes your own plan only. The community sees the part as it was posted." : "";
  openMissionDialog();
}

/** Plan with another ship. The space it has decides which order of stops works. */
function setShip(id, byHand = false) {
  state.ship = $("cargo-ship").value = id;
  state.chosenShip = byHand ? id : null;
  renderSelection();
  replan();
}

/** Follow the player into the ship they fly, asking first when cargo is recorded aboard another one. */
function useFlownShip(vehicle) {
  if (replayView || !ships) return;
  const result = followShip({
    ships: [...ships.values()], vehicle, chosen: state.ship, boarded: state.boarded, enabled: state.autoShip,
    cargoAboard: cargoLots(state.missions.map((mission) => mission.log?.ended ? null : mission)).lots
      .some(({ aboard }) => aboard),
  });
  if (!result) return;
  state.boarded = result.boarded;
  const { ship, action } = result;
  if (action === "ask") {
    persist();
    toast("You're flying the " + ship.name + ", but your cargo is aboard the " + (ships.get(state.ship)?.name ?? "other ship") + ".",
      () => setShip(ship.id), "Use the " + ship.name);
  } else if (action === "switch") {
    const { ship: before, chosenShip } = state;
    setShip(ship.id);
    toast("Now planning for the " + ship.name, before && (() => setShip(before, before === chosenShip)));
  } else persist();
}

let movingLot = null;
let movingShip = null;

function moveButton(lot, text) {
  const node = button(text, () => openMove(lot.id), "quiet");
  node.dataset.control = "move-" + lot.id;
  node.setAttribute("aria-label", text + ", " + lot.amount + " SCU " + lot.commodity);
  return node;
}

function openMove(lotId) {
  const ship = ships.get(state.ship);
  const lot = loadPreview?.lots.find(({ id }) => id === lotId);
  if (!ship || !lot || loadPreview.ship !== ship.id) return;
  const { loading } = loadPreview;
  const pins = state.pins[ship.id] ?? {};
  const spaces = loading.assignments.get(lot.id) ?? [];
  movingLot = lot.id;
  movingShip = ship.id;
  const cargo = (lot.boxes?.length ? describeBoxes(lot.boxes) : lot.amount + " SCU") + " " + lot.commodity;
  $("move-subtitle").textContent = cargo + ", " + state.missions[lot.mission].title;
  $("move-legend").textContent = lot.aboard ? "Which bay is it in?" : "Which bay should it go in?";
  $("move-feedback").textContent = "";
  $("move-auto").hidden = !pins[lot.id];
  const options = new Map(pinOptions(ship, lot, loading, pins).map((option) => [option.bay, option]));
  $("move-bays").replaceChildren($("move-legend"), ...ship.bays.map((bay) => {
    const { fits, reason } = options.get(bay.id);
    const choice = element("input");
    choice.type = "radio";
    choice.name = "move-bay";
    choice.value = bay.id;
    choice.disabled = !fits;
    choice.checked = fits && spaces.length === 1 && spaces[0].bay === bay.id;
    const label = element("label");
    label.append(choice, element("span", bay.name), element("span", fits ? bay.capacity + " SCU" : reason));
    return label;
  }));
  const sizes = lot.boxes?.length ? lot.boxes : [{ size: null, count: lot.amount }];
  $("move-split").open = spaces.length > 1;
  $("move-split").hidden = sizes.reduce((sum, { count }) => sum + count, 0) < 2;
  $("move-amounts").replaceChildren(...ship.bays.map((bay) => {
    const group = element("fieldset");
    group.append(element("legend", bay.name));
    const here = spaces.filter((space) => space.bay === bay.id);
    for (const { size, count } of sizes) {
      const input = element("input");
      input.type = "number";
      input.min = 0;
      input.max = count;
      input.inputMode = "numeric";
      input.dataset.bay = bay.id;
      if (size) input.dataset.size = size;
      input.value = here.reduce((sum, space) => sum + (size ?
        boxSizes(space.placements ?? []).find((box) => box.size === size)?.count ?? 0 : space.amount), 0);
      const label = element("label", size ? size + " SCU boxes, of " + count : "SCU, of " + count);
      label.append(input);
      group.append(label);
    }
    return group;
  }));
  $("move-dialog").showModal();
}

/** The bays entered in the open dialog, or a reason they can't be used. */
function chosenPin(lot) {
  if (!$("move-split").open) {
    const bay = document.querySelector("#move-bays input:checked")?.value;
    if (!bay) return { reason: "Choose a bay." };
    return { pin: [lot.boxes?.length ?
      { bay, counts: Object.fromEntries(lot.boxes.map(({ size, count }) => [size, count])) } : { bay, amount: lot.amount }] };
  }
  const bays = new Map();
  const totals = new Map();
  for (const { value, dataset: { bay, size } } of document.querySelectorAll("#move-amounts input")) {
    const count = Number(value || 0);
    if (!Number.isInteger(count) || count < 0) return { reason: "Use whole numbers." };
    totals.set(size, (totals.get(size) ?? 0) + count);
    if (count) bays.set(bay, size ? { bay, counts: { ...bays.get(bay)?.counts, [size]: count } } : { bay, amount: count });
  }
  for (const [size, total] of totals) {
    const wanted = size ? lot.boxes.find((box) => box.size === Number(size)).count : lot.amount;
    if (total !== wanted) {
      return { reason: size ? "Place all " + wanted + " of the " + size + " SCU boxes. You've placed " + total + "." :
        "Place all " + wanted + " SCU. You've placed " + total + "." };
    }
  }
  return { pin: [...bays.values()] };
}

/**
 * Pin a lot to bays, or unpin it with null so that the planner chooses again. `places` puts all cargo
 * aboard back where it was, to undo a move. Returns why it can't be done, if it can't.
 */
function pinLot(lotId, pin, places) {
  if (!state.plan || !loadPreview) return "The route is being worked out. Try again in a moment.";
  const ship = state.ship;
  const before = state.pins[ship] ?? {};
  const placed = state.placements[ship] ?? {};
  const seen = new Map(stowed.get(ship));
  const troubles = ({ ignoredPins, unassigned }) => new Map([
    ...ignoredPins, ...unassigned.filter(({ pinned }) => pinned),
  ].map(({ lot, reason }) => [lot.id, reason]));
  const known = troubles(loadPreview.loading);
  const { [lotId]: removed, ...others } = before;
  state.pins = { ...state.pins, [ship]: pin ? { ...others, [lotId]: pin } : others };
  if (places) state.placements[ship] = places;
  else if (!pin) {
    const { [lotId]: left, ...kept } = placed;
    state.placements[ship] = kept;
    stowed.get(ship)?.delete(lotId);
    loadPreview = null;
  }
  renderRoute();
  const found = [...troubles(loadPreview.loading)].find(([id]) => id === lotId || !known.has(id));
  if (pin && found) {
    state.pins = { ...state.pins, [ship]: before };
    state.placements[ship] = placed;
    stowed.set(ship, seen);
    renderRoute();
    return found[1] || "That cargo doesn't fit there.";
  }
  persist();
  return null;
}

function bindMoves() {
  const dialog = $("move-dialog");
  const finish = (lotId, message, pin) => {
    const ship = state.ship;
    const before = state.pins[ship]?.[lotId] ?? null;
    const places = state.placements[ship] ?? {};
    const problem = ship === movingShip ? pinLot(lotId, pin) :
      "The ship changed, so these are no longer its bays. Close this and choose the cargo again.";
    if (problem) {
      $("move-feedback").textContent = problem;
      return;
    }
    dialog.close();
    toast(message, () => {
      if (state.ship === ship && loadPreview?.ship === ship) pinLot(lotId, before, places);
    });
  };
  $("close-move").addEventListener("click", () => dialog.close());
  $("move-bays").addEventListener("change", () => {
    $("move-split").open = false;
    $("move-feedback").textContent = "";
  });
  $("move-auto").addEventListener("click", () => finish(movingLot, "The planner chooses the bay again", null));
  $("move-form").addEventListener("submit", (event) => {
    event.preventDefault();
    const lot = loadPreview?.lots.find(({ id }) => id === movingLot);
    if (!lot || loadPreview.ship !== state.ship || !state.plan) {
      $("move-feedback").textContent = lot ? "The route is being worked out. Try again in a moment." :
        "This cargo is no longer on the route.";
      return;
    }
    const { pin, reason } = chosenPin(lot);
    if (movingShip !== state.ship) finish(lot.id, "", null);
    else if (reason) $("move-feedback").textContent = reason;
    else finish(lot.id, lot.commodity + (lot.aboard ? " moved" : " will go") + " to " +
      nameList(pin.map(({ bay }) => ships.get(state.ship).bays.find(({ id }) => id === bay).name)), pin);
  });
}

let proposedRuns = null;
let runsRequest = 0;

/** Plan some of the missions alone and pack them in the ship, to see whether they fit in one run. */
async function checkRun(missions, indices, ship) {
  const chosen = missions.map((mission, index) => indices.includes(index) ? mission : null);
  const sent = indices.toSorted((a, b) => a - b);
  const plan = await post("/api/plan", routeRequest(chosen));
  const stops = plan.stops.map((stop) => ({ ...stop, mission: sent[stop.mission] }));
  const visits = groupVisits(stops, plan.end);
  const loading = buildLoadingPlan(ship, cargoLots(chosen).lots, visits);
  return {
    visits: visits.length,
    fits: plan.cargo?.fits !== false && !loading.unassigned.length,
    failed: [...new Set(loading.unassigned.map(({ lot }) => lot.mission))],
  };
}

/**
 * Whether a free part of a haul can be flown together with what is on the route now: true, false, or "again" if only by
 * coming back to a place. Null if not all cargo there is known. Only the planner on this computer is asked.
 */
async function goesAlong(part) {
  const ship = ships.get(state.ship);
  const missions = [...onRoute(), { id: "free-part", title: "", ...stopsFromPart(part) }];
  if (!ship || cargoLots(missions).unresolved.length) return null;
  const known = new Set([...routeNow().stops, state.end]);
  const flown = (list) => checkRun(list, list.flatMap((mission, index) => mission ? [index] : []), ship);
  const before = state.plan?.visits.length ?? (await flown(onRoute())).visits;
  const { fits, visits } = await flown(missions);
  const added = new Set([...part.pickups, ...part.deliveries].map(({ place }) => place.id).filter((id) => !known.has(id)));
  return fits && visits > before + added.size ? "again" : fits;
}

/** What is to be flown now, for the parts of hauls that are suggested. */
function routeNow() {
  const missions = onRoute().filter(Boolean);
  return {
    ship: ships.get(state.ship) ?? null, start: state.start, end: state.end || null,
    stops: missions.flatMap((mission) => [...mission.pickups, ...mission.deliveries]).filter(({ completed }) => !completed).map(({ location }) => location),
    key: JSON.stringify([state.ship, state.start, state.end, missions]),
  };
}

/** Work out runs that each fit the ship, dividing contracts that are too big for one trip. */
async function proposeRuns(ship) {
  let missions = state.missions.map((mission) => ({ ...mission }));
  let splits = { ...state.splits };
  const problems = [];
  // Start from whole contracts, since the trips may have been made for another ship.
  for (const id of Object.keys(splits)) {
    const joined = joinParts(missions, splits, id);
    if (!joined.reason) ({ missions, splits } = joined);
  }
  const flyable = (mission) => included(mission) && !stopsDone(mission);
  const divide = (indices) => {
    let divided = false;
    missions = missions.flatMap((mission, index) => {
      if (!indices.includes(index)) return [mission];
      const { parts, reason } = splitMission(mission, null, ship, missionId);
      if (!parts) {
        problems.push({ id: mission.id, text: mission.title + ": " + reason });
        return [mission];
      }
      splits[mission.id] = state.missions.find(({ id }) => id === mission.id) ?? mission;
      divided = true;
      return parts;
    });
    return divided;
  };
  for (;;) {
    const failed = new Set(problems.map(({ id }) => id));
    const indices = missions.flatMap((mission, index) => flyable(mission) && !failed.has(mission.id) ? [index] : []);
    if (!indices.length) return { missions, splits, problems, runs: [] };
    const result = await post("/api/runs", routeRequest(missions.map((mission, index) => indices.includes(index) ? mission : null)));
    const tooLarge = result.too_large.map((index) => indices[index]);
    if (tooLarge.length) {
      divide(tooLarge);
      continue;
    }
    const aboard = new Set(cargoLots(missions).lots.filter((lot) => lot.aboard).map(({ mission }) => mission));
    const checked = await verifyRuns({
      runs: result.runs.map((run) => run.map((index) => indices[index])),
      fixed: indices.filter((index) => aboard.has(index)),
      check: (run) => checkRun(missions, run, ship),
    });
    if (checked.tooLarge.length) {
      divide(checked.tooLarge);
      continue;
    }
    for (const index of checked.unverified) {
      problems.push({ id: missions[index].id, text: missions[index].title + ": the cargo aboard doesn't fit this ship's bays." });
    }
    return { missions, splits, problems, runs: checked.runs };
  }
}

const runsBasis = () => JSON.stringify([state.missions, state.splits, state.ship]);

async function openRuns() {
  const ship = ships.get(state.ship);
  if (!ship) return;
  const request = ++runsRequest;
  const basis = runsBasis();
  proposedRuns = null;
  $("apply-runs").hidden = true;
  $("runs-list").replaceChildren();
  $("runs-problems").replaceChildren();
  $("runs-feedback").textContent = "";
  $("runs-report").hidden = true;
  $("runs-subtitle").textContent = "Working out what fits the " + ship.name + "…";
  if (!$("runs-dialog").open) $("runs-dialog").showModal();
  try {
    const proposal = await proposeRuns(ship);
    if (request !== runsRequest || !$("runs-dialog").open) return;
    const { missions, runs, problems } = proposal;
    const useful = runs.length > 1;
    if (useful) proposedRuns = { ...proposal, basis };
    $("apply-runs").hidden = !useful;
    $("cancel-runs").textContent = useful ? "Cancel" : "Close";
    $("runs-subtitle").textContent = useful ?
      "Each run is one load of the " + ship.name + ". Finish one and the next becomes your flight plan." :
      problems.length ? "These missions couldn't be split." : "Everything fits aboard at once, so there is nothing to split.";
    $("runs-list").replaceChildren(...(useful ? runs : []).map((run, index) => {
      const row = element("li");
      const chosen = missions.map((mission, index) => run.includes(index) ? mission : null);
      const total = cargoLots(chosen).lots.reduce((sum, { amount }) => sum + amount, 0);
      const list = element("ul");
      list.append(...run.map((index) => element("li", missions[index].title)));
      row.append(element("h3", "Run " + (index + 1)),
        element("p", plural(run.length, "mission") + (total ? ", " + total + " of " + ship.capacity + " SCU" : "")), list);
      return row;
    }));
    $("runs-problems").replaceChildren(...problems.map(({ text }) => element("li", text)));
  } catch (error) {
    if (request !== runsRequest) return;
    $("runs-subtitle").textContent = "";
    $("runs-feedback").textContent = error.message;
    rememberError("Runs: " + error.message);
    $("runs-report").hidden = !isFault(error.message);
  }
}

function applyRuns() {
  if (!proposedRuns) return;
  if (proposedRuns.basis !== runsBasis()) {
    void openRuns().then(() => {
      if (proposedRuns) $("runs-feedback").textContent = "Your missions changed, so these runs are new.";
    });
    return;
  }
  const before = new Map(state.missions.map(({ id, run }) => [id, run]));
  const known = new Set(Object.keys(state.splits));
  const rejoined = [...known].some((id) => !proposedRuns.splits[id] || !state.missions.some((mission) =>
    mission.part?.of === id && proposedRuns.missions.some((other) => other.id === mission.id)));
  state.missions = assignRuns(proposedRuns.missions, proposedRuns.runs);
  state.splits = proposedRuns.splits;
  $("runs-dialog").close();
  renderMissions();
  replan();
  toast("Split into " + plural(proposedRuns.runs.length, "run"), rejoined ? null : () => {
    for (const id of Object.keys(state.splits).filter((id) => !known.has(id))) {
      const joined = joinParts(state.missions, state.splits, id);
      if (!joined.reason) ({ missions: state.missions, splits: state.splits } = joined);
    }
    state.missions = clearRuns(state.missions).map((mission) =>
      before.get(mission.id) ? { ...mission, run: before.get(mission.id) } : mission);
    renderMissions();
    replan();
  });
}

function joinTrips(id) {
  const joined = joinParts(state.missions, state.splits, id);
  if (joined.reason) {
    toast(joined.reason);
    return;
  }
  ({ missions: state.missions, splits: state.splits } = joined);
  // One remaining run is simply the route.
  if (new Set(state.missions.map(({ run }) => run).filter(Boolean)).size < 2) state.missions = clearRuns(state.missions);
  renderMissions();
  replan();
  toast(state.missions.find((mission) => mission.id === id).title + " is one mission again");
}

function bindRuns() {
  for (const id of ["open-runs", "menu-runs"]) $(id).addEventListener("click", () => {
    if ($("mission-menu").matches(":popover-open")) $("mission-menu").hidePopover();
    void openRuns();
  });
  for (const id of ["close-runs", "cancel-runs"]) $(id).addEventListener("click", () => $("runs-dialog").close());
  $("runs-dialog").addEventListener("close", () => { runsRequest += 1; });
  $("apply-runs").addEventListener("click", applyRuns);
  $("clear-runs").addEventListener("click", () => {
    $("mission-menu").hidePopover();
    const before = new Map(state.missions.map(({ id, run }) => [id, run]));
    state.missions = clearRuns(state.missions);
    renderMissions();
    replan();
    toast("Everything is on one route", () => {
      state.missions = state.missions.map((mission) => before.get(mission.id) ? { ...mission, run: before.get(mission.id) } : mission);
      renderMissions();
      replan();
    });
  });
}

/** Offer to split the route when its cargo can't be carried as planned. */
function renderRunBanner(loading) {
  const ship = ships.get(state.ship);
  if (ship && !loading) return;
  const waiting = loading?.unassigned.filter(({ pinned }) => !pinned) ?? [];
  const tight = Boolean(ship) && (state.plan?.cargo?.fits === false || waiting.length > 0);
  $("run-banner").hidden = !tight;
  if (!tight) {
    $("run-message").textContent = "";
    return;
  }
  const loads = new Map();
  for (const { mission, amount } of loadPreview.lots) loads.set(mission, (loads.get(mission) ?? 0) + amount);
  const big = [...loads].find(([, amount]) => amount > ship.capacity);
  const message = big ? state.missions[big[0]].title + " is " + big[1] + " SCU, more than the " + ship.name + " can carry in one trip." :
    "The cargo on this route doesn't all fit the " + ship.name + ".";
  if ($("run-message").textContent !== message) $("run-message").textContent = message;
}

function renderEarnings() {
  const { session, today, all, missing, perHour } = summarize(state.earnings, { now: Date.now() });
  const any = state.earnings.length > 0;
  $("earnings-empty").hidden = any;
  $("earnings-note").textContent = "The game's log doesn't say what a contract paid. The amount is read from your aUEC balance " +
    "when the game connection is on, and you can enter or correct it here." +
    (missing ? " " + plural(missing, "mission") + (missing === 1 ? " has" : " have") + " no amount yet." : "");
  const totals = [["This session", session.total], ["Today", today.total], ["Everything listed", all.total],
    ...(perHour ? [["Per hour, this session", perHour]] : [])];
  $("earnings-totals").replaceChildren(...(any ? totals : []).map(([label, amount]) => {
    const group = element("div");
    group.append(element("dt", label), element("dd", formatAmount(amount) + " aUEC"));
    return group;
  }));
  // Leave the rows alone while an amount is being typed.
  if ($("earnings-list").contains(document.activeElement) && document.activeElement.matches("input")) return;
  updateList("earnings-list", state.earnings.map((entry) => {
    const row = element("li");
    row.dataset.key = entry.id;
    const detail = element("div");
    const when = new Date(entry.at).toLocaleString([], { dateStyle: "medium", timeStyle: "short" });
    detail.append(element("strong", entry.title), element("p", when + (entry.amount === null ? ", amount unknown" : ""), "note"));
    const amount = element("input");
    amount.value = formatAmount(entry.amount);
    amount.placeholder = "Amount";
    amount.inputMode = "decimal";
    amount.maxLength = 20;
    amount.setAttribute("aria-label", "What " + entry.title + " paid, in aUEC");
    amount.addEventListener("change", () => {
      const value = parseAmount(amount.value);
      if (value === null && amount.value.trim()) {
        amount.setAttribute("aria-invalid", "true");
        toast("Enter an amount such as 125,000 or 125k.");
        return;
      }
      amount.removeAttribute("aria-invalid");
      amount.value = formatAmount(value);
      state.earnings = setAmount(state.earnings, entry.id, value);
      persist();
      // Let the focus reach the next field first.
      setTimeout(renderEarnings);
    });
    amount.addEventListener("blur", () => setTimeout(renderEarnings));
    row.append(detail, amount, iconButton("trash", "Remove " + entry.title + " from earnings", () => {
      state.earnings = removeEntry(state.earnings, entry.id);
      persist();
      renderEarnings();
      toast(entry.title + " removed from earnings", () => {
        state.earnings = [entry, ...removeEntry(state.earnings, entry.id)].sort((a, b) => b.at - a.at);
        persist();
        renderEarnings();
      });
    }));
    return row;
  }));
}

let runningVersion = null;
let updateTimer;
let saidUpdate = null; // The last version the player was told about.
const updateNewsKey = "star-map-update-news";
let reportedUpdate = ""; // What failed about the update, if the app can be at fault.

function renderUpdate(status) {
  const { version, state: phase, latest, url, message, automatic, can_install: canInstall } = status;
  runningVersion ??= version;
  if (version !== runningVersion) {
    // The app restarted as another version, so this page is out of date. Wait for an open form.
    if (!document.querySelector("dialog[open]:not(#update-dialog)")) location.reload();
    return;
  }
  const ready = phase === "installed";
  const available = phase === "available" || phase === "failed" && Boolean(latest) && latest !== version;
  const label = ready ? "Restart to update" : available ? "Update available" : "";
  $("update-label").textContent = label;
  $("open-update").classList.toggle("quiet", !label);
  $("open-update").setAttribute("aria-label", label || "App updates");
  $("open-update").title = label || "App updates";
  announceUpdate(status);
  const problem = updateProblem(status);
  if (problem && problem !== reportedUpdate) rememberError(problem);
  reportedUpdate = problem;
  $("update-status").dataset.phase = phase;
  $("update-status").textContent = message ?? {
    off: "You have version " + version + ". Update checks are turned off.",
    current: "You have the latest version, " + version + ".",
    available: "Version " + latest + " is available. You have " + version + ".",
    downloading: "Downloading version " + latest + "…",
    installed: "Version " + latest + " is ready. It starts the next time you open the app.",
    failed: "The update couldn't be installed. You still have version " + version + ".",
  }[phase];
  $("restart-update").hidden = $("restart-note").hidden = !ready;
  $("install-update").hidden = !available || !canInstall;
  $("check-update").hidden = ready || phase === "downloading" || phase === "off";
  $("update-report").hidden = !problem;
  $("update-link").hidden = !url;
  if (url) $("update-link").href = url;
  $("auto-update").checked = automatic;
  $("auto-update").disabled = phase === "off" || !canInstall;
}

function toldUpdate() {
  try {
    return localStorage.getItem(updateNewsKey);
  } catch {
    return null;
  }
}

/** Say once about each version that it is there, when the player can see it. It never takes the place of another message. */
function announceUpdate(status) {
  if (document.hidden || !$("toast").hidden || document.querySelector("dialog[open]")) return;
  const news = updateNews(status, saidUpdate ?? toldUpdate());
  if (!news) return;
  try {
    localStorage.setItem(updateNewsKey, news.key);
  } catch {
    // Without storage it is said again when the page is loaded again.
  }
  saidUpdate = news.key;
  toast(news.text, openUpdates, "Show");
}

async function updateRequest(path = "", options) {
  clearTimeout(updateTimer);
  let delay = 60_000; // The companion on this computer answers from memory.
  try {
    const response = await fetch("/api/update" + path, { cache: "no-store", ...options });
    const result = await response.json().catch(() => null);
    if (!response.ok || !result) throw new Error(result?.error ?? "The companion could not check for updates.");
    renderUpdate(result);
    if ($("update-dialog").open || result.state === "downloading") delay = 2000;
  } catch (error) {
    if ($("update-dialog").open) $("update-status").textContent = error.message;
  }
  updateTimer = setTimeout(updateRequest, delay);
}

/** Restart into the new version, then load its page once it answers. */
async function restartForUpdate() {
  $("restart-update").disabled = true;
  try {
    await post("/api/update/restart", {});
    $("update-status").textContent = "Restarting…";
    clearTimeout(updateTimer);
    for (let attempt = 0; attempt < 60; attempt++) {
      await new Promise((resolve) => setTimeout(resolve, 500));
      const status = await fetch("/api/update", { cache: "no-store" }).then((response) => response.json()).catch(() => null);
      if (status?.version && status.version !== runningVersion) {
        location.reload();
        return;
      }
    }
    $("update-status").textContent = "The app hasn't come back yet. Open Star Map Companion again to finish the update.";
  } catch (error) {
    $("update-status").textContent = error.message;
  }
  $("restart-update").disabled = false;
}

function openUpdates() {
  hideToast();
  $("update-dialog").showModal();
  void updateRequest();
}

function bindUpdates() {
  $("open-update").hidden = pairedView || replayView;
  if (pairedView || replayView) return;
  const dialog = $("update-dialog");
  $("open-update").addEventListener("click", openUpdates);
  $("close-update").addEventListener("click", () => dialog.close());
  $("check-update").addEventListener("click", () => {
    $("update-status").textContent = "Checking…";
    $("update-report").hidden = true;
    void updateRequest("/check", { method: "POST" });
  });
  $("install-update").addEventListener("click", () => void updateRequest("/install", { method: "POST" }));
  $("restart-update").addEventListener("click", () => void restartForUpdate());
  $("auto-update").addEventListener("change", () => void updateRequest("", {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ automatic: $("auto-update").checked }),
  }));
  // Whoever comes back from the game is told at once.
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden && $("update-status").textContent !== "Restarting…") void updateRequest();
  });
  void updateRequest();
}

function bind() {
  $("toast-action").addEventListener("click", undoLast);
  document.addEventListener("keydown", (event) => {
    if (!toastUndo || $("toast-action").textContent !== "Undo" || event.key.toLowerCase() !== "z" || !(event.ctrlKey || event.metaKey) || event.shiftKey) return;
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
  $("cargo-ship").addEventListener("change", () => setShip($("cargo-ship").value, true));
  $("auto-ship").addEventListener("change", () => {
    state.autoShip = $("auto-ship").checked;
    state.boarded = null;
    persist();
    useFlownShip(snapshot?.vehicle);
  });
  ignoreHeldKeys($("mission-list"));
  $("runs-report").addEventListener("click", () =>
    reportProblem({ kind: "route", what: "The missions couldn't be split into runs: " + $("runs-feedback").textContent }));
  $("update-report").addEventListener("click", () => reportProblem({ kind: "other", what: reportedUpdate }));
  describePlanner(() => {
    const { earnings, ...plan } = planData();
    return { plan, missions: state.missions.map(({ id, title }) => ({ id, title })), ship: ships.get(state.ship)?.name ?? null, placeName: name, announce: toast };
  });
  bindMoves();
  bindRuns();
  bindUpdates();
  board = createBoard({
    root: $("status-board"),
    ask: askApp,
    loadStage: async () => (await import("/hologram.js")).createHologramStage({ reducedMotion: matchMedia("(prefers-reduced-motion: reduce)").matches }),
    storage: browserStorage(),
    paired: pairedView,
    announce: communityNews.add,
    recheck: communityNews.check,
    aside: createAside(() => [...document.querySelectorAll("dialog[open]")].at(-1) ?? null),
    open() {
      location.hash = "status";
      return showView();
    },
    trouble: showTrouble,
    cargoShip: (vehicle, chosen = state.ship) => ships ? flownShip([...ships.values()], { class_name: vehicle.class, name: vehicle.name }, chosen)?.id : null,
    connectGame: () => $("telemetry-dialog").showModal(),
    openCommunity: () => $("open-community").click(),
    aloneChanged: (alone) => document.body.classList.toggle("board-alone", alone),
    sharedChanged(on) {
      for (const node of document.querySelectorAll("[data-when-shared]")) node.hidden = !on;
    },
  });
  board.show(shownView === "status");
  hauls = bindCommunity({
    hidden: pairedView || replayView,
    locate: placeOnMap,
    showPlace: showOnMap,
    onMap: showPartyMembers,
    haulsChanged: () => renderMissions(),
    offers: { root: $("haul-offers"), title: $("missions-title") },
    storage: browserStorage(),
    drafts: tabStorage(),
    suggest: {
      places: async () => cargoLocations.map(({ name, system }) => ({ name, about: system })),
      ships: async () => (await askApp("/api/hulls")).hulls.map(({ name }) => ({ name })),
    },
    plan: {
      read: haulPlan,
      write: changeHaulPlan,
      follow(change) {
        const before = haulPlan();
        const { plan: next, claims } = change(before);
        if (next !== before) takeHaulPlan(next);
        for (const claim of claims) markedElsewhere.add(claim);
        const paid = takePay(payMarked(haulPlan(), state.earnings, markedElsewhere, Date.now()));
        const due = payDelivered(haulPlan(), state.earnings);
        if (due.hauls.length) {
          takePay(due);
          takeHaulPlan(tidyHauls(haulPlan()));
        }
        if (next === before && !paid && !due.hauls.length) return;
        renderMissions();
        replan();
        // The app has to see this as it is, before the player changes the same stop.
        planSync?.pushNow();
      },
      newId: missionId,
      mission: (id) => state.missions.find((mission) => mission.id === id),
      postKey(id, fresh = false) {
        const mission = state.missions.find((mission) => mission.id === id);
        if (fresh || !postKey(mission)) {
          mission.postKey = missionId();
          persist();
        }
        return postKey(mission);
      },
      definition: definitionOf,
      placeName: name,
      misfit: (part) => ships.has(state.ship) ? fitProblem(ships.get(state.ship), part) : null,
      route: routeNow,
      goesAlong,
      saved: () => planSync?.saved() ?? null,
      announce: toast,
      tell: communityNews.add,
    },
  });
  document.addEventListener("close", () => setTimeout(communityNews.next), true);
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
      if (!selected || canFly(mission)) mission.included = selected;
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
    const reward = parseAmount($("mission-reward").value);
    if (reward === null && $("mission-reward").value.trim()) {
      $("mission-feedback").textContent = "Enter the reward as an amount such as 125,000 or 125k.";
      return;
    }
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
      Object.assign(editingMission, { title, pickups, deliveries, followObjective: false, reward: reward ?? undefined });
      if (editingMission.log) {
        editingMission.log.reviewed = true;
        editingMission.log.needsReview = false;
      }
    } else {
      state.missions.push({ id: missionId(), title, pickups, deliveries, reward: reward ?? undefined });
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

// Not with the other buttons, which are missing when the planner can't start.
let started = true;
$("route-report").addEventListener("click", () => reportProblem(started ?
  { kind: "route", what: "The route couldn't be worked out: " + planProblem } : { kind: "other", what: "The planner couldn't start." }));

window.addEventListener("hashchange", showView);
wideLayout.addEventListener("change", showView);

try {
  const responses = await Promise.all([fetch("/api/map"), fetch("/api/cargo-ships")]);
  if (responses.some(({ ok }) => !ok)) throw new Error("The map or the ships didn't load (" + responses.map(({ status }) => status).join(", ") + ").");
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
  restore(stored ?? (replayView ? { start: state.start, ...savedPlan(), missions: [], placements: {}, followGame: false } : null));
  showView();
  $("start").value = state.start;
  $("end-location").value = state.end;
  $("cargo-ship").value = state.ship;
  $("auto-ship").checked = state.autoShip;
  bind();
  renderMissions();
  renderLocationFollow();
  renderTelemetryControls();
  if (replayView && !stored) await loadRecentMissions();
  else {
    replan();
    if (replayView) describeReplayQueue();
    else {
      // Learn what other devices did before reacting to the game.
      await startPlanSync();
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
  rememberError(error);
  started = false;
  $("route-report").hidden = false;
}

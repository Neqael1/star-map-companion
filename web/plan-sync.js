/**
 * Keep one flight plan on every open device. The server holds the plan and refuses a change that is
 * based on an older revision, so the device that is behind merges first and then sends the result.
 */

import { coveredContracts, isDoneInGame, partKey, partOf, tidyHauls } from "./hauls.js";

const MAX_EARNINGS = 500;
const STOP_LISTS = ["pickups", "deliveries"];

const isRecord = (value) => Boolean(value) && typeof value === "object" && !Array.isArray(value);
const own = (record, key) => isRecord(record) && Object.hasOwn(record, key) ? record[key] : undefined;
const copy = (value) => value === undefined ? undefined : JSON.parse(JSON.stringify(value));
const smallest = (ids) => ids.length ? ids.reduce((least, id) => id < least ? id : least) : undefined;

/** Older phones lack Map.groupBy. */
function groupBy(items, keyOf) {
  const groups = new Map();
  for (const item of items) {
    const key = keyOf(item);
    if (groups.has(key)) groups.get(key).push(item);
    else groups.set(key, [item]);
  }
  return groups;
}

/** Whether two values mean the same JSON. The server returns the keys of a plan in another order. */
function same(a, b) {
  if (a === b) return true;
  if (Array.isArray(a)) return Array.isArray(b) && a.length === b.length && a.every((item, index) => same(item, b[index]));
  if (!isRecord(a) || !isRecord(b)) return false;
  const keys = (record) => Object.keys(record).filter((key) => record[key] !== undefined);
  const known = keys(a);
  return known.length === keys(b).length && known.every((key) => same(a[key], own(b, key)));
}

/** The side that changed wins, and `theirs` when both did. A missing value counts as removed. */
function choose(base, mine, theirs) {
  if (same(mine, base)) return theirs;
  return same(theirs, base) ? mine : theirs;
}

/** Look inside a value only when both sides changed it in different ways. */
function chooseOr(merge) {
  return (base, mine, theirs) => {
    if (same(mine, base) || same(theirs, base) || same(mine, theirs)) return choose(base, mine, theirs);
    return merge(base, mine, theirs);
  };
}

function mergeRecord(base, mine, theirs, merge = choose) {
  const merged = {};
  for (const key of new Set([...Object.keys(theirs ?? {}), ...Object.keys(mine ?? {})])) {
    const value = merge(own(base, key), own(mine, key), own(theirs, key), key);
    if (value !== undefined) merged[key] = value;
  }
  return merged;
}

/** Placements and pins, which hold a value for each lot of each ship. */
const mergeLots = chooseOr((base, mine, theirs) => mergeRecord(base, mine, theirs, chooseOr((...ship) => {
  const lots = mergeRecord(...ship);
  return Object.keys(lots).length || (ship[1] && ship[2]) ? lots : undefined;
})));

/** A list of plain values, such as the IDs of removed hauls. */
const mergeSet = chooseOr((base, mine, theirs) => {
  const [before, here, there] = [base, mine, theirs].map((list) => new Set(list));
  return [
    ...[...there].filter((value) => here.has(value) || !before.has(value)),
    ...[...here].filter((value) => !there.has(value) && !before.has(value)),
  ];
});

/** Put the keys of both sides in one order, following the side that moved something. */
function mergeOrder(base, mine, theirs) {
  const moved = (side) => {
    const shared = side.filter((key) => base.includes(key));
    return !same(shared, base.filter((key) => side.includes(key)));
  };
  const [first, second] = moved(mine) && !moved(theirs) ? [mine, theirs] : [theirs, mine];
  const order = [...first];
  for (let index = second.length - 1; index >= 0; index--) {
    if (order.includes(second[index])) continue;
    const next = order.indexOf(second[index + 1]);
    order.splice(next < 0 ? order.length : next, 0, second[index]);
  }
  return order;
}

/** What is left of an item that only one side still has: it was added, or the other side removed it. */
function survivor(base, side) {
  return base === undefined || !same(base, side) ? side : undefined;
}

function mergeStop(base, mine, theirs) {
  const stop = mergeRecord(base, mine, theirs);
  for (const key of ["completed", "loggedComplete"]) {
    // Without a base both sides added the stop, and one of them has already finished it.
    const value = base ? choose(...[base, mine, theirs].map((side) => Boolean(side[key]))) :
      Boolean(mine[key] || theirs[key]);
    if (Boolean(stop[key]) !== value) stop[key] = value;
  }
  // Cargo the player entered and the mark that says so stay together, and win over cargo read from the game.
  const cargo = [base, mine, theirs].map((side) => side && [side.cargo, Boolean(side.cargoEdited)]);
  let [items, edited] = choose(...cargo);
  if (!edited && mine.cargoEdited && !same(cargo[1], cargo[0])) [items, edited] = cargo[1];
  if (items === undefined) delete stop.cargo;
  else stop.cargo = items;
  if (edited) stop.cargoEdited = true;
  else if (stop.cargoEdited) delete stop.cargoEdited;
  return stop;
}

function stopsByLocation(stops) {
  const found = new Map();
  for (const stop of Array.isArray(stops) ? stops : []) {
    let key = String(stop.location);
    while (found.has(key)) key += "+";
    found.set(key, stop);
  }
  return found;
}

const mergeStops = chooseOr((...lists) => {
  const [base, mine, theirs] = lists.map(stopsByLocation);
  return mergeOrder(...[base, mine, theirs].map((side) => [...side.keys()])).flatMap((key) => {
    const [before, here, there] = [base, mine, theirs].map((side) => side.get(key));
    const stop = here && there ? mergeStop(before, here, there) : survivor(before, here ?? there);
    return stop ? [stop] : [];
  });
});

function mergeLog(base, mine, theirs) {
  if (!isRecord(mine) || !isRecord(theirs)) return choose(base, mine, theirs);
  const log = mergeRecord(base, mine, theirs);
  if (!base && (mine.reviewed || theirs.reviewed)) Object.assign(log, { reviewed: true, needsReview: false });
  return log;
}

/** Merge two copies of a mission. Without a base they were added separately, so everything is kept. */
function mergeMission(base, mine, theirs) {
  const merged = mergeRecord(base, mine, theirs, (before, here, there, key) => {
    if (STOP_LISTS.includes(key)) return mergeStops(before, here, there);
    if (key === "log") return mergeLog(before, here, there);
    // Imported missions start off the route, so only a player can have put one on it.
    if (key === "included" && !base && (here === false) !== (there === false)) return true;
    return choose(before, here, there);
  });
  return marksOfClaim(merged, mine, theirs);
}

/**
 * What is done on a part that the player flies along on, or did, belongs to the claim it is linked to. So if another
 * copy has another claim, or is only kept, its marks aren't taken over. What the game said is.
 */
function isOtherClaim(...missions) {
  const links = missions.map(partOf);
  return links.every(Boolean) && links.some(({ crew }) => crew) && links[0].claim !== links[1].claim;
}

function marksOfClaim(merged, mine, theirs) {
  if (!merged.haul || !isOtherClaim(mine, theirs)) return merged;
  const { kept, ...mission } = merged;
  const source = same(merged.haul, mine.haul) ? mine : theirs;
  for (const key of STOP_LISTS) {
    mission[key] = (merged[key] ?? []).map((stop) => {
      const own = source[key]?.find(({ location }) => location === stop.location);
      const completed = Boolean((own ?? stop).completed || stop.completed && [mine, theirs].some((mission) => isDoneInGame(mission, stop)));
      return completed === Boolean(stop.completed) ? stop : { ...stop, completed };
    });
  }
  return mission;
}

/** Group items that belong together, as sets of the items' positions. */
function createGroups(count) {
  const parent = Array.from({ length: count }, (_, index) => index);
  const find = (index) => parent[index] === index ? index : (parent[index] = find(parent[index]));
  return {
    find,
    join(a, b) {
      parent[find(b)] = find(a);
    },
    all() {
      return [...groupBy(parent.keys(), find).values()];
    },
  };
}

/** Join every item that has the same key as an earlier one. */
function joinByKey(groups, items, keyOf) {
  const first = new Map();
  items.forEach((item, index) => {
    const key = keyOf(item);
    if (key == null) return;
    if (first.has(key)) groups.join(first.get(key), index);
    else first.set(key, index);
  });
}

/**
 * Two devices can follow the same tracked contract, but the game also offers identical contracts.
 * Those have different log IDs and stay separate.
 */
function joinTracked(groups, items) {
  const logOf = (members) => members.map((index) => items[index].mission.log?.id).find(Boolean);
  const keys = groupBy(items.keys(), (index) => items[index].mission.telemetry?.key);
  for (const [key, indexes] of keys) {
    if (key == null) continue;
    const roots = new Set(indexes.map(groups.find));
    const candidates = groups.all().filter((members) => roots.has(groups.find(members[0])))
      .map((members) => ({ members, id: smallest(members.map((index) => items[index].mission.id)) }))
      .sort((a, b) => a.id < b.id ? -1 : 1);
    const [first, ...others] = candidates;
    let log = logOf(first.members);
    for (const { members } of others) {
      const otherLog = logOf(members);
      if (log && otherLog && log !== otherLog) continue;
      groups.join(first.members[0], members[0]);
      log ??= otherLog;
    }
  }
}

/** Choose one ID for each group like any other field, but settle a tie the same way on every device. */
function settleIds(groups, items, ids) {
  for (const members of groups.all()) {
    const [base, mine, theirs] = [0, 1, 2].map((side) =>
      smallest(members.filter((index) => items[index].side === side).map((index) => items[index].mission.id)));
    let id;
    if (mine === undefined || theirs === undefined) id = mine ?? theirs ?? base;
    else if (base !== undefined && (mine === base || theirs === base)) id = mine === base ? theirs : mine;
    else id = smallest([mine, theirs]);
    for (const index of members) ids.set(items[index].mission.id, id);
  }
}

/** The missions that hauls of a community were made from. */
const originals = (hauls) => Object.values(hauls).map(({ original }) => original).filter(Boolean);

/** Find which missions of the three plans are the same one, and the ID that each of them gets. */
function missionIds(sides) {
  const wholes = sides.flatMap(({ missions, splits, hauls }, side) => [
    ...missions.filter(({ part }) => !part), ...Object.values(splits), ...originals(hauls),
  ].map((mission) => ({ mission, side })));
  const groups = createGroups(wholes.length);
  joinByKey(groups, wholes, ({ mission }) => mission.id);
  joinByKey(groups, wholes, ({ mission }) => mission.log?.id);
  // Two devices can put the same part of a community's haul into the plan.
  joinByKey(groups, wholes, ({ mission }) => partKey(mission));
  joinTracked(groups, wholes);
  const ids = new Map();
  settleIds(groups, wholes, ids);

  // A part shares the log ID of its whole mission, so its number tells it from the others.
  const parts = sides.flatMap(({ missions }, side) =>
    missions.filter(({ part }) => part).map((mission) => ({ mission, side })));
  const partGroups = createGroups(parts.length);
  joinByKey(partGroups, parts, ({ mission }) => mission.id);
  joinByKey(partGroups, parts, ({ mission: { part } }) =>
    JSON.stringify([ids.get(part.of) ?? part.of, part.number, part.count]));
  settleIds(partGroups, parts, ids);
  return ids;
}

/** Rename the lots of missions that got another ID. A lot ID starts with its mission's ID. */
function renameLots(ships, ids) {
  if (!isRecord(ships)) return ships;
  return Object.fromEntries(Object.entries(ships).map(([ship, lots]) => {
    if (!isRecord(lots)) return [ship, lots];
    const renamed = {};
    for (const [lot, value] of Object.entries(lots)) {
      const end = lot.indexOf(":");
      const mission = end < 0 ? lot : lot.slice(0, end);
      const id = ids.get(mission) ?? mission;
      const name = id + lot.slice(mission.length);
      if (id === mission || !Object.hasOwn(lots, name)) renamed[name] = value;
    }
    return [ship, renamed];
  }));
}

/** Give one side the settled IDs, folding missions that turned out to be the same. */
function settle(plan, side, ids) {
  const fold = (missions) => [...groupBy(missions, ({ id }) => ids.get(id)).entries()].map(([id, copies]) => ({
    ...copies.sort((a, b) => a.id < b.id ? -1 : 1).reduce((kept, mission) => mergeMission(undefined, mission, kept)), id,
  }));
  const settled = { ...plan };
  settled.missions = fold(side.missions).map((mission) => mission.part ?
    { ...mission, part: { ...mission.part, of: ids.get(mission.part.of) ?? mission.part.of } } : mission);
  settled.splits = Object.fromEntries(fold(Object.values(side.splits)).map((mission) => [mission.id, mission]));
  settled.hauls = Object.fromEntries(Object.entries(side.hauls).map(([id, record]) => [id, record.original ?
    { ...record, original: { ...record.original, id: ids.get(record.original.id) ?? record.original.id } } : record]));
  tidySplits(settled);
  for (const key of ["placements", "pins"]) if (plan[key]) settled[key] = renameLots(plan[key], ids);
  if (Array.isArray(plan.earnings)) {
    const entries = new Map();
    for (const entry of plan.earnings.filter(isRecord)) {
      const id = ids.get(entry.id) ?? entry.id;
      entries.set(id, entries.has(id) ? mergeEarning(undefined, entry, entries.get(id)) : { ...entry, id });
    }
    settled.earnings = [...entries.values()];
  }
  return settled;
}

/**
 * Keep a mission either whole or split. The game can offer one again that is already split, which adds
 * nothing but the stops finished on it, and an original means nothing once all of its parts are gone.
 */
function tidySplits(plan) {
  for (const [id, original] of Object.entries(plan.splits)) {
    const isPart = ({ part }) => part?.of === id;
    if (!plan.missions.some(isPart)) {
      delete plan.splits[id];
      continue;
    }
    const whole = plan.missions.find((mission) => mission.id === id && !mission.part);
    if (!whole) continue;
    plan.missions = plan.missions.filter((mission) => mission !== whole)
      .map((mission) => isPart(mission) ? carryFinished([mission], [whole], [original])[0] : mission);
  }
}

function mergeEarning(base, mine, theirs) {
  const earning = mergeRecord(base, mine, theirs);
  const pay = [base, mine, theirs].map((side) => side && [side.amount ?? null, side.source ?? null]);
  let chosen = choose(...pay);
  const conflict = !same(pay[1], pay[0]) && !same(pay[2], pay[0]);
  // A known amount is better than none, and the player's own is better than the game's.
  if (conflict && pay[1][0] !== null && (pay[2][0] === null || (pay[1][1] === "entered" && pay[2][1] !== "entered"))) {
    chosen = pay[1];
  }
  if ("amount" in earning || chosen[0] !== null) earning.amount = chosen[0];
  if ("source" in earning || chosen[1] !== null) earning.source = chosen[1];
  return earning;
}

function mergeEarnings(...lists) {
  const [base, mine, theirs] = lists.map((list) => new Map((list ?? []).map((entry) => [entry.id, entry])));
  return mergeOrder(...[base, mine, theirs].map((side) => [...side.keys()])).flatMap((id) => {
    const [before, here, there] = [base, mine, theirs].map((side) => side.get(id));
    const entry = here && there ? mergeEarning(before, here, there) : survivor(before, here ?? there);
    return entry ? [entry] : [];
  }).sort((a, b) => (Number(b.at) || 0) - (Number(a.at) || 0)).slice(0, MAX_EARNINGS);
}

/** What the player can change. The game's own notes on a mission change by themselves. */
function playerPart({ telemetry, log, ...mission }) {
  return mission;
}

/** The places where every one of these missions has finished its stop. */
function finishedStops(missions) {
  return Object.fromEntries(STOP_LISTS.map((key) => {
    const stops = missions.flatMap((mission) => mission[key] ?? []);
    const open = new Set(stops.filter(({ completed }) => !completed).map(({ location }) => location));
    return [key, new Set(stops.map(({ location }) => location).filter((location) => !open.has(location)))];
  }));
}

/** A mission with only what the game said is done. */
const onlyInGame = (mission) => ({
  ...mission,
  ...Object.fromEntries(STOP_LISTS.filter((key) => mission[key]).map((key) => [key, mission[key].map((stop) =>
    ({ ...stop, completed: Boolean(stop.completed && isDoneInGame(mission, stop)) }))])),
});

/** Finish the stops of these missions that another version of the same cargo finished since the base. */
function carryFinished(missions, other, base) {
  const before = finishedStops(base);
  return missions.map((mission) => {
    const finished = finishedStops(other.map((copy) => isOtherClaim(mission, copy) ? onlyInGame(copy) : copy));
    // A stop that was finished here and no longer is has been undone on purpose.
    const undone = finishedStops(base.filter(({ id }) => id === mission.id));
    const carries = (key, { location }) =>
      finished[key].has(location) && !before[key].has(location) && !undone[key].has(location);
    return {
      ...mission,
      ...Object.fromEntries(STOP_LISTS.filter((key) => mission[key]).map((key) => [key, mission[key].map((stop) =>
        carries(key, stop) ? { ...stop, completed: true } : stop)])),
    };
  });
}

/**
 * A mission is either whole or split into parts. When the sides disagree about that, keep one version
 * of it instead of planning the same cargo twice. Returns what to keep by ID, and null for what to drop.
 */
function settleSplit(id, [base, mine, theirs], isDismissed) {
  const [before, here, there] = [base, mine, theirs].map(({ missions, splits }) => ({
    original: splits[id],
    whole: missions.find((mission) => mission.id === id && !mission.part),
    parts: missions.filter(({ part }) => part?.of === id),
  }));
  const version = (side) => side.original ? side.parts : side.whole ? [side.whole] : [];
  const kept = new Map([before, here, there].flatMap((side) =>
    [...side.parts, ...(side.whole ? [side.whole] : [])]).map((mission) => [mission.id, null]));
  const keep = (missions, original) => {
    for (const mission of missions) kept.set(mission.id, mission);
    return { missions: kept, original };
  };
  const unchanged = (side) => side.parts.every((part) =>
    before.parts.some((earlier) => earlier.id === part.id && same(playerPart(earlier), playerPart(part))));

  if (here.original && there.original) {
    const counts = new Set([...here.parts, ...there.parts].map(({ part }) => part.count));
    if (counts.size < 2) return null;
    const [chosen, other] = before.original && unchanged(there) ? [here, there] : [there, here];
    return keep(carryFinished(chosen.parts, version(other), version(before)),
      mergeMission(before.original ?? before.whole, here.original, there.original));
  }
  const [split, other] = here.original ? [here, there] : [there, here];
  if (!split.original || other.parts.length) return null;
  if (!other.whole) {
    const removed = (before.original && unchanged(split)) || [split.original, ...split.parts].some(isDismissed);
    return removed ? keep([], undefined) : keep(split.parts, split.original);
  }
  if (before.original && unchanged(split)) return keep([other.whole], undefined);
  return keep(carryFinished(split.parts, [other.whole], version(before)),
    mergeMission(before.original ?? before.whole, here.original ?? here.whole, there.original ?? there.whole));
}

function mergeMissions(sides, isDismissed) {
  const splitIds = new Set(sides.flatMap(({ splits }) => Object.keys(splits)));
  const decided = new Map();
  const splits = {};
  for (const id of splitIds) {
    const result = settleSplit(id, sides, isDismissed);
    for (const [mission, value] of result?.missions ?? []) decided.set(mission, value);
    const [before, here, there] = sides.map((side) => side.splits[id]);
    const whole = sides[0].missions.find((mission) => mission.id === id && !mission.part);
    const original = result ? result.original :
      here && there ? mergeMission(before ?? whole, here, there) : choose(before, here, there);
    if (original) splits[id] = original;
  }
  const [base, mine, theirs] = sides.map(({ missions }) => new Map(missions.map((mission) => [mission.id, mission])));
  const missions = mergeOrder(...[base, mine, theirs].map((side) => [...side.keys()])).flatMap((id) => {
    if (decided.has(id)) return decided.get(id) ?? [];
    const [before, here, there] = [base, mine, theirs].map((side) => side.get(id));
    if (here && there) return mergeMission(before, here, there);
    const only = here ?? there;
    const removed = isDismissed(only) || (before && same(playerPart(before), playerPart(only)));
    return removed ? [] : only;
  });
  const merged = { missions, splits };
  tidySplits(merged);
  return merged;
}

const mergeHauls = (...sides) => mergeRecord(...sides, chooseOr((base, mine, theirs) => {
  // The side that still has a haul has news of it.
  if (!mine || !theirs) return mine ?? theirs;
  return mergeRecord(base, mine, theirs, (before, here, there, key) => key === "original" && here && there ?
    mergeMission(before, here, there) : choose(before, here, there));
}));

/** Keep the record of every haul that one of these plans still has a part of, also if one side was done with it. */
function withRecords(records, [base, mine, theirs], plans) {
  const kept = { ...records };
  for (const mission of plans.flatMap(({ missions, splits }) => [...missions, ...Object.values(splits)])) {
    const id = partOf(mission)?.id;
    const record = id && !kept[id] && (theirs.hauls[id] ?? mine.hauls[id] ?? base.hauls[id]);
    if (record) kept[id] = record;
  }
  return kept;
}

function planSide(plan) {
  const missions = (Array.isArray(plan.missions) ? plan.missions : []).filter(isRecord)
    .map((mission, index) => ({ ...mission, id: String(mission.id ?? "mission-" + index) }));
  const splits = Object.fromEntries(Object.entries(isRecord(plan.splits) ? plan.splits : {})
    .filter(([, mission]) => isRecord(mission)).map(([id, mission]) => [id, { ...mission, id }]));
  const hauls = Object.fromEntries(Object.entries(isRecord(plan.hauls) ? plan.hauls : {}).filter(([, haul]) => isRecord(haul))
    .map(([id, haul]) => [id, isRecord(haul.original) ? { ...haul, original: { ...haul.original, id: String(haul.original.id) } } : haul]));
  return { missions, splits, hauls };
}

/**
 * Merge the changes that two devices made to the same `base` plan, and return a new plan.
 *
 * Game contracts that both devices imported become one mission. `theirs` is the server's plan and wins
 * where both sides changed the same field. A field missing from a side is taken as not changed there,
 * so that a page left open from an older version doesn't erase what it doesn't know.
 */
export function mergePlans(base, mine, theirs) {
  const started = base ?? {};
  const plans = [started, mine ?? started, theirs ?? started].map((plan) => ({ ...copy(started), ...copy(plan) }));
  const raw = plans.map(planSide);
  const ids = missionIds(raw);
  const sides = plans.map((plan, index) => settle(plan, raw[index], ids));
  const dismissed = new Set(mergeSet(...sides.map((side) => side.dismissedHauls ?? [])));
  const contract = choose(...sides.map((side) => side.dismissedContract ?? null));
  const records = mergeHauls(...sides.map((side) => side.hauls));
  // What was done on a whole contract that is only in parts now is taken over by them, so it isn't dropped yet.
  const covered = coveredContracts({ missions: sides.slice(1).flatMap((side) => side.missions), hauls: withRecords(records, sides, sides) });
  const isDismissed = ({ log, telemetry }) => dismissed.has(log?.id) && !covered.has(log.id) || (contract !== null && telemetry?.key === contract);
  const flown = mergeMissions(sides, isDismissed);
  const { missions, splits, hauls, dismissed: removed } = tidyHauls({ ...flown, hauls: withRecords(records, sides, [flown]), dismissed: [...dismissed] });
  const merged = mergeRecord(...sides, (before, here, there, key) => {
    switch (key) {
      case "missions": return missions;
      case "splits": return plans.some((plan) => plan.splits) ? splits : undefined;
      case "hauls": return plans.some((plan) => plan.hauls) ? hauls : undefined;
      case "placements": case "pins": return mergeLots(before, here, there);
      case "dismissedHauls": return removed;
      case "earnings": return mergeEarnings(before, here, there);
      default: return choose(before, here, there);
    }
  });
  return copy(merged);
}

const ENDPOINT = "/api/shared-plan";
const STORAGE_KEY = "star-map-companion-sync";
const PUSH_DELAY_MS = 250;
const PUSH_LIMIT_MS = 1000;
// Devices that keep undoing each other must not flood the server.
const BUSY_PUSHES = 20;
const BUSY_WINDOW_MS = 10_000;
const BUSY_DELAY_MS = 3000;
// The server answers a waiting request after 20 seconds, even without news.
const WAIT_TIMEOUT_MS = 30_000;
const REQUEST_TIMEOUT_MS = 10_000;
const MAX_RETRY_MS = 15_000;
// Browsers refuse larger requests that may outlive the page.
const KEEPALIVE_BYTES = 60_000;

/** What this browser keeps, or null if it doesn't let the page keep anything. */
export function browserStorage() {
  try {
    return globalThis.localStorage;
  } catch {
    return null;
  }
}

/**
 * Browsers have six connections to one address for all windows together, so only one window at a time waits for an answer.
 * `ask(mine)` is told whether it is this one. Otherwise it asks for an answer at once, and again after a moment.
 */
export function takeTurn(name, ask, locks = globalThis.navigator?.locks) {
  return locks ? locks.request(name, { ifAvailable: true }, (lock) => ask(Boolean(lock))) : ask(true);
}

/**
 * Keep this page's plan and the server's plan the same.
 *
 * `read()` returns the plan on the page and `apply(plan)` replaces it. Call `start()` once the page shows
 * its saved plan, `push()` after every local change, `pushNow()` if the server has to see one, and `hide()` and `show()`
 * as the page is hidden and shown. `saved()` tells which revision the page shows, or null while it differs from it.
 */
export function createPlanSync({
  paired = false, read, apply, onStatus = () => {}, storage = browserStorage(), storageKey = STORAGE_KEY,
  fetch = (...request) => globalThis.fetch(...request), timers = globalThis, locks,
}) {
  const client = Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2);
  // The last plan that this page and the server agreed on. Local changes are the difference from it.
  let base;
  let revision = null;
  let serverIsEmpty = false;
  // Whether this browser has a plan of its own that was never shared.
  let unshared = false;
  let started = false;
  let stopped = false;
  let hidden = false;
  let applying = false;
  let running = false;
  let due = false;
  // A plan that the server has to see before what was changed since.
  let first = null;
  // The plan that was sent last, until it is known whether the server has it.
  let unsure = null;
  let failures = 0;
  let recentPushes = 0;
  let pushTimer = null;
  let limitTimer = null;
  let interruptWait = null;
  let endPause = null;
  let lastStatus = null;
  let phase = "connecting";
  let message = "Loading the shared plan…";
  let answered;
  const firstAnswer = new Promise((resolve) => { answered = resolve; });

  /** The page's plan. Fields that the page doesn't know keep the server's value. */
  const pagePlan = () => ({ ...base, ...copy(read()) });
  // Merging a plan with itself folds missions that turned out to be the same contract.
  const tidy = (plan) => mergePlans(plan, plan, plan);
  const currentPlan = () => tidy(pagePlan());
  const isChanged = () => !same(currentPlan(), base);

  function report(nextPhase = phase, nextMessage = message, unsent = isChanged()) {
    phase = nextPhase;
    message = nextMessage;
    const status = { phase, message, unsent };
    if (same(status, lastStatus)) return;
    lastStatus = status;
    onStatus(status);
  }

  function reportLive() {
    if (serverIsEmpty && paired) report("waiting", "Open Star Map Companion on your computer to start a plan.");
    else report("live", paired ? "Your computer and this device show the same plan." : "Every open device shows this plan.");
  }

  function loadSaved() {
    try {
      const saved = JSON.parse(storage.getItem(storageKey));
      if (isRecord(saved)) return { plan: saved.plan ?? null, pending: isRecord(saved.pending) ? saved.pending : {} };
    } catch {
      // Without storage, changes made offline last as long as the page.
    }
    return { plan: null, pending: {} };
  }

  /**
   * Remember changes that the server doesn't have yet, together with what they are based on. Every tab
   * has its own entry, so that one tab can't drop what another still has to send.
   */
  function remember({ mine = currentPlan(), agreed = false, adopted = [] } = {}) {
    const saved = loadSaved();
    if (agreed) saved.plan = base;
    for (const other of adopted) delete saved.pending[other];
    if (same(mine, base)) delete saved.pending[client];
    else saved.pending[client] = { base, mine };
    try {
      storage.setItem(storageKey, JSON.stringify(saved));
    } catch {
      // The change still reaches the other devices while this page is open.
    }
  }

  function install(plan) {
    applying = true;
    try {
      apply(copy(plan));
    } finally {
      applying = false;
    }
  }

  function clearPushTimers() {
    timers.clearTimeout(pushTimer);
    timers.clearTimeout(limitTimer);
    pushTimer = limitTimer = null;
  }

  function schedulePush() {
    timers.clearTimeout(pushTimer);
    const delay = recentPushes > BUSY_PUSHES ? BUSY_DELAY_MS : PUSH_DELAY_MS;
    pushTimer = timers.setTimeout(flush, delay);
    limitTimer ??= timers.setTimeout(flush, Math.max(delay, PUSH_LIMIT_MS));
  }

  /** Send what changed now, instead of waiting for more changes. */
  function flush() {
    clearPushTimers();
    const plan = currentPlan();
    if (!same(plan, pagePlan())) install(plan);
    if (isChanged()) {
      due = true;
      endPause?.();
      interruptWait?.();
      void run();
    }
    report();
  }

  function failure(nextPhase, nextMessage) {
    return Object.assign(new Error(nextMessage), { phase: nextPhase });
  }

  /** Send one request. Resolves to null when `interruptWait` ends it early. */
  async function request(path, timeout, options = {}) {
    const controller = new AbortController();
    let timer;
    const ended = new Promise((resolve, reject) => {
      timer = timers.setTimeout(() => reject(new Error("No answer.")), timeout);
      if (!options.method) interruptWait = () => resolve(null);
    });
    const answer = async () => {
      const response = await fetch(path, { cache: "no-store", ...options, signal: controller.signal });
      return { status: response.status, body: await response.json().catch(() => null) };
    };
    try {
      const result = answer();
      result.catch(() => {}); // It fails once more when it is aborted below.
      return await Promise.race([result, ended]);
    } finally {
      timers.clearTimeout(timer);
      interruptWait = null;
      controller.abort();
    }
  }

  function checkAnswer({ status, body }) {
    if (status === 200 || status === 409) {
      if (Number.isSafeInteger(body?.revision)) return;
      throw new Error("The answer was cut off.");
    }
    if (paired && (status === 401 || status === 403)) {
      throw failure("ended", "Phone sharing ended. Open a new code from your computer. Your changes stay on this device until then.");
    }
    if (status === 413) throw failure("rejected", "This plan is too large to share. Remove missions you have finished.");
    throw failure("rejected", body?.error || "Star Map Companion could not share the plan.");
  }

  /** Bring the server's plan to the page, keeping what changed here in the meantime. */
  function receive({ revision: next, plan }) {
    // It did arrive, though its answer didn't. What was changed since is a change to that.
    if (unsure && plan && same(tidy(plan), unsure)) base = unsure;
    unsure = null;
    if (plan) {
      const shown = pagePlan();
      if (first) first = mergePlans(base, first, plan);
      if (first && same(first, tidy(plan))) first = null;
      // Another browser may have started the shared plan before the player added anything to it.
      // Then the missions kept here are the ones to go on with, rather than being emptied too.
      if (unshared && !plan.missions?.length) base = copy(plan);
      unshared = false;
      const merged = mergePlans(base, tidy(shown), plan);
      // Only a plan that the page really shows is agreed on. Otherwise the old one would undo it.
      if (!same(merged, shown)) install(merged);
      base = copy(plan);
      remember({ agreed: true });
    } else if (!paired) {
      // Only the computer starts a plan. A phone waits and keeps its changes for that plan.
      due = true;
    }
    revision = next;
    serverIsEmpty = !plan;
  }

  async function send() {
    clearPushTimers();
    due = false;
    const sent = first ?? currentPlan();
    if (!first && !same(sent, pagePlan())) install(sent);
    unsure = sent;
    const body = JSON.stringify({ base: revision, plan: sent });
    recentPushes++;
    timers.setTimeout(() => recentPushes--, BUSY_WINDOW_MS);
    try {
      const answer = await request(ENDPOINT, REQUEST_TIMEOUT_MS, {
        method: "PUT", headers: { "Content-Type": "application/json" }, body,
        keepalive: new TextEncoder().encode(body).length < KEEPALIVE_BYTES,
      });
      checkAnswer(answer);
      if (answer.status === 409) {
        receive(answer.body);
        due ||= Boolean(first) || isChanged();
        return;
      }
      // Anything the player changed since then differs from what was sent, so it goes out next.
      base = sent;
      first = unsure = null;
      unshared = false;
      revision = answer.body.revision;
      serverIsEmpty = false;
      remember({ agreed: true });
      if (isChanged() && !pushTimer) schedulePush();
    } catch (error) {
      // The server may have stored it. Then the next try is refused and merges to the same plan.
      due = true;
      throw error;
    }
  }

  async function listen() {
    let quick = true;
    const timer = timers.setTimeout(() => { quick = false; }, 1000);
    const known = revision;
    // After a failure, ask for an answer at once, to know that the connection is back.
    const wait = known !== null && !failures;
    const ask = () => request(ENDPOINT, REQUEST_TIMEOUT_MS);
    // Meanwhile there may be something to send, or nobody to wait for it.
    const answer = await (wait ? takeTurn(STORAGE_KEY, (mine) => hidden || canSend() ? null :
      mine ? request(ENDPOINT + "?after=" + known, WAIT_TIMEOUT_MS) : ask(), locks) : ask()).finally(() => timers.clearTimeout(timer));
    if (!answer) return;
    checkAnswer(answer);
    if (answer.body.revision !== known) {
      receive(answer.body);
      if (isChanged() && !pushTimer && !due) schedulePush();
    } else {
      unsure = null;
      // The companion answers at once while it is closing, and while another window waits.
      if (wait && quick) await pause(1000);
    }
  }

  function pause(delay) {
    return new Promise((resolve) => {
      const timer = timers.setTimeout(() => endPause(), delay);
      endPause = () => {
        timers.clearTimeout(timer);
        endPause = null;
        resolve();
      };
    });
  }

  const canSend = () => revision !== null && due && (serverIsEmpty ? !paired : Boolean(first) || isChanged());

  /** Do one thing at a time: send what is due, or else wait for news while the page is visible. */
  async function run() {
    if (running) return;
    running = true;
    while (!stopped) {
      if (hidden && !canSend() && (revision !== null || (failures && !isChanged()))) break;
      try {
        if (canSend()) await send();
        else await listen();
        failures = 0;
        if (!stopped) reportLive();
        answered();
      } catch (error) {
        if (stopped) break;
        failures++;
        if (error.phase) report(error.phase, error.message);
        // Once sharing ended, the computer can't be reached either. The first message says what to do.
        else if (phase !== "ended") report("offline", (paired ? "Could not reach your computer." :
          "Could not reach Star Map Companion.") + " Your changes are kept here and sent later.");
        else report();
        answered();
        await pause(Math.min(1000 * 2 ** (failures - 1), MAX_RETRY_MS));
      }
    }
    running = false;
  }

  /**
   * Show the last shared plan with any changes that were never sent, then connect.
   * Resolves after the first answer or failure, and never rejects.
   */
  function start() {
    if (started) return firstAnswer;
    started = true;
    const saved = loadSaved();
    const initial = copy(read());
    let plan = saved.plan;
    base = plan ?? undefined;
    for (const pending of Object.values(saved.pending)) {
      if (!isRecord(pending?.base) || !isRecord(pending.mine)) continue;
      base ??= pending.base;
      plan = plan ? mergePlans(pending.base, pending.mine, plan) : pending.mine;
    }
    base ??= initial;
    unshared = !paired && !plan && Boolean(initial?.missions?.length);
    if (plan && !same(plan, initial)) install(plan);
    remember({ adopted: Object.keys(saved.pending) });
    due = isChanged();
    report();
    void run();
    return firstAnswer;
  }

  /** Call after every local change. It is saved at once and sent a moment later. */
  function push() {
    if (!started || stopped || applying) return;
    const shown = pagePlan();
    const mine = tidy(shown);
    const changed = !same(mine, base);
    remember({ mine });
    if (changed || !same(mine, shown)) schedulePush();
    else clearPushTimers();
    report(phase, message, changed);
  }

  /** Send a local change without waiting for more. The server sees it even if it is taken back before it got there. */
  function pushNow() {
    if (!started || stopped || !isChanged()) return;
    first ??= currentPlan();
    flush();
  }

  /** The revision that the page shows, or null while something was changed that the server may not have. */
  function saved() {
    return !started || first || unsure || isChanged() ? null : revision;
  }

  /** The page is hidden or closing: send what is left and stop holding a connection. */
  function hide() {
    hidden = true;
    if (!started || stopped) return;
    if (pushTimer) flush();
    interruptWait?.();
  }

  /** The page is visible or back online: catch up now. */
  function show() {
    hidden = false;
    if (!started || stopped) return;
    interruptWait?.();
    endPause?.();
    void run();
  }

  function stop() {
    stopped = true;
    clearPushTimers();
    interruptWait?.();
    endPause?.();
    answered();
  }

  return { start, push, pushNow, saved, hide, show, stop };
}

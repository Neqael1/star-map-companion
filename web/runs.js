// Splitting work into runs: what each stop loads, trips for a mission bigger than the ship, and
// which missions are flown in which run. Everything here is pure; inputs are never changed.

import { buildLoadingPlan } from "./loading-plan.js";
import { BOX_SIZES, cargoLots } from "./mission-cargo.js";
import { canRoute } from "./mission-sync.js";

const MAX_TRIPS = 100;
const TITLE_LENGTH = 100;

const stopsOf = (mission) => [...mission.pickups ?? [], ...mission.deliveries ?? []];
const total = (lots) => lots.reduce((sum, { amount }) => sum + amount, 0);

/**
 * The missions as POST /api/plan and /api/runs want them: each stop with the SCU collected or
 * dropped there and each mission with the SCU already aboard. `lots` must come from cargoLots()
 * of this same array; null entries stay null so indices keep lining up.
 */
export function routeLoads(missions, lots) {
  return missions.map((mission, index) => {
    if (!mission) return null;
    const mine = lots.filter((lot) => lot.mission === index);
    const loaded = (role) => {
      const counted = new Set();
      return (mission[role === "pickup" ? "pickups" : "deliveries"] ?? []).map(({ location, completed }) => {
        const first = !completed && !counted.has(location);
        if (first) counted.add(location);
        const here = first ? mine.filter((lot) => lot[role] === location && !(role === "pickup" && lot.aboard)) : [];
        return { location, completed: Boolean(completed), load: total(here) };
      });
    };
    return {
      pickups: loaded("pickup"),
      deliveries: loaded("delivery"),
      aboard: total(mine.filter((lot) => lot.aboard)),
    };
  });
}

/** A share of a lot: whole boxes by size, or an amount of loose SCU. */
const chunkAmount = ({ counts, amount }) => counts ?
  Object.entries(counts).reduce((sum, [size, count]) => sum + Number(size) * count, 0) : amount;

/** The pickup and delivery stops of one trip, written so that cargoLots() reads back the chunks. */
function tripStops(chunks) {
  const pickups = new Map();
  const deliveries = new Map();
  const stopAt = (map, location, completed) => {
    if (!map.has(location)) map.set(location, { location, completed, cargo: [] });
    return map.get(location);
  };
  const addCargo = (stop, commodity, amount) => {
    const entry = stop.cargo.find((item) => item.commodity.toLocaleLowerCase() === commodity.toLocaleLowerCase());
    if (entry) entry.amount += amount;
    else stop.cargo.push({ commodity, amount, unit: "SCU" });
  };
  for (const chunk of chunks) {
    const { lot } = chunk;
    const pickup = stopAt(pickups, lot.pickup, lot.aboard);
    if (chunk.counts) {
      (pickup.boxes ??= []).push({ commodity: lot.commodity, counts: { ...chunk.counts }, delivery: lot.delivery });
    } else addCargo(pickup, lot.commodity, chunk.amount);
    addCargo(stopAt(deliveries, lot.delivery, false), lot.commodity, chunkAmount(chunk));
  }
  return { pickups: [...pickups.values()], deliveries: [...deliveries.values()] };
}

/** Whether one trip's cargo can all be on the ship at once, using its real grids when known. */
function fitsTrip(ship, chunks) {
  const amount = chunks.reduce((sum, chunk) => sum + chunkAmount(chunk), 0);
  if (typeof ship === "number") {
    return amount <= ship && chunks.every(({ counts }) => Object.keys(counts ?? {}).every((size) => size <= ship));
  }
  if (amount > ship.capacity) return false;
  const trip = tripStops(chunks);
  const { lots } = cargoLots([{ id: "trip", ...trip }]);
  const actions = [
    ...trip.pickups.filter(({ completed }) => !completed)
      .map(({ location }) => ({ mission: 0, action: "pickup", location })),
    ...trip.deliveries.map(({ location }) => ({ mission: 0, action: "delivery", location })),
  ];
  return !buildLoadingPlan(ship, lots, [{ number: 1, actions }]).unassigned.length;
}

/** How much of each cargo a set of lots holds, to prove a split loses and doubles nothing. */
function tally(lots) {
  const counts = new Map();
  for (const lot of lots) {
    for (const { size, count } of lot.boxes ?? [{ size: "loose", count: lot.amount }]) {
      const key = JSON.stringify([lot.commodity.toLocaleLowerCase(), lot.pickup, lot.delivery, lot.aboard, size]);
      counts.set(key, (counts.get(key) ?? 0) + count);
    }
  }
  return JSON.stringify([...counts].sort(([a], [b]) => a.localeCompare(b)));
}

const baseTitle = (title) => String(title ?? "").replace(/ \(trip \d+ of \d+\)$/, "");

/**
 * Divide a mission that is too big for one trip into separate missions that each fit.
 * `lots` are cargoLots() results that include this mission's (null to work them out),
 * `capacityOrShip` is a ship with bays (preferred) or a plain SCU number, and `newId` makes ids.
 * Returns {parts, reason: null}, or {parts: null, reason} when there is nothing sound to do.
 */
export function splitMission(mission, lots, capacityOrShip, newId) {
  const refuse = (reason) => ({ parts: null, reason });
  if (mission.part) return refuse("This is already one trip of a split mission. Join the trips first.");
  if (mission.log?.ended) return refuse("This contract has already ended.");
  if (mission.log?.needsReview) return refuse("Review this mission's stops before splitting it.");
  const own = cargoLots([mission]);
  if (own.unresolved.length) return refuse("Some of this mission's cargo is unknown. " + own.unresolved[0].reason);
  const id = String(mission.id);
  const mine = lots ? lots.filter((lot) => lot.id.startsWith(id + ":")) : own.lots;
  if (!mine.length) return refuse("There is no cargo left to split.");
  if (mine.some(({ delivery }) => !delivery)) return refuse("Add the delivery stop before splitting this mission.");
  if (mine.every(({ aboard }) => aboard)) return refuse("All of this cargo is already aboard, so there is nothing to split.");

  // Cargo on the ship can only belong to the first trip.
  const whole = (lot) => lot.boxes?.length ?
    { lot, counts: Object.fromEntries(lot.boxes.map(({ size, count }) => [size, count])) } :
    { lot, amount: lot.amount };
  const aboard = mine.filter((lot) => lot.aboard).map(whole);
  const waiting = mine.filter((lot) => !lot.aboard);
  if (fitsTrip(capacityOrShip, [...aboard, ...waiting.map(whole)])) return refuse("This mission already fits in one trip.");
  if (aboard.length && !fitsTrip(capacityOrShip, aboard)) {
    return refuse("The cargo aboard doesn't fit this ship's grids, so it can't be split.");
  }

  const order = (a, b) => a.delivery.localeCompare(b.delivery) || a.commodity.localeCompare(b.commodity) ||
    a.pickup.localeCompare(b.pickup);
  const queue = [...waiting].sort(order).flatMap((lot) => lot.boxes?.length ?
    [...lot.boxes].sort((a, b) => b.size - a.size).map(({ size, count }) => ({ lot, size, left: count })) :
    [{ lot, size: null, left: lot.amount }]);
  const share = (chunks, { lot, size }, take) => {
    if (!size) return [...chunks, { lot, amount: take }];
    const index = chunks.findIndex((chunk) => chunk.lot === lot && chunk.counts);
    if (index < 0) return [...chunks, { lot, counts: { [size]: take } }];
    return chunks.with(index, { lot, counts: { ...chunks[index].counts, [size]: take } });
  };

  const trips = [];
  let chunks = aboard;
  while (queue.some(({ left }) => left)) {
    if (trips.length >= MAX_TRIPS) return refuse("This mission would need more than " + MAX_TRIPS + " trips in this ship.");
    let added = false;
    for (const item of queue) {
      let low = 0;
      let high = item.left;
      while (low < high) {
        const middle = Math.ceil((low + high) / 2);
        if (fitsTrip(capacityOrShip, share(chunks, item, middle))) low = middle;
        else high = middle - 1;
      }
      if (!low) continue;
      chunks = share(chunks, item, low);
      item.left -= low;
      added = true;
    }
    if (!added && !chunks.length) {
      const size = Math.max(...queue.filter(({ left }) => left).map((item) => item.size ?? 1));
      return refuse(size + " SCU boxes don't fit any of this ship's cargo bays.");
    }
    trips.push(chunks);
    chunks = [];
  }

  const contract = mission.log?.id ?? mission.contract;
  // See followMarks.
  const dueOn = (key, stops) => stops.map((stop) => mission[key].some(({ location, tickAgain }) => tickAgain && location === stop.location) ? { ...stop, tickAgain: true } : stop);
  const parts = trips.map((trip, index) => ({
    id: newId(),
    title: baseTitle(mission.title).slice(0, TITLE_LENGTH - 20) + " (trip " + (index + 1) + " of " + trips.length + ")",
    ...Object.fromEntries(Object.entries(tripStops(trip)).map(([key, stops]) => [key, dueOn(key, stops)])),
    included: mission.included !== false,
    followObjective: false,
    part: { of: id, number: index + 1, count: trips.length },
    ...(contract ? { contract } : {}),
    // A part of a community's haul stays one on every trip, so that its progress is told once all of them are done.
    ...(mission.haul ? { haul: mission.haul } : {}),
    ...(mission.kept ? { kept: mission.kept } : {}),
    ...(mission.reward != null ? { reward: mission.reward } : {}),
  }));
  if (tally(cargoLots(parts).lots) !== tally(mine) || cargoLots(parts).unresolved.length) {
    return refuse("This mission's cargo can't be divided without losing track of some of it.");
  }
  return { parts, reason: null };
}

/**
 * Put a split mission back together. `splits` is {[missionId]: originalMission}. A stop is done
 * only when every trip with it has done it. Returns new {missions, splits, reason: null}, or the
 * inputs unchanged with a reason when joining would lose information.
 */
export function joinParts(missions, splits, id) {
  const refuse = (reason) => ({ missions, splits, reason });
  const original = splits?.[id];
  if (!original) return refuse("The original mission is no longer saved.");
  const parts = missions.filter((mission) => mission.part?.of === id);
  const numbers = new Set(parts.map(({ part }) => part.number));
  if (!parts.length || numbers.size !== parts[0].part.count) {
    return refuse("Some trips of this mission have been removed, so it can't be joined.");
  }

  const joined = structuredClone(original);
  for (const [key, done] of [["pickups", "collected"], ["deliveries", "delivered"]]) {
    for (const part of parts) {
      if (part[key].some((stop) => !(joined[key] ?? []).some(({ location }) => location === stop.location))) {
        return refuse("A trip has stops the original mission didn't have. Remove them before joining.");
      }
    }
    for (const stop of joined[key] ?? []) {
      if (stop.completed) continue;
      const copies = parts.flatMap((part) => part[key].filter(({ location }) => location === stop.location));
      const finished = copies.filter(({ completed }) => completed).length;
      if (!finished) {
        // See followMarks.
        if (copies.some(({ tickAgain }) => tickAgain)) stop.tickAgain = true;
        continue;
      }
      if (finished < copies.length) {
        return refuse("Only some trips have " + done + " their cargo at one of the stops. " +
          "Finish or undo that stop on every trip first.");
      }
      stop.completed = true;
    }
  }

  // Compare the cargo as it was at the split, so that progress doesn't look like an edit.
  const asSplit = parts.map((part) => {
    const restore = (key) => part[key].map((stop) => ({
      ...stop, completed: Boolean(original[key].find(({ location }) => location === stop.location).completed),
    }));
    return { ...part, pickups: restore("pickups"), deliveries: restore("deliveries") };
  });
  if (tally(cargoLots(asSplit).lots) !== tally(cargoLots([original]).lots)) {
    return refuse("The cargo on these trips has been changed since the split, so joining would lose it.");
  }

  const ended = parts.map((part) => part.log?.ended);
  if (ended.some(Boolean)) {
    if (new Set(ended).size > 1) return refuse("Only some trips of this contract have ended.");
    joined.log = { ...joined.log, ended: ended[0], needsReview: false };
  }
  if (parts.some(({ paid }) => paid)) joined.paid = true;
  joined.included = parts.some((part) => part.included !== false);
  if (parts.every((part) => part.run === parts[0].run) && parts[0].run) joined.run = parts[0].run;
  else delete joined.run;

  // What became of a part of a haul since then is known on the trips.
  if (parts[0].haul || parts[0].kept) {
    for (const key of ["haul", "kept", "haulState", "crewState"]) {
      if (parts[0][key]) joined[key] = parts[0][key];
      else delete joined[key];
    }
  }

  const at = missions.indexOf(parts[0]);
  const rest = missions.filter((mission) => mission.part?.of !== id);
  const { [id]: removed, ...remaining } = splits;
  return { missions: rest.toSpliced(at, 0, joined), splits: remaining, reason: null };
}

const withoutRun = ({ run, ...mission }) => mission;

export function clearRuns(missions) {
  return missions.map(withoutRun);
}

/** Number the missions by run. `runs` lists indices into `missions`; anything unlisted gets none. */
export function assignRuns(missions, runs) {
  const numbers = new Map();
  runs.filter((run) => run.length).forEach((run, index) => {
    for (const mission of run) numbers.set(mission, index + 1);
  });
  return missions.map((mission, index) => numbers.has(index) ?
    { ...withoutRun(mission), run: numbers.get(index) } : withoutRun(mission));
}

const finished = (mission) => Boolean(mission.log?.ended) ||
  (stopsOf(mission).length > 0 && stopsOf(mission).every(({ completed }) => completed));

/** The run being flown: the lowest with an unfinished included mission, or null if there is none. */
export function activeRun(missions) {
  const open = missions.filter((mission) => mission.run && mission.included !== false &&
    canRoute(mission) && !finished(mission)).map(({ run }) => run);
  return open.length ? Math.min(...open) : null;
}

/**
 * One row per run, in order: [{run, ids, count, finished, scu, active}]. Missions without a run
 * count towards the active one; unticked missions are left out. `scu` is the cargo still to fly.
 */
export function runSummary(missions) {
  const active = activeRun(missions);
  const rows = new Map();
  for (const mission of missions) {
    if (mission.included === false) continue;
    const run = mission.run ?? (canRoute(mission) && !finished(mission) ? active : null);
    if (!run) continue;
    if (!rows.has(run)) rows.set(run, { run, ids: [], count: 0, finished: 0, scu: 0, active: run === active });
    const row = rows.get(run);
    row.ids.push(mission.id);
    row.count += 1;
    if (finished(mission)) row.finished += 1;
    else row.scu += total(cargoLots([mission]).lots);
  }
  return [...rows.values()].sort((a, b) => a.run - b.run);
}

/**
 * Every mission under the run it is listed with: [{run, indices, summary}], in order. Unlike
 * runSummary, nothing is left out: `summary` is null for a run with nothing ticked, and `run` is
 * null for missions added after all runs were finished.
 */
export function runGroups(missions) {
  const active = activeRun(missions);
  const summaries = new Map(runSummary(missions).map((summary) => [summary.run, summary]));
  const groups = new Map();
  for (const [index, mission] of missions.entries()) {
    const run = mission.run ?? active;
    if (!groups.has(run)) groups.set(run, []);
    groups.get(run).push(index);
  }
  return [...groups].sort(([a], [b]) => (a ?? Infinity) - (b ?? Infinity))
    .map(([run, indices]) => ({ run, indices, summary: summaries.get(run) ?? null }));
}

/**
 * Close every trip of a split contract, and every part of a community's haul, that the game has ended, as
 * mission-sync does for a whole mission: a completed contract also marks all stops done. `ended` is [{id, outcome}].
 * Returns {missions, changed}.
 */
export function followContract(missions, ended) {
  const outcomes = new Map(ended.map(({ id, outcome }) => [id, String(outcome ?? "").toLowerCase() || "ended"]));
  let changed = false;
  const next = missions.map((mission) => {
    if (!(mission.part || mission.haul || mission.kept) || !outcomes.has(mission.contract) || mission.log?.ended) return mission;
    changed = true;
    const outcome = outcomes.get(mission.contract);
    const done = (stops) => outcome === "complete" ? stops.map((stop) => ({ ...stop, completed: true })) : stops;
    return {
      ...mission,
      log: { ...mission.log, ended: outcome, needsReview: false },
      pickups: done(mission.pickups),
      deliveries: done(mission.deliveries),
    };
  });
  return { missions: changed ? next : missions, changed };
}

/**
 * Test proposed runs one at a time and push what doesn't fit to the next run. `check(indices)`
 * resolves to {fits, failed: [index]}. `fixed` missions (cargo aboard) never move: others leave
 * their run instead. Every mission ends up in `runs` or in `tooLarge` (doesn't fit alone).
 * `unverified` repeats those kept in `runs` that never passed: fixed ones that don't fit by
 * themselves, or whatever was left when `maxRounds` checks ran out. A rejected check is passed on.
 */
export async function verifyRuns({ runs, check, maxRounds, fixed = [] }) {
  const queue = runs.map((run) => [...run]).filter((run) => run.length);
  const count = queue.reduce((sum, run) => sum + run.length, 0);
  // Generous: failing one mission at a time takes about half this.
  const rounds = maxRounds ?? count * (count + 2) + 8;
  const stay = new Set(fixed);
  const accepted = [];
  const tooLarge = [];
  const unverified = [];
  let used = 0;
  // Each turn either accepts a run, finds a mission too large, or shrinks the first run.
  for (let index = 0; index < queue.length; index++) {
    let run = queue[index];
    while (run.length) {
      if (used >= rounds) {
        unverified.push(...run);
        accepted.push(run);
        break;
      }
      used += 1;
      const result = await check([...run]);
      if (result.fits) {
        accepted.push(run);
        break;
      }
      const movable = run.filter((mission) => !stay.has(mission));
      if (!movable.length) {
        unverified.push(...run);
        accepted.push(run);
        break;
      }
      if (run.length === 1) {
        tooLarge.push(run[0]);
        break;
      }
      let failed = movable.filter((mission) => result.failed?.includes(mission));
      if (!failed.length) failed = [movable.at(-1)];
      if (failed.length === run.length) failed = failed.slice(1);
      run = run.filter((mission) => !failed.includes(mission));
      if (index + 1 === queue.length) queue.push([]);
      queue[index + 1] = [...failed, ...queue[index + 1]];
    }
  }
  return { runs: accepted, tooLarge, unverified };
}

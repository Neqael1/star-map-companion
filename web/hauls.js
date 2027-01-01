// Hauls of a community: dividing a mission into parts to post, and keeping claimed parts in the plan so that no
// cargo is ever in it twice or lost. Everything here is pure; inputs are never changed.

import { buildLoadingPlan } from "./loading-plan.js";
import { earningId, formatAmount, recordCompleted } from "./earnings.js";
import { isCrew, partProgress, roleText } from "./haul-text.js";
import { BOX_SIZES, cargoForStop, cargoLots, normalizeBoxCounts } from "./mission-cargo.js";
import { sameTitle } from "./mission-sync.js";

export { partProgress };

export const MAX_PARTS = 50;
export const MAX_NOTE = 200;
const MAX_STOPS = 12;
const MAX_CARGO = 12;
const MAX_AMOUNT = 100_000;
const MAX_BOXES = 1024; // The most boxes of one size that a stop of a mission can have.
const TITLE_LENGTH = 100;
const NAME_LENGTH = 80;
const ROLES = [["pickup", "pickups"], ["delivery", "deliveries"]];

const lower = (text) => String(text ?? "").toLocaleLowerCase();
const plain = (text, length) => [...String(text ?? "").trim()].slice(0, length).join("").trim();
const isAmount = (value) => Number.isSafeInteger(value) && value >= 1 && value <= MAX_AMOUNT;
const sum = (numbers) => numbers.reduce((total, number) => total + number, 0);
/** Adds amounts of which one that isn't known makes the sum unknown. */
const sumKnown = (amounts) => amounts.some((amount) => amount === null) ? null : sum(amounts);
const boxesScu = (boxes) => sum(boxes.map(({ size, count }) => size * count));
const stopsOf = (mission) => [...mission.pickups ?? [], ...mission.deliveries ?? []];
const places = (stops) => new Set((stops ?? []).map(({ location }) => location));
const allDone = (mission) => stopsOf(mission).every(({ completed }) => completed);

function grouped(items, keyOf) {
  const groups = new Map();
  for (const item of items) {
    const key = keyOf(item);
    if (groups.has(key)) groups.get(key).push(item);
    else groups.set(key, [item]);
  }
  return groups;
}

/* A mission as parts to post.
 *
 * A draft is {parts: [{id, mine, loads}], totals}. A load is cargo from one pickup to one delivery: {id, commodity,
 * amount, boxes, pickup, delivery, aboard, open}. What isn't known is null, and `open` says that the player can type
 * it in. `loose` cargo has only one of its ends known, so it stays with the rest of its kind. A total is an amount
 * that the contract gives for a place without saying which load has how much of it. */

const boxList = (counts) => BOX_SIZES.flatMap((size) => counts[size] ? [{ size, count: counts[size] }] : []);

/** What a stop says about its cargo, as [{commodity, amount, boxes}]. */
function cargoAt(mission, role, stop) {
  const boxes = (role === "pickup" && Array.isArray(stop.boxes) ? stop.boxes : [])
    .map((entry) => ({ entry, list: boxList(normalizeBoxCounts(entry?.counts)) })).filter(({ list }) => list.length);
  return cargoForStop(mission, role, stop.location).map(({ commodity, amount, unit, progress }) => {
    const own = commodity ? boxes.filter(({ entry }) => lower(entry.commodity) === lower(commodity)) : [];
    const left = unit === "SCU" ? amount - (progress > 0 ? progress : 0) : null;
    return {
      commodity: commodity ?? null,
      amount: isAmount(left) ? left : null,
      boxes: own.length === 1 && boxesScu(own[0].list) === left ? own[0].list : null,
    };
  });
}

/** The loads of a mission whose cargo isn't fully known. */
function guessLoads(mission) {
  const pickups = mission.pickups ?? [];
  const all = mission.deliveries ?? [];
  const deliveries = all.filter(({ completed }) => !completed);
  const loads = [];
  const totals = [];
  const add = (load) => {
    loads.push({ commodity: null, amount: null, boxes: null, aboard: false, open: load.amount == null, ...load });
    return loads.at(-1);
  };
  const from = (stop) => ({ pickup: stop.location, aboard: Boolean(stop.completed) });
  if (!all.length) {
    for (const stop of pickups.filter(({ completed }) => !completed)) {
      const cargo = cargoAt(mission, "pickup", stop);
      for (const entry of cargo.length ? cargo : [{}]) add({ ...entry, ...from(stop), delivery: null });
    }
    return { loads, totals };
  }
  if (!pickups.length) {
    for (const stop of deliveries) {
      const cargo = cargoAt(mission, "delivery", stop);
      for (const entry of cargo.length ? cargo : [{}]) add({ ...entry, pickup: null, aboard: true, delivery: stop.location });
    }
    return { loads, totals };
  }

  const read = (role, stops) => stops.map((stop) => ({ role, stop, cargo: cargoAt(mission, role, stop) }));
  const sources = read("pickup", pickups);
  const targets = read("delivery", deliveries);
  // With one place at the other end, a stop without cargo belongs to that one.
  const only = targets.length === 1 ? targets[0] : sources.length === 1 ? sources[0] : null;
  const many = only === targets[0] ? sources : targets;
  const names = (ends) => ends.flatMap(({ cargo }) => cargo).filter(({ commodity }) => commodity);
  const loose = (end, entry) => add({
    ...entry, loose: true,
    ...(end.role === "pickup" ? { ...from(end.stop), delivery: null } : { pickup: null, delivery: end.stop.location }),
  });
  if (only) {
    const join = (end, entry) => {
      const [source, target] = only.role === "delivery" ? [end, only] : [only, end];
      return add({ boxes: null, ...entry, ...from(source.stop), delivery: target.stop.location });
    };
    const single = only.cargo.length === 1 ? only.cargo[0] : null;
    const made = many.flatMap((end) => {
      if (end.cargo.length) return end.cargo.map((entry) => ({ load: join(end, { ...entry, boxes: only.role === "delivery" ? entry.boxes : null }), entry }));
      return [{ load: join(end, { commodity: single?.commodity ?? null }), entry: null }];
    });
    const nameless = made.some(({ load }) => !load.commodity);
    const matches = (load, { commodity }) => !commodity || !load.commodity || lower(load.commodity) === lower(commodity);
    const stated = only.cargo.filter((entry) => {
      if (made.some(({ load }) => load.commodity && lower(load.commodity) === lower(entry.commodity)) || nameless) return true;
      loose(only, entry);
      return false;
    });
    const groups = nameless && stated.length > 1 ? [stated] : stated.map((entry) => [entry]);
    for (const items of groups) {
      const members = made.filter(({ load }) => items.some((entry) => matches(load, entry))).map(({ load }) => load);
      const known = sumKnown(items.map(({ amount }) => amount));
      if (members.some(({ amount }) => amount === null) || known !== null && known !== sum(members.map(({ amount }) => amount))) {
        totals.push({ role: only.role, location: only.stop.location, items: items.map(({ commodity, amount }) => ({ commodity, amount })), loads: members });
      }
    }
    return { loads, totals };
  }

  for (const key of new Set(names([...sources, ...targets]).map(({ commodity }) => lower(commodity)))) {
    const having = (ends) => ends.flatMap((end) => end.cargo.filter(({ commodity }) => lower(commodity) === key).map((entry) => ({ end, entry })));
    const [here, there] = [having(sources), having(targets)];
    if (here.length === 1 && there.length) {
      for (const { end, entry } of there) {
        const amount = entry.amount ?? (there.length === 1 ? here[0].entry.amount : null);
        add({ commodity: here[0].entry.commodity, amount, boxes: there.length === 1 && amount === here[0].entry.amount ? here[0].entry.boxes : null, ...from(here[0].end.stop), delivery: end.stop.location });
      }
    } else if (there.length === 1 && here.length) {
      const members = here.map(({ end, entry }) => add({ ...entry, ...from(end.stop), delivery: there[0].end.stop.location }));
      const { commodity, amount } = there[0].entry;
      if (amount !== null && amount !== sumKnown(members.map((load) => load.amount))) {
        totals.push({ role: "delivery", location: there[0].end.stop.location, items: [{ commodity, amount }], loads: members });
      }
    } else for (const { end, entry } of [...here, ...there]) loose(end, entry);
  }
  for (const end of [...sources, ...targets]) {
    for (const entry of end.cargo.filter(({ commodity }) => !commodity)) loose(end, entry);
    if (!end.cargo.length) loose(end, {});
  }
  return { loads, totals };
}

/** The loads of a mission: exactly as the planner knows them, or as far as they can be told. */
function missionLoads(mission) {
  const { lots, unresolved } = cargoLots([{ ...mission, id: "m" }]);
  const wanted = lots.filter(({ aboard, delivery }) => !aboard || delivery);
  const covered = ROLES.every(([role, key]) => (mission[key] ?? []).every(({ location, completed }) =>
    completed || wanted.some((lot) => lot[role] === location)));
  if (unresolved.length || !covered || wanted.some(({ amount }) => !isAmount(amount))) return guessLoads(mission);
  return {
    loads: wanted.map(({ commodity, amount, boxes, pickup, delivery, aboard }) =>
      ({ commodity, amount, boxes: boxes?.length ? boxes : null, pickup, delivery, aboard, open: false })),
    totals: [],
  };
}

/** Cargo on the player's ship can't be flown by somebody else. */
const isAboard = ({ loads }) => loads.some(({ aboard }) => aboard);
const withMine = (part, mine = part.mine) => ({ ...part, mine: mine || isAboard(part) });

/** One part for each pickup and its delivery. */
export function suggestParts(mission) {
  const { loads, totals } = missionLoads(mission);
  const ids = new Map(loads.map((load, index) => [load, "l" + (index + 1)]));
  const named = loads.map((load) => ({ ...load, id: ids.get(load), commodity: load.commodity && plain(load.commodity, NAME_LENGTH) || null }));
  const groups = [...grouped(named, (load) => load.loose ? "loose" : JSON.stringify([load.pickup, load.delivery])).values()];
  if (groups.length > MAX_PARTS) groups.splice(MAX_PARTS - 1, Infinity, groups.slice(MAX_PARTS - 1).flat());
  return {
    parts: groups.map((group, index) => withMine({ id: "p" + (index + 1), mine: false, loads: group })),
    totals: totals.map((total) => ({ ...total, loads: total.loads.map((load) => ids.get(load)) })),
  };
}

const allLoads = (draft) => draft.parts.flatMap(({ loads }) => loads);

/** The amount of a load, also when it is all that is left of a total. */
export function loadAmount(draft, load) {
  if (load.amount !== null) return load.amount;
  const total = draft.totals.find(({ loads }) => loads.includes(load.id));
  if (total?.items.length !== 1 || total.items[0].amount === null) return null;
  const members = allLoads(draft).filter(({ id }) => total.loads.includes(id));
  if (members.filter(({ amount }) => amount === null).length !== 1) return null;
  const left = total.items[0].amount - sum(members.map(({ amount }) => amount ?? 0));
  return isAmount(left) ? left : null;
}

/** Totals that what was typed in doesn't add up to: [{role, location, items, entered}]. */
export function wrongTotals(draft) {
  return draft.totals.flatMap((total) => {
    const known = sumKnown(total.items.map(({ amount }) => amount));
    if (known === null) return [];
    const amounts = allLoads(draft).filter(({ id }) => total.loads.includes(id)).map(({ amount }) => amount);
    const entered = sum(amounts.map((amount) => amount ?? 0));
    const complete = !amounts.includes(null);
    return (complete ? entered !== known : entered >= known) ? [{ ...total, entered }] : [];
  });
}

/** How much of each cargo a draft holds, to prove that joining and dividing lose and double nothing. */
function tally(draft) {
  const counts = new Map();
  for (const load of allLoads(draft)) {
    const amount = loadAmount(draft, load);
    for (const { size, count } of load.boxes ?? [{ size: amount === null ? "unknown " + load.id : "loose", count: amount ?? 1 }]) {
      const key = JSON.stringify([lower(load.commodity), load.pickup, load.delivery, load.aboard, Boolean(load.loose), size]);
      counts.set(key, (counts.get(key) ?? 0) + count);
    }
  }
  return JSON.stringify([...counts].sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0));
}

/** The draft after a change, or the old one with a reason if that would lose or double cargo. */
function proven(before, after) {
  return tally(before) === tally(after) ? { draft: after, reason: null } :
    { draft: before, reason: "This can't be divided without losing track of some of the cargo." };
}

const mergeBoxes = (a, b) => BOX_SIZES.flatMap((size) => {
  const count = sum([...a, ...b].filter((box) => box.size === size).map((box) => box.count));
  return count ? [{ size, count }] : [];
});

/** Join a part with another one. What belongs together is added up again. */
export function joinDraft(draft, id, other) {
  const [first, second] = [id, other].map((wanted) => draft.parts.find((part) => part.id === wanted));
  if (!first || !second || first === second) return { draft, reason: "This part is no longer there." };
  const gone = new Map();
  const loads = [...first.loads];
  for (const load of second.loads) {
    const same = loads.findIndex((it) => it.amount !== null && load.amount !== null && Boolean(it.boxes) === Boolean(load.boxes) &&
      !it.loose && !load.loose && it.aboard === load.aboard && it.pickup === load.pickup && it.delivery === load.delivery &&
      lower(it.commodity) === lower(load.commodity) && it.open === load.open && isAmount(it.amount + load.amount));
    if (same < 0) loads.push(load);
    else {
      const it = loads[same];
      loads[same] = { ...it, amount: it.amount + load.amount, boxes: it.boxes && mergeBoxes(it.boxes, load.boxes) };
      gone.set(load.id, it.id);
    }
  }
  const joined = withMine({ ...first, loads }, first.mine && second.mine);
  const next = {
    parts: draft.parts.flatMap((part) => part === first ? [joined] : part === second ? [] : [part]),
    totals: draft.totals.map((total) => ({ ...total, loads: total.loads.filter((load) => !gone.has(load)) })),
  };
  const problem = partProblem(next, joined);
  return problem ? { draft, reason: problem } : proven(draft, next);
}

/**
 * Move cargo of a part into a new one. `take` maps the ID of a load to what goes: an amount of SCU, boxes by size,
 * or true for all of it.
 */
export function divideDraft(draft, id, take) {
  const refuse = (reason) => ({ draft, reason });
  const part = draft.parts.find((it) => it.id === id);
  if (!part) return refuse("This part is no longer there.");
  if (draft.parts.length >= MAX_PARTS) return refuse("A haul can have " + MAX_PARTS + " parts.");
  const numbers = [...draft.parts.map((it) => it.id), ...allLoads(draft).map((it) => it.id)].map((it) => Number(it.slice(1)));
  let next = Math.max(...numbers);
  const [stay, go] = [[], []];
  const copies = new Map();
  for (const load of part.loads) {
    const wanted = Object.hasOwn(take, load.id) ? take[load.id] : 0;
    if (!wanted) stay.push(load);
    else if (load.loose) return refuse("The app doesn't know both ends of this cargo, so it stays in one part.");
    else if (wanted === true) go.push(load);
    else {
      const amount = loadAmount(draft, load);
      if (amount === null) return refuse("Enter how much cargo this is before you divide it.");
      let [rest, moved] = [null, null];
      if (load.boxes) {
        const counts = load.boxes.map(({ size, count }) => ({ size, count, go: wanted[size] || 0 }));
        if (counts.some((box) => !Number.isSafeInteger(box.go) || box.go < 0 || box.go > box.count)) return refuse("Enter whole boxes, and no more than there are.");
        moved = counts.flatMap((box) => box.go ? [{ size: box.size, count: box.go }] : []);
        rest = counts.flatMap((box) => box.go < box.count ? [{ size: box.size, count: box.count - box.go }] : []);
      }
      const goes = load.boxes ? boxesScu(moved) : wanted;
      if (!Number.isSafeInteger(goes) || goes < 0 || goes > amount) return refuse("Enter whole SCU, and no more than there is.");
      if (!goes) stay.push(load);
      else if (goes === amount) go.push(load);
      else {
        const copy = { ...load, id: "l" + ++next, amount: goes, boxes: moved };
        stay.push({ ...load, amount: amount - goes, boxes: rest });
        go.push(copy);
        copies.set(load.id, copy.id);
      }
    }
  }
  if (!go.length) return refuse("Choose what goes into the new part.");
  if (!stay.length) return refuse("Leave something in this part.");
  const parts = [withMine({ ...part, loads: stay }), withMine({ ...part, id: "p" + ++next, loads: go })];
  return proven(draft, {
    parts: draft.parts.flatMap((it) => it === part ? parts : [it]),
    totals: draft.totals.map((total) => ({ ...total, loads: total.loads.flatMap((load) => copies.has(load) ? [load, copies.get(load)] : [load]) })),
  });
}

/** Set what the player types in about cargo that the contract doesn't tell. An amount of null is unknown again. */
export function enterLoad(draft, id, { amount, commodity }) {
  const change = (load) => load.id !== id || !load.open ? load : {
    ...load,
    ...(amount === null || isAmount(amount) ? { amount } : {}),
    ...(commodity === undefined ? {} : { commodity: plain(commodity, NAME_LENGTH) || null, named: true }),
  };
  return { ...draft, parts: draft.parts.map((part) => ({ ...part, loads: part.loads.map(change) })) };
}

export function takePart(draft, id, mine) {
  return { ...draft, parts: draft.parts.map((part) => part.id === id ? withMine(part, mine) : part) };
}

export { isAboard };

const cargoName = (commodity) => commodity || "Cargo";

/** The cargo of some loads at one end of theirs. A total counts where all of its loads are together. */
function stopCargo(draft, loads, role) {
  const totals = draft.totals.filter((total) => total.role === role && total.loads.every((id) => loads.some((load) => load.id === id)) &&
    loads.some((load) => total.loads.includes(load.id) && loadAmount(draft, load) === null));
  const rest = loads.filter(({ id }) => !totals.some((total) => total.loads.includes(id)));
  const entries = [
    ...totals.flatMap(({ items }) => items),
    // Without a name or an amount there is nothing to say about it.
    ...rest.map((load) => ({ commodity: load.commodity, amount: loadAmount(draft, load) })).filter(({ commodity, amount }) => commodity || amount !== null),
  ];
  return [...grouped(entries, ({ commodity }) => lower(cargoName(commodity))).values()].map((same) =>
    ({ commodity: cargoName(same[0].commodity), amount: sumKnown(same.map(({ amount }) => amount)) }));
}

/** The stops of a part as they are sent. `place(id)` gives {id, name}. */
export function partStops(draft, part, place) {
  const at = (role) => [...grouped(part.loads.filter((load) => load[role] !== null), (load) => load[role])];
  const pickups = at("pickup").flatMap(([location, loads]) => {
    // Boxes belong to the one kind of cargo of a stop, so others at the same place get a stop of their own.
    const boxed = loads.filter(({ boxes }) => boxes);
    const apart = loads.length > 1 ? boxed : [];
    const rest = loads.filter((load) => !apart.includes(load));
    return [...apart.map((load) => [load]), ...(rest.length ? [rest] : [])].map((group) => ({
      place: place(location), cargo: stopCargo(draft, group, "pickup"),
      boxes: group.length === 1 ? group[0].boxes ?? [] : [], done: group.every(({ aboard }) => aboard),
    }));
  });
  const deliveries = at("delivery").map(([location, loads]) =>
    ({ place: place(location), cargo: stopCargo(draft, loads, "delivery"), boxes: [], done: false }));
  return { pickups, deliveries };
}

/** Why a part can't be posted, or nothing. */
function partProblem(draft, part) {
  const stops = partStops(draft, part, (id) => ({ id }));
  if (stops.pickups.length > MAX_STOPS || stops.deliveries.length > MAX_STOPS) return "A part can have " + MAX_STOPS + " pickups and " + MAX_STOPS + " deliveries.";
  const cargo = stopsOf(stops).flatMap((stop) => stop.cargo);
  if (stopsOf(stops).some((stop) => stop.cargo.length > MAX_CARGO)) return "A stop of a part can have " + MAX_CARGO + " kinds of cargo.";
  return cargo.some(({ amount }) => amount !== null && !isAmount(amount)) ? "A stop of a part can have " + MAX_AMOUNT + " SCU of a cargo." : "";
}

export function draftProblem(draft) {
  if (!draft.parts.length) return "There is nothing left to post on this mission.";
  for (const [index, part] of draft.parts.entries()) {
    const problem = partProblem(draft, part);
    if (problem) return "Part " + (index + 1) + ": " + problem;
  }
  return "";
}

/** What the game's log calls this kind of contract. `logged` are the hauls in it. */
export const loggedDefinition = (mission, logged) => logged.find(({ id }) => id === mission.log?.id)?.definition || null;

/**
 * The whole request for a new haul, and nothing but what it is about. `definition` is from the game's log: what only
 * telemetry says, and the player doesn't see here, isn't for others.
 */
export function haulRequest(mission, draft, { key, note, definition = null, place }) {
  // The community refuses what is too long, and an ID that was cut would be another one.
  const short = (id, length) => typeof id === "string" && id && id.length <= length ? id : null;
  const contract = short(mission.log?.id, 100);
  return {
    key, title: postTitle(mission), note: plain(note, MAX_NOTE) || null,
    contract: contract ? { id: contract, definition: short(definition, 200) } : null,
    parts: draft.parts.map((part) => ({ ...partStops(draft, part, place), mine: part.mine })),
  };
}

export const postTitle = (mission) => plain(mission.title, TITLE_LENGTH) || "Haul";

/**
 * Posting again after a failure must not make a second haul, on no device, so the mission itself has the key.
 * Null if it needs one of its own first, since an ID that isn't random may have been another mission's.
 */
export const postKey = (mission) => mission.postKey ?? (/^[0-9a-f]{32}$/.test(mission.id) ? mission.id : null);

/** Whether what the community has is what was to be sent. It isn't if an earlier try got through after all. */
export function isAsSent(haul, request) {
  // The server may have tidied up the words.
  const seen = (stops) => stops.map(({ place, cargo, boxes }) => [place.id, cargo.map(({ amount }) => amount), boxes.map(({ size, count }) => [size, count])]);
  const parts = (list) => JSON.stringify(list.map(({ pickups, deliveries }) => [seen(pickups), seen(deliveries)]));
  const words = (text) => String(text ?? "").replace(/\s+/g, " ").trim();
  return words(haul.note) === words(request.note) && parts(haul.parts) === parts(request.parts);
}

/**
 * Whether a mission can be posted: null if there is nothing to offer, else why not yet, or "". `sharesTelemetry` tells
 * whether one that only the game's telemetry knows of is for others too. That stays so if the player edits its stops,
 * since nobody can tell then which of them are theirs.
 */
export function postReason(mission, sharesTelemetry = false) {
  if (partOf(mission) || mission.log?.ended || mission.log?.needsReview || !stopsOf(mission).length || allDone(mission)) return null;
  if (mission.part) return "This is one trip of a split mission. Join the trips first, then post it.";
  return mission.telemetry && !mission.log?.id && !sharesTelemetry ? "This contract only came from the game's telemetry, which can't be shared for now. Contracts from Game.log and missions you add yourself can be posted." : "";
}

/* Parts in the plan.
 *
 * A mission that flies a part has `haul: {id, part, claim, server}`, which the app reads to report the progress. Once
 * the player keeps one that isn't theirs any more, that becomes `kept: {id, part, server}`. Both also have `crew: true`
 * if the player is only in the crew of whoever holds the part. Its `contract` is the
 * game's ID, or one of its own, so that everything of one contract is found and paid once. The plan's `hauls` has a
 * record for each haul: {title, contract, server, pickups, deliveries, posted, original, log, tracked, ended, closed,
 * delivered, paid, reward}. `delivered` is when the community closed it as that, and `paid` that it is among the
 * earnings. `reward` is what the player typed for a part that they are only in the crew of now.
 *
 * What became of a part since is `haulState`, see followNews. If the player is in its crew, it is `crewState` instead:
 * a page from before there were crews takes such a part for lost, and the two would change the same field for ever. */

/** Which part of which haul a mission flies, or null. */
export const partOf = (mission) => mission.haul ?? mission.kept ?? null;

export function partKey(mission) {
  const part = partOf(mission);
  return part ? JSON.stringify([part.server ?? null, part.id, part.part]) : null;
}

/** Whether a player has to do with a part: they hold it, or are in its crew. */
export const isFlying = (part, me) => part.holder?.id === me || isCrew(part, me);

/** What became of a part in the plan, if anything. */
export const linkState = ({ haul, haulState, crewState }) => haul && (crewState ?? (haul.crew ? null : haulState)) || null;

/** Whether the player only flies along on a mission, also if they had the part themselves before. */
export const isAlong = (mission) => Boolean(partOf(mission)?.crew) || linkState(mission) === "joined";

const flying = (missions, id) => missions.filter((mission) => partOf(mission)?.id === id);
const isIn = (missions, id, part) => missions.some((mission) => partOf(mission)?.id === id && partOf(mission).part === part);

/** Whether the whole of this haul must stay out of the plan. */
function inForce(plan, id) {
  const record = plan.hauls?.[id];
  return Boolean(record?.posted && !record.closed) || flying(plan.missions, id).length > 0;
}

function contractIds(plan, id) {
  const record = plan.hauls?.[id];
  return new Set([record?.contract?.id, record?.log, ...flying(plan.missions, id).map(({ contract }) => contract)].filter(Boolean));
}

const knownHauls = (plan) => [...new Set([...Object.keys(plan.hauls ?? {}), ...plan.missions.map((mission) => partOf(mission)?.id).filter(Boolean)])];

/** The contracts of the game that the plan has only parts of, so that the log doesn't bring in the whole. */
export function coveredContracts(plan) {
  return new Set(knownHauls(plan).filter((id) => inForce(plan, id)).flatMap((id) => [...contractIds(plan, id)]));
}

/** Whether the game tracks a contract that the plan has only parts of. */
export function coversTracked(plan, key) {
  return knownHauls(plan).some((id) => inForce(plan, id) && plan.hauls?.[id]?.tracked === key);
}

/** In how many parts each place is, to know whether news about it can only mean this one. */
function placeCounts(parts, key) {
  const counts = {};
  for (const part of parts) {
    for (const id of new Set(part[key].map(({ place }) => place.id))) counts[id] = (counts[id] ?? 0) + 1;
  }
  return counts;
}

function recordOf(haul, server, prior = {}) {
  return {
    ...prior, title: haul.title, contract: haul.contract ?? null, server,
    pickups: placeCounts(haul.parts, "pickups"), deliveries: placeCounts(haul.parts, "deliveries"),
  };
}

/** The stops of a part as a mission has them, each place once. */
export function stopsFromPart({ pickups, deliveries }) {
  const merged = (stops) => [...grouped(stops, ({ place }) => place.id)].map(([location, same]) => {
    const cargo = [...grouped(same.flatMap((stop) => stop.cargo), ({ commodity }) => lower(commodity)).values()].map((entries) => {
      const amount = sumKnown(entries.map((entry) => entry.amount ?? null));
      return { commodity: entries[0].commodity, amount, unit: amount === null ? null : "SCU" };
    });
    return { location, completed: same.every(({ done }) => done), ...(cargo.length ? { cargo } : {}) };
  });
  const [from, to] = [merged(pickups), merged(deliveries)];
  const left = to.map(({ location, cargo }) => ({ location, cargo: new Map((cargo ?? []).map(({ commodity, amount }) => [lower(commodity), amount])) }));
  for (const { place, cargo, boxes } of pickups) {
    // Boxes that don't match the amount would hide some of the cargo.
    if (!boxes?.length || cargo.length !== 1 || boxes.some(({ count }) => count > MAX_BOXES)) continue;
    const { commodity, amount } = cargo[0];
    if (boxesScu(boxes) !== (amount ?? boxesScu(boxes))) continue;
    const key = lower(commodity);
    const having = left.filter((stop) => stop.cargo.has(key));
    const enough = having.filter((stop) => stop.cargo.get(key) === null || stop.cargo.get(key) >= boxesScu(boxes));
    const target = left.length === 1 ? left[0] : enough.find((stop) => stop.cargo.get(key) === boxesScu(boxes)) ?? (enough.length === 1 ? enough[0] : null);
    if (target?.cargo.get(key)) target.cargo.set(key, target.cargo.get(key) - boxesScu(boxes));
    const stop = from.find(({ location }) => location === place.id);
    (stop.boxes ??= []).push({ commodity, counts: Object.fromEntries(boxes.map(({ size, count }) => [size, count])), delivery: target?.location ?? null });
  }
  return { pickups: from, deliveries: to };
}

/** What a mission of this plan is called, so that two parts of a haul can be told apart. */
export const partTitle = (haul, index) => haul.parts.length < 2 ? haul.title :
  plain(haul.title, TITLE_LENGTH - 20) + " (part " + (index + 1) + " of " + haul.parts.length + ")";

const isLogged = (stop) => Boolean(stop.loggedComplete);

/** The missions that are the whole of a haul: one, or its trips. Each has the stops that count for all of it. */
function wholesOf(plan, id) {
  const record = plan.hauls?.[id] ?? {};
  const ids = contractIds(plan, id);
  const isWhole = (mission) => !partOf(mission) && !mission.log?.ended && (ids.has(mission.log?.id) ||
    record.original?.id === mission.id || Boolean(record.tracked) && mission.telemetry?.key === record.tracked && !mission.log?.id);
  const wholes = plan.missions.filter((mission) => !mission.part && isWhole(mission)).map((mission) => ({ mission, missions: [mission] }));
  for (const [key, original] of Object.entries(plan.splits ?? {})) {
    const trips = plan.missions.filter(({ part }) => part?.of === key);
    if (trips.length && !trips.some(partOf) && isWhole({ ...original, id: key })) wholes.push({ mission: original, missions: trips, split: key });
  }
  return wholes;
}

/** Whether some of what was loaded at a stop may still have to be delivered. Without knowing what it is, it may. */
function isOnTheWay(mission, { location, boxes }) {
  if (!mission.deliveries.length) return true;
  const open = mission.deliveries.filter(({ completed }) => !completed)
    .map((stop) => ({ location: stop.location, cargo: cargoForStop(mission, "delivery", stop.location) }));
  if (!open.length) return false;
  const boxed = (boxes ?? []).filter(({ commodity }) => commodity);
  const loose = cargoForStop(mission, "pickup", location).filter(({ commodity }) => !boxed.some((entry) => lower(entry.commodity) === lower(commodity)));
  const loaded = [...boxed, ...loose];
  return !loaded.length || loaded.some(({ commodity, delivery }) => delivery ? open.some((stop) => stop.location === delivery) :
    !commodity || open.some(({ cargo }) => !cargo.length || cargo.some((entry) => !entry.commodity || lower(entry.commodity) === lower(commodity))));
}

/** The pickups of a whole mission whose cargo the player has aboard, in none of the parts in the plan. */
function strayPickups(plan, id, { missions }) {
  const mine = places(flying(plan.missions, id).flatMap(({ pickups }) => pickups));
  return [...new Set(missions.flatMap((mission) => mission.pickups.filter((stop) =>
    stop.completed && !isLogged(stop) && !mine.has(stop.location) && isOnTheWay(mission, stop))).map(({ location }) => location))];
}

/** Whether news of the game about a place of a haul is about this mission's stop, whoever flew there. */
const concerns = (record, mission, role, location) => role === "delivery" || !mission.part && record?.pickups?.[location] === 1;

/** Take the whole of a haul out of the plan, and what is done on it over to the parts. */
function fold(plan, id, { missions, split }) {
  const record = plan.hauls?.[id];
  const gone = new Set(missions);
  const next = plan.missions.filter((mission) => !gone.has(mission)).map((mission) => {
    if (partOf(mission)?.id !== id || mission.log?.ended) return mission;
    const changes = {};
    for (const [role, key] of ROLES) {
      changes[key] = mission[key].map((stop) => {
        const copies = missions.flatMap((whole) => whole[key].filter(({ location }) => location === stop.location));
        if (!copies.length || !copies.every(({ completed }) => completed)) return stop;
        if (!copies.some(isLogged)) return stop.completed ? stop : { ...stop, completed: true };
        return logged(record, mission, role, stop);
      });
    }
    return changes.pickups.every((stop, index) => stop === mission.pickups[index]) &&
      changes.deliveries.every((stop, index) => stop === mission.deliveries[index]) ? mission : { ...mission, ...changes };
  });
  const { [split ?? ""]: dropped, ...splits } = plan.splits ?? {};
  return { ...plan, missions: next, splits: split ? splits : plan.splits };
}

/** A stop that the game says is done. That counts once, so that the player can undo it. */
function logged(record, mission, role, stop) {
  if (isLogged(stop) || !concerns(record, mission, role, stop.location)) return stop;
  return { ...stop, completed: true, loggedComplete: true };
}

/** The contract of a haul that wasn't made from one of the game's. */
const ownContract = (id) => "haul-" + id;

/** Mark the contracts of a haul as removed, so that a page of an older version doesn't import them again either. */
function keepOut(plan, id) {
  // One that is still in the plan, since the player has to answer something first, isn't removed.
  const ids = [...contractIds(plan, id)].filter((it) => it !== ownContract(id) && !plan.dismissed.includes(it) &&
    ![...plan.missions, ...Object.values(plan.splits ?? {})].some((mission) => mission.log?.id === it));
  return ids.length ? { ...plan, dismissed: [...plan.dismissed, ...ids] } : plan;
}

/** Whether the player posted this haul, from the mission that it has saved. */
const isPosted = (plan, id) => Boolean(plan.hauls?.[id]?.posted && plan.hauls[id].original);

const isUndone = (plan, id) => [...plan.missions, ...Object.values(plan.splits ?? {})].some(({ undone }) => undone?.includes(id));

/** Drop what another device still has of a haul whose mission was put back. What was picked up of it stays so. */
function dropUndone(plan, id) {
  const record = plan.hauls?.[id];
  const parts = flying(plan.missions, id);
  if (!record && !parts.length) return plan;
  const loaded = places(parts.flatMap(({ pickups }) => pickups).filter((stop) => stop.completed && record?.pickups?.[stop.location] === 1));
  const { [id]: gone, ...hauls } = plan.hauls ?? {};
  return {
    ...plan, hauls,
    missions: plan.missions.filter((mission) => !parts.includes(mission)).map((mission) => !mission.undone?.includes(id) ? mission :
      { ...mission, pickups: mission.pickups.map((stop) => loaded.has(stop.location) && !stop.completed ? { ...stop, completed: true } : stop) }),
    splits: Object.fromEntries(Object.entries(plan.splits ?? {}).filter(([, mission]) => partOf(mission)?.id !== id)),
  };
}

/**
 * Keep a haul either whole or in parts. Runs on every device after a merge, so it only does what is certain: a whole
 * mission with cargo aboard that none of the parts has stays, and the player is asked about it.
 */
export function tidyHauls(plan) {
  if (!plan.hauls && !plan.missions.some(partOf) && !Object.values(plan.splits ?? {}).some(partOf)) return plan;
  let next = plan;
  // Trips that a page of an older version made don't say what they are part of.
  const missions = next.missions.map((mission) => {
    const original = mission.part && !partOf(mission) && next.splits?.[mission.part.of];
    if (!original || !partOf(original)) return mission;
    return { ...mission, ...(original.haul ? { haul: original.haul } : { kept: original.kept }), contract: mission.contract ?? original.contract };
  });
  if (missions.some((mission, index) => mission !== next.missions[index])) next = { ...next, missions };
  for (const id of knownHauls(next)) {
    if (isUndone(next, id)) {
      next = dropUndone(next, id);
      continue;
    }
    const wholes = wholesOf(next, id);
    if (inForce(next, id)) {
      for (const whole of wholes) if (!strayPickups(next, id, whole).length) next = fold(next, id, whole);
      next = keepOut(next, id);
    } else {
      const record = next.hauls[id];
      // A cancelled haul can still be put back, and a delivered one has yet to be paid.
      if (isPosted(next, id) && !record.ended && !wholes.length && (record.closed === "cancelled" || record.delivered && !record.paid)) continue;
      const { [id]: gone, ...hauls } = next.hauls;
      next = { ...next, hauls };
    }
  }
  return next;
}

/**
 * A part's mission with what is done as the community has it. Others may have marked what it says, or for another holder
 * of the part, and that isn't the player's to tell. What their own game says is.
 */
function asTold(mission, part) {
  const told = stopsFromPart(part);
  return { ...mission, ...Object.fromEntries(ROLES.map(([, key]) => [key, (mission[key] ?? []).map(({ tickAgain, ...stop }) => {
    const theirs = told[key].find(({ location }) => location === stop.location);
    return { ...stop, completed: Boolean(theirs?.completed || stop.completed && isDoneInGame(mission, stop)) };
  })])) };
}

/**
 * Put the parts that the player holds, or is in the crew of, into the plan, and take out the whole contract. `plan` is {missions, splits,
 * hauls, dismissed}, `parts` limits it to some of them, and `original` is the mission they were made from.
 * `force` also takes out a whole mission with cargo aboard that isn't in the parts, once the player said so. One that
 * the player has just posted always leaves, since what is aboard was posted as theirs.
 */
export function putParts(plan, haul, { me, server, newId, parts = null, original = null, log = null, force = Boolean(original) }) {
  const held = haul.parts.map((part, index) => ({ part, index })).filter(({ part }) =>
    isFlying(part, me) && part.claim && (!parts || parts.includes(part.id)));
  const prior = plan.hauls?.[haul.id];
  const record = recordOf(haul, server, prior);
  if (original) Object.assign(record, { posted: true, original });
  if (original?.telemetry?.key) record.tracked = original.telemetry.key;
  if (log) record.log = log;
  const contract = record.log ?? haul.contract?.id ?? ownContract(haul.id);
  let next = { ...plan, hauls: { ...plan.hauls, [haul.id]: record } };
  // A whole one from the game may have become part of the plan since.
  const before = wholesOf(next, haul.id);
  const at = Math.min(...before.map(({ missions }) => plan.missions.indexOf(missions[0])), plan.missions.length);
  const source = original ?? before[0]?.mission;
  if (!record.tracked && before[0]?.mission.telemetry?.key) record.tracked = before[0].mission.telemetry.key;
  const added = [];
  let missions = next.missions;
  let splits = next.splits;
  const link = ({ kept, haulState, crewState, reward, ...mission }, { id, claim, holder }) => {
    if (holder?.id !== me) {
      // The reward is for whoever the game pays, and not for the crew. They may still get the part themselves.
      if (reward != null) record.reward = reward;
      return { ...mission, haul: { id: haul.id, part: id, claim, server, crew: true } };
    }
    return { ...mission, ...(reward != null && { reward }), haul: { id: haul.id, part: id, claim, server } };
  };
  for (const { part, index } of held) {
    if (isIn(missions, haul.id, part.id)) {
      const isOfPart = (mission) => partOf(mission)?.id === haul.id && partOf(mission).part === part.id;
      const holds = part.holder?.id === me;
      // Marks belong to a claim. Only who has the part again after having had it goes on with their own. What became of a
      // part is only known on its trips, and not on the whole of it.
      const goesOn = missions.filter(isOfPart).every((mission) => {
        const was = partOf(mission);
        return holds ? !was.crew : was.claim === part.claim && !linkState(mission);
      });
      const relink = (mission) => {
        if (!isOfPart(mission)) return mission;
        const linked = link(holds && partOf(mission).crew ? { ...mission, reward: mission.reward ?? record.reward } : mission, part);
        return goesOn ? linked : asTold(linked, part);
      };
      missions = missions.map(relink);
      splits = Object.fromEntries(Object.entries(splits ?? {}).map(([key, mission]) => [key, relink(mission)]));
    } else {
      added.push({
        ...link({ id: newId(), title: partTitle(haul, index), ...stopsFromPart(part), reward: source?.reward ?? (part.holder?.id === me ? record.reward : null) }, part),
        included: true, followObjective: false, contract, ...(source?.run ? { run: source.run } : {}),
      });
    }
  }
  next = { ...next, missions: missions.toSpliced(at, 0, ...added), splits };
  for (const whole of before) if (force || !strayPickups(next, haul.id, whole).length) next = fold(next, haul.id, whole);
  return { plan: keepOut(next, haul.id), added: added.map(({ id }) => id) };
}

/** The pickups whose cargo would leave the plan with the whole contract, if only these parts came into it. */
export function strayCargo(plan, haul, parts, { me = null, server = null } = {}) {
  const held = { ...haul, parts: haul.parts.map((part) => parts.includes(part.id) ? { ...part, holder: { id: me }, claim: "x" } : { ...part, holder: null, claim: null }) };
  const next = { ...plan, hauls: { ...plan.hauls, [haul.id]: recordOf(haul, server, plan.hauls?.[haul.id]) } };
  const wholes = wholesOf(next, haul.id);
  const { missions } = putParts({ ...plan, missions: [...flying(plan.missions, haul.id)], splits: {} }, held, { me, server, newId: () => "x" }).plan;
  return [...new Set(wholes.flatMap((whole) => strayPickups({ ...next, missions }, haul.id, whole)))];
}

/** Other hauls whose parts of the same contract are in the plan. Theirs may be the same cargo. */
export function sameContractHauls(plan, haul) {
  const id = haul.contract?.id;
  return id ? knownHauls(plan).filter((other) => other !== haul.id && flying(plan.missions, other).length && contractIds(plan, other).has(id))
    .map((other) => plan.hauls?.[other]?.title ?? "") : [];
}

/** Take a part out of the plan, or keep it there as a mission of the player's own. */
export function dropPart(plan, id, part, { keep = false } = {}) {
  const matches = (mission) => partOf(mission)?.id === id && partOf(mission).part === part;
  if (keep) {
    const loosen = (mission) => {
      if (!matches(mission)) return mission;
      const { haul, haulState, crewState, ...rest } = mission;
      const { server = null, crew } = partOf(mission);
      return { ...rest, kept: { id, part, server, ...(crew && { crew }) } };
    };
    return { ...plan, missions: plan.missions.map(loosen), splits: Object.fromEntries(Object.entries(plan.splits ?? {}).map(([key, mission]) => [key, loosen(mission)])) };
  }
  return tidyHauls({
    ...plan, missions: plan.missions.filter((mission) => !matches(mission)),
    splits: Object.fromEntries(Object.entries(plan.splits ?? {}).filter(([, mission]) => !matches(mission))),
  });
}

/** Keep a part in the plan that the player has just left the crew of, until they decide about it. */
export const loseCrew = (plan, id, part) => ({
  ...plan, missions: plan.missions.map((mission) => mission.haul?.id === id && mission.haul.part === part ? { ...mission, crewState: "freed" } : mission),
});

/** Whether cargo of a part is on the player's ship, as far as the plan knows. */
export function hasCargoAboard(missions) {
  return missions.some((mission) => mission.pickups.some(({ completed }) => completed) && !mission.deliveries.every(({ completed }) => completed));
}

export const missionsOfPart = (plan, id, part) => plan.missions.filter((mission) => partOf(mission)?.id === id && partOf(mission).part === part);

/**
 * Put the mission back that a haul was made from, once that is closed. `newId` gives it another key, or posting it
 * again would only find the closed one. Refuses when some of its cargo is on the way and some isn't.
 */
export function restoreWhole(plan, id, haul, newId) {
  const record = plan.hauls?.[id];
  if (!record?.original) return { plan, reason: "The mission isn't saved any more." };
  const own = flying(plan.missions, id);
  const original = structuredClone(record.original);
  for (const [, key] of ROLES) {
    for (const stop of original[key] ?? []) {
      if (stop.completed) continue;
      const done = haul.parts.flatMap((part) => {
        const mine = own.filter((mission) => partOf(mission).part === part.id);
        const stops = mine.length ? mine.flatMap((mission) => mission[key]).filter(({ location }) => location === stop.location).map(({ completed }) => completed) :
          part[key].filter(({ place }) => place.id === stop.location).map((it) => it.done);
        return stops.map(Boolean);
      });
      if (!done.includes(true)) continue;
      if (done.includes(false)) return { plan, reason: "Some of this haul's cargo has been moved and some hasn't, so the mission can't be put back as a whole. Parts of yours stay in your plan." };
      stop.completed = true;
    }
  }
  original.postKey = newId();
  // The mission earns under the ID it always had, so whatever the haul brought isn't counted again.
  const { reward } = postedWhole(plan, id);
  if (reward != null) original.reward = reward;
  original.undone = [...original.undone ?? [], id];
  const ids = contractIds(plan, id);
  const at = own.length ? plan.missions.indexOf(own[0]) : plan.missions.length;
  const rest = plan.missions.filter((mission) => !own.includes(mission) && mission.id !== original.id && !(original.log?.id && mission.log?.id === original.log.id));
  const { [id]: gone, ...hauls } = plan.hauls;
  const splits = Object.fromEntries(Object.entries(plan.splits ?? {}).filter(([, mission]) => partOf(mission)?.id !== id));
  return { plan: { missions: rest.toSpliced(at, 0, original), splits, hauls, dismissed: plan.dismissed.filter((it) => !ids.has(it)) }, reason: null };
}

/**
 * Bring the plan in line with what the community says, as far as that is certain: whether each part is still the
 * player's, and which of their own hauls are closed. It also finishes a posting whose answer never arrived.
 * `news` is {state, me, server, open, closed, mine}. `before` is the answer before that: another tab may put a part
 * into the plan before the news knows of it, so nothing counts as lost until two answers in a row say so.
 */
export function followNews(plan, news, newId, before = news) {
  if (news?.state !== "ready") return plan;
  let next = plan;
  for (const haul of news.mine) {
    const poster = haul.poster?.id === news.me && !haul.closed_at;
    if (!poster || next.hauls?.[haul.id]) continue;
    const probe = { ...next, hauls: { ...next.hauls, [haul.id]: recordOf(haul, news.server) } };
    const whole = haul.contract && wholesOf(probe, haul.id).find(({ split }) => !split);
    // One that was put back once is only posted again by the player.
    if (whole && !whole.mission.postKey) next = putParts(next, haul, { me: news.me, server: news.server, newId, original: whole.mission, log: haul.contract.id, force: false }).plan;
  }
  const back = new Map(); // Parts whose crew the player is in again, as the community has them.
  const missions = next.missions.map((mission) => {
    if (!mission.haul || mission.haul.server !== news.server) return mission;
    const state = partState(mission.haul, news);
    if (state === undefined || state === linkState(mission)) return mission;
    if (state && (before?.state !== "ready" || before.server !== news.server || partState(mission.haul, before) !== state)) return mission;
    const { crewState, ...rest } = mission;
    if (mission.haul.crew || state === "joined") {
      if (state) return { ...rest, crewState: state };
      const part = news.mine.find(({ id }) => id === mission.haul.id).parts.find(({ id }) => id === mission.haul.part);
      back.set(partKey(mission), part);
      return asTold(rest, part);
    }
    const { haulState, ...linked } = rest;
    return state ? { ...linked, haulState: state } : linked;
  });
  if (missions.some((mission, index) => mission !== next.missions[index])) next = { ...next, missions };
  if (back.size) {
    next = { ...next, splits: Object.fromEntries(Object.entries(next.splits ?? {}).map(([id, whole]) =>
      [id, back.has(partKey(whole)) ? asTold(whole, back.get(partKey(whole))) : whole])) };
  }
  for (const [id, record] of Object.entries(next.hauls ?? {})) {
    if (record.server !== news.server) continue;
    const outcome = closedAs(id, news);
    if (!outcome || outcome === record.closed || record.closed && outcome !== "gone") continue;
    // A closed haul stays closed, but one that isn't there may only be too new.
    if (outcome === "gone" && !(before?.state === "ready" && before.server === news.server && closedAs(id, before) === "gone")) continue;
    const { closed_at: at } = [...news.mine, ...news.closed].find((haul) => haul.id === id) ?? {};
    next = { ...next, hauls: { ...next.hauls, [id]: { ...record, closed: outcome, ...(outcome === "delivered" && { delivered: at }) } } };
  }
  return next === plan ? plan : tidyHauls(next);
}

/** Whether it is the game, and not only the player, that says a stop is done. */
export const isDoneInGame = (mission, stop) => isLogged(stop) || mission.log?.ended === "complete";

/** Whether a stop is still to be marked again, see followMarks. */
export const isTickDue = (plan, server) => [...plan.missions, ...Object.values(plan.splits ?? {})]
  .some((mission) => (mission.haul?.server ?? server) === server && stopsOf(mission).some(({ tickAgain }) => tickAgain));

/**
 * Take over the stops that were marked on another device or in a browser: `news.elsewhere` is
 * [{id, part, claim, pickups: {place: done}, deliveries}], on which the app and the community disagree although nothing
 * was done here. It has to go by the plan as it is here. Returns {plan, marks}, with
 * [{claim, title, role, location, done, logged, crew}] for what is new to this plan, where `crew` says that the part has one.
 *
 * The game has the last word. A stop that it says is done is only undone until the app has seen that, which is when an
 * answer doesn't list it any more. Being marked again then counts as this device's doing, so the community hears of it
 * as well. Otherwise the two would disagree for ever. Until then the stop has `tickAgain`, so that any page that shows
 * the plan can finish this, also if the one that began is closed.
 */
export function followMarks(plan, news) {
  const marks = new Map();
  if (news?.state !== "ready") return { plan, marks: [] };
  let changed = false;
  /** `whole` for what a mission was before it was split, on which nothing is marked that wasn't. */
  const follow = (mission, whole, mark = () => {}) => {
    const { haul } = mission;
    if (haul && haul.server !== news.server) return mission;
    const entry = haul && news.elsewhere?.find(({ id, part, claim }) => id === haul.id && part === haul.part && claim === haul.claim);
    let next = mission;
    for (const [role, key] of ROLES) {
      const stops = (mission[key] ?? []).map((stop) => {
        const { tickAgain, ...rest } = stop;
        const told = entry?.[key]?.[stop.location];
        if (typeof told === "boolean" && told !== Boolean(stop.completed) && !(whole && told)) {
          mark(role, stop, told);
          return { ...rest, completed: told, ...!told && isDoneInGame(mission, stop) && { tickAgain: true } };
        }
        // Somebody may have marked it meanwhile, and what is done after that is theirs.
        return !tickAgain || told === false && !stop.completed ? stop : { ...rest, completed: true };
      });
      if (stops.some((stop, index) => stop !== mission[key][index])) next = { ...next, [key]: stops };
    }
    changed ||= next !== mission;
    return next;
  };
  const missions = plan.missions.map((mission) => follow(mission, false, (role, stop, done) => {
    const { haul: { id, part, claim }, title } = mission;
    const logged = !done && isDoneInGame(mission, stop);
    // Every trip of a part has a stop of its own there, which is one for the community.
    const key = JSON.stringify([claim, role, stop.location]);
    const crew = Boolean(news.mine?.find((it) => it.id === id)?.parts.find((it) => it.id === part)?.crew?.length);
    if (!marks.has(key) || logged) marks.set(key, { claim, title: title.replace(/ \(trip \d+ of \d+\)$/, ""), role, location: stop.location, done, logged, ...crew && { crew } });
  }));
  // What was done before a mission was split stays done when its trips are joined, unless that is undone there too.
  const splits = Object.fromEntries(Object.entries(plan.splits ?? {}).map(([id, whole]) => [id, follow(whole, true)]));
  return { plan: changed ? { ...plan, missions, splits } : plan, marks: [...marks.values()] };
}

/** How a haul ended: "delivered", "cancelled", "gone" after it was deleted, or nothing while it is open. */
function closedAs(id, { mine, open, closed }) {
  const haul = [...mine, ...open, ...closed].find((it) => it.id === id);
  return !haul ? "gone" : !haul.closed_at ? "" : haul.outcome === "delivered" ? "delivered" : "cancelled";
}

/**
 * What became of a part: null while the player has it or is in its crew as the plan says, "again" if they have it under
 * another claim, and "joined" if they are in the crew of another holder. Undefined when it isn't known.
 */
function partState({ id, part, claim }, news) {
  const outcome = closedAs(id, news);
  if (outcome) return outcome;
  const { me, mine, open } = news;
  const haul = mine.find((it) => it.id === id);
  // Every open haul with a part of the player's, or one whose crew they are in, is among theirs.
  if (!haul) return open.some((it) => it.id === id && (it.mine > 0 || it.crewed > 0)) ? undefined : "freed";
  const held = haul.parts.find((it) => it.id === part);
  return !held || !isFlying(held, me) ? "freed" : held.claim === claim ? null : held.holder?.id === me ? "again" : "joined";
}

const UNSEEN = " Nobody sees what you do here until you go on with it.";
const STATES = {
  freed: "This part of the haul was freed, so somebody else can claim it now.",
  again: "This part was freed and you hold it again." + UNSEEN,
  joined: "You're in the crew of this part now." + UNSEEN,
  delivered: "The haul was closed as delivered.",
  cancelled: "The haul was cancelled.",
  gone: "The haul isn't in the community any more.",
};

const CREW_STATES = {
  ...STATES,
  freed: "You aren't in the crew of this part any more.",
  again: "You hold this part yourself now." + UNSEEN,
  joined: "You're in the crew of this part again." + UNSEEN,
};

/** That cargo of a part is aboard. With a crew, it may be somebody else who marked it. */
export const aboardText = (crewed) => crewed ? "Cargo of it is marked as picked up" : "You marked cargo of it as picked up";

/** What the player has to know about a part in the plan, if anything. */
export function partNote(mission) {
  const state = linkState(mission);
  const text = state && (mission.haul.crew ? CREW_STATES : STATES)[state];
  if (!text || state === "delivered" && allDone(mission)) return "";
  const aboard = hasCargoAboard([mission]) ? " " + aboardText(mission.haul.crew) + "." : "";
  const goesOn = state === "again" || state === "joined";
  // See putParts.
  const told = goesOn && (mission.haul.crew || state === "joined") && stopsOf(mission).some(({ completed }) => completed) ? " Its stops are marked as in the community then." : "";
  return text + aboard + told + (goesOn ? "" : " Keep it in your plan if you still fly it.");
}

/** Whether one of the game's whole contracts could be a haul that has another ID, or none. */
function looksLike(record, mission, definition) {
  if (record.log || !record.pickups || !sameTitle(record.title, mission.title)) return false;
  const theirs = record.contract?.definition;
  const known = definition ?? mission.telemetry?.definition;
  if (theirs && known && lower(theirs) !== lower(known)) return false;
  const stops = ROLES.map(([, key]) => [places(mission[key]), new Set(Object.keys(record[key]))]);
  const open = Boolean(mission.log?.needsReview);
  return stops.some(([here]) => here.size) && stops.every(([here, there]) => [...here].every((id) => there.has(id)) && (open || here.size === there.size));
}

/**
 * What to ask about a mission that may be the whole of a haul the plan has parts of: {haul, title, stray} or null.
 * `stray` lists pickups with cargo aboard that isn't in the parts; without any, it isn't certain that it is the same
 * contract. Until this is answered the mission stays off the route, or its cargo would be planned twice.
 */
export function wholeQuestion(plan, mission, definition = null) {
  if (partOf(mission) || mission.log?.ended) return null;
  const contract = mission.part ? plan.splits?.[mission.part.of] : mission;
  for (const id of knownHauls(plan)) {
    if (!inForce(plan, id)) continue;
    // A page of an older version can lose the record of a haul, but not the missions of it.
    const record = plan.hauls?.[id] ?? { title: flying(plan.missions, id)[0].title };
    const whole = wholesOf(plan, id).find(({ missions }) => missions.includes(mission));
    if (whole) return { haul: id, title: record.title, stray: strayPickups(plan, id, whole) };
    if (contract && !contract.apart?.includes(id) && looksLike(record, contract, definition)) return { haul: id, title: record.title, stray: [] };
  }
  return null;
}

/** Answer that question: it is the same contract, so that only the parts stay, or it is another one. */
export function answerWhole(plan, mission, id, same) {
  const whole = mission.part?.of;
  if (!same) {
    const set = (it) => ({ ...it, apart: [...it.apart ?? [], id] });
    if (whole) return { ...plan, splits: { ...plan.splits, [whole]: set(plan.splits[whole]) } };
    return { ...plan, missions: plan.missions.map((it) => it.id === mission.id ? set(it) : it) };
  }
  const contract = whole ? plan.splits[whole] : mission;
  const log = contract.log?.id;
  const record = { ...plan.hauls?.[id] };
  if (log) record.log = log;
  if (contract.telemetry?.key) record.tracked = contract.telemetry.key;
  let next = {
    ...plan, hauls: { ...plan.hauls, [id]: record },
    missions: log ? plan.missions.map((it) => partOf(it)?.id === id ? { ...it, contract: log } : it) : plan.missions,
  };
  const missions = next.missions.filter((it) => whole ? it.part?.of === whole : it.id === mission.id);
  return keepOut(fold(next, id, { missions, split: whole }), id);
}

/** Take over which stops the game says are done, and that a contract ended. `log` is {hauls, ended}. */
export function followLog(plan, { hauls, ended }) {
  const outcomes = new Map(ended.map(({ id, outcome }) => [id, lower(outcome) || "ended"]));
  const open = new Map(hauls.map((haul) => [haul.id, haul]));
  const missions = plan.missions.map((mission) => {
    const haul = partOf(mission) && !mission.log?.ended && !mission.part && open.get(mission.contract);
    if (!haul) return mission;
    const record = plan.hauls?.[partOf(mission).id];
    let changed = false;
    const stops = Object.fromEntries(ROLES.map(([role, key]) => [key, mission[key].map((stop) => {
      const markers = haul[key].filter(({ location }) => location === stop.location);
      const next = markers.length && markers.every(({ completed }) => completed) ? logged(record, mission, role, stop) : stop;
      changed ||= next !== stop;
      return next;
    })]));
    return changed ? { ...mission, ...stops } : mission;
  });
  let records = plan.hauls;
  for (const [id, record] of Object.entries(plan.hauls ?? {})) {
    const known = [...contractIds(plan, id)];
    const contract = known.find((it) => outcomes.has(it) || open.has(it));
    const outcome = outcomes.get(contract);
    // The log knowing it proves that this is the game's own ID of it.
    const log = record.log ?? contract;
    if (outcome && record.ended !== outcome || log !== record.log) records = { ...records, [id]: { ...record, log, ...(outcome ? { ended: outcome } : {}) } };
  }
  const changed = records !== plan.hauls || missions.some((mission, index) => mission !== plan.missions[index]);
  return { plan: changed ? { ...plan, missions, hauls: records } : plan, changed };
}

/** The player's own open hauls whose contract ended in the game: [{id, outcome}] to close them with. */
export function haulsToClose(plan, news) {
  if (news?.state !== "ready") return [];
  return news.mine.filter((haul) => haul.poster?.id === news.me && !haul.closed_at && plan.hauls?.[haul.id]?.server === news.server && plan.hauls[haul.id].ended)
    .map(({ id }) => ({ id, outcome: plan.hauls[id].ended === "complete" ? "delivered" : "cancelled" }));
}

/* Earnings.
 *
 * Who accepted a contract is paid for all of it, so a mission that the player posted earns once: when the community
 * has the haul as delivered, or for one of the game's contracts when the game says so. The parts that the player flies
 * of it earn nothing by themselves. Nor does a part that they only fly along with as crew, unless the game pays them
 * for its contract, and then it is that amount. Each function here returns {earnings, missions, hauls}: the earnings, and the IDs
 * of the missions and hauls to mark as paid. */

/** What a haul of the player's own earns as: the mission it was made from, under the same ID as if it was put back. */
function postedWhole(plan, id) {
  const { original, log, reward: saved } = plan.hauls[id];
  // Its parts show the reward, so it can have been corrected in one of them.
  const reward = flying(plan.missions, id).map((mission) => mission.reward).find((typed) => typed != null && typed !== original.reward) ?? saved ?? original.reward;
  return { id: original.id, title: original.title, reward, ...(log && { log: { id: log } }) };
}

/** What is told of a mission's reward. The game pays a contract as a whole, whoever flies which part or trip of it. */
export const rewardText = (mission) => mission.reward && !isAlong(mission) ? formatAmount(mission.reward) + " aUEC" + (mission.part || partOf(mission) ? " for the whole contract" : "") : "";

const missionIds = (missions) => missions.map(({ id }) => id);

/** Whether the parts in the plan are all there is of a haul. */
function isAllOfIt(plan, id) {
  return ROLES.every(([, key]) => Object.entries(plan.hauls[id][key]).every(([place, count]) =>
    new Set(flying(plan.missions, id).filter((mission) => places(mission[key]).has(place)).map((mission) => partOf(mission).part)).size >= count));
}

/** Whether the player only flew along, in the crew of a haul that isn't theirs. */
const isOnlyCrew = (plan, mission) => isAlong(mission) && !isPosted(plan, partOf(mission).id);

/** Missions that the player has just finished by hand. Contracts from the game wait for the game to close them. */
export function payFinished(plan, earnings, ids, at) {
  const paid = { earnings, missions: [], hauls: [], entries: [] };
  for (const mission of plan.missions.filter(({ id }) => ids.includes(id))) {
    if (mission.paid || isOnlyCrew(plan, mission) || isPaidByGame(plan, mission) || !allDone(mission)) continue;
    const part = partOf(mission);
    const trips = plan.missions.filter((other) => part ? other.contract === mission.contract && !isOnlyCrew(plan, other) : other.part && other.part.of === mission.part?.of);
    if (!trips.every(allDone)) continue;
    const posted = part && isPosted(plan, part.id);
    // Once nobody else can deliver the rest, only a player who flew all of it is paid.
    if (posted && !(["cancelled", "gone"].includes(plan.hauls[part.id].closed) && isAllOfIt(plan, part.id))) continue;
    const earns = posted ? postedWhole(plan, part.id) : mission;
    paid.earnings = recordCompleted(paid.earnings, earns, { at, earned: null });
    paid.missions.push(mission.id);
    paid.entries.push(earningId(earns));
  }
  return paid;
}

/**
 * Parts with a stop that was marked on another device. `claims` are remembered for as long as the page is open: what is
 * still missing may have been done on a third one, whose plan arrives later. A mission that was paid isn't paid again.
 */
export const payMarked = (plan, earnings, claims, at) =>
  payFinished(plan, earnings, missionIds(plan.missions.filter(({ haul }) => haul && claims.has(haul.claim))), at);

/** The player's own hauls that were delivered. One of the game's contracts waits for the game, unless the haul is deleted first. */
export function payDelivered(plan, earnings) {
  const paid = { earnings, missions: [], hauls: [] };
  for (const [id, record] of Object.entries(plan.hauls ?? {})) {
    if (!isPosted(plan, id) || !record.delivered || record.paid || record.log && record.closed !== "gone") continue;
    paid.earnings = recordCompleted(paid.earnings, postedWhole(plan, id), { at: record.delivered, earned: null });
    paid.missions.push(...missionIds(flying(plan.missions, id)));
    paid.hauls.push(id);
  }
  return paid;
}

/** Contracts that the game closed: [{id, outcome, at, earned}]. The pay can show up in the balance a little later than the contract. */
export function payEnded(plan, earnings, ended, now) {
  const paid = { earnings, missions: [], hauls: [] };
  const record = (mission, { at, earned }) => { paid.earnings = recordCompleted(paid.earnings, mission, { at: at ?? now, earned: earned ?? null }); };
  for (const { id, outcome, at, earned } of ended) {
    if (lower(outcome) !== "complete") continue;
    const all = plan.missions.filter((mission) => mission.log?.id === id || mission.contract === id);
    const trips = all.filter((mission) => !isOnlyCrew(plan, mission));
    const entry = paid.earnings.find((it) => it.id === id);
    const better = entry && entry.source !== "entered" && earned != null && entry.amount !== earned;
    const own = Object.keys(plan.hauls ?? {}).find((haul) => isPosted(plan, haul) && plan.hauls[haul].log === id && !plan.hauls[haul].paid);
    if (own) {
      record(postedWhole(plan, own), { at, earned });
      paid.hauls.push(own);
    } else if (!trips.length && all.length) {
      if (!(earned > 0) || all.some((mission) => mission.paid) && !better) continue;
      const { reward, ...flown } = all[0];
      record(flown, { at, earned });
    } else if (!trips.length) {
      // The mission was removed before its pay was known.
      if (better) record({ title: entry.title, log: { id } }, { at: entry.at, earned });
      continue;
    } else if (trips.some((mission) => mission.paid) && !better) continue;
    else record(trips[0], { at, earned });
    paid.missions.push(...missionIds(all));
  }
  return paid;
}

/** Whether the game's log will tell when this mission is done and paid, so that ticking its stops isn't enough. */
export function isPaidByGame(plan, mission) {
  const part = partOf(mission);
  return Boolean(mission.log || (part ? plan.hauls?.[part.id]?.log : mission.contract));
}

/** Parts that the player holds or is in the crew of, but that aren't in this plan, such as those claimed on another computer. */
export function missingParts(plan, haul, me) {
  return haul.closed_at ? [] : haul.parts.filter((part) => isFlying(part, me) && part.claim && !isIn(plan.missions, haul.id, part.id));
}

/**
 * What to offer of the hauls in the news: [{claim, haul, part, title, number, parts, crew}], for parts that still have to
 * be flown, where `crew` tells that somebody else holds it. `newest(id)` is the newest that is known of a haul.
 */
export function strayParts(plan, { mine, me }, newest) {
  return mine.map(({ id }) => newest(id)).flatMap((haul) => {
    // The answer to a posting got lost, and the mission is still whole. Posting it again puts that right, but with a
    // part beside it, its cargo would be in the plan twice.
    if (haul.poster?.id === me && !plan.hauls?.[haul.id] && plan.missions.some((mission) => !partOf(mission) && postTitle(mission) === haul.title)) return [];
    return missingParts(plan, haul, me).filter((part) => partProgress(part) !== "delivered")
      .map((part) => ({ claim: part.claim, haul: haul.id, part: part.id, title: haul.title, number: haul.parts.indexOf(part) + 1, parts: haul.parts.length, crew: part.holder?.id !== me }));
  });
}

const capital = (text) => text[0].toUpperCase() + text.slice(1);

/** Whether the player was in the crew of a part without holding it, and now has nothing to do with it. */
const lostSeat = (part, next, me) => isCrew(part, me) && part.holder?.id !== me && !(next && isFlying(next, me));

/** What the player can do to a haul that would be news if others did it. A part is given back or freed by either. */
export const ownDoing = {
  close: (haul) => "close " + haul,
  free: (haul, part) => "free " + haul + " " + part,
  unseat: (haul, part, account) => "unseat " + haul + " " + part + " " + account,
};

const canCompare = (before, after) => before?.state === "ready" && after?.state === "ready" && before.me === after.me && before.server === after.server;

/** Open hauls whose crew the player isn't in any more. The news says nothing else about them, so why has to be looked up. */
export const lostCrews = (before, after, own = new Set()) => !canCompare(before, after) ? [] : before.mine.filter((haul) => !haul.closed_at && closedAs(haul.id, after) === "" &&
  !after.mine.some(({ id }) => id === haul.id) && haul.parts.some((part) => lostSeat(part, null, after.me) && !own.has(ownDoing.unseat(haul.id, part.id, after.me)))).map(({ id }) => id);

/**
 * What others did with the hauls that concern the player, in words, from two answers after each other. `newest(id)` is
 * the newest that is known of a haul, for those in lostCrews. `own` is what the player did there themselves, see ownDoing.
 */
export function haulNews(before, after, newest = () => null, own = new Set()) {
  if (!canCompare(before, after)) return [];
  const { me } = after;
  return before.mine.filter((haul) => !haul.closed_at).flatMap((was) => {
    const posted = was.poster?.id === me;
    const freed = ({ id }) => own.has(ownDoing.free(was.id, id));
    const holds = was.parts.some((part) => part.holder?.id === me && !freed(part));
    /** Whether somebody else ended the player's seat. */
    const unseatedBy = (part, next) => lostSeat(part, next, me) && !freed(part) && !own.has(ownDoing.unseat(was.id, part.id, me));
    const outcome = closedAs(was.id, after);
    if (outcome === "gone") return ["The haul " + was.title + " isn't there any more."];
    if (outcome && own.has(ownDoing.close(was.id))) return [];
    if (outcome) return ["The haul " + was.title + (outcome === "delivered" ? " was delivered." : " was cancelled.")];
    const several = was.parts.length > 1;
    /** They may have left on another device, so nobody is named. */
    const unseated = (part, next, index) => {
      const name = several ? "part " + (index + 1) + " of " + was.title : "the haul " + was.title;
      return next && next.holder?.id !== part.holder?.id ? capital(name) + " was given back or freed, so you aren't in its crew any more." :
        "You aren't in the crew of " + name + " any more.";
    };
    const now = after.mine.find(({ id }) => id === was.id);
    if (!now) {
      const seen = newest(was.id);
      const parts = seen?.version > was.version ? seen.parts : [];
      return [...holds ? ["Your part of " + was.title + " was freed."] : [],
        ...was.parts.flatMap((part, index) => unseatedBy(part, null) ? [unseated(part, parts.find(({ id }) => id === part.id), index)] : [])];
    }
    return was.parts.flatMap((part, index) => {
      const next = now.parts.find(({ id }) => id === part.id);
      if (!next) return [];
      const name = (several ? "part " + (index + 1) + " of " : "") + was.title;
      if (part.holder?.id === me && !(next.holder?.id !== me && freed(part))) {
        if (next.holder?.id !== me) return ["Your " + (several ? name : "part of " + name) + " was freed."];
        // With another claim, the part was given up and claimed anew, and that has a crew of its own.
        if (next.claim !== part.claim) return [];
        const others = (crew, than) => (crew ?? []).filter(({ id }) => !than?.some((it) => it.id === id));
        return [
          ...others(next.crew, part.crew).map(({ name: who, role }) => who + " joined your crew for " + name + " (" + roleText(role).toLowerCase() + ")."),
          ...others(part.crew, next.crew).filter(({ id }) => !own.has(ownDoing.unseat(was.id, part.id, id))).map(({ name: who }) => who + " isn't in your crew for " + name + " any more."),
        ];
      }
      if (unseatedBy(part, next)) return [unseated(part, next, index)];
      if (!posted || next.holder?.id === me) return [];
      if (next.holder && next.holder.id !== part.holder?.id) return [next.holder.name + " claimed " + name + "."];
      if (part.holder && !next.holder) return freed(part) ? [] : [capital(name) + " is free again."];
      if (next.holder && partProgress(next) === "delivered" && partProgress(part) !== "delivered") return [next.holder.name + " delivered " + name + "."];
      return [];
    });
  });
}

/** Whether a part fits a ship by itself: true, false, or null when its cargo isn't known well enough. */
export function partFits(ship, part) {
  const mission = { id: "part", ...stopsFromPart(part) };
  const { lots, unresolved } = cargoLots([mission]);
  if (!lots.length && allDone(mission)) return true;
  const amount = sum(lots.map((lot) => lot.amount));
  if (amount > ship.capacity) return false;
  if (unresolved.length || !lots.length) return null;
  const actions = ROLES.flatMap(([action, key]) => mission[key].filter(({ completed }) => !completed).map(({ location }) => ({ mission: 0, action, location })));
  return !buildLoadingPlan(ship, lots, [{ number: 1, actions }]).unassigned.length;
}

/** Why a part doesn't fit a ship: {text, trips} where `trips` says whether several would do. Null if it fits or that isn't known. */
export function fitProblem(ship, part) {
  if (partFits(ship, part) !== false) return null;
  const largest = Math.max(0, ...part.pickups.flatMap(({ boxes }) => boxes).map(({ size }) => size));
  return ship.bays.every(({ max_container_scu: max }) => max && largest > max) ? { text: "Your " + ship.name + " can't take its " + largest + " SCU boxes.", trips: false } :
    { text: "It doesn't fit your " + ship.name + " in one trip.", trips: true };
}

/* Free parts that suit the player.
 *
 * `free` is [{haul, title, poster, number, of, part}] as the community gives it, and `route` what is planned to be flown:
 * {ship, start, end, stops}, where `stops` lists the places that are still to be visited. All of this stays here. */

const wantedPlaces = (part, key) => part[key].filter(({ done }) => !done).map(({ place }) => place.id);

/**
 * How a part goes with the route: {here, extra}, where `extra` lists the places that it adds, which are none or one, and
 * `here` tells that something is picked up where the player is, which is no extra stop. If nothing is planned, that has
 * to be so for all of it. Null if it is further away than that.
 */
function wayTo(part, { start, end, stops }) {
  const [from, to] = [wantedPlaces(part, "pickups"), wantedPlaces(part, "deliveries")];
  if (!stops.size) return from.length && from.every((id) => id === start) ? { here: true, extra: [] } : null;
  const here = from.some((id) => id === start && !stops.has(id));
  const extra = [...new Set([...from.filter((id) => !stops.has(id) && id !== start), ...to.filter((id) => !stops.has(id) && id !== end)])];
  return extra.length < 2 ? { here, extra } : null;
}

/** Whether the plan seems to have the whole contract of a part already. Its stops are on the route for that reason only. */
function isPlanned(missions, title, part) {
  const wanted = [...wantedPlaces(part, "pickups"), ...wantedPlaces(part, "deliveries")];
  return missions.some((mission) => {
    if (partOf(mission) || mission.log?.ended || !sameTitle(title, String(mission.title).replace(/ \(trip \d+ of \d+\)$/, ""))) return false;
    const own = places(stopsOf(mission));
    return wanted.every((id) => own.has(id));
  });
}

/**
 * The free parts near the route, the best first: no extra stop, then one, each as the community has them in order. Without
 * a look at their cargo, which takes longer. `knows(place)` tells whether the map has a place.
 */
export function nearParts(free, route, { me, missions, knows }) {
  const way = { ...route, stops: new Set(route.stops) };
  return free.flatMap((it) => {
    const { part, poster, title } = it;
    if (poster?.id === me || part.holder || ![...part.pickups, ...part.deliveries].every(({ place }) => knows(place.id))) return [];
    const found = wayTo(part, way);
    return found && !isIn(missions, it.haul, part.id) && !isPlanned(missions, title, part) ? [{ ...it, ...found }] : [];
  }).sort((a, b) => a.extra.length - b.extra.length);
}

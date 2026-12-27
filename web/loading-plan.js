import { packCrates, validatePlacements } from "./crate-fit.js";

const actionKey = (mission, action, location) => JSON.stringify([mission, action, location]);
const placementSize = ({ dimensions }) => dimensions?.width * dimensions?.height * dimensions?.length;

function lotCrates(lot) {
  return lot.boxes.flatMap(({ size, count }) => Array.from({ length: count }, (_, index) => ({
    id: JSON.stringify([lot.id, size, index]), scu: size,
  })));
}

// Bay corrections ("pins") say where the player put a lot, or wants it to go:
// {[lotId]: [{bay, amount}]} for loose SCU, {[lotId]: [{bay, counts: {"8": 2}}]} for boxes.

const boxList = (boxes) => boxes.map(({ size, count }) => count + " x " + size + " SCU").join(", ");
const bayName = (bay) => bay.name ?? bay.id;

/** Read one lot's pins against the lot and the bays' own limits, ignoring all other cargo. */
function checkPin(ship, lot, pin) {
  if (!Array.isArray(pin) || new Set(pin.map((entry) => entry?.bay)).size !== pin.length) {
    return { reason: "The saved bay correction can't be read." };
  }
  const isBoxed = Boolean(lot.boxes?.length);
  const crates = isBoxed ? lotCrates(lot) : [];
  const totals = new Map();
  const spaces = [];
  for (const entry of pin) {
    const bay = ship.bays.find(({ id }) => id === entry?.bay);
    if (!bay) return { reason: "This ship doesn't have that bay." };
    if (!isBoxed) {
      if (!Number.isSafeInteger(entry.amount) || entry.amount <= 0) {
        return { reason: "The correction needs a whole SCU amount for each bay." };
      }
      if (entry.amount > bay.capacity) {
        return { reason: bayName(bay) + " only holds " + bay.capacity + " SCU." };
      }
      spaces.push({ bay: bay.id, amount: entry.amount });
      continue;
    }
    const counts = Object.entries(entry.counts ?? {});
    if (!counts.length || counts.some(([, count]) => !Number.isSafeInteger(count) || count <= 0 || count > crates.length)) {
      return { reason: "The correction needs box counts for each bay." };
    }
    for (const [size, count] of counts) totals.set(Number(size), (totals.get(Number(size)) ?? 0) + count);
    const amount = counts.reduce((sum, [size, count]) => sum + Number(size) * count, 0);
    spaces.push({ bay: bay.id, amount, counts: Object.fromEntries(counts) });
  }
  if (!isBoxed) {
    const total = spaces.reduce((sum, { amount }) => sum + amount, 0);
    return total === lot.amount ? { spaces } :
      { reason: "The correction covers " + total + " SCU but this cargo is " + lot.amount + " SCU." };
  }
  if (totals.size !== lot.boxes.length || lot.boxes.some(({ size, count }) => totals.get(size) !== count)) {
    return { reason: "The corrected boxes don't match this cargo (" + boxList(lot.boxes) + ")." };
  }
  for (const space of spaces) {
    const bay = ship.bays.find(({ id }) => id === space.bay);
    const boxes = Object.entries(space.counts).flatMap(([size, count]) => Array.from({ length: count },
      (_, index) => ({ id: size + ":" + index, scu: Number(size) })));
    if (space.amount > bay.capacity || packCrates({ ...ship, bays: [bay] }, boxes).unplaced.length) {
      return { reason: "Those boxes don't fit in " + bayName(bay) + "." };
    }
  }
  return { spaces };
}

const intersects = (a, b) => a.bayId === b.bayId && a.gridIndex === b.gridIndex &&
  ["x", "y", "z"].every((axis, index) => {
    const side = ["width", "height", "length"][index];
    return a.position[axis] < b.position[axis] + b.dimensions[side] &&
      b.position[axis] < a.position[axis] + a.dimensions[side];
  });
const clearOf = (placements, taken) => placements.every((item) => taken.every((other) => !intersects(item, other)));
const overlapping = (a, b) => a.from < b.to && b.from < a.to;

/**
 * Turn occupied space into stand-in crates for packCrates. Pinned lots that are never aboard
 * together may share cells, so a box overlapping an earlier one is broken into its free 1 SCU cells.
 */
function obstacles(placements) {
  const crates = [];
  const blocks = [];
  const add = (placement, scu) => {
    const crateId = "taken:" + crates.length;
    crates.push({ id: crateId, scu });
    blocks.push({ ...placement, crateId });
  };
  for (const placement of placements) {
    if (clearOf([placement], blocks)) {
      add(placement, placementSize(placement));
      continue;
    }
    const { position, dimensions } = placement;
    for (let x = position.x; x < position.x + dimensions.width; x++) {
      for (let y = position.y; y < position.y + dimensions.height; y++) {
        for (let z = position.z; z < position.z + dimensions.length; z++) {
          const cell = { ...placement, position: { x, y, z },
            dimensions: { width: 1, height: 1, length: 1 }, rotated: false };
          if (clearOf([cell], blocks)) add(cell, 1);
        }
      }
    }
  }
  return { crates, placements: blocks };
}

/** The most SCU of pinned cargo a bay holds at any moment of a stay. */
function pinnedPeak(held, bayId, stay) {
  const moments = [stay.from, ...held.map(({ from }) => from).filter((from) => from > stay.from && from < stay.to)];
  return Math.max(0, ...moments.map((moment) => held
    .filter(({ from, to }) => from <= moment && moment < to)
    .flatMap(({ spaces }) => spaces)
    .reduce((sum, space) => sum + (space.bay === bayId ? space.amount : 0), 0)));
}

/**
 * Give pinned lots their places before anything else is stowed. `entries` hold a lot, its checked
 * pin and its stay (the route positions it is aboard for); `previous` is where lots were before.
 */
function planPins(ship, entries, previous) {
  const placed = [];
  const failed = [];
  const spacesBefore = (id) => Object.hasOwn(previous, id) && Array.isArray(previous[id]) ? previous[id] : [];
  const positionsBefore = (id) => spacesBefore(id).flatMap((space) => space?.placements ?? []);
  const largest = ({ lot }) => Math.max(0, ...(lot.boxes ?? []).map(({ size }) => size));
  const ordered = [...entries].sort((a, b) => Number(b.lot.aboard) - Number(a.lot.aboard) ||
    Number(positionsBefore(b.lot.id).length > 0) - Number(positionsBefore(a.lot.id).length > 0) ||
    a.from - b.from || largest(b) - largest(a));
  const pinnedIds = new Set(entries.map(({ lot }) => lot.id));
  // Where unpinned cargo already sits is worth keeping clear when there is room to.
  const settled = Object.keys(previous).filter((id) => !pinnedIds.has(id)).flatMap(positionsBefore)
    .filter((item) => item?.position && item?.dimensions);

  function pack(entry) {
    const { lot } = entry;
    const together = placed.filter((other) => overlapping(entry, other));
    const positions = (rows) => rows.flatMap(({ spaces }) => spaces.flatMap((space) => space.placements ?? []));
    const needed = positions(together);
    const tiers = [[...positions(placed), ...settled], positions(placed), needed];
    const before = positionsBefore(lot.id);
    const unused = lot.boxes?.length ? lotCrates(lot) : [];
    const spaces = [];
    for (const space of entry.spaces) {
      const bay = ship.bays.find(({ id }) => id === space.bay);
      const full = { reason: "There is no room left in " + bayName(bay) + " when this cargo is aboard." };
      if (space.amount > bay.capacity - pinnedPeak(placed, bay.id, entry)) return full;
      if (!space.counts) {
        spaces.push({ bay: bay.id, amount: space.amount });
        continue;
      }
      const wasHere = new Set(before.filter((item) => item?.bayId === bay.id).map((item) => item.crateId));
      const crates = Object.entries(space.counts).flatMap(([size, count]) => {
        const chosen = unused.filter(({ scu }) => scu === Number(size))
          .sort((a, b) => Number(wasHere.has(b.id)) - Number(wasHere.has(a.id))).slice(0, count);
        for (const crate of chosen) unused.splice(unused.indexOf(crate), 1);
        return chosen;
      });
      const wanted = new Set(crates.map(({ id }) => id));
      const preferred = before.filter((item) => item?.bayId === bay.id && wanted.has(item.crateId));
      let placements = null;
      for (const tier of tiers) {
        const taken = obstacles(tier.filter((item) => item.bayId === bay.id));
        const result = packCrates({ ...ship, bays: [bay] }, [...taken.crates, ...crates],
          [...taken.placements, ...preferred]);
        const mine = result.placements.filter((item) => wanted.has(item.crateId));
        if (mine.length === crates.length && clearOf(mine, needed)) {
          placements = mine;
          break;
        }
      }
      if (!placements) return full;
      spaces.push({ bay: bay.id, amount: space.amount, placements });
    }
    return { spaces };
  }

  for (const entry of ordered) {
    const { spaces, reason } = pack(entry);
    if (spaces) placed.push({ ...entry, spaces });
    else failed.push({ entry, reason });
  }
  return { placed, failed };
}

/** Which of the pinned lots can be planned, with their stays, and which pins make no sense. */
function pinEntries(ship, lots, spans, pins) {
  const entries = [];
  const ignored = [];
  for (const lot of lots) {
    const pin = pins && Object.hasOwn(pins, lot.id) ? pins[lot.id] : null;
    if (pin == null || (Array.isArray(pin) && !pin.length) || !spans.has(lot.id)) continue;
    const { spaces, reason } = checkPin(ship, lot, pin);
    if (spaces) entries.push({ lot, spaces, ...spans.get(lot.id) });
    else ignored.push({ lot, reason });
  }
  return { entries, ignored };
}

/**
 * Whether the whole lot could be pinned to each bay, given the other pins. Unpinned cargo doesn't
 * count against a bay because the planner moves it out of the way. Returns [{bay, fits, reason?}].
 */
export function pinOptions(ship, lot, loading, pins = {}) {
  const { lots, spans, previous } = loading?.pinContext ?? { lots: [], spans: new Map(), previous: {} };
  const others = pinEntries(ship, lots.filter((other) => other.id !== lot.id), spans, pins).entries;
  const baseline = spans.has(lot.id) && planPins(ship, others, previous).placed.map((entry) => entry.lot.id);
  return ship.bays.map((bay) => {
    const whole = lot.boxes?.length ?
      { bay: bay.id, counts: Object.fromEntries(lot.boxes.map(({ size, count }) => [size, count])) } :
      { bay: bay.id, amount: lot.amount };
    const { spaces, reason } = checkPin(ship, lot, [whole]);
    if (!spaces) return { bay: bay.id, fits: false, reason };
    if (!baseline) return { bay: bay.id, fits: true };
    const trial = planPins(ship, [...others, { lot, spaces, ...spans.get(lot.id) }], previous);
    const failure = trial.failed.find(({ entry }) => entry.lot.id === lot.id);
    if (failure) return { bay: bay.id, fits: false, reason: failure.reason };
    if (trial.failed.some(({ entry }) => baseline.includes(entry.lot.id))) {
      return { bay: bay.id, fits: false, reason: "Other cargo you placed in " + bayName(bay) + " would no longer fit." };
    }
    return { bay: bay.id, fits: true };
  });
}

/** The stretch of the route, counted in actions, during which each lot is aboard. */
function lotSpans(lots, visits) {
  const at = new Map();
  visits.flatMap((visit) => visit.actions).forEach((action, index) => {
    const key = actionKey(action.mission, action.action, action.location);
    if (!at.has(key)) at.set(key, index);
  });
  const spans = new Map();
  for (const lot of lots) {
    const from = lot.aboard ? -1 : at.get(actionKey(lot.mission, "pickup", lot.pickup));
    if (from === undefined) continue;
    const to = at.get(actionKey(lot.mission, "delivery", lot.delivery)) ?? Infinity;
    spans.set(lot.id, { from, to: to > from ? to : Infinity });
  }
  return spans;
}

export function loadingForAction(plan, action) {
  return plan?.actions.get(actionKey(action.mission, action.action, action.location)) ?? [];
}

export function loadingLayoutForAction(plan, action) {
  return plan?.layouts.get(actionKey(action.mission, action.action, action.location)) ?? {
    target: [], context: [], unpositioned: [], unpositionedContext: [],
  };
}

/**
 * Decide which bay every lot goes in along the route. `previous` is where cargo sat before and
 * `pins` is where the player says it is or wants it; pinned lots are placed first and stay put.
 * Pins that can't apply are listed in `ignoredPins`; a pinned lot whose bay is full when it is
 * collected is left in `unassigned` with `pinned: true` rather than moved.
 */
export function buildLoadingPlan(ship, lots, visits, previous = {}, pins = {}) {
  const bays = ship.bays.map((bay) => ({ ...bay, used: 0, loads: new Map() }));
  const assignments = new Map();
  const actions = new Map();
  const layouts = new Map();
  const deliveredAt = new Map();
  const unassigned = [];
  const pickupLots = new Map();
  const deliveryLots = new Map();

  function index(map, key, lot) {
    if (!map.has(key)) map.set(key, []);
    map.get(key).push(lot);
  }

  for (const visit of visits) {
    for (const action of visit.actions) {
      if (action.action === "delivery") {
        deliveredAt.set(actionKey(action.mission, "delivery", action.location), visit.number);
      }
    }
  }
  for (const lot of lots) {
    const pickup = actionKey(lot.mission, "pickup", lot.pickup);
    const delivery = actionKey(lot.mission, "delivery", lot.delivery);
    if (!lot.aboard) index(pickupLots, pickup, lot);
    if (lot.delivery) index(deliveryLots, delivery, lot);
  }

  const spans = lotSpans(lots, visits);
  const { entries, ignored: ignoredPins } = pinEntries(ship, lots, spans, pins);
  const { placed, failed } = planPins(ship, entries, previous);
  const held = new Map(placed.map((entry) => [entry.lot.id, entry]));
  // A planned lot whose pinned bay is full waits for the player instead of going somewhere else.
  const waiting = new Set();
  for (const { entry: { lot }, reason } of failed) {
    if (lot.aboard) ignoredPins.push({ lot, reason });
    else waiting.add(lot.id);
  }
  // The route position being loaded, which starts before the first action.
  let now = -1;

  const stayOf = (lot) => ({ from: now, to: spans.get(lot.id)?.to ?? Infinity });
  const heldDuring = (stay, bayId) => placed.filter((entry) => overlapping(stay, entry) &&
    !bays.find(({ id }) => id === bayId).loads.has(entry.lot.id))
    .flatMap(({ spaces }) => spaces.filter((space) => space.bay === bayId));

  /** Room for other cargo over a whole stay, keeping pinned cargo's space free until it comes. */
  function freeIn(bay, stay) {
    let used = bay.used;
    for (const [id, load] of bay.loads) if (held.has(id)) used -= load.amount;
    return bay.capacity - used - pinnedPeak(placed, bay.id, stay);
  }

  function reserve(lot, spaces) {
    assignments.set(lot.id, spaces);
    for (const { bay, amount, placements } of spaces) {
      const bin = bays.find(({ id }) => id === bay);
      bin.used += amount;
      bin.loads.set(lot.id, { lot, amount, placements });
    }
  }

  function packedContents(candidateBays) {
    const placements = candidateBays.flatMap((bay) => [...bay.loads.values()]
      .flatMap((load) => load.placements ?? []));
    return { placements, crates: placements.map((item) => ({ id: item.crateId, scu: placementSize(item) })) };
  }

  function restore(lot) {
    const spaces = Object.hasOwn(previous, lot.id) ? previous[lot.id] : null;
    if (!Array.isArray(spaces) || !spaces.length ||
        new Set(spaces.map((space) => space?.bay)).size !== spaces.length) return false;
    let total = 0;
    for (const space of spaces) {
      const bay = bays.find(({ id }) => id === space?.bay);
      if (!bay || !Number.isSafeInteger(space.amount) || space.amount <= 0 ||
          space.amount > freeIn(bay, stayOf(lot))) return false;
      total += space.amount;
    }
    if (total !== lot.amount) return false;
    if (lot.boxes?.length) {
      if (spaces.some((space) => !Array.isArray(space.placements) ||
          space.placements.some((item) => item?.bayId !== space.bay) ||
          space.placements.reduce((sum, item) => sum + placementSize(item), 0) !== space.amount)) return false;
      const saved = spaces.flatMap((space) => space.placements);
      const crates = lotCrates(lot);
      const active = packedContents(bays);
      const taken = spaces.flatMap(({ bay }) => heldDuring(stayOf(lot), bay))
        .flatMap((space) => space.placements ?? []);
      if (saved.length !== crates.length || !validatePlacements(ship, [...active.crates, ...crates],
        [...active.placements, ...saved]).valid || !clearOf(saved, taken)) return false;
    } else if (spaces.some((space) => space.placements?.length)) return false;
    reserve(lot, spaces);
    return true;
  }

  function packLot(lot, available) {
    const crates = lotCrates(lot);
    const stay = stayOf(lot);
    // Loose cargo has no positions, so a bay holding any can't take positioned boxes.
    const eligible = available.map(({ bay }) => bay)
      .filter((bay) => [...bay.loads.values(), ...heldDuring(stay, bay.id)].every((load) => load.placements?.length));
    const candidateSets = [...eligible.map((bay) => [bay]), eligible];
    const wanted = new Set(crates.map(({ id }) => id));
    for (const candidateBays of candidateSets) {
      if (candidateBays.reduce((sum, bay) => sum + freeIn(bay, stay), 0) < lot.amount) continue;
      const active = packedContents(candidateBays);
      const reserved = candidateBays.flatMap((bay) => heldDuring(stay, bay.id)).flatMap((space) => space.placements);
      const taken = obstacles([...active.placements, ...reserved]);
      const result = packCrates({ ...ship, bays: candidateBays }, [...taken.crates, ...crates], taken.placements);
      if (result.unplaced.length ||
          !clearOf(result.placements.filter((item) => wanted.has(item.crateId)), reserved)) continue;
      const byBay = new Map();
      for (const placement of result.placements) {
        if (!wanted.has(placement.crateId)) continue;
        const space = byBay.get(placement.bayId) ?? { bay: placement.bayId, amount: 0, placements: [] };
        space.amount += placementSize(placement);
        space.placements.push(placement);
        byBay.set(space.bay, space);
      }
      if ([...byBay.values()].reduce((sum, space) => sum + space.amount, 0) === lot.amount) {
        return [...byBay.values()];
      }
    }
    return null;
  }

  function load(lot, visit) {
    const stay = stayOf(lot);
    const free = bays.reduce((sum, bay) => sum + freeIn(bay, stay), 0);
    if (lot.amount > free) {
      unassigned.push({ lot, visit, shortfall: lot.amount - free });
      return;
    }

    const group = (bay, shipment) => {
      if (!bay.loads.size) return 1;
      return [...bay.loads.values()].every(({ lot: existing }) =>
        existing.mission === shipment.mission && existing.delivery === shipment.delivery &&
        existing.commodity === shipment.commodity) ? 0 : 2;
    };
    const available = bays.filter((bay) => freeIn(bay, stay) > 0)
      .map((bay) => ({ bay, free: freeIn(bay, stay), group: group(bay, lot) }))
      .sort((a, b) => Number(b.free >= lot.amount) - Number(a.free >= lot.amount) ||
        a.group - b.group || (a.free >= lot.amount ? a.free - b.free : b.free - a.free));
    if (lot.boxes?.length) {
      const spaces = packLot(lot, available);
      if (spaces) reserve(lot, spaces);
      else {
        const largest = Math.max(...lot.boxes.map(({ size }) => size));
        const tooLarge = bays.every((bay) => bay.max_container_scu && largest > bay.max_container_scu);
        unassigned.push({ lot, visit, reason: tooLarge ?
          largest + " SCU boxes exceed the ship’s bay limits." :
          "No fit found on available grids. Check bay space and any cargo with unknown box sizes." });
      }
      return;
    }
    let remaining = lot.amount;
    const spaces = [];
    for (const entry of available) {
      const amount = Math.min(remaining, entry.free);
      spaces.push({ bay: entry.bay.id, amount });
      remaining -= amount;
      if (!remaining) break;
    }
    reserve(lot, spaces);
  }

  function unload(lot) {
    const spaces = assignments.get(lot.id) ?? [];
    for (const { bay, amount } of spaces) {
      const bin = bays.find(({ id }) => id === bay);
      bin.used -= amount;
      bin.loads.delete(lot.id);
    }
  }

  function positionedLoads(exclude = new Set()) {
    return bays.flatMap(({ id, loads }) => [...loads.values()]
      .filter(({ lot }) => !exclude.has(lot.id))
      .flatMap(({ lot, placements }) => (placements ?? [])
        .map((placement) => ({ lot, bay: id, placement }))));
  }

  function layout(rows) {
    const targetIds = new Set(rows.map(({ lot }) => lot.id));
    const target = positionedLoads().filter(({ lot }) => targetIds.has(lot.id));
    const unpositionedContext = bays.flatMap(({ id, loads }) => [...loads.values()]
      .filter(({ lot, placements }) => !targetIds.has(lot.id) && !placements?.length)
      .map(({ lot, amount }) => ({ lot, spaces: [{ bay: id, amount }] })));
    return {
      target,
      context: positionedLoads(targetIds),
      unpositioned: rows.filter(({ spaces }) => !spaces.length ||
        spaces.some((space) => !space.placements?.length)).map(({ lot, spaces }) => ({ lot, spaces })),
      unpositionedContext,
    };
  }

  // Fit everything collected in one go with the biggest boxes first, so small ones don't block their
  // space. The bays are then emptied again for the caller to fill in mission order.
  function assignPickups(batch, visit) {
    const largestBox = ({ boxes }) => Math.max(0, ...(boxes ?? []).map(({ size }) => size));
    const ordered = [...batch].sort((a, b) => largestBox(b) - largestBox(a));
    for (const lot of ordered) load(lot, visit);
    for (const lot of ordered) unload(lot);
  }

  const dropOrder = (lot) => deliveredAt.get(actionKey(lot.mission, "delivery", lot.delivery)) ?? Infinity;
  const aboard = lots.filter((lot) => lot.aboard).sort((a, b) => dropOrder(a) - dropOrder(b) || b.amount - a.amount);
  for (const lot of aboard) if (held.has(lot.id)) reserve(lot, held.get(lot.id).spaces);
  const boxesFirst = aboard.filter((lot) => !held.has(lot.id))
    .sort((a, b) => Number(Boolean(b.boxes?.length)) - Number(Boolean(a.boxes?.length)));
  const withoutPlacement = boxesFirst.filter((lot) => !restore(lot));
  for (const lot of withoutPlacement) load(lot, null);
  const onboard = bays.map(({ id, used, loads }) => ({ id, used, loads: [...loads.values()] }));
  const volume = () => bays.reduce((sum, bay) => sum + bay.used, 0);
  let peak = volume();
  // Planned pinned lots have their place already; it takes effect when the route collects them.
  for (const { lot, spaces } of placed) if (!lot.aboard) assignments.set(lot.id, spaces);
  let position = 0;

  for (const visit of visits) {
    for (const [step, action] of visit.actions.entries()) {
      now = position++;
      if (action.action === "pickup" && visit.actions[step - 1]?.action !== "pickup") {
        const rest = visit.actions.slice(step);
        const next = rest.findIndex((later) => later.action !== "pickup");
        assignPickups((next < 0 ? rest : rest.slice(0, next)).flatMap((pickup) =>
          pickupLots.get(actionKey(pickup.mission, "pickup", pickup.location)) ?? [])
          .filter((lot) => !held.has(lot.id) && !waiting.has(lot.id)), visit.number);
      }
      const key = actionKey(action.mission, action.action, action.location);
      const batches = (action.action === "pickup" ? pickupLots : deliveryLots).get(key) ?? [];
      const rows = [];
      for (const lot of batches) {
        if (action.action === "pickup") {
          const stuck = waiting.has(lot.id) && failed.find(({ entry }) => entry.lot.id === lot.id);
          if (stuck) unassigned.push({ lot, visit: visit.number, reason: stuck.reason, pinned: true });
          if (assignments.has(lot.id)) reserve(lot, assignments.get(lot.id));
          peak = Math.max(peak, volume());
        }
        rows.push({ lot, spaces: assignments.get(lot.id) ?? [], drop: deliveredAt.get(
          actionKey(lot.mission, "delivery", lot.delivery),
        ) });
      }
      if (action.action === "delivery") {
        layouts.set(key, layout(rows));
        for (const lot of batches) unload(lot);
      } else {
        layouts.set(key, layout(rows));
      }
      actions.set(key, rows);
    }
  }
  return { actions, assignments, onboard, unassigned, peak, layouts, ignoredPins,
    pinContext: { lots, spans, previous } };
}

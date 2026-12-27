import { packCrates, validatePlacements } from "./crate-fit.js";

const actionKey = (mission, action, location) => JSON.stringify([mission, action, location]);
const placementSize = ({ dimensions }) => dimensions?.width * dimensions?.height * dimensions?.length;

function lotCrates(lot) {
  return lot.boxes.flatMap(({ size, count }) => Array.from({ length: count }, (_, index) => ({
    id: JSON.stringify([lot.id, size, index]), scu: size,
  })));
}

export function loadingForAction(plan, action) {
  return plan?.actions.get(actionKey(action.mission, action.action, action.location)) ?? [];
}

export function loadingLayoutForAction(plan, action) {
  return plan?.layouts.get(actionKey(action.mission, action.action, action.location)) ?? {
    target: [], context: [], unpositioned: [], unpositionedContext: [],
  };
}

export function buildLoadingPlan(ship, lots, visits, previous = {}) {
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
          space.amount > bay.capacity - bay.used) return false;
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
      if (saved.length !== crates.length || !validatePlacements(ship, [...active.crates, ...crates],
        [...active.placements, ...saved]).valid) return false;
    } else if (spaces.some((space) => space.placements?.length)) return false;
    reserve(lot, spaces);
    return true;
  }

  function packLot(lot, available) {
    const crates = lotCrates(lot);
    const eligible = available.map(({ bay }) => bay)
      .filter((bay) => [...bay.loads.values()].every((load) => load.placements?.length));
    const candidateSets = [...eligible.map((bay) => [bay]), eligible];
    const wanted = new Set(crates.map(({ id }) => id));
    for (const candidateBays of candidateSets) {
      if (candidateBays.reduce((sum, bay) => sum + bay.capacity - bay.used, 0) < lot.amount) continue;
      const active = packedContents(candidateBays);
      const result = packCrates({ ...ship, bays: candidateBays }, [...active.crates, ...crates], active.placements);
      if (result.unplaced.length) continue;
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
    const free = bays.reduce((sum, bay) => sum + bay.capacity - bay.used, 0);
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
    const available = bays.filter((bay) => bay.used < bay.capacity)
      .map((bay) => ({ bay, free: bay.capacity - bay.used, group: group(bay, lot) }))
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
  const boxesFirst = [...aboard].sort((a, b) => Number(Boolean(b.boxes?.length)) - Number(Boolean(a.boxes?.length)));
  const withoutPlacement = boxesFirst.filter((lot) => !restore(lot));
  for (const lot of withoutPlacement) load(lot, null);
  const onboard = bays.map(({ id, used, loads }) => ({ id, used, loads: [...loads.values()] }));
  const volume = () => bays.reduce((sum, bay) => sum + bay.used, 0);
  let peak = volume();

  for (const visit of visits) {
    for (const [position, action] of visit.actions.entries()) {
      if (action.action === "pickup" && visit.actions[position - 1]?.action !== "pickup") {
        const rest = visit.actions.slice(position);
        const next = rest.findIndex((later) => later.action !== "pickup");
        assignPickups((next < 0 ? rest : rest.slice(0, next)).flatMap((pickup) =>
          pickupLots.get(actionKey(pickup.mission, "pickup", pickup.location)) ?? []), visit.number);
      }
      const key = actionKey(action.mission, action.action, action.location);
      const batches = (action.action === "pickup" ? pickupLots : deliveryLots).get(key) ?? [];
      const rows = [];
      for (const lot of batches) {
        if (action.action === "pickup") {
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
  return { actions, assignments, onboard, unassigned, peak, layouts };
}

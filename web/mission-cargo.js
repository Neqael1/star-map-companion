const ACTION_KEYS = {
  pickup: ["pickups", "pickup", "picked_up"],
  delivery: ["deliveries", "delivery", "delivered"],
};

export const BOX_SIZES = [1, 2, 4, 8, 16, 24, 32];
const MAX_BOXES_PER_SIZE = 1024;
const MAX_BOX_CARGO_SCU = 1_000_000;

export function normalizeBoxCounts(counts) {
  if (!counts || typeof counts !== "object" || Array.isArray(counts)) return {};
  const normalized = {};
  for (const size of BOX_SIZES) {
    const value = counts[String(size)];
    if (Number.isSafeInteger(value) && value > 0) {
      normalized[String(size)] = Math.min(value, MAX_BOXES_PER_SIZE);
    }
  }
  return normalized;
}

export function boxCargo(boxesOrCounts) {
  const entries = Array.isArray(boxesOrCounts) ? boxesOrCounts : [boxesOrCounts];
  let total = 0;
  for (const entry of entries) {
    const counts = normalizeBoxCounts(entry?.counts ?? entry);
    for (const [size, count] of Object.entries(counts)) {
      total += Number(size) * count;
      if (total >= MAX_BOX_CARGO_SCU) return MAX_BOX_CARGO_SCU;
    }
  }
  return total;
}

function normalizedBoxEntries(stop) {
  if (!Array.isArray(stop?.boxes)) return [];
  return stop.boxes.flatMap((box) => {
    const commodity = typeof box?.commodity === "string" && box.commodity.trim()
      ? box.commodity.trim()
      : null;
    const counts = normalizeBoxCounts(box?.counts);
    if (!commodity || !Object.keys(counts).length) return [];
    const delivery = typeof box.delivery === "string"
      ? box.delivery.trim() || null
      : typeof box.delivery?.location === "string" ? box.delivery.location : null;
    return [{ commodity, counts, delivery }];
  });
}

function aggregateBoxEntries(entries) {
  const byCommodity = new Map();
  for (const entry of entries) {
    const key = entry.commodity.toLocaleLowerCase();
    const prior = byCommodity.get(key) ?? { commodity: entry.commodity, counts: {}, delivery: entry.delivery };
    for (const [size, count] of Object.entries(entry.counts)) {
      prior.counts[size] = Math.min(MAX_BOXES_PER_SIZE, (prior.counts[size] ?? 0) + count);
    }
    byCommodity.set(key, prior);
  }
  return [...byCommodity.values()];
}

function stopsFor(mission, action) {
  const [plural, singular, legacyCompleted] = ACTION_KEYS[action] ?? [];
  if (!plural) return [];
  const stops = Array.isArray(mission?.[plural]) ? mission[plural] : [];
  if (stops.length) return stops;
  const location = mission?.[singular];
  return typeof location === "string" && location
    ? [{ location, completed: !!mission?.[legacyCompleted] }]
    : [];
}

function normalizeCargo(items) {
  if (!Array.isArray(items)) return [];
  return items.flatMap((item) => {
    if (!item || typeof item !== "object") return [];
    const commodity = typeof item.commodity === "string" && item.commodity.trim()
      ? item.commodity.trim()
      : null;
    const amount = item.amount == null || item.amount === "" ? null : Number(item.amount);
    const unit = typeof item.unit === "string" && item.unit.trim()
      ? item.unit.trim().toUpperCase()
      : null;
    if (!commodity && (!Number.isFinite(amount) || !unit)) return [];
    const progress = item.progress == null ? null : Number(item.progress);
    return [{
      commodity,
      amount: Number.isFinite(amount) && amount > 0 ? amount : null,
      unit,
      ...(progress !== null && Number.isFinite(progress) ? { progress } : {}),
    }];
  });
}

function cargoKey(item) {
  return item.commodity && item.unit
    ? `${item.commodity.toLocaleLowerCase()}\0${item.unit}`
    : null;
}

function aggregate(cargo) {
  const totals = new Map();
  for (const item of cargo) {
    const key = cargoKey(item);
    if (!key || !Number.isFinite(item.amount)) continue;
    const prior = totals.get(key);
    totals.set(key, prior
      ? { ...prior, amount: prior.amount + item.amount }
      : { ...item });
  }
  return [...totals.values()];
}

export function cargoForStop(mission, action, location) {
  const stops = stopsFor(mission, action);
  const stop = stops.find((item) => item?.location === location);
  if (!stop) return [];
  const boxes = action === "pickup" ? aggregateBoxEntries(normalizedBoxEntries(stop)) : [];
  const boxCargoByCommodity = new Map(boxes.map((entry) => [entry.commodity.toLocaleLowerCase(), {
    commodity: entry.commodity, amount: boxCargo(entry.counts), unit: "SCU",
  }]));
  const explicit = normalizeCargo(stop.cargo).filter((item) =>
    !item.commodity || !boxCargoByCommodity.has(item.commodity.toLocaleLowerCase()));
  if (boxes.length) return [...explicit, ...boxCargoByCommodity.values()];
  if (explicit.length) return explicit;

  const oppositeAction = action === "pickup" ? "delivery" : action === "delivery" ? "pickup" : null;
  if (!oppositeAction || stops.length !== 1) return [];
  const opposite = stopsFor(mission, oppositeAction);
  if (!opposite.length) return [];
  const known = opposite.map((counterpart) => normalizeCargo(counterpart.cargo));
  if (known.some((cargo) => !cargo.length || cargo.some((item) =>
    !item.commodity || !Number.isFinite(item.amount) || !item.unit))) return [];
  return aggregate(known.flat()).map(({ commodity, amount, unit }) => ({ commodity, amount, unit }));
}

function completeScu(item) {
  return Boolean(item.commodity) && item.unit === "SCU" && Number.isSafeInteger(item.amount) && item.amount > 0;
}

function groupCargo(mission, action, warn, known = new Set()) {
  const groups = new Map();
  for (const stop of stopsFor(mission, action)) {
    const cargo = cargoForStop(mission, action, stop.location);
    const ready = cargo.filter(completeScu);
    if (!stop.completed && !cargo.length && !known.has(stop.location)) warn("Its cargo is unknown. Enter the boxes to plan where they go.", stop.location);
    if (!stop.completed && cargo.length !== ready.length) {
      warn("Enter the commodity and quantity in whole SCU for bay assignments.", stop.location);
    }
    for (const item of aggregate(ready)) {
      const key = cargoKey(item);
      const partial = !stop.completed && ready.some((entry) => cargoKey(entry) === key && entry.progress > 0);
      if (partial) warn("Review cargo quantities at this partially completed stop.", stop.location);
      const group = groups.get(key) ?? [];
      group.push({ stop, item, partial });
      groups.set(key, group);
    }
  }
  return groups;
}

export function cargoLots(missions) {
  const lots = [];
  const unresolved = [];
  for (const [index, mission] of missions.entries()) {
    if (!mission) continue;
    const pickupStops = stopsFor(mission, "pickup");
    const deliveryStops = stopsFor(mission, "delivery");
    if (pickupStops.every(({ completed }) => completed) &&
        deliveryStops.length && deliveryStops.every(({ completed }) => completed)) continue;
    const id = String(mission.id ?? mission.uid ?? `mission-${index}`);
    const warn = (reason, location) => unresolved.push({ mission: index, reason, location });
    const add = (item, pickup, delivery) => {
      const source = pickup?.location ?? null;
      const destination = delivery?.location ?? null;
      lots.push({
        id: `${id}:${item.commodity.toLocaleLowerCase()}:${item.amount}:${source ?? "aboard"}:${destination ?? "no-delivery"}`,
        mission: index, commodity: item.commodity, amount: item.amount,
        pickup: source, delivery: destination, aboard: !pickup || Boolean(pickup.completed),
      });
    };

    const boxStops = pickupStops.flatMap((stop, stopIndex) => {
      const grouped = new Map();
      for (const entry of normalizedBoxEntries(stop)) {
        const key = `${entry.commodity.toLocaleLowerCase()}\0${entry.delivery ?? ""}`;
        const prior = grouped.get(key) ?? { commodity: entry.commodity, counts: {}, delivery: entry.delivery };
        for (const [size, count] of Object.entries(entry.counts)) {
          prior.counts[size] = Math.min(MAX_BOXES_PER_SIZE, (prior.counts[size] ?? 0) + count);
        }
        grouped.set(key, prior);
      }
      return [...grouped.values()].map((entry) => ({ stop, stopIndex, entry }));
    });
    const addBox = (stop, entry, destination) => {
      const amount = boxCargo(entry.counts);
      if (!amount) return;
      const boxes = BOX_SIZES.flatMap((size) => entry.counts[String(size)]
        ? [{ size, count: entry.counts[String(size)] }]
        : []);
      const source = stop.location ?? null;
      lots.push({
        id: `${id}:${entry.commodity.toLocaleLowerCase()}:${amount}:${source ?? "aboard"}:${destination?.location ?? "no-delivery"}`,
        mission: index, commodity: entry.commodity, amount,
        pickup: source, delivery: destination?.location ?? null,
        aboard: Boolean(stop.completed), boxes,
      });
    };

    const resolvedBoxes = [];
    for (const { stop, stopIndex, entry } of boxStops) {
      let destination = null;
      if (entry.delivery) {
        destination = deliveryStops.find((candidate) => candidate.location === entry.delivery) ?? null;
        if (!destination) {
          warn("Choose a delivery stop for " + entry.commodity + " that belongs to this mission.", stop.location);
          continue;
        }
      } else if (deliveryStops.length === 1) {
        destination = deliveryStops[0];
      } else if (deliveryStops.length > 1) {
        warn("Choose which delivery stop receives the " + entry.commodity + " boxes.", stop.location);
        continue;
      }
      if (destination?.completed) continue;
      const prior = resolvedBoxes.find((box) => box.stopIndex === stopIndex &&
        box.entry.commodity.toLocaleLowerCase() === entry.commodity.toLocaleLowerCase() &&
        box.destination?.location === destination?.location);
      if (prior) {
        for (const [size, count] of Object.entries(entry.counts)) {
          prior.entry.counts[size] = Math.min(MAX_BOXES_PER_SIZE, (prior.entry.counts[size] ?? 0) + count);
        }
      } else resolvedBoxes.push({ stop, stopIndex, entry: { ...entry, counts: { ...entry.counts } }, destination });
    }

    const pickups = groupCargo(mission, "pickup", warn);
    // Boxes entered at a pickup already say what their delivery receives.
    const boxedDeliveries = new Set(resolvedBoxes.map(({ destination }) => destination?.location));
    const deliveries = groupCargo(mission, "delivery", warn, boxedDeliveries);
    const boxSourceKeys = new Map();
    for (const { stop, entry } of boxStops) {
      const key = cargoKey({ commodity: entry.commodity, unit: "SCU" });
      const sources = boxSourceKeys.get(key) ?? new Set();
      sources.add(stop);
      boxSourceKeys.set(key, sources);
    }
    const boxDeliveryTotals = new Map();
    for (const { stop, entry, destination } of resolvedBoxes) {
      const key = cargoKey({ commodity: entry.commodity, unit: "SCU" });
      const deliveryKey = `${key}\0${destination?.location ?? ""}`;
      boxDeliveryTotals.set(deliveryKey, (boxDeliveryTotals.get(deliveryKey) ?? 0) + boxCargo(entry.counts));
      addBox(stop, entry, destination);
    }
    // Box entries are authoritative only at their own pickup. Keep exact SCU
    // facts entered at other pickup stops so they can cover the remaining load.
    for (const [key, sources] of boxSourceKeys) {
      const group = pickups.get(key);
      if (!group) continue;
      const remaining = group.filter(({ stop }) => !sources.has(stop));
      if (remaining.length) pickups.set(key, remaining);
      else pickups.delete(key);
    }
    // Reduce a known delivery by boxes already assigned there. This preserves
    // explicit quantities at other pickups without trying to split unknown cargo.
    for (const [key, group] of deliveries) {
      const remaining = group.flatMap(({ stop, item, partial }) => {
        const assigned = boxDeliveryTotals.get(`${key}\0${stop.location}`) ?? 0;
        if (!assigned) return [{ stop, item, partial }];
        const amount = item.amount - assigned;
        if (amount <= 0) return [];
        return [{ stop, item: { ...item, amount }, partial }];
      });
      if (remaining.length) deliveries.set(key, remaining);
      else deliveries.delete(key);
    }
    for (const [deliveryKey, entered] of boxDeliveryTotals) {
      const separator = deliveryKey.lastIndexOf("\0");
      const key = deliveryKey.slice(0, separator);
      const location = deliveryKey.slice(separator + 1);
      const destination = deliveryStops.find((stop) => stop.location === location);
      const known = destination && normalizeCargo(destination.cargo).find((item) => cargoKey(item) === key);
      const exactOtherPickups = deliveryStops.length === 1
        ? (pickups.get(key) ?? []).reduce((sum, { item }) => sum + item.amount, 0)
        : 0;
      const accounted = entered + exactOtherPickups;
      if (known && Number.isSafeInteger(known.amount) && accounted !== known.amount) {
        const commodity = key.split("\0")[0];
        warn(`Entered ${accounted} SCU of ${commodity} for ${location}; known delivery amount is ${known.amount} SCU.`, location);
      }
    }
    if (!pickupStops.length || !deliveryStops.length) {
      for (const group of pickups.values()) {
        for (const { stop, item, partial } of group) if (!partial) add(item, stop, null);
      }
      for (const group of deliveries.values()) {
        for (const { stop, item, partial } of group) if (!stop.completed && !partial) add(item, null, stop);
      }
      continue;
    }

    const total = (group) => group.reduce((sum, { item }) => sum + item.amount, 0);
    for (const key of new Set([...pickups.keys(), ...deliveries.keys()])) {
      const sources = pickups.get(key) ?? [];
      const destinations = deliveries.get(key) ?? [];
      // Boxes for a delivery that is done, which can be marked before its pickup is, need nothing more.
      if (!sources.length && destinations.every(({ stop }) => stop.completed)) continue;
      const commodity = (sources[0] ?? destinations[0]).item.commodity;
      if (!sources.length || !destinations.length) {
        warn("Identify both pickup and delivery amounts for " + commodity + ".");
      } else if (total(sources) !== total(destinations)) {
        warn(commodity + " pickup and delivery amounts conflict.");
      } else if (sources.length > 1 && destinations.length > 1) {
        warn("Multiple locations make the " + commodity + " assignment ambiguous.");
      } else if (![...sources, ...destinations].some(({ partial }) => partial)) {
        if (sources.length === 1) {
          for (const { stop, item } of destinations) {
            if (!stop.completed) add(item, sources[0].stop, stop);
          }
        } else if (!destinations[0].stop.completed) {
          for (const { stop, item } of sources) add(item, stop, destinations[0].stop);
        }
      }
    }
  }
  return { lots, unresolved };
}

import { cargoClauses, normalizeLocation, parseCargoDetails, parseDeliveryLocations, parsePickupLocations } from "./mission-objective.js";

export const CARGO_ROLES = ["pickup", "delivery"];

export function hasStops(mission) {
  return Boolean(mission.pickups.length || mission.deliveries.length);
}

export function cargoKey(role) {
  return role === "pickup" ? "pickups" : "deliveries";
}

export function canRoute(mission) {
  return hasStops(mission) && !mission.log?.needsReview && !mission.log?.ended;
}

function cleanTitle(title) {
  return normalizeLocation((title ?? "").replace(/\[[^\]]*\]/g, ""));
}

/** Whether two titles are the same as far as a community keeps them. */
export const sameTitle = (a, b) => {
  const [one, other] = [a, b].map((title) => cleanTitle(String(title ?? "").trim().slice(0, 100)));
  return Boolean(one) && one === other;
};

export function matchingHauls(hauls, definition, title) {
  const byDefinition = definition && hauls.filter((haul) =>
    haul.definition.toLowerCase() === definition.toLowerCase());
  if (byDefinition?.length) return byDefinition;
  return title ? hauls.filter((haul) => haul.title && cleanTitle(haul.title) === cleanTitle(title)) : [];
}

/** Keep the mission queue in step with Game.log hauls and the contract tracked in game. */
export function createMissionSync({ cargoLocations, newId }) {
  const knownLocations = new Set(cargoLocations.map(({ id }) => id));

  // A gateway's name is only unique within one system, so it helps to know that.
  function parseCargoLocations(role, text, title, system) {
    const parse = role === "pickup" ? parsePickupLocations : parseDeliveryLocations;
    const context = system ? { title, pickupSystem: system, deliverySystem: system } : { title };
    return parse(text ?? "", cargoLocations, context);
  }

  function cargoAtLocation(role, location, text, system) {
    return cargoClauses(text).flatMap((clause) => {
      const matched = parseCargoLocations(role, clause, undefined, system);
      const cargo = matched.length === 1 && matched[0] === location ? parseCargoDetails(clause) : null;
      return cargo ? [cargo] : [];
    });
  }

  // Of the places a text names, those the marker can be at.
  const fitting = (ids, options) => options.length ? ids.filter((id) => options.includes(id)) : ids;

  function loggedStops(haul, mission, role) {
    const known = new Map();
    const missing = [];
    const chosen = mission.log?.chosen ?? {};
    const add = (location, completed, objective) => {
      const data = known.get(location) ?? { location, completed: true, cargo: [] };
      data.completed &&= completed;
      const cargo = parseCargoDetails(objective);
      if (cargo) data.cargo.push(cargo);
      known.set(location, data);
    };
    for (const [index, marker] of haul[cargoKey(role)].entries()) {
      const options = (marker.options ?? []).filter((id) => knownLocations.has(id));
      const picked = chosen[role + index];
      const parsed = fitting(parseCargoLocations(role, marker.objective, undefined, haul.system), options);
      const location = marker.location ?? (parsed.length === 1 ? parsed[0] : options.includes(picked) ? picked : null);
      if (location && knownLocations.has(location)) add(location, marker.completed, marker.objective);
      else missing.push({ ...marker, key: role + index, options });
    }
    const observed = [...new Set([
      ...parseCargoLocations(role, haul.objective, haul.title, haul.system),
      ...parseCargoLocations(role, mission.telemetry?.objective, mission.telemetry?.title, haul.system),
    ])].filter((id) => !known.has(id));
    if (missing.length === 1) {
      const seen = fitting(observed, missing[0].options);
      if (seen.length === 1) {
        const marker = missing.pop();
        add(seen[0], marker.completed, marker.objective);
      }
    }
    if (!haul[cargoKey(role)].length) {
      for (const id of observed) add(id, false);
    }
    for (const stop of known.values()) {
      if (stop.cargo.length) continue;
      const line = cargoAtLocation(role, stop.location, mission.telemetry?.objective, haul.system);
      stop.cargo = line.length ? line : cargoAtLocation(role, stop.location, haul.objective, haul.system);
    }
    const choices = missing.filter(({ options }) => options.length > 1).map(({ key, options }) => ({ role, key, options }));
    return { stops: [...known.values()], missing: missing.length, choices };
  }

  function applyLoggedHaul(mission, haul) {
    const reviewed = mission.log?.reviewed === true || mission.followObjective === false;
    const log = { id: haul.id, objective: haul.objective, reviewed, needsReview: false };
    if (mission.log?.chosen) log.chosen = mission.log.chosen;
    for (const role of CARGO_ROLES) {
      const key = cargoKey(role);
      const { stops, missing, choices } = loggedStops(haul, mission, role);
      const minimum = stops.length + missing;
      const previous = mission[key];
      const keepPrevious = reviewed || missing > 0 || !stops.length;
      const combined = new Map(keepPrevious ? previous.map((stop) => [stop.location, stop]) : []);
      for (const stop of stops) {
        const prior = previous.find(({ location }) => location === stop.location);
        if (reviewed && previous.length >= minimum && !prior) continue;
        combined.set(stop.location, {
          ...prior,
          location: stop.location,
          // Apply each logged completion once, so that Undo stop is not reversed by the next read.
          completed: Boolean(prior?.completed || (stop.completed && !prior?.loggedComplete)),
          loggedComplete: stop.completed,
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
      if (unresolved && choices.length) log.choices = [...log.choices ?? [], ...choices];
    }
    mission.log = log;
  }

  /** Put a stop where the player says it is, out of the places that fit. */
  function chooseStop(mission, { role, key, options }, location) {
    const log = mission.log;
    if (!log?.choices?.some((choice) => choice.key === key) || !options.includes(location)) return;
    const stops = mission[cargoKey(role)];
    if (!stops.some((stop) => stop.location === location)) stops.push({ location, completed: false });
    const count = role === "pickup" ? "unresolvedPickups" : "unresolvedDeliveries";
    const { choices, ...rest } = log;
    const left = choices.filter((choice) => choice.key !== key);
    mission.log = { ...rest, ...left.length && { choices: left }, chosen: { ...log.chosen, [key]: location }, [count]: log[count] - 1 };
    mission.log.needsReview = Boolean(mission.log.unresolvedPickups || mission.log.unresolvedDeliveries);
  }

  /** Close a queued haul with the game's outcome: "complete", "abandon", or "fail". */
  function endMission(mission, outcome) {
    mission.log = { ...mission.log, ended: outcome.toLowerCase() || "ended", needsReview: false };
    if (mission.log.ended !== "complete") return;
    for (const stop of [...mission.pickups, ...mission.deliveries]) stop.completed = true;
  }

  /**
   * Apply one Game.log read to the queue and report whether anything changed.
   * `dismissed` holds the IDs of hauls the player removed.
   */
  function importHauls(queue, { hauls, ended }, dismissed) {
    const before = JSON.stringify(queue);
    const outcomes = new Map(ended.map(({ id, outcome }) => [id, outcome]));
    for (const mission of queue) {
      if (mission.log && !mission.log.ended && outcomes.has(mission.log.id)) {
        endMission(mission, outcomes.get(mission.log.id));
      }
    }
    for (const id of outcomes.keys()) dismissed.delete(id);
    for (const haul of hauls) {
      if (dismissed.has(haul.id)) continue;
      const trackedMatches = queue.filter((mission) => {
        if (!mission.telemetry || mission.log) return false;
        const matches = matchingHauls(hauls, mission.telemetry.definition, mission.telemetry.title ?? mission.title);
        return matches.length === 1 && matches[0].id === haul.id;
      });
      let mission = queue.find((entry) => entry.log?.id === haul.id) ??
        (trackedMatches.length === 1 ? trackedMatches[0] : null);
      if (!mission) {
        mission = { id: newId(), title: haul.title || "Game haul", pickups: [], deliveries: [], included: false };
        queue.push(mission);
      }
      applyLoggedHaul(mission, haul);
    }
    return before !== JSON.stringify(queue);
  }

  /** Add or update the contract tracked in game. Returns null when nothing changed. */
  function trackContract(queue, key, snapshot, hauls, dismissed) {
    const { objective, completed, total } = snapshot;
    const logMatches = matchingHauls(hauls, snapshot.contract_id, snapshot.title);
    const match = logMatches.length === 1 ? logMatches[0] : null;
    let mission = queue.find((item) => item.telemetry?.key === key) ??
      (match && queue.find((item) => item.log?.id === match.id && !item.telemetry));
    if (!mission && match && dismissed.has(match.id)) return null;
    const previous = mission && JSON.stringify(mission);
    if (!mission) {
      mission = {
        id: newId(),
        title: (snapshot.title || "Tracked game mission").slice(0, 100),
        pickups: [],
        deliveries: [],
        included: false,
        followObjective: true,
      };
      queue.push(mission);
    }
    mission.telemetry = { key, objective, completed, total, definition: snapshot.contract_id, title: snapshot.title };
    const haul = mission.log ? hauls.find(({ id }) => id === mission.log.id) : match;
    const oldStops = JSON.stringify([mission.pickups, mission.deliveries, canRoute(mission)]);
    if (haul && !mission.log?.ended && !dismissed.has(haul.id)) {
      applyLoggedHaul(mission, haul);
    } else if (!mission.log && mission.followObjective) {
      for (const role of CARGO_ROLES) {
        const stops = mission[cargoKey(role)];
        for (const id of parseCargoLocations(role, objective, snapshot.title)) {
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
    if (previous === JSON.stringify(mission)) return null;
    const routeChanged = oldStops !== JSON.stringify([mission.pickups, mission.deliveries, canRoute(mission)]);
    return { replan: !previous || (routeChanged && mission.included !== false) };
  }

  return { parseCargoLocations, cargoAtLocation, applyLoggedHaul, chooseStop, importHauls, trackContract };
}

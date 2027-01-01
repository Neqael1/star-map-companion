// The game writes the same ship with and without a "_GS" part, depending on where the name comes from.
export const plain = (gameClass) => (gameClass ?? "").toLowerCase().split("_").filter((part) => part && part !== "gs").join("_");
const plainName = (name) => (name ?? "").toLowerCase().replace(/[^a-z0-9]+/g, " ").trim();

/**
 * The cargo ship a telemetry vehicle stands for, or null for one without a cargo grid.
 * The game doesn't always say which module a ship has. So a chosen ship that is the reported one
 * with a module, see `module_of`, is kept. With a class of its own, or one that isn't known here,
 * the ship has another module.
 */
export function flownShip(ships, vehicle, chosen) {
  if (!vehicle) return null;
  const wanted = plain(vehicle.class_name);
  let matches = wanted ? ships.filter((ship) => plain(ship.game_class) === wanted) : [];
  const isKnown = matches.length > 0 || !wanted;
  if (!matches.length) {
    const name = plainName(vehicle.name);
    matches = name ? ships.filter((ship) => plainName(ship.name) === name) : [];
  }
  const kept = ships.find(({ id }) => id === chosen);
  return kept && matches.some(({ id }) => id === kept.id || isKnown && id === kept.module_of) ? kept : matches[0] ?? null;
}

/**
 * Decide what the vehicle being flown should do to the plan. Returns null when nothing changes, or
 * `{ boarded, ship, action }`: "switch" to the ship, "ask" because cargo is recorded aboard another one,
 * or no action. `boarded` belongs in the plan: it makes this act once per boarding, on every device and
 * after a reload, so a ship chosen by hand stays chosen until the player flies a different one.
 */
export function followShip({ ships, vehicle, chosen, boarded, enabled, cargoAboard }) {
  const key = vehicle && (plain(vehicle.class_name) || plainName(vehicle.name));
  if (!key || !enabled || key === boarded) return null;
  const ship = flownShip(ships, vehicle, chosen);
  if (!ship || ship.id === chosen) return { boarded: key, ship, action: null };
  return { boarded: key, ship, action: cargoAboard ? "ask" : "switch" };
}

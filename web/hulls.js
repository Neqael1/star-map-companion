// The hulls that there are holograms of, and which of them a vehicle in the game has.
import { plain } from "./flown-ship.js";

/**
 * The hull for the class the game gives a vehicle, or null. The same class comes first. An edition that isn't known,
 * such as one with a livery, has the hull of the longest known class that its own goes on from.
 */
export function findHull(hulls, className) {
  const wanted = plain(className);
  if (!wanted) return null;
  let best = null;
  let length = 0;
  for (const hull of hulls) for (const known of hull.classes) {
    const name = plain(known);
    if (name === wanted) return hull;
    if (name.length > length && wanted.startsWith(name + "_")) {
      best = hull;
      length = name.length;
    }
  }
  return best;
}

/** What the player chooses from: every hull. The maker is part of most names, but doesn't have to be typed. */
export const hullChoices = (hulls) => hulls.map(({ id, name, manufacturer }) => {
  const named = name.startsWith(manufacturer + " ");
  return { id, name, system: named ? "" : manufacturer, aliases: named ? [name.slice(manufacturer.length + 1)] : [] };
});

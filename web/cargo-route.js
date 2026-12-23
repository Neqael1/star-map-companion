/**
 * Keep cargo stops, system-crossing gates, and the destination's approach body.
 *
 * The planner graph may include intermediate navigation nodes that are useful
 * for calculating cost but are not cargo actions. This projection preserves
 * the route endpoints and both sides of each system transition.
 *
 * @param {string[]} path Inclusive graph path.
 * @param {Map<string, { system?: string }>} locations Location catalog indexed by ID.
 * @param {string} [approach] Destination body to preserve on the map.
 * @returns {string[]} Cargo endpoints and navigation waypoints, in travel order.
 */
export function cargoWaypoints(path, locations, approach) {
  if (!Array.isArray(path) || path.length === 0) return [];
  const pathIds = path.filter((id) => typeof id === "string" && id.length > 0);
  if (pathIds.length === 0) return [];

  const waypoints = [];
  const append = (id) => {
    if (typeof id === "string" && id.length > 0 && waypoints.at(-1) !== id) {
      waypoints.push(id);
    }
  };

  append(pathIds[0]);

  for (let index = 1; index < pathIds.length; index += 1) {
    const departure = pathIds[index - 1];
    const arrival = pathIds[index];
    const departureSystem = locations?.get(departure)?.system;
    const arrivalSystem = locations?.get(arrival)?.system;

    if (departureSystem && arrivalSystem && departureSystem !== arrivalSystem) {
      append(departure);
      append(arrival);
    }
    if (arrival === approach) append(arrival);
  }

  append(pathIds.at(-1));
  return waypoints;
}

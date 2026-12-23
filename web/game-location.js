function normalize(value) {
  return String(value ?? "")
    .normalize("NFKD")
    .replace(/[’‘]/g, "'")
    .replace(/&/g, " and ")
    .replace(/[^\p{L}\p{N}]+/gu, " ")
    .trim()
    .toLocaleLowerCase();
}

function locationNames(location) {
  return [location.name, ...(location.aliases ?? [])]
    .map(normalize)
    .filter(Boolean);
}

function entryNames(entry) {
  if (typeof entry === "string") return [normalize(entry)];
  return [normalize(entry?.display_name), normalize(entry?.id)].filter(Boolean);
}

/**
 * Resolve telemetry's outermost-first location hierarchy to a map location ID.
 * A recognized enclosing location can anchor an unmapped local area.
 */
export function resolveGameLocation(hierarchy, catalogLocations) {
  if (!Array.isArray(hierarchy) || !Array.isArray(catalogLocations)) return null;

  const entries = hierarchy.map(entryNames);
  if (entries.length < 2) return null;

  const system = entries[0].find((name) =>
    catalogLocations.some((location) => normalize(location.system) === name));
  const candidates = system ? catalogLocations.filter((location) => normalize(location.system) === system) : catalogLocations;

  for (let index = entries.length - 1; index >= 1; index -= 1) {
    const names = entries[index];
    const matches = candidates.filter((location) =>
      locationNames(location).some((name) => names.includes(name)));
    if (!matches.length) continue;
    return matches.length === 1 ? matches[0].id : null;
  }

  return null;
}

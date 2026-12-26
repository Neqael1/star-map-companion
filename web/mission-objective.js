const PICKUP_ACTION = /\b(?:pick\s*up|pickup|collect|retrieve|obtain)\b/i;
const DELIVERY_ACTION = /\b(?:deliver|delivery|drop\s*off)\b/i;

export function normalizeLocation(value) {
  return String(value ?? "").normalize("NFKD").replace(/[\u0300-\u036f]/g, "")
    .toLowerCase().replace(/[^a-z0-9]+/g, "");
}

function escaped(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function locationMatches(text, locations) {
  const matches = [];
  for (const location of locations) {
    for (const label of [location.name, ...(location.aliases ?? [])]) {
      const normalized = normalizeLocation(label);
      if (!normalized) continue;
      const pattern = new RegExp("(^|[^a-z0-9])(" + [...normalized].map(escaped).join("[^a-z0-9]*") + ")(?=$|[^a-z0-9])", "gi");
      for (const match of text.matchAll(pattern)) {
        const start = match.index + match[1].length;
        matches.push({ id: location.id, start, end: start + match[2].length });
      }
    }
  }
  matches.sort((a, b) => a.start - b.start || b.end - a.end);
  const nonNested = matches.filter((match, index) =>
    !matches.slice(0, index).some((earlier) => earlier.start <= match.start && earlier.end >= match.end &&
      (earlier.start !== match.start || earlier.end !== match.end)));
  const grouped = new Map();
  for (const match of nonNested) {
    const key = `${match.start}:${match.end}`;
    const group = grouped.get(key) ?? { start: match.start, end: match.end, ids: [] };
    if (!group.ids.includes(match.id)) group.ids.push(match.id);
    grouped.set(key, group);
  }
  return [...grouped.values()];
}

function uniqueId(matches) {
  const ids = [...new Set(matches.map((match) => match.id))];
  return ids.length === 1 ? ids[0] : null;
}

function classifyClause(clause, locations, context = {}) {
  const matches = locationMatches(clause, locations);
  if (!matches.length) return { pickup: [], delivery: [], seen: { pickup: 0, delivery: 0 } };
  const pickup = [];
  const delivery = [];
  const seen = { pickup: 0, delivery: 0 };
  const pickupAction = PICKUP_ACTION.test(clause);
  const deliveryAction = DELIVERY_ACTION.test(clause);

  for (const match of matches) {
    const before = clause.slice(0, match.start);
    const from = /\bfrom\s*$/i.test(before);
    const to = /\bto\s*$/i.test(before);
    const at = /\bat\s*$/i.test(before);
    const actions = before.match(/\b(?:pick\s*up|pickup|collect|retrieve|obtain|deliver|delivery|drop\s*off)\b/gi) ?? [];
    const recentAction = actions.at(-1)?.toLowerCase();
    let role = null;
    if (from) role = "pickup";
    else if (to) role = "delivery";
    else if (at && /deliver|drop/.test(recentAction ?? "")) role = "delivery";
    else if (at && /pick|collect|retriev|obtain/.test(recentAction ?? "")) role = "pickup";
    else if (pickupAction && !deliveryAction) role = "pickup";
    else if (deliveryAction && !pickupAction) role = "delivery";
    else if (pickupAction && deliveryAction) {
      const verbs = [...before.matchAll(/\b(?:pick\s*up|pickup|collect|retrieve|obtain|deliver|delivery|drop\s*off)\b/gi)];
      const verb = verbs.at(-1)?.[0] ?? "";
      role = /deliver|drop/i.test(verb) ? "delivery" : "pickup";
    }
    if (role) {
      seen[role] += 1;
      const resolved = resolveLocation(match, clause, locations, role, context);
      (role === "pickup" ? pickup : delivery).push(...resolved.map((endpoint) => ({
        ...endpoint,
        ambiguous: role === "delivery" && resolved.length > 1,
      })));
    }
  }
  return { pickup, delivery, seen };
}

function systemValues(locations) {
  return [...new Set(locations.flatMap((location) => [location.system, location.gate_to]).filter(Boolean))];
}

function hasSystem(text, system) {
  return new RegExp("(^|[^a-z0-9])" + escaped(String(system)).replace(/\\ /g, "\\s+") + "(?=$|[^a-z0-9])", "i").test(text);
}

function roleSystemHint(text, role, systems) {
  const marker = role === "pickup" ? "(?:from|pickup\\s+(?:at|in))" : "(?:to|destination\\s+(?:at|in))";
  const found = systems.filter((system) => new RegExp("\\b" + marker + "\\s+" + escaped(String(system)).replace(/\\ /g, "\\s+") + "(?:\\s+system)?\\b(?!\\s+(?:gateway|station|point|harbou?r|spaceport))", "i").test(text));
  return found.length === 1 ? found[0] : null;
}

function titleHasRole(title, role) {
  if (typeof title !== "string") return false;
  const marker = role === "pickup" ? /\bfrom\b|\b(?:pickup|pick\s*up|collect|retrieve)\b/i : /\bto\b|\b(?:deliver(?:y)?|drop\s*off|destination)\b/i;
  return marker.test(title);
}

function titleSystemHint(title, role, systems) {
  if (!titleHasRole(title, role)) return null;
  return roleSystemHint(title, role, systems);
}

function hasUnknownNamedEndpoint(text, role, locations, systems) {
  const marker = role === "pickup" ? /\bfrom\s+([^.!?;\n]+)/gi : /\bto\s+([^.!?;\n]+)/gi;
  for (const clause of objectiveClauses(text)) {
    for (const match of clause.matchAll(marker)) {
      const tail = match[1].trim();
      if (!tail || /^(?:a|an|the|some|unknown)\b/i.test(tail)) continue;
      if (locations.some((location) => [location.name, ...(location.aliases ?? [])].some((label) =>
        normalizeLocation(tail).startsWith(normalizeLocation(label))))) continue;
      if (systems.some((system) => hasSystem(tail, system))) continue;
      if (/^[A-Z][\w'-]*(?:\s+[A-Z][\w'-]*){0,5}/.test(tail)) return true;
    }
  }
  return false;
}

function resolveLocation(match, clause, locations, role, context) {
  let candidates = locations.filter((location) => match.ids.includes(location.id));
  if (!candidates.length) return [];

  const systemNames = systemValues(locations);
  const roleContext = role === "pickup" ? context.pickupSystem : context.deliverySystem;
  if (context._systemConflict?.[role]) return [];
  const parenthetical = clause.slice(match.end).match(/^\s*\(([^)]{1,40})\)/)?.[1] ?? "";
  const immediateBefore = clause.slice(Math.max(0, match.start - 40), match.start);
  const immediateAfter = clause.slice(match.end, Math.min(clause.length, match.end + 40));
  const inHint = systemNames.find((system) => new RegExp("^\\s+(?:in|at)\\s+" + escaped(String(system)).replace(/\\ /g, "\\s+") + "\\b", "i").test(immediateAfter));
  const parentheticalHint = systemNames.find((system) => hasSystem(parenthetical, system));
  const prefixHint = systemNames.find((system) => new RegExp(escaped(String(system)).replace(/\\ /g, "\\s+") + "\\s+$", "i").test(immediateBefore));

  // Explicit role system and the phrase's `in/at` system identify the gate node's own system.
  const originHints = [roleContext, inHint].filter(Boolean);
  if (originHints.some((hint) => originHints.some((other) => normalizeLocation(hint) !== normalizeLocation(other)))) return [];
  if (originHints.length) candidates = candidates.filter((location) => normalizeLocation(location.system) === normalizeLocation(originHints[0]));

  const gateCandidates = candidates.filter((location) => location.gate_to || /gateway|jump\s*point|gate/i.test(location.name ?? ""));
  if (gateCandidates.length && prefixHint) {
    candidates = candidates.filter((location) => normalizeLocation(location.system) === normalizeLocation(prefixHint));
  }
  if (gateCandidates.length && parentheticalHint) {
    candidates = candidates.filter((location) => normalizeLocation(location.system) === normalizeLocation(parentheticalHint) ||
      normalizeLocation(location.gate_to) === normalizeLocation(parentheticalHint));
  }
  return candidates.map((location) => ({ ...match, id: location.id }));
}

function objectiveClauses(text) {
  if (typeof text !== "string") return [];
  return text.replace(/\r/g, "").split(/[\n.!?;]+|\s+·\s+/)
    .map((clause) => clause.replace(/^\s*[-*•]+\s*/, "").trim()).filter(Boolean);
}

function collectEndpoints(text, locations, context = {}) {
  const endpoints = { pickup: [], delivery: [], seen: { pickup: 0, delivery: 0 } };
  if (!Array.isArray(locations)) return endpoints;
  const systems = systemValues(locations);
  const inferred = Object.fromEntries(["pickup", "delivery"].map((role) => [role, roleSystemHint(text, role, systems)]));
  const conflicts = Object.fromEntries(["pickup", "delivery"].map((role) => {
    const explicit = role === "pickup" ? context.pickupSystem : context.deliverySystem;
    return [role, !!(explicit && inferred[role] && normalizeLocation(explicit) !== normalizeLocation(inferred[role]))];
  }));
  const resolvedContext = {
    ...context,
    pickupSystem: context.pickupSystem ?? inferred.pickup ?? titleSystemHint(context.title, "pickup", systems),
    deliverySystem: context.deliverySystem ?? inferred.delivery ?? titleSystemHint(context.title, "delivery", systems),
    _systemConflict: conflicts,
  };
  for (const clause of objectiveClauses(text)) {
    const parsed = classifyClause(clause, locations, resolvedContext);
    endpoints.pickup.push(...parsed.pickup);
    endpoints.delivery.push(...parsed.delivery);
    endpoints.seen.pickup += parsed.seen.pickup;
    endpoints.seen.delivery += parsed.seen.delivery;
  }
  // Contract titles often carry a clear, role-tagged endpoint even when the HUD omits it.
  // Do not let a title replace a named HUD endpoint that was ambiguous or conflicted.
  if (typeof context.title === "string") {
    for (const role of ["pickup", "delivery"]) {
      if (endpoints.seen[role] || !titleHasRole(context.title, role) || hasUnknownNamedEndpoint(text, role, locations, systems)) continue;
      const parsed = classifyClause(context.title, locations, resolvedContext);
      endpoints[role].push(...parsed[role]);
    }
  }
  return endpoints;
}

export function parsePickupLocations(text, locations, context = {}) {
  const endpoints = collectEndpoints(text, locations, context);
  return [...new Set(endpoints.pickup.map((match) => match.id))];
}

export function parseDeliveryLocations(text, locations, context = {}) {
  const endpoints = collectEndpoints(text, locations, context);
  return [...new Set(endpoints.delivery.filter((match) => !match.ambiguous).map((match) => match.id))];
}

export function parseObjective(text, locations, context = {}) {
  const endpoints = collectEndpoints(text, locations, context);
  return {
    pickup: uniqueId(endpoints.pickup),
    delivery: uniqueId(endpoints.delivery),
  };
}

export function cargoClauses(text) {
  return typeof text === "string" ? text.split(/\r?\n|[!?;]+|\.(?=\s|$)|\s+·\s+/)
    .map((clause) => clause.trim()).filter(Boolean) : [];
}

/** Extract cargo only when an objective states its amount, unit, or commodity explicitly. */
export function parseCargoDetails(text) {
  if (typeof text !== "string") return null;

  for (const clause of cargoClauses(text)) {
    const match = clause.match(
      /\b(\d[\d,.]*)\s*(?:\/\s*(\d[\d,.]*))?\s*(SCU|units?|boxes?|packages?|crates?)\b(?:\s+of\s+([^,;.!?\n]+?))?(?=\s+(?:from|to|at|for)\b|\s*$)/i,
    );
    if (!match) continue;

    const amount = Number((match[2] ?? match[1]).replaceAll(",", ""));
    const progress = match[2] === undefined ? null : Number(match[1].replaceAll(",", ""));
    const unit = match[3].toLowerCase() === "scu" ? "SCU" : match[3].toLowerCase();
    const namedCargo = match[4]?.trim();
    const commodity = namedCargo &&
      !/^(?:cargo|goods|freight|supplies|packages?|boxes?|items?|materials?)$/i.test(namedCargo)
      ? namedCargo
      : null;
    return {
      amount: Number.isFinite(amount) ? amount : null,
      unit,
      commodity,
      progress: Number.isFinite(progress) ? progress : null,
    };
  }

  return null;
}

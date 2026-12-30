/** A community server's hauls in memory, as far as the page needs them: who holds what, claims, progress and versions. */
export function haulServer({ server = "club/a" } = {}) {
  let number = 0;
  let revision = 0;
  const hauls = new Map();
  const keys = new Map();
  const names = { a1: "Ada", b2: "Bo", c3: "Cy" };
  const person = (id) => id && { id, name: names[id] ?? id };
  const refuse = (error) => { throw Object.assign(new Error(error), { code: error }); };
  const find = (id) => hauls.get(id) ?? refuse("not_found");
  const partOf = (haul, id) => haul.parts.find((part) => part.id === id) ?? refuse("not_found");
  const change = (haul) => { haul.version++; revision++; };
  const view = (haul, me) => {
    const copy = structuredClone(haul);
    for (const part of copy.parts) {
      if (part.holder?.id !== me) part.claim = null;
    }
    return copy;
  };
  const stops = (part) => [...part.pickups, ...part.deliveries];
  const undo = (part) => {
    part.holder = part.claim = null;
    for (const stop of stops(part)) stop.done = false;
  };
  const settle = (haul) => {
    if (!haul.closed_at && haul.parts.every((part) => stops(part).every(({ done }) => done))) Object.assign(haul, { closed_at: 2, outcome: "delivered" });
  };
  const open = (id) => {
    const haul = find(id);
    return haul.closed_at ? refuse("haul_closed") : haul;
  };
  const summary = (haul, me) => {
    const done = (list) => list.every((stop) => stop.done);
    const delivered = haul.parts.filter((part) => done(stops(part))).length;
    const cargo = haul.parts.flatMap(({ deliveries }) => deliveries).flatMap((stop) => stop.cargo.length ? stop.cargo : [{ amount: null }]);
    const places = (key) => [...new Map(haul.parts.flatMap((part) => part[key]).map(({ place }) => [place.id, place])).values()].slice(0, 6);
    return {
      id: haul.id, version: haul.version, title: haul.title, poster: haul.poster, posted_at: haul.posted_at, closed_at: haul.closed_at, outcome: haul.outcome,
      scu: cargo.some(({ amount }) => amount === null) ? null : cargo.reduce((total, { amount }) => total + amount, 0),
      from: places("pickups"), to: places("deliveries"), parts: haul.parts.length,
      free: haul.parts.filter((part) => !part.holder && !done(stops(part))).length, delivered,
      picked_up: haul.parts.filter((part) => part.pickups.length && done(part.pickups) && !done(part.deliveries)).length,
      mine: haul.parts.filter((part) => part.holder?.id === me).length,
    };
  };
  return {
    server, hauls, names,
    get revision() { return revision; },
    get: (me, id) => view(find(id), me),
    post(me, { key, title, note, contract, parts }) {
      const known = keys.get(me + " " + key);
      if (known) return view(find(known), me);
      const id = "h" + ++number;
      const haul = {
        id, version: 0, title, note, contract, poster: person(me), posted_at: number, closed_at: null, outcome: null,
        parts: parts.map(({ pickups, deliveries, mine }, index) => {
          const part = structuredClone({ id: "q" + (index + 1), holder: mine ? person(me) : null, claim: mine ? "claim" + ++number : null, pickups, deliveries });
          if (!mine) for (const stop of stops(part)) stop.done = false;
          return part;
        }),
      };
      hauls.set(id, haul);
      keys.set(me + " " + key, id);
      change(haul);
      return view(haul, me);
    },
    claim(me, id, partId) {
      const haul = open(id);
      const part = partOf(haul, partId);
      if (part.holder && part.holder.id !== me) refuse("part_taken");
      if (!part.holder) {
        Object.assign(part, { holder: person(me), claim: "claim" + ++number });
        change(haul);
      }
      return view(haul, me);
    },
    /** `version` is the one that the sender looked at, here and for progress. Without it, the haul may have another by now. */
    free(me, id, partId, claim, version) {
      const haul = open(id);
      const part = partOf(haul, partId);
      if (claim && claim !== part.claim) refuse("part_taken");
      if (!part.holder) return view(haul, me);
      if (version && version !== haul.version) refuse("haul_changed");
      undo(part);
      change(haul);
      return view(haul, me);
    },
    progress(me, id, partId, { claim, pickups, deliveries, version }) {
      const isSame = (part) => part.claim === claim && JSON.stringify(stops(part).map(({ done }) => done)) === JSON.stringify([...pickups, ...deliveries]);
      if (isSame(partOf(find(id), partId))) return view(find(id), me);
      const haul = open(id);
      const part = partOf(haul, partId);
      if (part.claim !== claim) refuse("part_taken");
      if (version && version !== haul.version) refuse("haul_changed");
      const before = JSON.stringify(part);
      part.pickups.forEach((stop, index) => { stop.done = pickups[index]; });
      part.deliveries.forEach((stop, index) => { stop.done = deliveries[index]; });
      settle(haul);
      if (JSON.stringify(part) !== before) change(haul);
      return view(haul, me);
    },
    close(me, id, outcome) {
      const haul = find(id);
      if (!haul.closed_at) {
        Object.assign(haul, { closed_at: 1, outcome });
        change(haul);
      }
      return view(haul, me);
    },
    /** What the app tells the page. `planned` are hauls that the plan has a part of. */
    news(me, planned = []) {
      const all = [...hauls.values()].reverse();
      const mine = all.filter((haul) => haul.closed_at ? planned.includes(haul.id) :
        haul.poster?.id === me || haul.parts.some((part) => part.holder?.id === me));
      return {
        state: "ready", me, manage: false, server, revision, unsent: 0, mine: mine.map((haul) => view(haul, me)),
        open: all.filter((haul) => !haul.closed_at).map((haul) => summary(haul, me)),
        closed: all.filter((haul) => haul.closed_at).map((haul) => summary(haul, me)),
      };
    },
  };
}

/** What the app does with a plan: it tells the server which stops of the claimed parts are done. */
export function reportProgress(community, me, plan) {
  const claims = new Map();
  for (const { haul, pickups, deliveries } of plan.missions) {
    if (haul?.server !== community.server) continue;
    if (!claims.has(haul.claim)) claims.set(haul.claim, { haul, missions: [] });
    claims.get(haul.claim).missions.push({ pickups, deliveries });
  }
  for (const { haul: { id, part, claim }, missions } of claims.values()) {
    const stored = community.hauls.get(id)?.parts.find((it) => it.id === part);
    if (!stored || stored.claim !== claim || community.hauls.get(id).closed_at) continue;
    // Trips share a claim: a stop is done once it is done on every trip that has it.
    const done = (key) => stored[key].map(({ place }) => {
      const stops = missions.flatMap((mission) => mission[key]).filter(({ location }) => location === place.id);
      return stops.length > 0 && stops.every(({ completed }) => completed);
    });
    community.progress(me, id, part, { claim, pickups: done("pickups"), deliveries: done("deliveries") });
  }
}

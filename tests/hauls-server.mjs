/**
 * A community server's hauls in memory, as far as the page needs them: who holds what, claims, crews, progress and
 * versions. One without `crews` is from before 0.11.0.
 */
export function haulServer({ server = "club/a", crews = true } = {}) {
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
  const isCrew = (part, me) => part.crew.some(({ id }) => id === me);
  const view = (haul, me) => {
    const copy = structuredClone(haul);
    for (const part of copy.parts) {
      if (part.holder?.id !== me && !isCrew(part, me)) part.claim = null;
      delete part.removed;
      if (!crews) {
        delete part.seats;
        delete part.crew;
      }
    }
    return copy;
  };
  const stops = (part) => [...part.pickups, ...part.deliveries];
  const undo = (part) => {
    Object.assign(part, { holder: null, claim: null, seats: 0, crew: [], removed: [] });
    for (const stop of stops(part)) stop.done = false;
  };
  const settle = (haul) => {
    if (!haul.closed_at && haul.parts.every((part) => stops(part).every(({ done }) => done))) Object.assign(haul, { closed_at: 2, outcome: "delivered" });
  };
  const open = (id) => {
    const haul = find(id);
    return haul.closed_at ? refuse("haul_closed") : haul;
  };
  const isDelivered = (part) => stops(part).every(({ done }) => done);
  const openSeats = (part) => part.holder && !isDelivered(part) ? part.seats - part.crew.length : 0;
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
      ...crews && {
        seats: haul.closed_at ? 0 : haul.parts.reduce((total, part) => total + openSeats(part), 0),
        crewed: haul.parts.filter((part) => isCrew(part, me)).length,
      },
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
          const part = structuredClone({ id: "q" + (index + 1), holder: mine ? person(me) : null, claim: mine ? "claim" + ++number : null, pickups, deliveries, seats: 0, crew: [], removed: [] });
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
    seats(me, id, partId, { claim, seats }) {
      const haul = open(id);
      const part = partOf(haul, partId);
      if (part.holder?.id !== me || claim !== part.claim) refuse("part_taken");
      if (seats < part.crew.length) refuse("seats_taken");
      if (seats !== part.seats) {
        part.seats = seats;
        change(haul);
      }
      return view(haul, me);
    },
    join(me, id, partId, { role, holder }) {
      const haul = open(id);
      const part = partOf(haul, partId);
      if (!part.holder || part.holder.id !== holder) refuse("part_taken");
      if (holder === me) refuse("own_part");
      if (part.removed.includes(me)) refuse("not_allowed");
      const own = part.crew.find((member) => member.id === me);
      if (!own && openSeats(part) < 1) refuse("no_seat");
      if (own?.role === role) return view(haul, me);
      if (own) own.role = role;
      else part.crew.push({ ...person(me), role });
      change(haul);
      return view(haul, me);
    },
    /** By `me`, who leaves or has the part. */
    unseat(me, id, partId, account, claim) {
      const haul = open(id);
      const part = partOf(haul, partId);
      if (claim && claim !== part.claim) refuse("part_taken");
      if (account !== me && part.holder?.id !== me) refuse("not_allowed");
      if (!isCrew(part, account)) return view(haul, me);
      part.crew = part.crew.filter((member) => member.id !== account);
      if (account !== me) part.removed.push(account);
      change(haul);
      return view(haul, me);
    },
    freeParts() {
      if (!crews) return { state: "unsupported" };
      const parts = [...hauls.values()].reverse().filter((haul) => !haul.closed_at).flatMap((haul) => view(haul, null).parts.flatMap((part, index) =>
        part.holder || isDelivered(part) ? [] : [{ haul: haul.id, title: haul.title, poster: haul.poster, number: index + 1, of: haul.parts.length, part }]));
      return structuredClone({ state: "ready", epoch: "e", revision, parts });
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
        haul.poster?.id === me || haul.parts.some((part) => part.holder?.id === me || isCrew(part, me)));
      return {
        state: "ready", me, manage: false, server, revision, crews, unsent: 0, mine: mine.map((haul) => view(haul, me)),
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

/**
 * The app of a member between the plan that its pages share and the community: what was last settled between the two is
 * what tells the player's own marks from those made elsewhere.
 */
export function companion(community, me, plan) {
  const settled = new Map();
  const flown = () => {
    const claims = new Map();
    for (const { haul, pickups, deliveries } of app.plan.missions) {
      const stored = haul?.server === community.server && community.hauls.get(haul.id);
      const part = stored && stored.parts.find((it) => it.id === haul.part && it.claim === haul.claim);
      if (!part) continue;
      if (!claims.has(haul.claim)) claims.set(haul.claim, { haul, stored, part, stops: new Map() });
      const { stops } = claims.get(haul.claim);
      for (const [key, list] of [["pickups", pickups], ["deliveries", deliveries]]) {
        for (const { location, completed } of list) stops.set(key + " " + location, Boolean(completed) && (stops.get(key + " " + location) ?? true));
      }
    }
    return claims;
  };
  const theirs = (part, stop) => {
    const [key, place] = stop.split(" ");
    return part[key].filter((it) => it.place.id === place).every(({ done }) => done);
  };
  const last = (claim, stop) => settled.get(claim + " " + stop) ?? false;
  let shared = plan;
  const app = {
    get plan() { return shared; },
    /** It looks at every plan that a page sends, so it knows what the plan said in between. */
    set plan(next) {
      shared = next;
      app.news();
    },
    /** What it tells a page that asks. */
    news() {
      const elsewhere = [];
      for (const [claim, { haul, part, stops }] of flown()) {
        const marks = { pickups: {}, deliveries: {} };
        for (const [stop, ours] of stops) {
          if (ours === theirs(part, stop)) settled.set(claim + " " + stop, ours);
          else if (ours === last(claim, stop)) marks[stop.split(" ")[0]][stop.split(" ")[1]] = !ours;
        }
        if (Object.values(marks).some((it) => Object.keys(it).length)) elsewhere.push({ id: haul.id, part: haul.part, claim, ...marks });
      }
      return { ...community.news(me, app.plan.missions.flatMap(({ haul }) => haul?.id ?? [])), ...elsewhere.length && { elsewhere } };
    },
    /** Tells the community what the player did. Returns how many parts there was something to say about. */
    report() {
      app.news();
      let sent = 0;
      for (const [claim, { haul, stored, part, stops }] of flown()) {
        const ours = [...stops].filter(([stop, completed]) => completed !== last(claim, stop));
        if (!ours.length || stored.closed_at) continue;
        const own = new Map(ours);
        const all = (key) => part[key].map(({ place, done }) => own.get(key + " " + place.id) ?? done);
        community.progress(me, haul.id, haul.part, { claim, pickups: all("pickups"), deliveries: all("deliveries") });
        for (const [stop, completed] of ours) settled.set(claim + " " + stop, completed);
        sent++;
      }
      return sent;
    },
  };
  return app;
}

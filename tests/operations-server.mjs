/** A community server's operations in memory, as far as the page needs them: roles, reserve, versions and a clock of its own. */
export const NOW = Date.UTC(2027, 0, 9, 9); // A Saturday.
const MINUTE = 60_000;

export function operationServer({ now = NOW, managers = ["a1"] } = {}) {
  let number = 0;
  let revision = 0;
  const all = new Map();
  const keys = new Map();
  const names = { a1: "Ada", b2: "Bo", c3: "Cy" };
  const refuse = (code, text = code) => { throw Object.assign(new Error(text), { code }); };
  const find = (id) => all.get(id) ?? refuse("not_found", "There is no such operation.");
  const manages = (me) => managers.includes(me);
  const end = (it) => it.starts_at + it.minutes * MINUTE;
  const change = (it) => { it.changes = ++revision; };
  const ordered = (it, role) => it.signups.filter((signup) => signup.answer === "going" && signup.role === role).sort((a, b) => a.joined - b.joined);
  const reserve = (it, signup) => {
    const role = it.roles.find(({ id }) => id === signup.role);
    if (signup.answer !== "going" || !role || role.places === null) return null;
    const at = ordered(it, role.id).indexOf(signup) + 1 - role.places;
    return at > 0 ? at : null;
  };
  const open = (id) => {
    const it = find(id);
    return it.cancelled_at || end(it) <= server.now ? refuse("operation_over", "This operation is over or cancelled.") : it;
  };
  const lookedAfter = (me, id) => {
    const it = open(id);
    return manages(me) || it.creator?.id === me ? it : refuse("not_allowed", "Your rank doesn't allow this.");
  };
  const summary = (it, me) => {
    const own = it.signups.find(({ id }) => id === me);
    return structuredClone({
      id: it.id, version: it.version, changes: it.changes, title: it.title, place: it.place, starts_at: it.starts_at, minutes: it.minutes, creator: it.creator, cancelled_at: it.cancelled_at,
      roles: it.roles.map((role) => ({ ...role, going: ordered(it, role.id).length })), maybe: it.signups.filter(({ answer }) => answer === "maybe").length,
      mine: own ? { answer: own.answer, role: own.role, ship: own.ship, reserve: reserve(it, own), signed_for: own.signed_for } : null,
    });
  };
  const whole = (it, me) => ({
    ...summary(it, me), description: it.description, epoch: server.epoch, now: server.now,
    signups: it.signups.map((signup) => ({ id: signup.id, name: names[signup.id], answer: signup.answer, role: signup.role, ship: signup.ship, reserve: reserve(it, signup) })),
  });
  const server = {
    now, epoch: "e1", names, all, asked: [],
    get: (me, id) => whole(find(id), me),
    list(me) {
      const sorted = [...all.values()].sort((a, b) => a.starts_at - b.starts_at);
      return {
        epoch: server.epoch, revision, now: server.now,
        upcoming: sorted.filter((it) => end(it) > server.now).map((it) => summary(it, me)), past: sorted.filter((it) => end(it) <= server.now).reverse().map((it) => summary(it, me)),
      };
    },
    /** As the app tells its page. */
    news: (me) => ({ ...server.list(me), state: "ready", server: "club/a", me, manage: manages(me) }),
    create(me, { key, ...given }) {
      if (!manages(me)) refuse("not_allowed", "Your rank doesn't allow this.");
      const before = keys.get(me + key);
      if (before) return whole(find(before), me);
      const id = "op" + ++number;
      const it = { description: null, place: null, minutes: 120, ...given, id, version: 1, creator: { id: me, name: names[me] }, cancelled_at: null, signups: [], roles: given.roles.map(({ name, places }) => ({ id: "r" + ++number, name, places })) };
      all.set(id, it);
      if (key) keys.set(me + key, id);
      change(it);
      return whole(it, me);
    },
    edit(me, id, { version, ...given }) {
      const it = lookedAfter(me, id);
      if (version !== it.version) refuse("operation_changed", "This operation has just been changed.");
      Object.assign(it, given, { version: version + 1, roles: given.roles.map(({ id, name, places }) => ({ id: id ?? "r" + ++number, name, places })) });
      for (const signup of it.signups) if (!it.roles.some(({ id }) => id === signup.role)) signup.role = null;
      change(it);
      return whole(it, me);
    },
    cancel(me, id) {
      const it = lookedAfter(me, id);
      it.cancelled_at = server.now;
      change(it);
      return whole(it, me);
    },
    signUp(me, id, { answer, role = null, ship = null, starts_at }) {
      const it = open(id);
      if (starts_at !== it.starts_at || role && !it.roles.some((each) => each.id === role)) refuse("operation_changed", "This operation has just been changed.");
      let own = it.signups.find((signup) => signup.id === me);
      if (!own) it.signups.push(own = { id: me });
      if (own.answer !== answer || own.role !== role) own.joined = ++number;
      Object.assign(own, { answer, role, ship: answer === "no" ? null : ship, signed_for: starts_at });
      change(it);
      return whole(it, me);
    },
    takeBack(me, id, who = me) {
      const it = who === me ? open(id) : lookedAfter(me, id);
      it.signups = it.signups.filter((signup) => signup.id !== who);
      change(it);
      return whole(it, me);
    },
    remove(me, id) {
      const it = find(id);
      if (!manages(me) && it.creator?.id !== me) refuse("not_allowed", "Your rank doesn't allow this.");
      if (!it.cancelled_at && end(it) > server.now) refuse("operation_open", "Cancel it first.");
      all.delete(id);
      revision++;
      return {};
    },
    /** What the page's `call` would answer `me`. */
    answer(me, path, method = "GET", body = undefined) {
      server.asked.push({ me, path, method, body: structuredClone(body) });
      const [, , id, what, who] = path.split("/").map(decodeURIComponent);
      if (!id) return method === "POST" ? server.create(me, body) : server.list(me);
      if (!what && method === "DELETE") return server.remove(me, id);
      if (!what) return method === "PUT" ? server.edit(me, id, body) : server.get(me, id);
      if (what === "cancel") return server.cancel(me, id);
      if (what === "signups") return server.takeBack(me, id, who);
      return method === "DELETE" ? server.takeBack(me, id) : server.signUp(me, id, body);
    },
  };
  return server;
}

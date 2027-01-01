import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { createMissionSync } from "../web/mission-sync.js";
import { createPlanSync, mergePlans } from "../web/plan-sync.js";

const copy = (value) => JSON.parse(JSON.stringify(value));
const stop = (location, completed = false, rest = {}) => ({ location, completed, ...rest });
const mission = (id, rest = {}) =>
  ({ id, title: "Mission " + id, pickups: [stop("everus")], deliveries: [stop("levski")], ...rest });
const plan = (missions = [], rest = {}) => ({ start: "everus", missions, ...rest });
const ids = ({ missions }) => missions.map(({ id }) => id);

function freeze(value) {
  if (value && typeof value === "object") Object.values(Object.freeze(value)).forEach(freeze);
  return value;
}

/** Merge frozen copies, and check what must hold for every merge. */
function merge(base, mine, theirs) {
  const inputs = [base, mine, theirs].map((side) => freeze(copy(side)));
  const merged = mergePlans(...inputs);
  assert.deepEqual(mergePlans(...inputs), merged, "the same input gives the same plan");
  assert.deepEqual(mergePlans(inputs[0], inputs[1], merged), merged, "merging the same change again changes nothing");
  assert.deepEqual(mergePlans(merged, merged, merged), merged, "a merged plan is already tidy");
  return merged;
}

test("the changed side of a simple field wins, and the server when both changed it", () => {
  const base = plan([], { end: "", ship: "raft", followGame: true });
  const merged = merge(base, { ...base, ship: "c2", end: "levski" }, { ...base, followGame: false, end: "orison" });
  assert.deepEqual(merged, { ...base, ship: "c2", followGame: false, end: "orison" });
});

test("a field that a page doesn't know is not erased", () => {
  const base = plan([], { pins: { raft: { "a:x": [{ bay: "b", amount: 1 }] } }, autoShip: true });
  assert.deepEqual(merge(base, plan([], { start: "levski" }), base), { ...base, start: "levski" });
});

test("changes to different stops and fields of one mission all survive", () => {
  const boxes = [{ commodity: "Ice", counts: { 8: 2 }, delivery: "levski" }];
  const base = plan([mission("a", { included: false })]);
  const mine = plan([mission("a", { included: true, pickups: [stop("everus", true)] })]);
  const theirs = plan([mission("a", {
    title: "Renamed", included: false, pickups: [stop("everus", false, { boxes })], deliveries: [stop("levski"), stop("orison")],
  })]);
  assert.deepEqual(merge(base, mine, theirs).missions, [mission("a", {
    title: "Renamed", included: true, pickups: [stop("everus", true, { boxes })], deliveries: [stop("levski"), stop("orison")],
  })]);
});

test("cargo the player entered wins over cargo read from the game at the same time", () => {
  const withCargo = (amount, edited) => plan([mission("a", {
    pickups: [stop("everus", false, { cargo: [{ commodity: "Ice", amount }], ...(edited && { cargoEdited: true }) })],
  })]);
  const base = withCargo(1);
  for (const [mine, theirs] of [[withCargo(5, true), withCargo(2)], [withCargo(2), withCargo(5, true)]]) {
    assert.deepEqual(merge(base, mine, theirs), withCargo(5, true));
  }
});

test("a removed mission stays removed unless the other device edited it", () => {
  const base = plan([mission("a"), mission("b")]);
  const removed = plan([mission("b")]);
  const edited = plan([mission("a", { pickups: [stop("everus", true)] }), mission("b")]);
  assert.deepEqual(ids(merge(base, removed, base)), ["b"]);
  assert.deepEqual(ids(merge(base, base, removed)), ["b"]);
  assert.deepEqual(merge(base, removed, edited), edited);
  assert.deepEqual(merge(base, edited, removed), edited);
  // Progress that the game reports is not an edit.
  const progress = plan([mission("a", { telemetry: { key: "k", completed: 1 } }), mission("b")]);
  assert.deepEqual(ids(merge(base, removed, progress)), ["b"]);
});

test("a contract the player dismissed is not brought back by an edit or a late import", () => {
  const haul = (rest) => mission("a", { log: { id: "log-a" }, ...rest });
  const dismissed = plan([], { dismissedHauls: ["log-a"] });
  const edited = plan([haul({ pickups: [stop("everus", true)] })], { dismissedHauls: [] });
  assert.deepEqual(merge(plan([haul()], { dismissedHauls: [] }), dismissed, edited), dismissed);
  assert.deepEqual(merge(plan([], { dismissedHauls: [] }), edited, dismissed), dismissed);
  // Undoing the removal brings it back.
  assert.deepEqual(merge(dismissed, edited, { ...dismissed, start: "levski" }), { ...edited, start: "levski" });
  const tracked = mission("t", { telemetry: { key: "contract" } });
  const ignored = plan([], { dismissedContract: "contract" });
  assert.deepEqual(merge(plan([], { dismissedContract: null }), ignored, plan([tracked], { dismissedContract: null })), ignored);
});

test("a contract imported on two devices becomes one mission with the same id on both", () => {
  for (const link of [{ log: { id: "log-a" } }, { telemetry: { key: "contract" } }]) {
    const base = plan([mission("first")], { placements: {}, pins: {} });
    const lots = (id, bay) => ({ raft: { [id + ":ice:4:everus:levski"]: [{ bay, amount: 4 }] } });
    const imported = (id, rest) => mission(id, { title: "Haul", included: false, ...link, ...rest });
    const mine = plan([mission("first"), imported("zz", { pickups: [stop("everus", true)] })],
      { placements: lots("zz", "front"), pins: {} });
    const theirs = plan([mission("first"), imported("aa", { included: true })], { placements: {}, pins: lots("aa", "rear") });
    const expected = plan([mission("first"), imported("aa", { included: true, pickups: [stop("everus", true)] })],
      { placements: lots("aa", "front"), pins: lots("aa", "rear") });
    assert.deepEqual(merge(base, mine, theirs), expected);
    assert.deepEqual(merge(base, theirs, mine), expected);
    // The device that already sent "zz" takes over the new id without changing it back.
    assert.deepEqual(merge(mine, mine, expected), expected);
  }
});

test("identical contracts with their own log ids stay separate", () => {
  const contract = (id, log) => mission(id, { log: { id: log }, telemetry: { key: "same" } });
  const merged = merge(plan(), plan([contract("a", "log-1")]), plan([contract("b", "log-2")]));
  assert.deepEqual(ids(merged), ["b", "a"]);
});

test("a tracked contract and its log entry are folded once the link between them is known", () => {
  const tracked = mission("t", { telemetry: { key: "k" }, pickups: [stop("everus", true)] });
  const logged = mission("l", { log: { id: "log-a" } });
  const apart = plan([tracked, logged]);
  assert.deepEqual(ids(merge(apart, apart, apart)), ["t", "l"]);
  const linked = plan([{ ...tracked, log: { id: "log-a" } }, logged]);
  const [only, ...others] = merge(linked, linked, linked).missions;
  assert.equal(others.length, 0);
  assert.deepEqual([only.id, only.log.id, only.telemetry.key, only.pickups[0].completed], ["l", "log-a", "k", true]);
});

test("missions keep their order when both devices add, move and remove some", () => {
  const list = (...names) => plan(names.map((id) => mission(id)));
  const base = list("a", "b", "c", "d");
  assert.deepEqual(ids(merge(base, list("a", "b", "x", "c", "d", "y"), list("a", "b", "c", "d", "z"))),
    ["a", "b", "x", "c", "d", "z", "y"]);
  assert.deepEqual(ids(merge(base, list("d", "a", "b", "c"), list("a", "c", "d", "e"))), ["d", "a", "c", "e"]);
  assert.deepEqual(ids(merge(list("a", "b", "c", "d", "e"), list("a", "b", "c", "d", "e"), list("e", "a", "b", "c", "d"))),
    ["e", "a", "b", "c", "d"]);
});

test("keyed fields merge by key and honour removals", () => {
  const base = plan([], {
    dismissedHauls: ["a", "b"], placements: { raft: { "m:1": ["x"], "m:2": ["y"] } }, pins: { raft: { "m:1": ["p"] } },
    earnings: [{ id: "e1", title: "One", at: 1, amount: null, source: null }],
  });
  const mine = {
    ...base, dismissedHauls: ["b", "c"], placements: { raft: { "m:2": ["y"], "m:3": ["z"] } }, pins: {},
    earnings: [{ id: "e2", title: "Two", at: 2, amount: 5, source: "game" }, { ...base.earnings[0], amount: 70, source: "entered" }],
  };
  const theirs = {
    ...base, dismissedHauls: ["a", "b", "d"], placements: { raft: { "m:1": ["x"], "m:2": ["w"] }, c2: { "m:9": ["q"] } },
    earnings: [{ id: "e3", title: "Three", at: 3, amount: 6, source: "game" }, { ...base.earnings[0], amount: 60, source: "game" }],
  };
  assert.deepEqual(merge(base, mine, theirs), {
    ...base, dismissedHauls: ["b", "d", "c"], placements: { raft: { "m:2": ["w"], "m:3": ["z"] }, c2: { "m:9": ["q"] } }, pins: {},
    earnings: [theirs.earnings[0], mine.earnings[0], mine.earnings[1]],
  });
});

test("a known payment survives a device that doesn't know it", () => {
  const entry = (amount, source) => plan([], { earnings: [{ id: "e", title: "E", at: 1, amount, source }] });
  assert.deepEqual(merge(plan([], { earnings: [] }), entry(5, "game"), entry(null, null)), entry(5, "game"));
  assert.deepEqual(merge(entry(5, "game"), entry(5, "game"), entry(null, null)), entry(null, null));
  const many = (from) => Array.from({ length: 400 }, (_, index) => ({ id: "e" + (from + index), at: from + index }));
  const merged = merge(plan([], { earnings: [] }), plan([], { earnings: many(0) }), plan([], { earnings: many(400) }));
  assert.deepEqual([merged.earnings.length, merged.earnings[0].id, merged.earnings.at(-1).id], [500, "e799", "e300"]);
});

function split(original, count, prefix = original.id) {
  return Array.from({ length: count }, (_, index) => ({
    ...copy(original), id: prefix + "-" + (index + 1), part: { of: original.id, number: index + 1, count }, run: index + 1,
  }));
}

test("a mission split on one device and finished in part on another is not planned twice", () => {
  const whole = mission("m", { log: { id: "log-m" } });
  const base = plan([mission("a"), whole, mission("z")], { splits: {} });
  const parts = plan([mission("a"), ...split(whole, 2), mission("z")], { splits: { m: whole } });
  assert.deepEqual(merge(base, parts, base), parts);
  const collected = { ...base, missions: [mission("a"), { ...whole, pickups: [stop("everus", true)] }, mission("z")] };
  for (const [mine, theirs] of [[parts, collected], [collected, parts]]) {
    const merged = merge(base, mine, theirs);
    assert.deepEqual(ids(merged), ["a", "m-1", "m-2", "z"]);
    assert.deepEqual(merged.missions.slice(1, 3).map(({ pickups }) => pickups[0].completed), [true, true]);
    assert.equal(merged.splits.m.pickups[0].completed, true);
  }
});

test("putting a split mission back together waits for work on its parts", () => {
  const whole = mission("m");
  const base = plan(split(whole, 2), { splits: { m: whole } });
  const together = plan([whole], { splits: {} });
  assert.deepEqual(merge(base, together, base), together);
  const worked = copy(base);
  worked.missions[0].pickups[0].completed = true;
  assert.deepEqual(merge(base, together, worked), worked);
  assert.deepEqual(merge(base, worked, together), worked);
});

test("a mission split on two devices keeps one set of parts", () => {
  const [mine, theirs] = ["zz", "aa"].map((id) => mission(id, { log: { id: "log-m" } }));
  const splitPlan = (whole, count) => plan(split(whole, count), { splits: { [whole.id]: whole } });
  const equal = merge(plan(), splitPlan(mine, 2), splitPlan(theirs, 2));
  assert.deepEqual(equal, splitPlan(theirs, 2));
  const different = merge(plan(), splitPlan(mine, 3), splitPlan(theirs, 2));
  assert.deepEqual(different, splitPlan(theirs, 2));
  const gone = plan([], { splits: {} });
  assert.deepEqual(merge(splitPlan(mine, 2), gone, splitPlan(mine, 2)), gone);
});

test("a split contract that is imported again is folded into its parts", () => {
  const whole = mission("m", { log: { id: "log-m" } });
  const again = mission("new", { log: { id: "log-m" }, pickups: [stop("everus", true)] });
  const both = plan([...split(whole, 2), again], { splits: { m: whole } });
  const { missions, splits } = merge(both, both, both);
  assert.deepEqual(missions.map(({ id, part, pickups }) => [id, part.of, pickups[0].completed]),
    [["m-1", "m", true], ["m-2", "m", true]]);
  assert.deepEqual(splits, { m: whole });
});

/** A repeatable random source, so that a failing seed can be run again. */
function randomSource(seed) {
  let state = seed * 2654435761 >>> 0;
  const next = () => {
    state = state + 0x6d2b79f5 | 0;
    let value = Math.imul(state ^ state >>> 15, 1 | state);
    value = value + Math.imul(value ^ value >>> 7, 61 | value) ^ value;
    return ((value ^ value >>> 14) >>> 0) / 4294967296;
  };
  return {
    chance: (odds) => next() < odds,
    below: (limit) => Math.floor(next() * limit),
    pick: (list) => list[Math.floor(next() * list.length)],
    id: () => Math.floor(next() * 2 ** 40).toString(36),
  };
}

function createClock() {
  let now = 0;
  let number = 0;
  const waiting = new Map();
  return {
    now: () => now,
    setTimeout(callback, delay = 0) {
      waiting.set(++number, { at: now + delay, callback });
      return number;
    },
    clearTimeout: (id) => waiting.delete(id),
    async run(duration) {
      const end = now + duration;
      await new Promise(setImmediate);
      for (;;) {
        const [id, timer] = [...waiting].reduce((next, item) => !next[1] || item[1].at < next[1].at ? item : next, []);
        if (!timer || timer.at > end) break;
        waiting.delete(id);
        now = timer.at;
        timer.callback();
        await new Promise(setImmediate);
      }
      now = end;
    },
  };
}

/** The server's answers sort their keys, as the real one does. */
function sorted(value) {
  if (Array.isArray(value)) return value.map(sorted);
  if (!value || typeof value !== "object") return value;
  return Object.fromEntries(Object.keys(value).sort().map((key) => [key, sorted(value[key])]));
}
const text = (value) => JSON.stringify(sorted(value));

function createServer(clock) {
  let waiting = new Set();
  const server = {
    revision: 1000, plan: null, up: true, puts: 0,
    state: () => ({ revision: server.revision, plan: server.plan && JSON.parse(server.plan) }),
    /** Every open request fails, and the plan is still there afterwards. */
    restart(outage) {
      server.up = false;
      for (const { lose } of waiting) lose();
      waiting = new Set();
      clock.setTimeout(() => { server.up = true; }, outage);
    },
    handle(path, { method = "GET", body } = {}) {
      if (method === "PUT") {
        server.puts++;
        const change = JSON.parse(body);
        if (change.base !== server.revision) return { status: 409, body: server.state() };
        const next = text(change.plan);
        if (next !== server.plan) {
          server.plan = next;
          server.revision++;
          for (const { answer } of waiting) answer();
          waiting = new Set();
        }
        return { status: 200, body: { revision: server.revision } };
      }
      const after = new URL(path, "http://companion").searchParams.get("after");
      if (after === null || Number(after) !== server.revision) return { status: 200, body: server.state() };
      return new Promise((resolve, reject) => {
        const answer = () => resolve({ status: 200, body: server.state() });
        waiting.add({ answer, lose: () => reject(new TypeError("Connection lost")) });
        clock.setTimeout(answer, 20_000);
      });
    },
    waiting: () => waiting.size,
  };
  return server;
}

/** A network that is slow, and loses requests on the way there or answers on the way back. */
function createNetwork(clock, server, random) {
  const network = { online: true, loss: 0, delay: 20, open: 0 };
  const sleep = (delay) => new Promise((resolve) => clock.setTimeout(resolve, delay));
  const trip = () => sleep(1 + random.below(network.delay));
  const lost = () => !network.online || !server.up || random.chance(network.loss);
  network.fetch = async (path, options = {}) => {
    const aborted = new Promise((_, reject) => options.signal?.addEventListener("abort",
      () => reject(new DOMException("Aborted", "AbortError"))));
    const answer = async () => {
      await trip();
      if (lost()) throw new TypeError("Failed to fetch");
      const { status, body } = await server.handle(path, options);
      await trip();
      if (lost()) {
        if (random.chance(0.2)) await new Promise(() => {}); // Some connections die without a sign.
        throw new TypeError("Failed to fetch");
      }
      return { status, json: async () => copy(body) };
    };
    network.open++;
    try {
      return await Promise.race([answer(), aborted]);
    } finally {
      network.open--;
    }
  };
  return network;
}

function createStorage() {
  const items = new Map();
  return { getItem: (key) => items.get(key) ?? null, setItem: (key, value) => items.set(key, String(value)) };
}

/** A page that keeps its plan the way the app does: in memory, saved after every change. */
function openPage({ clock, network, locks = null, storage = createStorage(), paired = false, initial = plan() }) {
  const page = { plan: JSON.parse(storage.getItem("page")) ?? copy(initial), applied: 0, status: null, storage, open: true };
  page.sync = createPlanSync({
    paired, storage, fetch: network.fetch, locks,
    timers: {
      setTimeout: (callback, delay) => clock.setTimeout(() => page.open && callback(), delay),
      clearTimeout: clock.clearTimeout,
    },
    read: () => page.plan,
    apply(next) {
      page.applied++;
      page.plan = next;
      page.save();
    },
    onStatus: (status) => { page.status = status; },
  });
  page.save = () => {
    storage.setItem("page", JSON.stringify(page.plan));
    page.sync.push();
  };
  page.change = (edit) => {
    edit(page.plan);
    page.save();
  };
  /** The tab is gone at once, without a chance to say goodbye. */
  page.close = () => {
    page.open = false;
    page.sync.stop();
  };
  return page;
}

function setup() {
  const clock = createClock();
  const server = createServer(clock);
  const network = createNetwork(clock, server, randomSource(1));
  return { clock, server, network, page: (options) => openPage({ clock, network, ...options }) };
}

test("the computer starts the shared plan and a phone only shows it", async () => {
  const { clock, server, page } = setup();
  const phone = page({ paired: true, initial: plan([mission("old-phone-plan")]) });
  await Promise.all([phone.sync.start(), clock.run(1000)]);
  assert.deepEqual([server.plan, phone.status.phase, ids(phone.plan)], [null, "waiting", ["old-phone-plan"]]);
  const desktop = page({ initial: plan([mission("a")]) });
  void desktop.sync.start();
  await clock.run(1000);
  assert.deepEqual(ids(server.state().plan), ["a"]);
  assert.deepEqual([ids(phone.plan), phone.status.phase], [["a"], "live"]);
  // Another browser that never shared before shows the shared plan instead of its own.
  const browser = page({ initial: plan([mission("b")]) });
  void browser.sync.start();
  await clock.run(1000);
  assert.deepEqual([ids(browser.plan), ids(desktop.plan)], [["a"], ["a"]]);
});

test("a change that can't wait is seen by the server before the next one undoes it", async () => {
  for (const now of [true, false]) {
    const { clock, server, page } = setup();
    const desktop = page({ initial: plan([mission("a")]) });
    void desktop.sync.start();
    await clock.run(1000);
    const seen = [];
    const { handle } = server;
    server.handle = (path, options) => {
      if (options.method === "PUT") seen.push(JSON.parse(options.body).plan.missions[0].pickups[0].completed);
      return handle(path, options);
    };
    const set = (completed) => desktop.change(({ missions }) => { missions[0].pickups[0].completed = completed; });
    set(true);
    if (now) desktop.sync.pushNow();
    await new Promise(setImmediate);
    set(false);
    await clock.run(2000);
    assert.deepEqual(seen, now ? [true, false] : [], "without it, nothing was ever different");
    assert.equal(server.state().plan.missions[0].pickups[0].completed, false);
  }
});

/** A desktop page and everything that its server is sent, as whether the first stop is done. */
async function sending() {
  const all = setup();
  const desktop = all.page({ initial: plan([mission("a")]) });
  void desktop.sync.start();
  await all.clock.run(1000);
  const seen = [];
  const { handle } = all.server;
  const at = { answer: true, ends: [] };
  all.server.handle = (path, options) => {
    if (options.method !== "PUT") return handle(path, options);
    const answer = handle(path, options);
    if (answer.status === 200) {
      const sent = JSON.parse(options.body).plan;
      seen.push(sent.missions[0].pickups[0].completed);
      at.ends.push(sent.end);
    }
    if (!at.answer) throw new TypeError("Connection lost");
    return answer;
  };
  const set = (completed) => desktop.change(({ missions }) => { missions[0].pickups[0].completed = completed; });
  const done = () => [desktop.plan, all.server.state().plan].map(({ missions }) => missions[0].pickups[0].completed);
  return { ...all, desktop, seen, set, done, at };
}

test("a change that the server has to see gets there first, however long that takes", async () => {
  const { clock, server, desktop, seen, set, done } = await sending();
  server.up = false;
  set(true);
  desktop.sync.pushNow();
  await clock.run(500);
  set(false);
  assert.equal(desktop.sync.saved(), null, "the page is as it was, but the server is to see something else");
  await clock.run(3000);
  server.up = true;
  await clock.run(20_000);
  assert.deepEqual([seen, done()], [[true, false], [false, false]]);
  assert.equal(desktop.sync.saved(), server.revision);
});

test("what another device changed meanwhile stays when a change is sent first", async () => {
  const { clock, server, page, desktop, seen, set, done, at } = await sending();
  const other = page();
  void other.sync.start();
  await clock.run(1000);
  desktop.sync.hide();
  await clock.run(100);
  other.change((shared) => { shared.end = "Lorville"; });
  await clock.run(1000);
  set(true);
  desktop.sync.pushNow();
  set(false);
  desktop.sync.show();
  await clock.run(5000);
  assert.deepEqual([seen.slice(-2), done()], [[true, false], [false, false]]);
  assert.deepEqual([server.state().plan.end, desktop.plan.end], ["Lorville", "Lorville"]);
  assert.deepEqual([...new Set(at.ends)], ["Lorville"], "nor is it gone for a moment");
});

test("a change stays undone although the answer to it got lost", async () => {
  const { clock, desktop, seen, set, done, at } = await sending();
  at.answer = false;
  set(true);
  await clock.run(400);
  assert.deepEqual(seen, [true], "the server has it, but this page doesn't know that");
  set(false);
  assert.equal(desktop.sync.saved(), null);
  at.answer = true;
  await clock.run(20_000);
  assert.deepEqual(done(), [false, false]);
});

test("a new change doesn't wait until a long pause after failures is over", async () => {
  const { clock, server, desktop, seen, set } = await sending();
  server.up = false;
  set(true);
  await clock.run(33_000);
  server.up = true;
  set(false);
  set(true);
  desktop.change((shared) => { shared.end = "Lorville"; });
  desktop.sync.pushNow();
  await clock.run(200);
  assert.deepEqual(seen, [true]);
});

test("the page knows whether the server has the plan as it is shown", async () => {
  const { clock, server, page } = setup();
  const desktop = page({ initial: plan([mission("a")]) });
  assert.equal(desktop.sync.saved(), null);
  void desktop.sync.start();
  assert.equal(desktop.sync.saved(), null);
  await clock.run(1000);
  const before = desktop.sync.saved();
  assert.equal(before, server.revision);
  const set = (completed) => desktop.change(({ missions }) => { missions[0].pickups[0].completed = completed; });
  set(true);
  assert.equal(desktop.sync.saved(), null);
  desktop.sync.pushNow();
  set(false);
  assert.equal(desktop.sync.saved(), null, "something else is to be sent");
  await new Promise(setImmediate);
  assert.equal(desktop.sync.saved(), null, "or on its way");
  await clock.run(5000);
  assert.equal(desktop.sync.saved(), server.revision);
  assert.notEqual(desktop.sync.saved(), before, "the plan looks the same, but was another in between");
});

test("an empty browser that starts the shared plan doesn't empty the one with missions", async () => {
  const { clock, server, page } = setup();
  const empty = page({ initial: plan([]) });
  void empty.sync.start();
  await clock.run(1000);
  assert.deepEqual(ids(server.state().plan), []);
  const usual = page({ initial: plan([mission("a")], { ship: "raft" }) });
  void usual.sync.start();
  await clock.run(1000);
  assert.deepEqual([ids(usual.plan), ids(empty.plan), empty.plan.ship], [["a"], ["a"], "raft"]);
  // Only that first meeting is special: missions removed later stay removed.
  empty.change((current) => { current.missions = []; });
  await clock.run(1000);
  assert.deepEqual(ids(usual.plan), []);
});

test("a change reaches the other devices soon, and nothing is sent without one", async () => {
  const { clock, server, page } = setup();
  const [desktop, phone] = [page({ initial: plan([mission("a")]) }), page({ paired: true })];
  void desktop.sync.start();
  void phone.sync.start();
  await clock.run(1000);
  const before = server.puts;
  for (let stroke = 0; stroke < 5; stroke++) {
    phone.change((current) => { current.missions[0].title = "Title " + stroke; });
    await clock.run(50);
  }
  await clock.run(600);
  assert.equal(server.puts, before + 1);
  assert.equal(desktop.plan.missions[0].title, "Title 4");
  phone.sync.push();
  phone.change((current) => { current.missions = sorted(current.missions); });
  await clock.run(60_000);
  assert.equal(server.puts, before + 1);
  assert.deepEqual([desktop.status.phase, phone.status.unsent], ["live", false]);
  // Steady changes still go out while they continue.
  for (let second = 0; second < 20; second++) {
    phone.change((current) => { current.start = "place-" + second; });
    await clock.run(100);
  }
  assert.notEqual(desktop.plan.start, "everus");
});

test("a change made while another one is being sent is kept and sent next", async () => {
  const { clock, server, network, page } = setup();
  const desktop = page({ initial: plan([mission("a"), mission("b")]) });
  void desktop.sync.start();
  await clock.run(1000);
  network.delay = 2000;
  desktop.change(({ missions }) => { missions[0].pickups[0].completed = true; });
  await clock.run(300);
  desktop.change(({ missions }) => { missions[1].pickups[0].completed = true; });
  await clock.run(20_000);
  assert.deepEqual(server.state().plan.missions.map(({ pickups }) => pickups[0].completed), [true, true]);
  assert.equal(text(desktop.plan), server.plan);
});

test("changes made offline survive closing the page and merge later", async () => {
  const { clock, server, network, page } = setup();
  const other = createNetwork(clock, server, randomSource(2));
  const [desktop, phone] = [page({ initial: plan([mission("a")]) }), page({ paired: true, network: other })];
  void desktop.sync.start();
  await clock.run(500);
  void phone.sync.start();
  await clock.run(500);
  other.online = false;
  other.fetch = async () => { throw new TypeError("Failed to fetch"); };
  phone.sync.show();
  phone.change(({ missions }) => { missions[0].pickups[0].completed = true; });
  phone.close();
  desktop.change((current) => { current.missions.push(mission("b")); });
  await clock.run(5000);
  const again = page({ paired: true, storage: phone.storage });
  assert.equal(network.online, true);
  void again.sync.start();
  await clock.run(1000);
  for (const { plan: shown } of [desktop, again]) {
    assert.deepEqual(shown.missions.map(({ id, pickups }) => [id, pickups[0].completed]), [["a", true], ["b", false]]);
  }
});

test("one tab doesn't drop what another tab still has to send", async () => {
  const { clock, server, network, page } = setup();
  const storage = createStorage();
  const first = page({ storage, initial: plan([mission("a"), mission("b")]) });
  void first.sync.start();
  await clock.run(500);
  const second = page({ storage });
  void second.sync.start();
  await clock.run(500);
  network.online = false;
  first.change(({ missions }) => { missions[0].pickups[0].completed = true; });
  second.change(({ missions }) => { missions[1].pickups[0].completed = true; });
  await clock.run(500);
  first.close();
  second.close();
  network.online = true;
  const third = page({ storage });
  void third.sync.start();
  await clock.run(1000);
  assert.deepEqual(server.state().plan.missions.map(({ pickups }) => pickups[0].completed), [true, true]);
  assert.deepEqual(JSON.parse(storage.getItem("star-map-companion-sync")).pending, {});
});

test("of several windows only one waits, and all of them follow", async () => {
  const { clock, server, network, page } = setup();
  let held = false;
  const locks = { async request(name, { ifAvailable }, run) {
    assert.deepEqual([typeof name, ifAvailable], ["string", true]);
    if (held) return run(null);
    held = true;
    try {
      return await run({ name });
    } finally {
      held = false;
    }
  } };
  const windows = Array.from({ length: 7 }, () => page({ initial: plan([mission("a")]), locks }));
  for (const { sync } of windows) void sync.start();
  await clock.run(5000);
  assert.equal(server.waiting(), 1);
  assert.equal(network.open, 1, "the others ask, and hold nothing");
  for (const [index, window] of windows.entries()) {
    window.change(({ missions }) => { missions[0].title = "From " + index; });
    await clock.run(2500);
    assert.deepEqual(windows.map(({ plan }) => plan.missions[0].title), Array(7).fill("From " + index));
  }
  for (const { sync } of windows.slice(0, -1)) sync.hide();
  await clock.run(3000);
  assert.equal(server.waiting(), 1, "the one that is left waits now");
});

test("a window that was hidden or changed while it took its turn doesn't wait for news", async () => {
  const { clock, server, page } = setup();
  let slow = false;
  const locks = { async request(name, options, run) {
    if (slow) await new Promise((done) => clock.setTimeout(done, 300));
    return run({ name });
  } };
  const window = page({ initial: plan([mission("a")]), locks });
  void window.sync.start();
  await clock.run(500);
  slow = true;
  window.change(({ missions }) => { missions[0].title = "One"; });
  await clock.run(1000);
  window.change(({ missions }) => { missions[0].title = "Two"; });
  while (server.waiting()) await clock.run(10);
  window.sync.hide();
  await clock.run(1000);
  assert.equal(server.waiting(), 0);
});

test("a hidden page sends its last change, holds no connection and catches up when shown", async () => {
  const { clock, server, network, page } = setup();
  const [desktop, phone] = [page({ initial: plan([mission("a")]) }), page({ paired: true })];
  void desktop.sync.start();
  await clock.run(500);
  void phone.sync.start();
  await clock.run(500);
  phone.change(({ missions }) => { missions[0].pickups[0].completed = true; });
  phone.sync.hide();
  phone.change(({ missions }) => { missions[0].title = "Closing"; });
  phone.sync.hide();
  await clock.run(200);
  assert.equal(server.state().plan.missions[0].title, "Closing");
  assert.equal(server.state().plan.missions[0].pickups[0].completed, true);
  assert.equal(network.open, 1, "only the desktop waits");
  desktop.change((current) => { current.missions.push(mission("b")); });
  await clock.run(30_000);
  assert.deepEqual(ids(phone.plan), ["a"]);
  // The game log can still change a hidden page.
  phone.change((current) => { current.missions.push(mission("c")); });
  await clock.run(1000);
  assert.deepEqual(ids(desktop.plan), ["a", "b", "c"]);
  assert.equal(network.open, 1);
  desktop.change((current) => { current.start = "levski"; });
  await clock.run(1000);
  phone.sync.show();
  await clock.run(100);
  assert.equal(phone.plan.start, "levski");
});

test("a page that fails to show a plan doesn't undo it for the others", async () => {
  const { clock, server, page } = setup();
  const [desktop, phone] = [page({ initial: plan([mission("a")]) }), page({ paired: true })];
  void desktop.sync.start();
  await clock.run(500);
  void phone.sync.start();
  await clock.run(500);
  let broken = true;
  const { save } = phone;
  const shown = phone.plan;
  phone.save = () => {
    if (!broken) return save();
    phone.plan = shown;
    throw new Error("Could not draw the plan.");
  };
  desktop.change((current) => { current.missions.push(mission("b")); });
  await clock.run(1000);
  shown.missions[0].pickups[0].completed = true;
  phone.sync.push();
  await clock.run(20_000);
  assert.deepEqual(ids(server.state().plan), ["a", "b"]);
  broken = false;
  await clock.run(30_000);
  assert.deepEqual(ids(phone.plan), ["a", "b"]);
  assert.equal(desktop.plan.missions[0].pickups[0].completed, true);
});

test("a refused or ended connection is explained and tried again", async () => {
  const { clock, server, network, page } = setup();
  const desktop = page({ initial: plan([mission("a")]) });
  void desktop.sync.start();
  await clock.run(500);
  const phone = page({ paired: true });
  void phone.sync.start();
  await clock.run(500);
  const { handle } = server;
  const refuse = (status, body) => {
    server.handle = () => ({ status, body });
    for (const { sync } of [desktop, phone]) {
      sync.hide();
      sync.show();
    }
  };
  refuse(401, null);
  phone.change((current) => { current.start = "levski"; });
  await clock.run(1000);
  assert.deepEqual([phone.status.phase, phone.status.unsent], ["ended", true]);
  refuse(500, { error: "Could not save the plan." });
  desktop.change((current) => { current.end = "orison"; });
  await clock.run(1000);
  assert.deepEqual(desktop.status, { phase: "rejected", message: "Could not save the plan.", unsent: true });
  network.online = false;
  desktop.sync.show();
  await clock.run(200);
  assert.equal(desktop.status.phase, "offline");
  network.online = true;
  server.handle = handle;
  await clock.run(60_000);
  assert.deepEqual([desktop.plan.start, phone.plan.end, phone.status.phase, desktop.status.unsent],
    ["levski", "orison", "live", false]);
});

test("a page says it is connected again soon after the server returns, even without changes", async () => {
  const { clock, server, page } = setup();
  const desktop = page({ initial: plan([mission("a")]) });
  void desktop.sync.start();
  await clock.run(1000);
  server.restart(1500);
  await clock.run(500);
  assert.equal(desktop.status.phase, "offline");
  await clock.run(4000);
  assert.equal(desktop.status.phase, "live");
});

test("a server that lost its plan gets it back from the computer, not from a phone", async () => {
  const { clock, server, page } = setup();
  const [desktop, phone] = [page({ initial: plan([mission("a")]) }), page({ paired: true })];
  void desktop.sync.start();
  await clock.run(500);
  void phone.sync.start();
  await clock.run(500);
  desktop.sync.hide();
  server.restart(100);
  Object.assign(server, { plan: null, revision: 9000 });
  phone.change(({ missions }) => { missions[0].pickups[0].completed = true; });
  await clock.run(10_000);
  assert.deepEqual([server.plan, phone.status.phase, phone.status.unsent], [null, "waiting", true]);
  desktop.sync.show();
  await clock.run(1000);
  assert.equal(server.state().plan.missions[0].pickups[0].completed, true);
});

test("pages that keep undoing each other don't flood the server", async () => {
  const { clock, server, page } = setup();
  const pages = ["x", "y"].map((name) => {
    const opened = page({ initial: plan([mission("a")]) });
    const timer = () => {
      if (opened.plan.start !== name) opened.change((current) => { current.start = name; });
      clock.setTimeout(timer, 10);
    };
    void opened.sync.start();
    timer();
    return opened;
  });
  await clock.run(60_000);
  assert.ok(server.puts < 250, String(server.puts));
  assert.equal(pages.length, 2);
});

const { locations } = JSON.parse(readFileSync(new URL("../data/map.json", import.meta.url), "utf8"));
const cargoLocations = locations.filter(({ kind }) => kind !== "body").slice(0, 6);
const PLACES = cargoLocations.map(({ id }) => id);

/** Several devices that plan, follow the game, lose their connection and reopen the page. */
async function simulate(seed) {
  const random = randomSource(seed);
  const clock = createClock();
  const server = createServer(clock);
  const game = { hauls: [], ended: [], tracked: null };
  const done = new Set();
  const removed = new Set();
  const manual = new Set();
  const boxes = new Map();
  const nameOf = (item) => item.log?.id ?? item.title;
  const importer = createMissionSync({ cargoLocations, newId: random.id });

  const devices = Array.from({ length: 2 + random.below(3) }, (_, index) => {
    const network = createNetwork(clock, server, random);
    Object.assign(network, { delay: 20 + random.below(400), loss: random.pick([0, 0.1, 0.3]) });
    const device = { network, storage: createStorage(), paired: index > 0 && random.chance(0.6) };
    device.open = () => {
      const page = openPage({ clock, ...device, initial: plan([], { dismissedHauls: [], dismissedContract: null, placements: {} }) });
      device.page = page;
      void page.sync.start();
      const follow = (interval, react) => {
        const poll = () => {
          if (!page.open) return;
          // What the page knows of the game is a moment old when it reacts.
          const known = copy(game);
          clock.setTimeout(() => page.open && react(page.plan, known), random.below(200));
          clock.setTimeout(poll, interval);
        };
        clock.setTimeout(poll, random.below(interval));
      };
      follow(6000, (current, { hauls, ended }) => {
        const dismissed = new Set(current.dismissedHauls);
        page.hauls = hauls;
        if (!importer.importHauls(current.missions, { hauls, ended }, dismissed)) return;
        current.dismissedHauls = [...dismissed];
        page.save();
      });
      follow(3000, (current, { tracked }) => {
        if (!tracked || tracked.key === current.dismissedContract) return;
        if (importer.trackContract(current.missions, tracked.key, tracked, page.hauls ?? [],
          new Set(current.dismissedHauls))) page.save();
      });
    };
    device.open();
    return device;
  });

  let count = 0;
  const actions = [
    ({ page }) => page.change(({ missions }) => {
      const added = mission(random.id(), { title: "Manual " + ++count, pickups: [stop(random.pick(PLACES))], deliveries: [stop(random.pick(PLACES))] });
      manual.add(added.title);
      missions.push(added);
    }),
    ...Array(4).fill(({ page }) => {
      const item = random.pick(page.plan.missions);
      const role = random.pick(["pickups", "deliveries"]);
      const target = item && random.pick(item[role]);
      if (!target) return;
      page.change(() => { target.completed = true; });
      done.add(JSON.stringify([nameOf(item), role, target.location]));
      if (item.telemetry && !item.log) done.add(JSON.stringify([item.telemetry.key, role, target.location]));
    }),
    ({ page }) => {
      const item = random.pick(page.plan.missions.filter((candidate) => manual.has(candidate.title) && !boxes.has(candidate.title)));
      if (!item) return;
      boxes.set(item.title, [{ commodity: "Ice", counts: { 8: ++count } }]);
      page.change(() => { item.pickups[0].boxes = boxes.get(item.title); });
    },
    ({ page }) => {
      const item = random.chance(0.4) && random.pick(page.plan.missions);
      if (!item) return;
      removed.add(nameOf(item)).add(item.telemetry?.key);
      page.change((current) => {
        current.missions.splice(current.missions.indexOf(item), 1);
        if (item.log && !item.log.ended) current.dismissedHauls.push(item.log.id);
        if (item.telemetry) current.dismissedContract = item.telemetry.key;
      });
    },
    ({ page }) => page.change((current) => { current.start = random.pick(PLACES); }),
    () => {
      const id = "log-" + ++count;
      const place = () => ({ location: random.pick(PLACES), completed: false, objective: null });
      game.hauls.push({ id, definition: "def-" + id, title: "Haul " + id, objective: null, pickups: [place()], deliveries: [place()] });
      if (random.chance(0.6)) {
        game.tracked = { key: "key-" + id, contract_id: "def-" + id, title: "Haul " + id, objective: "Go", completed: 0, total: 2 };
      }
    },
    () => {
      const haul = random.pick(game.hauls);
      if (!haul) return;
      random.pick([haul.pickups, haul.deliveries])[0].completed = true;
      if (game.tracked) game.tracked.completed++;
      if (random.chance(0.3)) {
        game.hauls.splice(game.hauls.indexOf(haul), 1);
        game.ended.push({ id: haul.id, outcome: "Complete" });
      }
    },
    ({ page }) => page.sync.hide(),
    ({ page }) => page.sync.show(),
    ({ network }) => { network.online = !network.online; },
    (device) => {
      device.page.close();
      device.open();
    },
    () => { if (random.chance(0.3)) server.restart(random.below(5000)); },
  ];
  for (let step = 0; step < 60; step++) {
    random.pick(actions)(random.pick(devices));
    await clock.run(random.pick([0, 10, 300, 1500, 6000]));
  }

  for (const { network, page } of devices) {
    Object.assign(network, { online: true, loss: 0 });
    page.sync.show();
  }
  await clock.run(120_000);
  const puts = server.puts;
  await clock.run(60_000);
  assert.equal(server.puts, puts, "every device is quiet");
  const { missions } = server.state().plan;
  for (const { page } of devices) {
    assert.equal(text(page.plan), server.plan);
    assert.deepEqual(page.status.unsent, false);
  }
  const unique = (list) => assert.equal(new Set(list).size, list.length, "duplicates in " + list);
  unique(missions.map(({ id }) => id));
  unique(missions.flatMap(({ log }) => log ? [log.id] : []));
  unique(missions.flatMap(({ telemetry }) => telemetry ? [telemetry.key] : []));
  for (const title of manual) {
    if (!removed.has(title)) assert.ok(missions.some((item) => item.title === title), title + " is lost");
  }
  for (const entry of done) {
    const [name, role, location] = JSON.parse(entry);
    if (removed.has(name)) continue;
    const item = missions.find((candidate) => nameOf(candidate) === name || candidate.telemetry?.key === name);
    // A tracked contract that was removed before its log entry was known comes back from the log.
    if (!item || [nameOf(item), item.telemetry?.key, item.title].some((known) => removed.has(known))) continue;
    assert.equal(item[role].find((candidate) => candidate.location === location)?.completed, true, entry + " is undone");
  }
  for (const [title, expected] of boxes) {
    const item = missions.find((candidate) => candidate.title === title);
    // A mission that was removed can come back with only the edit that brought it back.
    if (item && !removed.has(title)) assert.deepEqual(item.pickups[0].boxes, expected);
  }
}

test("devices always converge, whatever happens to them and their connections", async () => {
  const first = Number(process.env.PLAN_SYNC_SEED ?? 1);
  const count = Number(process.env.PLAN_SYNC_RUNS ?? 40);
  for (let seed = first; seed < first + count; seed++) {
    try {
      await simulate(seed);
    } catch (error) {
      throw new Error("PLAN_SYNC_SEED=" + seed + " fails: " + error.message, { cause: error });
    }
  }
});

import assert from "node:assert/strict";
import test from "node:test";
import { followLog, followMarks, followNews, isTickDue, payDelivered, payFinished, payMarked, putParts, strayParts, tidyHauls } from "../web/hauls.js";
import { cargoLots } from "../web/mission-cargo.js";
import { mergePlans } from "../web/plan-sync.js";
import { activeRun, joinParts, routeLoads, splitMission } from "../web/runs.js";
import { companion, haulServer } from "./hauls-server.mjs";

const copy = (value) => JSON.parse(JSON.stringify(value));
const place = (id) => ({ id, name: id });
const boxes = [{ size: 16, count: 4 }];
const cargo = [{ commodity: "Quartz", amount: 64 }];

/** A haul of Bo's with a part from Area18 to the depot for each of `mine`, and Ada holding those that are. */
function hauling({ mine = [true], poster = "b2", contract = null, me = "a1" } = {}) {
  const community = haulServer();
  const { id } = community.post(poster, {
    key: "k", title: "Quartz", note: null, contract,
    parts: mine.map(() => ({ mine: false, pickups: [{ place: place("area18"), cargo, boxes, done: false }], deliveries: [{ place: place("depot"), cargo, boxes: [], done: false }] })),
  });
  mine.forEach((it, index) => { if (it) community.claim(me, id, "q" + (index + 1)); });
  return { community, id };
}

const read = ({ missions, splits, hauls, dismissedHauls }) => ({ missions, splits: splits ?? {}, hauls: hauls ?? {}, dismissed: dismissedHauls ?? [] });
const write = (whole, { missions, splits, hauls, dismissed }) => ({ ...whole, missions, splits, hauls, dismissedHauls: dismissed });
const empty = () => ({ missions: [], splits: {}, hauls: {}, dismissedHauls: [], earnings: [] });

let ids = 0;
const newId = () => "m" + ++ids;
const holding = ({ community, id }, me = "a1") => write(empty(), putParts(read(empty()), community.get(me, id), { me, server: community.server, newId }).plan);

/** A page as app.js has it: a copy of the plan, what it was based on, and what it does with an answer of the app. */
function page(app) {
  const it = {
    base: copy(app.plan), plan: copy(app.plan), before: null, claims: new Set(), marks: [], changes: 0,
    pay(paid) {
      it.plan.earnings = paid.earnings;
      for (const mission of it.plan.missions) if (paid.missions.includes(mission.id)) mission.paid = true;
      for (const id of paid.hauls) it.plan.hauls[id] = { ...it.plan.hauls[id], paid: true };
    },
    settle(at) {
      it.pay(payMarked(read(it.plan), it.plan.earnings, it.claims, at));
      it.pay(payDelivered(read(it.plan), it.plan.earnings));
      it.plan = write(it.plan, tidyHauls(read(it.plan)));
    },
    hear(news = app.news(), at = 1000) {
      const { plan, marks } = followMarks(followNews(read(it.plan), news, newId, it.before), news);
      if (JSON.stringify(plan.missions) !== JSON.stringify(it.plan.missions)) it.changes++;
      it.before = news;
      it.marks.push(...marks);
      it.plan = write(it.plan, copy(plan));
      for (const { claim, done } of marks) if (done) it.claims.add(claim);
      it.settle(at);
      return it;
    },
    /** Merge with what the others did meanwhile, and share the result. */
    share() {
      const merged = mergePlans(it.base, it.plan, app.plan);
      app.plan = copy(merged);
      it.base = copy(merged);
      it.plan = copy(merged);
      it.settle(1000);
      if (JSON.stringify(it.plan) !== JSON.stringify(it.base)) it.share();
      return it;
    },
    /** The player ticks a stop here, or undoes it. */
    tick(key, location, completed = true) {
      const done = it.plan.missions.filter((mission) => mission[key].some((stop) => stop.location === location));
      for (const mission of done) mission[key].find((stop) => stop.location === location).completed = completed;
      if (completed) it.pay(payFinished(read(it.plan), it.plan.earnings, done.map(({ id }) => id), 1000));
      return it;
    },
    done: (key, location) => it.plan.missions.flatMap((mission) => mission[key].filter((stop) => stop.location === location).map(({ completed }) => Boolean(completed))),
  };
  return it;
}

/** Marks a stop in the browser, for whoever holds the part. */
function mark(community, id, part, [pickup, delivery], me = "a1") {
  const { claim } = community.get(me, id).parts.find((it) => it.id === part);
  community.progress(me, id, part, { claim, pickups: [pickup], deliveries: [delivery] });
}

test("a stop that was marked elsewhere is marked here, once, and undone when it is undone there", () => {
  const { community, id } = hauling();
  const app = companion(community, "a1", holding({ community, id }));
  const here = page(app).hear();
  assert.deepEqual(here.marks, []);
  mark(community, id, "q1", [true, false]);
  const { claim } = community.get("a1", id).parts[0];
  here.hear().share().hear().share().hear();
  assert.deepEqual(here.marks, [{ claim, title: "Quartz", role: "pickup", location: "area18", done: true, logged: false }]);
  assert.deepEqual(here.done("pickups", "area18"), [true]);
  assert.equal(app.report(), 0, "that isn't the player's doing, so it isn't sent back");
  mark(community, id, "q1", [false, false]);
  here.hear().share().hear();
  assert.deepEqual(here.marks.slice(1).map(({ done }) => done), [false]);
  assert.deepEqual(here.done("pickups", "area18"), [false]);
});

test("only the part with that claim is changed", () => {
  const { community, id } = hauling();
  const plan = read(holding({ community, id }));
  const { claim } = community.get("a1", id).parts[0];
  const entry = { id, part: "q1", claim, pickups: { area18: true }, deliveries: {} };
  const news = (extra) => ({ ...community.news("a1"), elsewhere: [{ ...entry, ...extra }] });
  assert.equal(followMarks(plan, news({})).marks.length, 1);
  for (const other of [{ claim: "older" }, { part: "q2" }, { id: "h9" }, { pickups: { depot: true, constructor: true } }]) {
    assert.equal(followMarks(plan, news(other)).plan, plan, JSON.stringify(other));
  }
  assert.equal(followMarks(plan, { ...news({}), server: "another/a" }).plan, plan, "another community or account");
  assert.equal(followMarks(plan, { ...news({}), state: "unreachable" }).plan, plan);
  assert.equal(followMarks(plan, community.news("a1")).plan, plan, "an older app says nothing about it");
  const own = { ...plan, missions: plan.missions.map(({ haul, ...mission }) => ({ ...mission, kept: { id, part: "q1", server: community.server } })) };
  assert.equal(followMarks(own, news({})).plan, own, "one that the player kept is theirs alone");
});

test("what the player does right after that is theirs, and stays", () => {
  const { community, id } = hauling();
  const app = companion(community, "a1", holding({ community, id }));
  const here = page(app).hear();
  mark(community, id, "q1", [true, false]);
  here.hear().share().tick("pickups", "area18", false).share();
  assert.equal(app.report(), 1);
  assert.equal(community.get("a1", id).parts[0].pickups[0].done, false);
  here.hear().share().hear();
  assert.deepEqual(here.done("pickups", "area18"), [false]);
  assert.equal(here.marks.length, 1);
});

/** Splits the only mission of a plan in two trips. */
function inTrips(plan) {
  const [whole] = plan.missions;
  const { parts } = splitMission(whole, null, 32, newId);
  return { ...plan, missions: parts.map((part, index) => ({ ...part, run: index + 1 })), splits: { [whole.id]: whole } };
}

test("every trip of a part gets the mark, which is told once, and the next run is due", () => {
  const { community, id } = hauling();
  const app = companion(community, "a1", inTrips(holding({ community, id })));
  const here = page(app);
  assert.equal(here.plan.missions.length, 2);
  assert.equal(activeRun(here.plan.missions), 1);
  here.tick("pickups", "area18").tick("pickups", "area18", false);
  here.plan.missions[0].pickups[0].completed = true;
  here.share();
  assert.equal(app.report(), 0, "one trip isn't all of it");
  mark(community, id, "q1", [true, false]);
  here.hear().share();
  assert.deepEqual(here.done("pickups", "area18"), [true, true]);
  assert.deepEqual(here.marks.map(({ title, role }) => [title, role]), [["Quartz", "pickup"]]);
  here.plan.missions[0].deliveries[0].completed = true;
  assert.equal(activeRun(here.plan.missions), 2);
  mark(community, id, "q1", [true, true]);
  here.share().hear();
  assert.equal(activeRun(here.plan.missions), null);
  assert.equal(here.plan.earnings.length, 1, "one contract, however many trips");
});

test("a stop that is undone elsewhere doesn't come back when the trips are joined", () => {
  const { community, id } = hauling();
  const plan = holding({ community, id });
  plan.missions[0].pickups[0].completed = true;
  const app = companion(community, "a1", plan);
  app.report();
  const [whole] = plan.missions;
  // Cargo aboard can only be on the first trip, so the second one gets its own from another pickup.
  app.plan = { ...plan, missions: [1, 2].map((number) => ({ ...copy(whole), id: newId(), part: { of: whole.id, number, count: 2 }, contract: whole.contract })), splits: { [whole.id]: copy(whole) } };
  const here = page(app).hear();
  mark(community, id, "q1", [false, false]);
  here.hear();
  assert.deepEqual(here.done("pickups", "area18"), [false, false]);
  assert.equal(here.marks.length, 1, "for both trips together");
  assert.equal(here.plan.splits[whole.id].pickups[0].completed, false);
});

test("the game's log has the last word, and it doesn't go back and forth", () => {
  const contract = { id: "c1", definition: null };
  const { community, id } = hauling({ contract });
  const app = companion(community, "a1", holding({ community, id }));
  const here = page(app).hear();
  const log = { hauls: [{ id: "c1", pickups: [{ location: "area18", completed: true }], deliveries: [{ location: "depot", completed: false }] }], ended: [] };
  const hearLog = () => {
    here.plan = write(here.plan, copy(followLog(read(here.plan), log).plan));
    here.share();
  };
  hearLog();
  assert.equal(app.report(), 1);
  mark(community, id, "q1", [false, false]);
  const changes = here.changes;
  let sent = 0;
  // Whichever comes first, over and over.
  for (let round = 0; round < 12; round++) {
    hearLog();
    here.hear();
    hearLog();
    here.share();
    sent += app.report();
  }
  assert.deepEqual(here.done("pickups", "area18"), [true]);
  assert.equal(community.get("a1", id).parts[0].pickups[0].done, true, "the community hears of it as well");
  assert.deepEqual([here.changes - changes, sent], [2, 1], "undone, and done again");
  assert.deepEqual(here.marks.map(({ done, logged }) => [done, logged]), [[false, true]], "said once");
  // What the player undoes here themselves is up to them.
  here.tick("pickups", "area18", false).share();
  for (let round = 0; round < 3; round++) {
    hearLog();
    app.report();
    here.hear().share();
  }
  assert.deepEqual(here.done("pickups", "area18"), [false]);
});

/** Ada's plan with a pickup that the game says is done, but that was undone in a browser. */
function undoneAgainstTheGame() {
  const { community, id } = hauling();
  const plan = holding({ community, id });
  Object.assign(plan.missions[0].pickups[0], { completed: true, loggedComplete: true });
  const app = companion(community, "a1", plan);
  app.report();
  mark(community, id, "q1", [false, false]);
  const here = page(app).hear();
  assert.deepEqual(here.done("pickups", "area18"), [false]);
  return { community, id, app, here };
}

test("another page finishes what a closed one began, and only once", () => {
  const { community, id, app, here } = undoneAgainstTheGame();
  here.share();
  // That page is closed. The next one knows only the plan, and so does an older one, which leaves it alone.
  const [next, other] = [page(app), page(app)];
  next.hear();
  assert.deepEqual(next.done("pickups", "area18"), [true]);
  other.hear().share();
  next.share();
  assert.equal(app.report(), 1);
  assert.equal(community.get("a1", id).parts[0].pickups[0].done, true);
  assert.equal(JSON.stringify(app.plan).includes("tickAgain"), false, "nothing is left to do");
  next.tick("pickups", "area18", false).share().hear().share();
  assert.deepEqual(next.done("pickups", "area18"), [false], "what the player undoes later stays so");
});

test("a stop isn't marked again before the app has seen that it was undone", () => {
  const { app, here } = undoneAgainstTheGame();
  const news = app.news();
  assert.equal(news.elsewhere?.length, 1);
  assert.deepEqual(here.hear(news).done("pickups", "area18"), [false]);
  assert.deepEqual(here.share().hear().done("pickups", "area18"), [true]);
});

test("a stop that is due to be marked again is forgotten once somebody has marked it", () => {
  const { community, app, here } = undoneAgainstTheGame();
  here.share();
  // As an older page does it, which doesn't know what else is there.
  here.tick("pickups", "area18").share().hear().share();
  assert.equal(JSON.stringify(app.plan).includes("tickAgain"), false);
  const plan = read(app.plan);
  assert.equal(isTickDue(plan, community.server), false);
});

test("a stop is still marked again if its mission is split, joined or kept meanwhile", () => {
  const { community, here } = undoneAgainstTheGame();
  assert.equal(isTickDue(read(here.plan), community.server), true);
  assert.equal(isTickDue(read(here.plan), "another/a"), false);
  const news = community.news("a1");
  const pickups = (plan) => plan.missions.map((mission) => mission.pickups[0].completed);
  const split = inTrips(here.plan);
  const finished = followMarks(read(split), news).plan;
  assert.deepEqual(pickups(finished), [true, true]);
  const [whole] = here.plan.missions;
  const joined = joinParts(split.missions, { [whole.id]: { ...whole, pickups: whole.pickups.map(({ tickAgain, ...stop }) => stop) } }, whole.id);
  assert.equal(joined.reason, null);
  assert.deepEqual(pickups(followMarks({ ...read(here.plan), missions: joined.missions }, news).plan), [true]);
  const { haul: { claim, ...kept }, ...own } = whole;
  assert.deepEqual(pickups(followMarks({ ...read(here.plan), missions: [{ ...own, kept }] }, news).plan), [true]);
  assert.deepEqual(pickups(followMarks(read(here.plan), { ...news, server: "another/a" }).plan), [false]);
});

test("a contract that the game has completed stays so", () => {
  const { community, id } = hauling();
  const plan = holding({ community, id });
  for (const stop of [...plan.missions[0].pickups, ...plan.missions[0].deliveries]) stop.completed = true;
  plan.missions[0].log = { ended: "complete" };
  const { claim } = community.get("a1", id).parts[0];
  const news = { ...community.news("a1"), elsewhere: [{ id, part: "q1", claim, pickups: {}, deliveries: { depot: false } }] };
  const undone = followMarks(read(plan), news);
  assert.equal(undone.marks[0].logged, true);
  const again = followMarks(undone.plan, community.news("a1"));
  assert.deepEqual([again.plan.missions[0].deliveries[0].completed, again.marks], [true, []]);
});

test("a delivery can be marked before its pickup, and the plan copes", () => {
  const { community, id } = hauling();
  const app = companion(community, "a1", holding({ community, id }));
  const here = page(app).hear();
  mark(community, id, "q1", [false, true]);
  here.hear().share();
  const [mission] = here.plan.missions;
  assert.deepEqual([mission.pickups[0].completed, mission.deliveries[0].completed], [false, true]);
  const { lots, unresolved } = cargoLots([mission]);
  assert.deepEqual([lots, unresolved], [[], []], "nothing left to load, and nothing to ask");
  assert.deepEqual(routeLoads([mission], lots)[0].pickups.map(({ load }) => load), [0], "the stop that is left takes no space");
  assert.deepEqual(here.plan.earnings, [], "it isn't finished yet");
  here.tick("pickups", "area18").share().hear();
  assert.equal(here.plan.earnings.length, 1);
});

test("the bay that was planned for the cargo stays its bay", () => {
  const { community, id } = hauling();
  const plan = holding({ community, id });
  const app = companion(community, "a1", plan);
  const [before] = cargoLots(plan.missions).lots;
  mark(community, id, "q1", [true, false]);
  const [after] = cargoLots(page(app).hear().hear().plan.missions).lots;
  assert.deepEqual([before.id === after.id, before.aboard, after.aboard], [true, false, true]);
});

test("a part that was finished elsewhere is earned once, however many devices hear of it", () => {
  for (const order of [[0, 1, 2], [2, 1, 0], [1, 2, 0]]) {
    const { community, id } = hauling();
    const app = companion(community, "a1", holding({ community, id }));
    const [one, other, phone] = [page(app), page(app), page(app)];
    one.hear();
    other.hear();
    mark(community, id, "q1", [true, true]);
    assert.equal(community.get("a1", id).outcome, "delivered", "that stop closes the haul");
    const news = app.news();
    one.hear(news, 1000);
    other.hear(news, 2000);
    // The phone doesn't hear from the community, but the player ticks the same there.
    phone.tick("pickups", "area18").tick("deliveries", "depot");
    for (const at of order) [one, other, phone][at].share();
    for (let round = 0; round < 3; round++) for (const it of [one, other]) it.hear().share();
    phone.share();
    for (const it of [one, other, phone]) {
      assert.equal(it.plan.earnings.length, 1);
      assert.deepEqual([it.plan.missions[0].paid, ...it.done("deliveries", "depot")], [true, true]);
    }
    // Undoing a stop and doing it again earns nothing more.
    one.tick("deliveries", "depot", false).share().tick("deliveries", "depot").share();
    assert.equal(app.plan.earnings.length, 1);
  }
});

test("a page that was in the background for an hour takes over what is missing, and earns the part", () => {
  const { community, id } = hauling();
  const app = companion(community, "a1", holding({ community, id }));
  const here = page(app).hear();
  // Meanwhile the phone loads the cargo, and the delivery is marked in a browser.
  page(app).tick("pickups", "area18").share();
  app.report();
  mark(community, id, "q1", [true, true]);
  // The community's news can come before the plan does.
  here.hear();
  assert.deepEqual([here.plan.earnings.length, ...here.done("pickups", "area18")], [0, false]);
  here.share();
  assert.deepEqual([...here.done("pickups", "area18"), ...here.done("deliveries", "depot")], [true, true]);
  assert.equal(app.plan.earnings.length, 1);
  here.hear().share().hear();
  assert.deepEqual([app.plan.earnings.length, here.marks.length], [1, 1]);
});

test("the player's own haul that closes by a stop marked elsewhere is earned once, as what it was made from", () => {
  const community = haulServer();
  const original = { id: "w", title: "Quartz", reward: 90_000, included: true, pickups: [{ location: "area18", completed: false }], deliveries: [{ location: "depot", completed: false }] };
  const parts = [{ mine: true, pickups: [{ place: place("area18"), cargo, boxes, done: false }], deliveries: [{ place: place("depot"), cargo, boxes: [], done: false }] }];
  const haul = community.post("a1", { key: "k", title: "Quartz", note: null, contract: null, parts });
  const plan = write(empty(), putParts({ ...read(empty()), missions: [original] }, haul, { me: "a1", server: community.server, newId, original }).plan);
  const app = companion(community, "a1", plan);
  const [one, other] = [page(app).hear(), page(app).hear()];
  mark(community, haul.id, "q1", [true, true]);
  for (let round = 0; round < 3; round++) for (const it of [one, other]) it.hear().share();
  assert.deepEqual(app.plan.earnings.map(({ id, amount }) => [id, amount]), [["w", 90_000]]);
});

test("only parts that still have to be flown and aren't in the plan are strays", () => {
  const { community, id } = hauling({ mine: [true, false, true, true] });
  const strays = (plan, me = "a1") => strayParts(plan, community.news(me), (it) => community.get(me, it)).map(({ part, number, parts, title }) => [part, number, parts, title]);
  const none = read(empty());
  assert.deepEqual(strays(none), [["q1", 1, 4, "Quartz"], ["q3", 3, 4, "Quartz"], ["q4", 4, 4, "Quartz"]]);
  mark(community, id, "q3", [true, true]);
  const { plan } = putParts(none, community.get("a1", id), { me: "a1", server: community.server, newId, parts: ["q1"] });
  assert.deepEqual(strays(plan), [["q4", 4, 4, "Quartz"]], "neither what is delivered nor what is in the plan");
  assert.deepEqual(strays(none, "b2"), [], "somebody else's parts are theirs");
  community.close("b2", id, "cancelled");
  assert.deepEqual(strays(none), []);
});

test("a posting whose answer got lost isn't offered beside the whole mission", () => {
  const { community } = hauling({ poster: "a1" });
  const strays = (missions) => strayParts({ ...read(empty()), missions }, community.news("a1"), (it) => community.get("a1", it)).length;
  assert.equal(strays([{ id: "w", title: "Quartz", pickups: [], deliveries: [] }]), 0);
  assert.equal(strays([{ id: "w", title: "Copper", pickups: [], deliveries: [] }]), 1, "such as one that was posted on another computer");
});

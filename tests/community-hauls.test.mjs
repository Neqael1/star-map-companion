import assert from "node:assert/strict";
import test, { mock } from "node:test";
import { cargoText, countParts, createCommunityHauls, createNewsQueue, hasHauls, haulDelay, haulParty, marksText, partState, partyQuestion, scuText, suitedText, withHauls } from "../web/community-hauls.js";
import { fitProblem, postKey, putParts, tidyHauls } from "../web/hauls.js";
import { haulServer } from "./hauls-server.mjs";
import { pageWith } from "./small-dom.mjs";

const ready = { state: "ready", server: "club/a", me: "a1", manage: false, revision: 3, open: [], closed: [], mine: [], unsent: 0 };
const scu = (commodity, amount) => ({ commodity, amount, unit: "SCU" });
const stop = (location, extra) => ({ location, completed: false, ...extra });
const hex = (number) => String(number).padStart(32, "0");
const mission = (extra) => ({
  id: hex(1), title: "Junior | Small Haul", reward: 90_000, included: true,
  pickups: [stop("north", { cargo: [scu("Copper", 60)] }), stop("south", { cargo: [scu("Quartz", 40)] })],
  deliveries: [stop("depot", { cargo: [scu("Copper", 60), scu("Quartz", 40)] })], ...extra,
});
const PLACES = { north: "North Outpost", south: "South Outpost", depot: "Depot" };

/** What was asked for is done once everything that was waiting has run. Nothing here waits for a clock. */
const settled = () => new Promise((resolve) => setImmediate(resolve));

/** What a browser keeps. */
const memory = () => {
  const kept = new Map();
  return { getItem: (key) => kept.get(key) ?? null, setItem: (key, value) => void kept.set(key, value) };
};

/** The two windows of a member, and what is offered beside the missions, with the community in memory and timers that only run when told. */
function member(community, me = "a1", missions = [], { fail = null, ship = null, placeName = (id) => PLACES[id] ?? "", live = null, storage = memory() } = {}) {
  const root = pageWith("community-hauls", "post-dialog", "missions-title", "haul-offers");
  const [, dialog, title, offers] = document.body.children;
  dialog.open = false;
  let number = me === "a1" ? 100 : 200;
  const app = {
    root, dialog, plan: { missions, splits: {}, hauls: {}, dismissed: [] }, said: [], undo: null, calls: [], fail, extra: {}, changes: 0,
    offers, title, live, storage, claims: [], entered: [], windows: 0, slow: null, saved: 1, asked: 0, next: null, silent: false,
    ship, start: "depot", planned: [], goes: () => true,
    $: (id) => root.querySelector("#" + id) ?? dialog.querySelector("#" + id),
    key: (key) => [root, dialog, offers].map((box) => box.querySelector('[data-key="' + key + '"]')).find(Boolean) ?? null,
    status: () => app.$("community-hauls-status").textContent,
    /** What is offered beside the missions. */
    offered: () => offers.hidden ? [] : offers.children.map((row) => row.firstChild.textContent),
    /** There is news about the party. */
    async hear(next) {
      app.live = next;
      app.asked++;
      app.hauls.partyChanged();
      await settled();
    },
    async press(key) {
      const node = app.key(key) ?? app.$(key);
      node.focus();
      node.click();
      await settled();
    },
    async submit() {
      app.$("post-send").focus();
      app.$("post-form").dispatchEvent(new Event("submit", { cancelable: true }));
      await settled();
    },
    async wait(time = 10_000) {
      mock.timers.tick(time);
      await settled();
    },
    type(key, text) {
      app.key(key).value = text;
      app.key(key).dispatchEvent(new Event("input"));
    },
  };
  const answer = (path, method = "GET", body) => {
    const [, id, , part, what, account] = path.split("/").slice(1).map(decodeURIComponent);
    if (id === "free-parts") return community.freeParts();
    if (!id) return method === "POST" ? community.post(me, body) : { ...community.news(me, app.plan.missions.flatMap(({ haul, kept }) => haul?.id ?? kept?.id ?? [])), ...app.extra };
    if (method === "GET") return community.get(me, id);
    if (path.endsWith("/close")) return community.close(me, id, body.outcome);
    if (what === "seats") return community.seats(me, id, part, body);
    if (what === "crew") return method === "PUT" ? community.join(me, id, part, body) : community.unseat(me, id, part, account, body.claim);
    return method === "POST" ? community.claim(me, id, part) : community.free(me, id, part, body.claim);
  };
  app.hauls = createCommunityHauls({
    root, dialog, storage, offers: { root: offers, title }, settled() {}, changed() { app.changes++; },
    openWindow() {
      app.windows++;
      app.hauls.show({ identity: "one", open: true, shown: true });
    },
    party: {
      news: () => app.live,
      async forHaul(id, expect) {
        app.entered.push(id);
        app.expected = expect;
        const answer = await app.enter(id, expect);
        app.live = answer;
        app.hauls.partyChanged();
        return { party: answer.party, me: "a1", more: "" };
      },
      /** The app is asked again, and may have news by now. */
      async look() {
        if (app.silent) return;
        app.live = app.next ?? app.live;
        app.asked++;
        app.hauls.partyChanged();
      },
      mark: () => app.asked,
      knows: (mark) => app.asked > mark,
      show() { app.entered.push("shown"); },
    },
    async call(path, method, body) {
      app.calls.push([method ?? "GET", path, body]);
      if (app.slow && !(path === "/hauls" && !method)) await app.slow;
      if (app.fail) throw app.fail;
      return structuredClone(answer(path, method, body));
    },
    plan: {
      read: () => app.plan,
      write(next) {
        app.plan = tidyHauls(next);
        app.hauls.planChanged();
      },
      follow(change) {
        const { plan, claims } = change(app.plan);
        app.plan = plan;
        app.claims.push(...claims);
      },
      newId: () => hex(++number), definition: () => null, placeName,
      mission: (id) => app.plan.missions.find((it) => it.id === id),
      postKey(id, fresh) {
        const found = app.plan.missions.find((it) => it.id === id);
        if (fresh || !postKey(found)) found.postKey = hex(++number);
        return postKey(found);
      },
      misfit: (part) => app.ship ? fitProblem(app.ship, part) : null,
      route() {
        const open = app.plan.missions.flatMap(({ pickups, deliveries }) => [...pickups, ...deliveries]).filter(({ completed }) => !completed);
        return { ship: app.ship, start: app.start, end: null, stops: open.map(({ location }) => location), key: JSON.stringify([app.ship?.name, app.start, app.plan.missions]) };
      },
      async goesAlong(part) {
        app.planned.push(part.id);
        return app.goes(part);
      },
      saved: () => app.saved,
      announce(text, undo, label) {
        app.said.push(text);
        Object.assign(app, { undo, label });
      },
      tell({ text, work, label, holds, said }) {
        if (app.busy) return;
        if (holds && !holds()) return;
        app.said.push(text);
        Object.assign(app, { undo: work, label });
        said?.();
      },
    },
  });
  return app;
}

/** Runs with timers that stand still until they are told. */
const screen = (name, run) => test(name, async () => {
  mock.timers.enable({ apis: ["setTimeout", "Date"], now: 1_000_000 });
  try {
    await run();
  } finally {
    mock.timers.reset();
  }
});

async function looking(app) {
  await settled();
  app.hauls.show({ identity: "one", open: true, shown: true });
  await settled();
  return app;
}

const post = (community, me, whole = mission(), mine = []) => community.post(me, {
  key: hex(Math.random()), title: whole.title, note: null, contract: null,
  parts: whole.pickups.map((from, index) => ({
    pickups: [{ place: { id: from.location, name: "Theirs" }, cargo: from.cargo.map(({ commodity, amount }) => ({ commodity, amount })), boxes: [], done: false }],
    deliveries: [{ place: { id: "depot", name: "Theirs" }, cargo: from.cargo.map(({ commodity, amount }) => ({ commodity, amount })), boxes: [], done: false }],
    mine: mine.includes(index),
  })),
});

test("hauls are shown only where the community has them", () => {
  const sections = ["online", "account", "members"];
  assert.deepEqual(withHauls(sections, ready), ["online", "hauls", "account", "members"]);
  assert.deepEqual(withHauls(sections, { ...ready, state: "unreachable" }), ["online", "hauls", "account", "members"], "with what was read last");
  assert.deepEqual(withHauls([], { ...ready, state: "unreachable" }), ["hauls", "account"]);
  for (const none of [null, undefined, {}, { ...ready, server: null }, { ...ready, state: "unsupported" }, { ...ready, state: "loading", revision: null }]) {
    assert.equal(hasHauls(none), false);
    assert.deepEqual(withHauls(sections, none), sections);
  }
});

test("news is asked for often while the window is open, and not at all while nobody sees the page", () => {
  assert.equal(haulDelay({ hidden: false, open: true }), 2000);
  assert.equal(haulDelay({ hidden: false, open: false }), 10_000);
  assert.equal(haulDelay({ hidden: true, open: true }), null);
});

test("parts and cargo are told in words", () => {
  const counts = { parts: 6, free: 2, picked_up: 1, delivered: 1, closed_at: null, outcome: null };
  assert.equal(countParts(counts), "6 parts: 2 free, 2 claimed, 1 on the way, 1 delivered");
  assert.equal(countParts({ ...counts, parts: 1, free: 1, picked_up: 0, delivered: 0 }), "1 part: 1 free");
  assert.match(countParts({ ...counts, closed_at: 1, outcome: "cancelled" }), /^Cancelled /);
  assert.deepEqual([scuText(null), scuText(2025)], ["Amount not known", "2,025 SCU"]);
  assert.equal(cargoText({ cargo: [{ commodity: "Copper", amount: 96 }], boxes: [{ size: 16, count: 6 }] }), "96 SCU of Copper (6 × 16 SCU)");
  assert.equal(cargoText({ cargo: [{ commodity: "Copper", amount: null }], boxes: [] }), "Copper");
  assert.equal(cargoText({ cargo: [], boxes: [] }), "");
  const part = (holder, loaded, done) => ({ holder, pickups: [{ done: loaded }], deliveries: [{ done }] });
  const ada = { id: "a1", name: "Ada" };
  assert.deepEqual([part(null, false, false), part(ada, false, false), part(ada, true, false), part(ada, true, true)].map((it) => partState(it, "b2")),
    ["Free", "Claimed by Ada", "Ada is on the way", "Delivered by Ada"]);
  assert.deepEqual([part(ada, false, false), part(ada, true, false), part(ada, true, true)].map((it) => partState(it, "a1")), ["Claimed by you", "You are on the way", "You delivered it"]);
});

screen("without hauls in the community nothing shows, and nothing can be posted", async () => {
  const app = member(haulServer(), "a1", [mission()], { fail: new Error("Not found.") });
  await looking(app);
  assert.equal(app.root.hidden, true);
  assert.equal(app.hauls.canPost(), false);
  assert.equal(app.hauls.news(), null);
  app.fail = null;
  app.extra = { state: "unsupported", server: null, revision: null };
  await app.wait();
  assert.deepEqual([app.root.hidden, app.hauls.canPost()], [true, false]);
  app.extra = {};
  const { changes } = app;
  await app.wait();
  assert.deepEqual([app.root.hidden, app.hauls.canPost(), app.changes - changes], [false, true, 1], "they came with an update of the server");
});

screen("a part is claimed from the list, and the keyboard keeps its place", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const app = await looking(member(community));
  await app.press("haul:" + id);
  assert.equal(document.activeElement.id, "community-haul-title");
  assert.match(app.$("community-haul-parts").textContent, /North Outpost.*60 SCU of Copper/, "places have the names of the player's own map");
  app.key("claim:q2").focus();
  community.claim("c3", id, "q1");
  await app.wait();
  assert.equal(document.activeElement, app.key("claim:q2"), "after a redraw by what somebody else did");
  assert.equal(app.key("claim:q1"), null);
  await app.press("claim:q2");
  assert.equal(app.$("community-hauls-status").textContent, "You claimed part 2. It is in your plan.");
  assert.equal(document.activeElement, app.key("part:q2"));
  assert.deepEqual(app.plan.missions.map(({ title, haul }) => [title, haul.part]), [["Junior | Small Haul (part 2 of 2)", "q2"]]);
});

screen("a part that somebody else has just claimed doesn't get into the plan", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const app = await looking(member(community));
  await app.press("haul:" + id);
  const late = app.key("claim:q1");
  community.claim("c3", id, "q1");
  late.click();
  await settled();
  assert.equal(app.$("community-hauls-status").textContent, "Somebody else has just claimed this part.");
  assert.deepEqual(app.plan.missions, []);
  assert.equal(document.activeElement.id, "community-haul-title");
  assert.match(app.$("community-haul-parts").textContent, /Claimed by Cy/, "and the page has caught up");
});

screen("what doesn't fit is asked about, and Cancel changes nothing", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const ship = { name: "Small Ship", capacity: 46, bays: [{ id: "bay", capacity: 46, max_container_scu: 32, grids: [] }] };
  const app = await looking(member(community, "a1", [], { ship }));
  await app.press("haul:" + id);
  assert.match(app.$("community-haul-parts").textContent, /It doesn't fit your Small Ship in one trip\./);
  await app.press("claim:q1");
  assert.equal(document.activeElement, app.key("no:claim:q1"));
  assert.equal(app.calls.some(([method]) => method === "POST"), false);
  await app.press("no:claim:q1");
  assert.equal(document.activeElement, app.key("claim:q1"));
  await app.press("claim:q1");
  await app.press("yes0:claim:q1");
  assert.equal(app.plan.missions.length, 1);
});

screen("a part with places that the app doesn't know can't be claimed", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const app = await looking(member(community, "a1", [], { placeName: (place) => place === "north" ? "" : PLACES[place] ?? "" }));
  await app.press("haul:" + id);
  assert.match(app.$("community-haul-parts").textContent, /Theirs/, "but its name can be read");
  await app.press("claim:q1");
  assert.match(app.$("community-hauls-status").textContent, /doesn't have every place/);
  assert.equal(community.get("a1", id).parts[0].holder, null);
});

screen("giving back, freeing and closing ask first, and only those who may do it", async () => {
  const community = haulServer();
  const { id } = post(community, "a1", mission(), [0]);
  community.claim("b2", id, "q2");
  const other = await looking(member(community, "c3"));
  await other.press("haul:" + id);
  assert.deepEqual(["free:q1", "free:q2", "back:q1", "close"].map(other.key), [null, null, null, null]);

  const app = await looking(member(community, "a1"));
  await app.press("haul:" + id);
  await app.press("free:q2");
  assert.match(app.root.textContent, /Bo loses it/);
  await app.press("yes0:free:q2");
  assert.equal(community.get("a1", id).parts[1].holder, null);
  assert.equal(document.activeElement, app.key("part:q2"));
  await app.press("close");
  assert.equal(document.activeElement.textContent, "Keep it open");
  await app.press("yes1:close");
  assert.equal(community.get("a1", id).outcome, "cancelled");
  assert.equal(app.key("close"), null);
  assert.equal(document.activeElement.id, "community-haul-title");
});

/** Enter as a browser has it: held down, it repeats, and it presses the button that has the focus by then. */
async function enter(repeat = false) {
  const node = document.activeElement;
  const event = Object.assign(new Event("keydown", { cancelable: true }), { key: "Enter", repeat });
  // Events of the small page don't rise, so the window hears it by itself.
  Object.defineProperty(event, "target", { value: node });
  let root = node;
  while (root.parentElement !== document.body) root = root.parentElement;
  root.dispatchEvent(event);
  if (!event.defaultPrevented && node.tagName === "button") node.click();
  await settled();
}

screen("Enter pressed twice, or held down, does only what was asked", async () => {
  const community = haulServer();
  const { id } = post(community, "a1", mission(), [0]);
  community.claim("b2", id, "q2");
  const app = await looking(member(community, "a1"));
  const holders = () => community.get("a1", id).parts.map(({ holder }) => holder?.id ?? null);
  await app.press("haul:" + id);
  for (const [question, after] of [["free:q2", ["a1", null]], ["back:q1", [null, null]]]) {
    await app.press(question);
    app.key("yes0:" + question).focus();
    for (const repeat of [false, false, true, true]) await enter(repeat);
    assert.deepEqual(holders(), after, question);
    assert.equal(document.activeElement, app.key("part:" + question.split(":")[1]));
  }
  app.key("claim:q1").focus();
  for (const repeat of [false, true, true, true]) await enter(repeat);
  assert.deepEqual(holders(), ["a1", null]);
  assert.equal(app.key("no:back:q1"), null, "nor is anything asked");
  // The second click of a double-click may be on another button already.
  app.key("claim:q2").dispatchEvent(Object.assign(new Event("click"), { detail: 2 }));
  await settled();
  assert.deepEqual(holders(), ["a1", null]);

  app.key("back:q1").focus();
  for (const repeat of [false, true]) await enter(repeat);
  assert.equal(document.activeElement, app.key("no:back:q1"), "a question isn't cancelled by the key that asked it");
  app.key("yes0:back:q1").focus();
  await enter();
  app.plan = { ...app.plan, hauls: { [id]: { title: "x", server: "club/a", posted: true, original: mission(), pickups: {}, deliveries: {} } } };
  await app.press("close");
  app.key("yes1:close").focus();
  for (const repeat of [false, false, true]) await enter(repeat);
  assert.equal(community.get("a1", id).outcome, "cancelled");
  assert.ok(app.key("restore"));
  assert.deepEqual(app.plan.missions, [], "it wasn't put back as well");
});

screen("a contract that only telemetry knows of isn't posted unless the app says that it may be shared", async () => {
  const tracked = { ...mission(), telemetry: { key: "k" } };
  const app = await looking(member(haulServer(), "a1", [tracked]));
  app.hauls.post(hex(1));
  assert.equal(app.dialog.open, false);
  assert.match(app.said.at(-1), /^This contract only came from the game's telemetry/);

  app.extra = { shared_telemetry: true };
  await app.wait();
  app.hauls.post(hex(1));
  assert.equal(app.dialog.open, true);
  // It may be another version of the app by the time it is posted.
  app.extra = { shared_telemetry: false };
  await app.wait();
  await app.submit();
  assert.match(app.$("post-feedback").textContent, /can't be posted now/);
  assert.equal(app.calls.filter(([method, path]) => method === "POST" && path === "/hauls").length, 0);
});

screen("holding Enter in the window for posting writes lines, and posts nothing", async () => {
  const app = await looking(member(haulServer(), "a1", [mission()]));
  app.hauls.post(hex(1));
  for (const [id, stopped] of [["post-note", false], ["post-send", true]]) {
    app.$(id).focus();
    const event = Object.assign(new Event("keydown", { cancelable: true }), { key: "Enter", repeat: true });
    Object.defineProperty(event, "target", { value: app.$(id) });
    app.dialog.dispatchEvent(event);
    assert.equal(event.defaultPrevented, stopped, id);
  }
});

screen("a haul that couldn't be read is read again once the community is back", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const app = await looking(member(community));
  app.fail = Object.assign(new Error("Could not reach the community."), { code: "unreachable" });
  await app.press("haul:" + id);
  assert.match(app.$("community-haul-parts").textContent, /Loading/);
  assert.equal(app.$("community-hauls-status").textContent, "Could not reach the community.");
  // The app has the list from before, but reading still fails.
  const news = { ...community.news("a1"), state: "unreachable" };
  app.fail = null;
  app.extra = news;
  await app.wait(2000);
  assert.match(app.$("community-haul-parts").textContent, /Loading/);
  app.extra = {};
  await app.wait(2000);
  assert.match(app.$("community-haul-parts").textContent, /60 SCU of Copper/);
  assert.equal(app.$("community-hauls-status").textContent, "");
});

screen("a haul that is gone doesn't look as if it was still loading", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const app = await looking(member(community));
  app.fail = Object.assign(new Error("This haul isn't there any more."), { code: "not_found" });
  await app.press("haul:" + id);
  const reads = () => app.calls.filter(([, path]) => path !== "/hauls").length;
  assert.equal(app.$("community-hauls-status").textContent, "This haul isn't there any more.");
  assert.doesNotMatch(app.root.textContent, /Loading/);
  app.fail = null;
  const before = reads();
  await app.wait(2000);
  assert.equal(reads(), before, "it isn't asked for again and again");
});

screen("a mission is posted with the player's own parts, and undone as it was", async () => {
  const community = haulServer();
  const app = await looking(member(community, "a1", [mission()]));
  app.hauls.post(hex(1));
  assert.equal(document.activeElement.id, "post-title");
  app.key("mine:p2").checked = true;
  app.key("mine:p2").dispatchEvent(new Event("change"));
  assert.equal(app.$("post-summary").textContent, "2 parts, 1 of them yours.");
  app.$("post-note").value = "Meet at the depot";
  await app.submit();
  assert.equal(app.dialog.open, false);
  assert.deepEqual(app.said, ["Posted to the community. 1 part stays in your plan."]);
  const sent = app.calls.find(([method]) => method === "POST")[2];
  assert.deepEqual(Object.keys(sent).sort(), ["contract", "key", "note", "parts", "title"]);
  assert.doesNotMatch(JSON.stringify(sent), /90000|reward|ship|included/, "nothing else of the plan");
  assert.deepEqual(app.plan.missions.map(({ pickups }) => pickups.map(({ location }) => location)), [["south"]]);
  app.undo();
  await settled();
  await settled();
  assert.equal(app.said.at(-1), "The haul is cancelled and the mission is back.");
  assert.deepEqual(app.plan.missions.map(({ title, reward, pickups }) => [title, reward, pickups.length]), [["Junior | Small Haul", 90_000, 2]]);
});

screen("undoing a posting leaves the haul alone once somebody has a part of it", async () => {
  const community = haulServer();
  const app = await looking(member(community, "a1", [mission()]));
  app.hauls.post(hex(1));
  await app.submit();
  const [id] = community.hauls.keys();
  community.claim("b2", id, "q1");
  app.undo();
  await settled();
  assert.match(app.said.at(-1), /^Bo already claimed a part/);
  assert.equal(community.get("a1", id).closed_at, null);
  assert.deepEqual(app.plan.missions, []);
});

screen("posting that failed keeps what was entered, and trying again makes no second haul", async () => {
  const community = haulServer();
  const app = await looking(member(community, "a1", [mission()]));
  app.hauls.post(hex(1));
  app.$("post-note").value = "Bring a tractor beam";
  // It gets there, but the answer doesn't come back.
  const reach = community.post;
  community.post = (...request) => {
    reach(...request);
    throw Object.assign(new Error("Could not reach the community."), { code: "unreachable" });
  };
  await app.submit();
  assert.equal(app.$("post-feedback").textContent, "Could not reach the community. You can safely try again.");
  assert.equal(document.activeElement.id, "post-send");
  assert.deepEqual([app.dialog.open, app.$("post-note").value, app.plan.missions.length], [true, "Bring a tractor beam", 1]);
  community.post = reach;
  await app.submit();
  assert.equal(community.hauls.size, 1);
  assert.deepEqual([app.dialog.open, app.plan.missions.length], [false, 0]);
});

screen("amounts that don't add up are asked about once", async () => {
  const community = haulServer();
  const unknown = mission({ pickups: [stop("north"), stop("south")], deliveries: [stop("depot", { cargo: [scu("Copper", 100)] })] });
  const app = await looking(member(community, "a1", [unknown]));
  app.hauls.post(hex(1));
  app.type("amount:l1", "many");
  await app.submit();
  assert.match(app.$("post-feedback").textContent, /^Enter whole SCU/);
  assert.equal(document.activeElement, app.key("amount:l1"));
  app.type("amount:l1", "90");
  assert.equal(app.key("amount:l2").getAttribute("placeholder"), "10", "what is left");
  app.type("amount:l2", "90");
  await app.submit();
  assert.match(app.$("post-feedback").textContent, /100 SCU of Copper in all for Depot\. You entered 180\..*press Post again/);
  assert.equal(document.activeElement.id, "post-feedback", "so that Enter pressed twice doesn't post it");
  assert.equal(community.hauls.size, 0);
  await app.submit();
  assert.equal(community.hauls.size, 1);
});

screen("Enter in a field for dividing divides, and doesn't post", async () => {
  const community = haulServer();
  const app = await looking(member(community, "a1", [mission()]));
  app.hauls.post(hex(1));
  await app.press("divide:p1");
  const field = app.key("take:l1");
  assert.equal(document.activeElement, field);
  field.value = "20";
  app.$("post-form").dispatchEvent(new Event("submit", { cancelable: true }));
  await settled();
  assert.equal(community.hauls.size, 0);
  assert.match(app.$("post-parts").textContent, /Part 3/);
  assert.match(app.$("post-parts").textContent, /40 SCU of Copper.*20 SCU of Copper/);
});

screen("what others write is only ever text", async () => {
  const community = haulServer();
  const evil = '<img src=x onerror="alert(1)">';
  community.names.b2 = evil;
  const { id } = community.post("b2", {
    key: hex(9), title: evil, note: evil, contract: null, parts: [{ mine: true, pickups: [], deliveries: [{ place: { id: "elsewhere", name: evil }, cargo: [{ commodity: evil, amount: 5 }], boxes: [], done: false }] }],
  });
  const app = await looking(member(community));
  await app.press("haul:" + id);
  assert.equal(app.root.textContent.split(evil).length - 1 >= 5, true, "title, note, poster, place and cargo");
  assert.equal([...app.root.all()].some(({ tagName }) => tagName === "img"), false);
  assert.doesNotMatch(String(createCommunityHauls), /innerHTML|insertAdjacentHTML/);
});

screen("the news of others is said once, in the window or beside it", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const app = member(community, "a1");
  await settled();
  community.claim("b2", id, "q1");
  await app.wait();
  await app.wait();
  assert.deepEqual(app.said, ["Bo claimed part 1 of Junior | Small Haul."]);
  await looking(app);
  community.claim("c3", id, "q2");
  await app.wait(2000);
  assert.equal(app.$("community-hauls-status").textContent, "Cy claimed part 2 of Junior | Small Haul.");
  assert.equal(app.said.length, 1);
});

/* Stops marked elsewhere */

test("what was marked elsewhere is told in one sentence for each part", () => {
  const mark = (role, location, extra) => ({ claim: "c1", title: "Quartz", role, location, done: true, logged: false, ...extra });
  const say = (...marks) => marksText(marks, (id) => PLACES[id]);
  assert.deepEqual(say(mark("pickup", "north")), ["Marked on another device: picked up at North Outpost for Quartz."]);
  assert.deepEqual(say(mark("pickup", "north"), mark("pickup", "south"), mark("delivery", "depot"), mark("delivery", "depot", { claim: "c2", title: "Copper", done: false })),
    ["Marked on another device: picked up at North Outpost and South Outpost, delivered at Depot for Quartz.", "Undone on another device: delivered at Depot for Copper."]);
  assert.match(say(mark("pickup", "north", { done: false, logged: true }))[0], /^Undone on another device: .* The game's log says that it is done, so it is marked again\.$/);
});

screen("a stop that was marked elsewhere is in the plan, and said once", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const app = member(community);
  await settled();
  const { claim } = community.claim("a1", id, "q1").parts[0];
  app.plan = putParts(app.plan, community.get("a1", id), { me: "a1", server: "club/a", newId: () => hex(7) }).plan;
  await app.wait();
  app.extra = { elsewhere: [{ id, part: "q1", claim, pickups: { north: true }, deliveries: {} }] };
  await app.wait();
  assert.equal(app.plan.missions[0].pickups[0].completed, true);
  assert.deepEqual(app.claims, [claim], "so that it can be earned");
  assert.equal(app.said.at(-1), "Marked on another device: picked up at North Outpost for Junior | Small Haul (part 1 of 2).");
  const said = app.said.length;
  // The app is asked again soon, and may not have the plan yet.
  const asked = app.calls.length;
  await app.wait(2000);
  assert.equal(app.calls.length, asked + 1);
  app.extra = {};
  await app.wait();
  assert.equal(app.said.length, said);
});

/* Parts claimed elsewhere */

const OFFER = "You hold part 1 of Junior | Small Haul, which isn't in your plan.";

screen("a part that was claimed elsewhere is offered beside the missions, and added on request", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const app = member(community);
  await settled();
  community.claim("a1", id, "q1");
  await app.wait();
  // Two answers right after each other say no more than one.
  document.dispatchEvent(new Event("visibilitychange"));
  await settled();
  assert.deepEqual(app.offered(), [], "another tab may just be putting it into the plan");
  await app.wait(2000);
  assert.deepEqual(app.offered(), [OFFER], "but it is looked at again soon");
  // Neither an answer that says nothing nor none at all takes it away.
  for (const extra of [{ state: "unreachable" }, { state: "loading", mine: [] }]) {
    app.extra = extra;
    await app.wait();
    assert.deepEqual(app.offered(), [OFFER], extra.state);
  }
  app.extra = {};
  app.fail = new Error("The app is closed.");
  await app.wait();
  assert.deepEqual(app.offered(), [OFFER]);
  const [add] = app.offers.querySelectorAll("button");
  await app.press(add.dataset.key);
  assert.equal(app.said.at(-1), "The app is closed.");
  assert.equal(document.activeElement, app.key(add.dataset.key), "and it can be tried again");
  app.fail = null;
  await app.press(add.dataset.key);
  assert.equal(app.said.at(-1), "Part 1 of Junior | Small Haul is in your plan now.");
  assert.deepEqual([app.offered(), app.plan.missions.length, document.activeElement], [[], 1, app.title]);
  await app.wait();
  assert.deepEqual([app.offered(), app.plan.missions.length], [[], 1]);
});

screen("a part is not offered while the claim made here is on its way", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const app = await looking(member(community));
  await app.press("haul:" + id);
  const { promise, resolve } = Promise.withResolvers();
  // The community has it already, but its answer takes long, and the page asks for news meanwhile.
  app.slow = promise;
  app.key("claim:q1").click();
  community.claim("a1", id, "q1");
  for (let round = 0; round < 3; round++) {
    mock.timers.tick(5000);
    document.dispatchEvent(new Event("visibilitychange"));
    await settled();
    assert.deepEqual(app.offered(), []);
  }
  resolve();
  await settled();
  await settled();
  assert.equal(app.plan.missions.length, 1);
  for (let round = 0; round < 3; round++) {
    await app.wait(2000);
    assert.deepEqual(app.offered(), []);
  }
});

screen("a part that was put off, or just taken out here, isn't offered again on this device", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const first = community.claim("a1", id, "q1").parts[0].claim;
  const second = community.claim("a1", id, "q2").parts[1].claim;
  const storage = memory();
  const app = member(community, "a1", [], { storage });
  await settled();
  await app.wait(2000);
  assert.equal(app.offered().length, 2);
  app.key("later:" + first).focus();
  // The second click of a double-click, or a held key, isn't for the next part.
  await enter();
  app.key("later:" + second).dispatchEvent(Object.assign(new Event("click"), { detail: 2 }));
  assert.equal(app.offered().length, 1);
  assert.equal(document.activeElement, app.title);
  assert.match(app.said.at(-1), /under Hauls in the Community window/);
  await app.press("offer:" + second);
  assert.equal(app.plan.missions.length, 1);
  app.hauls.leave(second);
  app.plan = { ...app.plan, missions: [] };
  for (let round = 0; round < 3; round++) await app.wait(2000);
  assert.deepEqual(app.offered(), []);

  const again = member(community, "a1", [], { storage });
  await settled();
  await again.wait(2000);
  assert.deepEqual(again.offered(), [], "nor after a reload");
  community.free("b2", id, "q1");
  community.claim("a1", id, "q1");
  await again.wait();
  await again.wait(2000);
  assert.deepEqual(again.offered(), [OFFER], "but a new claim is another one");
  await looking(again);
  await again.press("haul:" + id);
  await again.press("add:q2");
  assert.equal(again.plan.missions.length, 1, "what was put off can still be added there");
  again.plan = { ...again.plan, missions: [] };
  for (let round = 0; round < 3; round++) await again.wait(2000);
  assert.equal(again.offered().length, 2, "and once it was in the plan, that is forgotten");
});

screen("a part that was given back isn't offered before the news knows of it", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const app = member(community);
  await settled();
  await looking(app);
  await app.press("haul:" + id);
  await app.press("claim:q1");
  const { claim } = community.get("a1", id).parts[0];
  const old = community.news("a1");
  app.extra = { mine: old.mine };
  await app.hauls.giveBack({ id, part: "q1", claim });
  for (let round = 0; round < 3; round++) {
    await app.wait(2000);
    assert.deepEqual(app.offered(), []);
  }
});

screen("a part that was lost before it was given back isn't offered either", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const app = await looking(member(community));
  await app.press("haul:" + id);
  await app.press("claim:q1");
  const { claim } = community.get("a1", id).parts[0];
  // The page doesn't look at the haul any more, so it knows no more than the news.
  await app.press("community-haul-back");
  app.extra = { mine: community.news("a1").mine };
  community.free("b2", id, "q1");
  await app.hauls.giveBack({ id, part: "q1", claim });
  assert.deepEqual(app.plan.missions, []);
  for (let round = 0; round < 3; round++) {
    await app.wait(2000);
    assert.deepEqual(app.offered(), []);
  }
});

screen("adding a part warns of the same as beside the haul", async () => {
  const contract = { id: "c1", definition: null };
  const community = haulServer();
  const whole = mission({ log: { id: "c1" } });
  whole.pickups[1].completed = true;
  const { id } = community.post("b2", { ...structuredClone({ key: hex(5), title: "Another", note: null }), contract, parts: [{
    mine: false, pickups: [{ place: { id: "north", name: "N" }, cargo: [{ commodity: "Copper", amount: 60 }], boxes: [], done: false }], deliveries: [{ place: { id: "depot", name: "D" }, cargo: [{ commodity: "Copper", amount: 60 }], boxes: [], done: false }],
  }] });
  const { claim } = community.claim("a1", id, "q1").parts[0];
  const app = member(community, "a1", [whole]);
  await settled();
  await app.wait(2000);
  assert.deepEqual(app.offered(), ["You hold the haul Another, which isn't in your plan."]);
  await app.press("offer:" + claim);
  assert.match(app.said.at(-1), /cargo from South Outpost aboard that isn't in this part/);
  assert.equal(app.plan.missions.length, 1);
});

/* The party for a haul */

const others = (haul, members = 3) => ({ haul, members });
const online = (extra) => ({ connected: true, online: ["a1"], visible: true, me: "a1", party: null, haul_parties: [], ...extra });
const partyOf = (leader, hauls = [], ids = ["a1", "b2"]) => ({ code: "7KQ2MX", leader, hauls, members: ids.map((id) => ({ id, name: id, online: true })) });
const partyText = (app) => app.$("community-haul-party").textContent;

test("whoever goes to the party for a haul is only asked what they may not expect", () => {
  const about = (extra) => haulParty(online(extra), "h1");
  const asks = (extra) => partyQuestion(about(extra))?.text ?? null;
  assert.equal(haulParty(null, "h1"), null);
  assert.equal(about({ connected: false }), null);
  assert.equal(about({ haul_parties: undefined }), null, "an older server");
  assert.deepEqual([about({}).state, about({ haul_parties: [others("h1")] }).state, about({ party: partyOf("b2", ["h1"]) }).state], ["none", "there", "in"]);
  assert.equal(asks({}), null);
  assert.equal(asks({ party: partyOf("a1") }), null, "a party that they lead gets the haul as well");
  assert.match(asks({ party: partyOf("b2") }), /^You're in another party\. Leave it and start one/);
  assert.match(asks({ visible: false }), /^You appear offline\. .*everybody with a part of it will see that there is one, and its members will see you\. Start it anyway\?$/);
  assert.match(asks({ visible: false, party: partyOf("b2") }), /^You appear offline\..* Leave it and start one/);
  assert.equal(asks({ haul_parties: [others("h1")] }), null);
  assert.equal(asks({ haul_parties: [others("h1")], visible: false }), null);
  for (const leader of ["a1", "b2"]) assert.equal(asks({ haul_parties: [others("h1")], party: partyOf(leader) }), "You're in another party. Leave it and join this one?");
});

screen("a party for a haul is started with one press, by those it is for", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const app = await looking(member(community, "a1", [], { live: online() }));
  await app.press("haul:" + id);
  assert.equal(partyText(app), "", "whoever has no part of it isn't told of any party");
  await app.press("claim:q1");
  await app.wait(1500);
  assert.equal(partyText(app), "Start a party for this haul");
  app.enter = () => online({ party: partyOf("a1", [id], ["a1"]), haul_parties: [others(id, 1)] });
  app.key("party").focus();
  for (const repeat of [false, true, false]) await enter(repeat);
  assert.deepEqual(app.entered, [id], "however long or often Enter is pressed");
  assert.equal(partyText(app), "You're in this haul's party.Show the party");
  assert.match(app.status(), /^You started a party for this haul\./);
  assert.equal(document.activeElement, app.key("party-state"));
  await app.press("party");
  assert.deepEqual(app.entered, [id, "shown"]);
  community.close("b2", id, "cancelled");
  await app.wait(2000);
  assert.equal(partyText(app), "");
  assert.deepEqual(app.said, []);
});

screen("without parties for hauls in the community, nothing about them shows", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  for (const live of [null, { ...online(), haul_parties: undefined }, online({ connected: false })]) {
    const app = await looking(member(community, "a1", [], { live }));
    await app.press("haul:" + id);
    await app.hear(live);
    assert.deepEqual([partyText(app), app.key("party"), app.said], ["", null, []]);
  }
});

screen("joining asks before another party is left, and only as long as that is so", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const app = await looking(member(community, "a1", [], { live: online({ party: partyOf("a1"), haul_parties: [others(id, 1)] }) }));
  await app.press("haul:" + id);
  assert.equal(partyText(app), "1 member is in this haul's party.Join them");
  await app.press("party");
  assert.equal(document.activeElement, app.key("no:party"));
  await app.hear(online({ party: partyOf("a1"), haul_parties: [others(id, 2)] }));
  assert.equal(document.activeElement, app.key("no:party"), "more of them change nothing about the question");
  await app.press("no:party");
  assert.equal(document.activeElement, app.key("party"));
  await app.press("party");
  await app.hear(online({ haul_parties: [others(id)] }));
  assert.equal(app.key("no:party"), null, "there is nothing to leave any more");
  assert.equal(partyText(app), "3 members are in this haul's party.Join them");
  assert.equal(document.activeElement.id, "community-haul-title");
  app.enter = () => { throw Object.assign(new Error("The leader has removed you from this party."), { code: "not_allowed" }); };
  await app.press("party");
  assert.equal(app.status(), "The leader has removed you from this party.");
  app.enter = () => online({ party: partyOf("b2", [id]), haul_parties: [others(id, 4)] });
  await app.press("party");
  assert.equal(app.status(), "You joined the party for this haul.");
});

screen("a party that the player leads becomes the one for the haul, without a question", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const app = await looking(member(community, "a1", [], { live: online({ party: partyOf("a1", ["h9"]) }) }));
  await app.press("haul:" + id);
  assert.match(partyText(app), /^The party that you lead will be the one for this haul too\./);
  app.enter = () => online({ party: partyOf("a1", ["h9", id]), haul_parties: [others(id, 2)] });
  await app.press("party");
  assert.deepEqual(app.entered, [id]);
  assert.equal(app.status(), "Your party is the one for this haul too now.");
});

screen("a party that starts is told once, also after a reconnect and a reload", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const storage = memory();
  const app = member(community, "a1", [], { live: online(), storage });
  await settled();
  const started = online({ haul_parties: [others(id, 1)] });
  await app.hear(started);
  assert.deepEqual([app.said, app.label], [["There is a party for Junior | Small Haul now."], "Join"]);
  await app.hear(online({ haul_parties: [others(id, 5)] }));
  await app.hear({ ...online({ connected: false }), haul_parties: undefined });
  await app.hear(online({ connected: false }));
  await app.hear(started);
  await app.wait();
  assert.equal(app.said.length, 1);
  const again = member(community, "a1", [], { live: started, storage });
  await settled();
  await again.hear(started);
  assert.deepEqual(again.said, [], "nor after a reload");
  await again.hear(online());
  await again.hear(started);
  assert.equal(again.said.length, 1, "but it is another one after the last has ended");
});

screen("the player's own party isn't news, also once they have left it", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const app = member(community, "a1", [], { live: online() });
  await settled();
  await app.hear(online({ party: partyOf("a1", [id]), haul_parties: [others(id, 2)] }));
  await app.hear(online({ haul_parties: [others(id, 1)] }));
  assert.deepEqual(app.said, []);
});

screen("the message about a party joins it, or asks beside the haul first", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const started = { haul_parties: [others(id, 1)] };
  const app = member(community, "a1", [], { live: online(started) });
  await settled();
  app.enter = () => online({ ...started, party: partyOf("b2", [id]) });
  app.undo();
  await settled();
  assert.deepEqual([app.entered, app.windows, app.said.at(-1)], [[id], 0, "You joined the party for this haul."]);

  const other = member(community, "a1", [], { live: online({ ...started, party: partyOf("b2") }) });
  await settled();
  other.undo();
  await settled();
  assert.deepEqual([other.entered, other.windows], [[], 1]);
  assert.equal(document.activeElement, other.key("no:party"));
  other.enter = app.enter;
  await other.press("yes0:party");
  assert.deepEqual(other.entered, [id]);
});

screen("a party for a haul without a name so far waits for the next news of hauls", async () => {
  const community = haulServer();
  const app = member(community, "a1", [], { live: online() });
  await settled();
  const { id } = post(community, "a1");
  await app.hear(online({ haul_parties: [others(id)] }));
  assert.deepEqual(app.said, ["There is a party for Junior | Small Haul now."]);
  await app.hear(online({ haul_parties: [others(id), others("hidden")] }));
  assert.equal(app.said.at(-1), "There is a party for a haul now.", "but not for ever");
  await app.hear(online({ haul_parties: [others(id), others("hidden")] }));
  assert.equal(app.said.length, 2);
});

screen("news about a party doesn't take away what the player has just done", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const app = await looking(member(community, "a1", [], { live: online() }));
  await app.press("haul:" + id);
  await app.press("claim:q1");
  await app.hear(online({ haul_parties: [others(id)] }));
  assert.equal(app.status(), "You claimed part 1. It is in your plan. There is a party for Junior | Small Haul now.");
});

const changedParty = () => { throw Object.assign(new Error("This haul's party has just changed. Look again first."), { code: "party_changed" }); };

screen("what the player agreed to is sent along, and nobody is taken out of their party for something else", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const app = await looking(member(community, "a1", [], { live: online({ party: partyOf("a1") }) }));
  await app.press("haul:" + id);
  app.enter = changedParty;
  // Somebody else has started it half a second ago, which the app doesn't know yet either.
  await app.press("party");
  assert.deepEqual([app.entered.length, app.expected, app.key("no:party")], [1, "start", null]);
  app.next = online({ party: partyOf("a1"), haul_parties: [others(id, 1)] });
  await app.wait(300);
  assert.equal(partyText(app), "1 member is in this haul's party.You're in another party. Leave it and join this one?Leave it and joinCancel");
  assert.equal(document.activeElement, app.key("no:party"), "the question that is due now");
  assert.match(app.status(), /^This haul's party has just changed\. Look again first\./);
  assert.equal(app.entered.length, 1, "nothing else by itself");
  app.enter = () => online({ party: partyOf("b2", [id]), haul_parties: [others(id)] });
  await app.press("yes0:party");
  assert.deepEqual([app.expected, app.status()], ["join", "You joined the party for this haul."]);
});

screen("without anything to ask, the choice is shown again when the party has changed", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const app = await looking(member(community, "a1", [], { live: online({ haul_parties: [others(id, 1)] }) }));
  await app.press("haul:" + id);
  app.enter = changedParty;
  app.next = online();
  await app.press("party");
  assert.deepEqual([app.expected, partyText(app)], ["join", "Start a party for this haul"]);
  assert.equal(document.activeElement, app.key("party"));
  app.key("claim:q1").focus();
  await app.hear(online());
  assert.equal(document.activeElement, app.key("claim:q1"), "the keyboard is only moved once");
  app.next = online({ haul_parties: [others(id, 2)] });
  await app.press("party");
  assert.deepEqual([app.expected, partyText(app)], ["start", "2 members are in this haul's party.Join them"]);
  assert.equal(document.activeElement, app.key("party"));
  assert.equal(app.entered.length, 2);
  assert.match(app.status(), /^This haul's party has just changed\./, "the news of that party doesn't take its place");
});

screen("joining from the message shows the haul when its party has changed", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const app = member(community, "a1", [], { live: online({ haul_parties: [others(id, 1)] }) });
  await settled();
  app.enter = changedParty;
  app.next = online();
  app.undo();
  await settled();
  assert.deepEqual([app.entered, app.expected, app.windows, app.said.length], [[id], "join", 1, 1]);
  assert.equal(document.activeElement, app.key("party"));
  assert.match(app.status(), /^This haul's party has just changed\./);
});

screen("what was done about a party is told by the answer, also if it comes without one", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const tells = async (live, party) => {
    const app = await looking(member(community, "a1", [], { live: online(live) }));
    await app.press("haul:" + id);
    app.enter = () => online({ party });
    await app.press("party");
    return app.status();
  };
  assert.match(await tells({}, null), /^You started a party for this haul\./);
  assert.equal(await tells({ party: partyOf("a1") }, null), "Your party is the one for this haul too now.");
  assert.equal(await tells({ haul_parties: [others(id)] }, null), "You joined the party for this haul.");
  assert.equal(await tells({}, partyOf("b2", [id])), "You're in this haul's party.", "joined on another device just before");
});

screen("after a claim, nothing is offered about a party before there is news of it", async () => {
  for (const there of [true, false]) {
    const community = haulServer();
    const { id } = post(community, "b2");
    const app = await looking(member(community, "a1", [], { live: online({ party: partyOf("a1") }) }));
    await app.press("haul:" + id);
    await app.press("claim:q1");
    assert.equal(app.status(), "You claimed part 1. It is in your plan.");
    await app.wait(1000);
    // The app was asked again, but the server hasn't told it yet.
    await app.hear(app.live);
    assert.equal(partyText(app), "", "whether there is one already isn't known");
    if (there) {
      await app.hear(online({ party: partyOf("a1"), haul_parties: [others(id, 1)] }));
      assert.equal(partyText(app), "1 member is in this haul's party.Join them", "at once");
      continue;
    }
    app.silent = true;
    await app.wait(1000);
    app.hauls.partyChanged();
    assert.equal(partyText(app), "", "that is still from before");
    await app.hear(app.live);
    assert.match(partyText(app), /Start a party for this haul$/);
  }
});

screen("the question comes although the window finds out only later who is signed in", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const app = member(community, "a1", [], { live: online({ haul_parties: [others(id, 1)], party: partyOf("b2") }) });
  await settled();
  const show = app.hauls.show;
  let opened = false;
  app.hauls.show = (next) => {
    if (opened) return show(next);
    opened = true;
    show({ identity: null, open: true, shown: false });
  };
  app.undo();
  await settled();
  assert.equal(app.key("no:party"), null);
  show({ identity: "one", open: true, shown: true });
  await settled();
  show({ identity: "one", open: true, shown: true });
  assert.equal(document.activeElement, app.key("no:party"));
  assert.deepEqual(app.entered, []);
  // Nor if only the section comes later.
  show({ identity: null, open: false, shown: false });
  opened = false;
  app.hauls.show = (next) => {
    if (opened) return show(next);
    opened = true;
    show({ identity: "one", open: true, shown: false });
  };
  app.undo();
  await settled();
  show({ identity: "one", open: true, shown: true });
  assert.equal(document.activeElement, app.key("no:party"));
  // Cancelled is cancelled.
  await app.press("no:party");
  show({ identity: "one", open: true, shown: true });
  await app.wait(2000);
  assert.equal(app.key("no:party"), null);
});

screen("a party that starts behind another section is told when the window closes, or beside the hauls", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const started = online({ haul_parties: [others(id, 1)] });
  const online_ = { identity: "one", open: true, shown: false };
  const closed = { identity: null, open: false, shown: false };
  const open = async (storage) => {
    const app = member(community, "a1", [], { live: online(), storage });
    await settled();
    app.hauls.show(online_);
    await settled();
    await app.hear(started);
    await app.wait(2000);
    assert.deepEqual(app.said, []);
    return app;
  };
  const storage = memory();
  const app = await open(storage);
  // Reloaded before anybody was told.
  const again = await open(storage);
  again.hauls.show(closed);
  await settled();
  assert.deepEqual([again.said, again.label], [["There is a party for Junior | Small Haul now."], "Join"]);
  app.hauls.show(closed);
  await app.wait();
  assert.equal(app.said.length, 0, "once on this device");
  // It still waits behind an Undo when the page is reloaded.
  const behind = memory();
  const waiting = member(community, "a1", [], { live: started, storage: behind });
  waiting.busy = true;
  await settled();
  const reloaded = member(community, "a1", [], { live: started, storage: behind });
  await settled();
  assert.deepEqual([waiting.said.length, reloaded.said.length], [0, 1]);
  const other = await open();
  other.hauls.show({ ...online_, shown: true });
  assert.equal(other.status(), "There is a party for Junior | Small Haul now.");
  other.hauls.show(closed);
  await other.wait();
  assert.deepEqual(other.said, []);
  const over = await open();
  await over.hear(online());
  over.hauls.show(closed);
  await over.wait();
  assert.deepEqual(over.said, [], "it is over by then");
});

screen("what others did behind another section isn't lost when the window closes", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const app = member(community, "a1");
  await settled();
  app.hauls.show({ identity: "one", open: true, shown: false });
  await settled();
  community.claim("b2", id, "q1");
  await app.wait(2000);
  assert.deepEqual(app.said, []);
  app.hauls.show({ identity: null, open: false, shown: false });
  assert.deepEqual(app.said, ["Bo claimed part 1 of Junior | Small Haul."]);
});

screen("Join waits its turn while something else is being done", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const other = post(community, "b2", mission({ title: "Another" }));
  const { claim } = community.claim("a1", other.id, "q1").parts[0];
  const app = member(community, "a1", [], { live: online({ haul_parties: [others(id, 1)] }) });
  await settled();
  const join = app.undo;
  await app.wait(2000);
  const { promise, resolve } = Promise.withResolvers();
  app.slow = promise;
  await app.press("offer:" + claim);
  app.enter = () => online({ party: partyOf("b2", [id]), haul_parties: [others(id, 2)] });
  join();
  await settled();
  assert.deepEqual(app.entered, []);
  resolve();
  await settled();
  await settled();
  assert.deepEqual(app.entered, [id]);
  assert.equal(app.said.at(-1), "You joined the party for this haul.");
});

screen("what is said right after something else is added to it, but not for ever", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  const app = await looking(member(community, "a1", [], { live: online() }));
  community.claim("b2", id, "q1");
  await app.wait(2000);
  await app.hear(online({ haul_parties: [others(id, 1)] }));
  assert.equal(app.status(), "Bo claimed part 1 of Junior | Small Haul. There is a party for Junior | Small Haul now.");
  await app.wait(4000);
  community.claim("c3", id, "q2");
  await app.wait(2000);
  assert.equal(app.status(), "Cy claimed part 2 of Junior | Small Haul.");
});

/* Marks and a plan that isn't saved */

screen("marks that go by an older plan are asked for again", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const app = member(community);
  await settled();
  const { claim } = community.claim("a1", id, "q1").parts[0];
  app.plan = putParts(app.plan, community.get("a1", id), { me: "a1", server: "club/a", newId: () => hex(7) }).plan;
  await app.wait();
  const done = () => app.plan.missions[0].pickups[0].completed;
  app.extra = { elsewhere: [{ id, part: "q1", claim, pickups: { north: true }, deliveries: {} }] };
  app.saved = null;
  await app.wait();
  await app.wait(2000);
  assert.deepEqual([done(), app.said], [false, []], "the app doesn't have the plan as it is");
  // It is saved, but the player changes a stop while the app answers.
  app.saved = 2;
  mock.timers.tick(2000);
  app.saved = 3;
  await settled();
  assert.equal(done(), false);
  await app.wait(2000);
  assert.equal(done(), true, "soon, and not only at the next usual time");
});

screen("a stop that the game says is done is looked at again soon, also after a reload", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  community.claim("a1", id, "q1");
  const plan = putParts({ missions: [], splits: {}, hauls: {}, dismissed: [] }, community.get("a1", id), { me: "a1", server: "club/a", newId: () => hex(7) }).plan;
  Object.assign(plan.missions[0].pickups[0], { loggedComplete: true, tickAgain: true });
  const app = member(community, "a1", plan.missions);
  app.saved = null;
  await settled();
  app.saved = 1;
  await app.wait(2000);
  assert.deepEqual([app.plan.missions[0].pickups[0].completed, app.plan.missions[0].pickups[0].tickAgain, app.said], [true, undefined, []]);
});

/* News outside the window */

/** The page's one place for messages, as app.js has it. */
function messages() {
  const page = { now: null, all: [], window: false };
  const show = (text, work, label) => {
    page.now = { text, work, label };
    page.all.push(text);
  };
  const hide = () => page.hide();
  const news = createNewsQueue({ free: () => !page.now && !page.window, show, hide });
  return Object.assign(page, {
    news,
    own(text, work) {
      news.replaced();
      show(text, work, work && "Undo");
    },
    hide() {
      page.now = null;
      news.closed();
      news.next();
    },
  });
}

screen("news waits for an open Undo, and is said afterwards", async () => {
  const page = messages();
  const said = [];
  const item = (text, extra) => ({ text, said: () => said.push(text), ...extra });
  page.own("Area18 complete", () => {});
  page.news.add(item("One."));
  page.news.add(item("Two."));
  mock.timers.tick(200);
  assert.deepEqual([page.now.text, said], ["Area18 complete", []]);
  page.hide();
  assert.deepEqual([page.now.text, said], ["One. Two.", ["One.", "Two."]]);
  page.hide();
  assert.equal(page.now, null, "once");
  page.window = true;
  page.news.add(item("Three."));
  mock.timers.tick(200);
  assert.equal(page.now, null, "nobody could press anything behind a window");
  page.window = false;
  page.news.next();
  assert.equal(page.now.text, "Three.");
});

screen("news that leads to the same place doesn't wait for each other", async () => {
  const page = messages();
  const [show, open] = [() => {}, () => {}];
  const trouble = (text, extra) => ({ text, work: show, label: "Show", group: "trouble", ...extra });
  page.news.add({ text: "The party is for Salt.", work: open, label: "Show haul" });
  page.news.add(trouble("Mira needs help."));
  page.news.add(trouble("Bo is downed."));
  mock.timers.tick(200);
  assert.deepEqual([page.now.text, page.now.label], ["The party is for Salt.", "Show haul"]);
  page.hide();
  assert.deepEqual([page.now.text, page.now.label], ["Mira needs help. Bo is downed.", "Show"]);
  const said = [];
  let there = true;
  page.news.add(trouble("Ada needs help.", { said: () => said.push("Ada"), holds: () => there }));
  assert.equal(page.now.text, "Mira needs help. Bo is downed. Ada needs help.", "at once, in the message that is there");
  assert.deepEqual(said, ["Ada"]);
  there = false;
  page.news.add(trouble("Wex is under attack."));
  assert.equal(page.now.text, "Mira needs help. Bo is downed. Wex is under attack.");
  page.own("Mission removed", () => {});
  page.news.add(trouble("Pip needs help."));
  mock.timers.tick(200);
  assert.equal(page.now.text, "Mission removed", "never in the place of an Undo");
});

screen("a message that isn't true any more is corrected, or goes", async () => {
  const page = messages();
  const calls = new Set(["Mira", "Bo"]);
  let said = 0;
  const call = (names) => {
    const left = () => names.filter((name) => calls.has(name));
    return { text: () => left().map((name) => name + " needs help.").join(" "), holds: () => left().length > 0, work() {}, label: "Show", group: "trouble", said: () => said++ };
  };
  page.news.check();
  page.news.add(call(["Mira", "Bo"]));
  mock.timers.tick(200);
  page.news.check();
  assert.deepEqual(page.all, ["Mira needs help. Bo needs help."], "still true, so it isn't said again");
  calls.delete("Mira");
  page.news.check();
  assert.deepEqual([page.now.text, page.now.label, said], ["Bo needs help.", "Show", 1]);
  page.news.add({ text: "One." });
  mock.timers.tick(200);
  calls.delete("Bo");
  page.news.check();
  assert.equal(page.now.text, "One.", "and what waited for it has its place");
  // Never an "Undo".
  page.own("Mission removed", () => {});
  page.news.check();
  assert.equal(page.now.text, "Mission removed");
});

screen("news with something to do about it has a message of its own, and is given up once it isn't true any more", async () => {
  const page = messages();
  let there = true;
  const join = () => {};
  page.own("Area18 complete", () => {});
  page.news.add({ text: "Party.", work: join, label: "Join", holds: () => there });
  page.news.add({ text: "One." });
  page.news.add({ text: "Another party.", work() {}, label: "Join" });
  mock.timers.tick(200);
  page.hide();
  assert.deepEqual(page.now, { text: "One. Party.", work: join, label: "Join" }, "what came later doesn't have to wait until that is gone");
  mock.timers.tick(3000);
  // Something of the player's takes its place, and then it comes back.
  page.own("Copied");
  page.hide();
  assert.equal(page.now.work, join);
  page.own("Copied");
  there = false;
  page.hide();
  assert.equal(page.now.text, "One. Another party.");
});

screen("news that was read doesn't come back, and it never piles up", async () => {
  const page = messages();
  page.news.add({ text: "Read" });
  page.news.add({ text: "together." });
  mock.timers.tick(200);
  assert.equal(page.now.text, "Read together.");
  mock.timers.tick(3000);
  page.own("Copied", () => {});
  let said = 0;
  for (let number = 1; number <= 9; number++) page.news.add({ text: number + ".", said: () => said++ });
  page.news.add({ text: "Party.", work() {}, label: "Join" });
  page.hide();
  assert.deepEqual([page.now.text, said], ["8. 9. And 7 more changes. Party.", 9]);
  page.hide();
  assert.equal(page.now, null);
  // What there is something to do about goes last.
  page.news.add({ text: "Party.", work() {}, label: "Join" });
  for (let number = 1; number <= 5; number++) page.news.add({ text: number + "." });
  page.hide();
  assert.equal(page.now.text, "4. 5. And 3 more changes. Party.");
});

/* Crews */

/** A haul of Bo's whose first part Bo flies with some seats, and a member who looks at it. */
async function crewed({ me = "a1", seats = 2, server = haulServer(), ...options } = {}) {
  const { id, parts: [{ claim }] } = post(server, "b2", mission(), [0]);
  if (seats) server.seats("b2", id, "q1", { claim, seats });
  const app = await looking(member(server, me, [], options));
  await app.press("haul:" + id);
  const part = () => server.get(me, id).parts[0];
  return { server, app, id, claim, part };
}
const sentTo = (app, last) => app.calls.filter(([method, path]) => method !== "GET" && path.endsWith(last)).map(([method, path, body]) => [method, path, body]);

screen("a seat in a crew is taken with a role, changed and given up, one press each", async () => {
  const { app, id, claim, part } = await crewed();
  assert.match(app.$("community-haul-parts").textContent, /Claimed by BoJoin the crewCrew wanted: 2 open seats/);
  await app.press("join:q1");
  assert.equal(document.activeElement, app.key("no:join:q1"), "nothing is chosen for the player");
  await app.press("yes1:join:q1");
  assert.deepEqual(part().crew, [{ id: "a1", name: "Ada", role: "loading" }]);
  assert.equal(app.status(), "You're in the crew of part 1 now (loading). Add it to your plan if you want its stops there.");
  assert.equal(document.activeElement, app.key("part:q1"));
  assert.match(app.$("community-haul-parts").textContent, /Crew: You \(loading\)\. 1 open seat/);
  assert.deepEqual(app.plan.missions, [], "the plan is the player's business");

  await app.press("role:q1");
  assert.equal(app.key("yes1:role:q1").getAttribute("aria-pressed"), "true");
  await app.press("yes2:role:q1");
  assert.equal(part().crew[0].role, "escort");
  await app.press("add:q1");
  assert.deepEqual(app.plan.missions.map(({ haul }) => haul), [{ id, part: "q1", claim, server: "club/a", crew: true }]);
  assert.equal(app.key("add:q1"), null);
  await app.press("leave:q1");
  assert.match(app.root.textContent, /Leave the crew of part 1\? It leaves your plan\./);
  await app.press("yes0:leave:q1");
  assert.deepEqual([part().crew, app.plan.missions], [[], []]);
  assert.ok(app.key("join:q1"), "and they may come back");
  await app.wait();
  assert.deepEqual(app.said, [], "one's own doing is no news");
  // All that the community ever gets to know of it.
  assert.deepEqual(app.calls.filter(([method]) => method !== "GET"), [
    ["PUT", "/hauls/" + id + "/parts/q1/crew", { role: "loading", holder: "b2" }],
    ["PUT", "/hauls/" + id + "/parts/q1/crew", { role: "escort", holder: "b2" }],
    ["DELETE", "/hauls/" + id + "/parts/q1/crew/a1", { claim }],
  ]);
});

screen("whoever leaves a crew with cargo aboard keeps the mission until they decide", async () => {
  const { app } = await crewed();
  await app.press("join:q1");
  await app.press("yes0:join:q1");
  await app.press("add:q1");
  app.plan = structuredClone(app.plan);
  app.plan.missions[0].pickups[0].completed = true;
  await app.press("leave:q1");
  assert.match(app.root.textContent, /Cargo of it is marked as picked up, so it stays in your plan/);
  await app.press("yes0:leave:q1");
  assert.deepEqual(app.plan.missions.map(({ crewState, pickups }) => [crewState, pickups[0].completed]), [["freed", true]]);
  await app.wait();
  assert.equal(app.plan.missions[0].crewState, "freed");
});

screen("a seat that is gone by then, or a part that changed hands, is told in plain words", async () => {
  const { app, server, id, claim, part } = await crewed({ seats: 1 });
  await app.press("join:q1");
  const last = app.key("yes0:join:q1");
  server.join("c3", id, "q1", { role: "flying", holder: "b2" });
  last.click();
  await settled();
  assert.equal(app.status(), "Somebody else has just taken the last seat.");
  assert.equal(app.key("join:q1"), null);
  server.seats("b2", id, "q1", { claim, seats: 3 });
  await app.wait(2000);
  await app.press("join:q1");
  const late = app.key("yes0:join:q1");
  server.free("b2", id, "q1");
  server.claim("c3", id, "q1");
  late.click();
  await settled();
  assert.equal(app.status(), "Bo doesn't have this part any more. Look at it again first.");
  assert.deepEqual(part().crew, []);
});

screen("whoever has a part sets the seats and removes somebody, who is asked about first", async () => {
  const { app, server, id, claim, part } = await crewed({ me: "b2", seats: 0 });
  const choose = (value) => {
    const select = app.key("seats:q1");
    select.focus();
    select.value = value;
    select.dispatchEvent(new Event("change"));
  };
  // With the arrow keys, each number on the way is chosen for a moment.
  for (const value of ["1", "2", "3"]) choose(value);
  await app.wait(700);
  assert.deepEqual(sentTo(app, "/seats"), [["PUT", "/hauls/" + id + "/parts/q1/seats", { claim, seats: 3 }]]);
  assert.equal(app.status(), "Part 1 has 3 seats for crew now.");
  assert.equal(document.activeElement, app.key("seats:q1"));
  for (const who of ["a1", "c3"]) server.join(who, id, "q1", { role: "escort", holder: "b2" });
  await app.wait(2000);
  assert.match(app.status(), /Ada joined your crew for part 1 of Junior \| Small Haul \(escort\)\. Cy joined/);
  assert.deepEqual(app.key("seats:q1").children.map(({ disabled }) => disabled).slice(0, 3), [true, true, false], "nobody is removed by a number");
  await app.press("remove:q1:a1");
  assert.match(app.root.textContent, /Remove Ada from your crew\? They can't come back to part 1 while you have it\./);
  assert.equal(document.activeElement, app.key("no:remove:q1:a1"));
  await app.press("yes0:remove:q1:a1");
  assert.deepEqual(part().crew.map(({ id }) => id), ["c3"]);
  assert.throws(() => server.join("a1", id, "q1", { role: "escort", holder: "b2" }));
  await app.press("back:q1");
  assert.match(app.root.textContent, /One person in your crew loses their seat\./);
});

/** Chooses a number of seats as with the keyboard. */
const chooseSeats = (app, part, value) => {
  const select = app.key("seats:" + part);
  select.focus();
  select.value = value;
  select.dispatchEvent(new Event("change"));
};
/** A haul of Ada's who flies both of its parts, and looks at it. */
async function holding(options) {
  const server = haulServer();
  const { id } = post(server, "a1", mission(), [0, 1]);
  const app = await looking(member(server, "a1", [], options));
  await app.press("haul:" + id);
  return { server, app, id, parts: () => server.get("a1", id).parts };
}

screen("seats chosen for two parts soon after each other both count", async () => {
  const { app, parts } = await holding();
  chooseSeats(app, "q1", "2");
  await app.wait(300);
  chooseSeats(app, "q2", "3");
  for (let again = 0; again < 4; again++) await app.wait(600);
  assert.deepEqual(parts().map(({ seats }) => seats), [2, 3]);
  assert.deepEqual(["q1", "q2"].map((part) => app.key("seats:" + part).value), ["2", "3"]);
  assert.match(app.status(), /Part 1 has 2 seats.*Part 2 has 3 seats/, "both are said");
});

screen("seats that are sent leave an open question and the keyboard alone, and an answer meanwhile isn't lost", async () => {
  const { app, parts } = await holding();
  chooseSeats(app, "q1", "2");
  await app.press("back:q2");
  await app.wait(700);
  assert.equal(parts()[0].seats, 2);
  assert.match(app.root.textContent, /Give back part 2\?/);
  assert.equal(document.activeElement, app.key("no:back:q2"));
  // The connection is slow, and they answer before the seats are there.
  let arrive;
  app.slow = new Promise((resolve) => { arrive = resolve; });
  chooseSeats(app, "q1", "4");
  await app.wait(700);
  await app.press("yes0:back:q2");
  assert.ok(parts()[1].holder);
  app.slow = null;
  arrive();
  for (let again = 0; again < 3; again++) await settled();
  assert.deepEqual([parts()[0].seats, parts()[1].holder], [4, null]);
  assert.equal(app.status(), "You gave back part 2.");
  assert.equal(document.activeElement, app.key("part:q2"));
});

screen("seats that don't come about are told although the window is closed, and go with the part", async () => {
  const { app, server, id, parts } = await holding();
  chooseSeats(app, "q1", "2");
  await app.press("back:q1");
  await app.press("yes0:back:q1");
  await app.wait(2000);
  assert.deepEqual(sentTo(app, "/seats"), []);
  chooseSeats(app, "q2", "1");
  app.hauls.show({ identity: "one", open: false, shown: false });
  server.free("a1", id, "q2");
  await app.wait(600);
  assert.equal(parts()[1].seats, 0);
  assert.ok(app.said.includes("Junior | Small Haul: You don't have this part any more."), String(app.said));
});

screen("who joins while the holder does something is told, and the holder's own doing isn't", async () => {
  const { app, server, id, parts } = await holding();
  server.seats("a1", id, "q1", { claim: parts()[0].claim, seats: 3 });
  await app.wait(2000);
  server.join("b2", id, "q1", { role: "loading", holder: "a1" });
  await app.press("back:q2");
  await app.press("yes0:back:q2");
  await settled();
  assert.equal(app.status(), "You gave back part 2. Bo joined your crew for part 1 of Junior | Small Haul (loading).");
  server.join("c3", id, "q1", { role: "escort", holder: "a1" });
  await app.press("remove:q1:b2");
  await app.press("yes0:remove:q1:b2");
  await settled();
  assert.equal(app.status(), "Bo isn't in your crew any more. Cy joined your crew for part 1 of Junior | Small Haul (escort).");
  // Once that is told, the same by somebody else is news.
  server.seats("a1", id, "q1", { claim: parts()[0].claim, seats: 3 });
  server.unseat("c3", id, "q1", "c3");
  await app.wait(2000);
  assert.match(app.status(), /Cy isn't in your crew for part 1/);
});

screen("who left a crew by themselves and came back is told when the holder removes them", async () => {
  const { app, server, id } = await crewed();
  for (const key of ["join:q1", "yes0:join:q1", "leave:q1", "join:q1", "yes0:join:q1"]) await app.press(key);
  await app.wait(2000);
  server.unseat("b2", id, "q1", "a1");
  await app.wait(2000);
  assert.match(app.status(), /You aren't in the crew of part 1/);
});

screen("news that comes while something is being done stays to be read", async () => {
  const { app, server, id, parts } = await holding();
  server.seats("a1", id, "q1", { claim: parts()[0].claim, seats: 3 });
  await app.wait(2000);
  await app.press("back:q2");
  let arrive;
  app.slow = new Promise((resolve) => { arrive = resolve; });
  await app.press("yes0:back:q2");
  server.join("b2", id, "q1", { role: "loading", holder: "a1" });
  await app.hauls.look();
  app.slow = null;
  arrive();
  for (let again = 0; again < 3; again++) await settled();
  assert.equal(app.status(), "You gave back part 2. Bo joined your crew for part 1 of Junior | Small Haul (loading).");
});

screen("leaving a crew or giving back from the missions isn't told as news, however long that takes", async () => {
  for (const crew of [true, false]) {
    const { app, server, id, claim } = await crewed({ me: crew ? "a1" : "b2" });
    if (crew) {
      await app.press("join:q1");
      await app.press("yes0:join:q1");
    }
    app.hauls.show({ identity: "one", open: false, shown: false });
    await app.wait();
    let arrive;
    app.slow = new Promise((resolve) => { arrive = resolve; });
    const leaving = app.hauls.giveBack({ id, part: "q1", claim, crew });
    // The community has it before its answer is here, and is asked for news meanwhile.
    const { unseat, free } = server;
    await app.wait();
    if (crew) unseat("a1", id, "q1", "a1", claim);
    else free("b2", id, "q1", claim);
    for (let again = 0; again < 3; again++) await app.wait();
    server.free = () => { throw Object.assign(new Error("Taken."), { code: "part_taken" }); };
    app.slow = null;
    arrive();
    await leaving;
    for (let again = 0; again < 3; again++) await app.wait();
    assert.deepEqual(app.said, [], crew ? "left" : "given back");
  }
});

screen("the question about giving a part back follows its crew", async () => {
  const { app, server, id, claim } = await crewed({ me: "b2" });
  await app.press("back:q1");
  assert.doesNotMatch(app.root.textContent, /seat\./);
  server.join("a1", id, "q1", { role: "escort", holder: "b2" });
  await app.wait(2000);
  assert.match(app.root.textContent, /Give back part 1\?.* One person in your crew loses their seat\./);
  assert.equal(document.activeElement, app.key("no:back:q1"));
  server.unseat("a1", id, "q1", "a1", claim);
  await app.wait(2000);
  assert.doesNotMatch(app.root.textContent, /loses their seat/);
});

screen("the crew of a delivered part can still be changed while the haul is open", async () => {
  const deliver = async ({ app, server, id, claim }) => {
    server.join("c3", id, "q1", { role: "escort", holder: "b2" });
    const { pickups, deliveries } = server.get("b2", id).parts[0];
    server.progress("b2", id, "q1", { claim, pickups: pickups.map(() => true), deliveries: deliveries.map(() => true) });
    await app.wait(2000);
  };
  const his = await crewed({ me: "b2" });
  await deliver(his);
  assert.equal(his.app.key("seats:q1"), null, "nobody else can come along");
  await his.app.press("remove:q1:c3");
  await his.app.press("yes0:remove:q1:c3");
  assert.deepEqual(his.part().crew, []);

  const hers = await crewed({ me: "c3" });
  await deliver(hers);
  const keys = () => ["add:q1", "join:q1", "role:q1", "leave:q1"].map((key) => Boolean(hers.app.key(key)));
  assert.deepEqual(keys(), [false, false, true, true]);
  await hers.app.press("role:q1");
  await hers.app.press("yes1:role:q1");
  assert.equal(hers.part().crew[0].role, "loading");
  await hers.app.press("leave:q1");
  assert.deepEqual(hers.part().crew, []);
});

screen("who goes on in the crew of another holder doesn't tell them what was done before", async () => {
  const { app, server, id } = await crewed();
  await app.press("join:q1");
  await app.press("yes0:join:q1");
  await app.press("add:q1");
  app.plan = structuredClone(app.plan);
  app.plan.missions[0].pickups[0].completed = true;
  server.free("b2", id, "q1");
  const { claim } = server.claim("c3", id, "q1").parts[0];
  server.seats("c3", id, "q1", { claim, seats: 1 });
  await app.wait(2000);
  await app.press("join:q1");
  await app.press("yes0:join:q1");
  await app.press("add:q1");
  assert.deepEqual(app.plan.missions.map(({ haul, pickups }) => [haul.claim, pickups[0].completed]), [[claim, false]]);
});

screen("a part has one action that stands out, whoever looks", async () => {
  const { app, server, id } = await crewed();
  app.extra = { manage: true };
  await app.wait(2000);
  const row = () => app.key("part:q1").closest("li").querySelectorAll("button").filter(({ dataset }) => /:q1$/.test(dataset.key)).map(({ textContent, className }) => [textContent, className]);
  assert.deepEqual(row(), [["Join the crew", "button"], ["Free it", "button quiet"]]);
  server.join("a1", id, "q1", { role: "escort", holder: "b2" });
  await app.wait(2000);
  assert.deepEqual(row(), [["Add to plan", "button"], ["Change role", "button quiet"], ["Leave the crew", "button quiet"], ["Free it", "button quiet"]]);
});

screen("who is out of a crew hears of it once and why, also outside the window", async () => {
  for (const [act, text] of [
    [(server, id) => server.unseat("b2", id, "q1", "a1"), "You aren't in the crew of part 1 of Junior | Small Haul any more."],
    [(server, id) => server.free("b2", id, "q1"), "Part 1 of Junior | Small Haul was given back or freed, so you aren't in its crew any more."],
  ]) {
    const { app, server, id } = await crewed();
    await app.press("join:q1");
    await app.press("yes0:join:q1");
    app.hauls.show({ identity: "one", open: false, shown: false });
    await app.wait();
    act(server, id);
    app.extra = { state: "unreachable" };
    await app.wait();
    app.extra = {};
    for (let again = 0; again < 3; again++) await app.wait();
    assert.deepEqual(app.said, [text]);
  }
});

screen("the crew's parts are offered beside the missions, and a part of the same contract is asked about", async () => {
  const contract = { id: "c-1", definition: null };
  const server = haulServer();
  const { app, id } = await crewed({ server });
  server.hauls.get(id).contract = contract;
  await app.press("join:q1");
  await app.press("yes0:join:q1");
  app.plan = putParts(app.plan, { id: "other", title: "The same", contract, parts: [{ id: "q9", holder: { id: "a1" }, claim: "k", pickups: [], deliveries: [{ place: { id: "depot" }, cargo: [], boxes: [], done: false }] }] },
    { me: "a1", server: "club/a", newId: () => "x" }).plan;
  app.hauls.show({ identity: "one", open: false, shown: false });
  for (let again = 0; again < 2; again++) await app.wait();
  assert.deepEqual(app.offered(), ["You're in the crew of part 1 of Junior | Small Haul, which isn't in your plan."]);
  await app.press("offer:" + server.get("a1", id).parts[0].claim);
  assert.equal(app.plan.missions.length, 1);
  assert.match(app.root.textContent, /a part of the same contract from another haul, The same\. It may be the same cargo\. Add it to your plan anyway\?/);
  await app.press("yes0:add:q1");
  assert.equal(app.plan.missions.length, 2);
});

test("marks in a part with a crew may be theirs", () => {
  const mark = { claim: "k", title: "Quartz", role: "pickup", location: "north", done: true, logged: false };
  assert.deepEqual(marksText([{ ...mark, crew: true }], (id) => PLACES[id]), ["Marked by your crew or on another device: picked up at North Outpost for Quartz."]);
});

screen("hauls that look for crew are easy to find", async () => {
  const server = haulServer();
  const { app, id } = await crewed({ server });
  post(server, "c3", mission({ title: "No crew" }));
  await app.press("community-haul-back");
  await app.wait(2000);
  const titles = () => app.$("community-hauls-open").children.map((row) => row.querySelector("button").textContent);
  assert.match(app.$("community-hauls-open").textContent, /Crew wanted: 2 open seats/);
  assert.deepEqual(titles(), ["No crew", "Junior | Small Haul"]);
  assert.equal(app.$("community-hauls-crew").textContent, "Crew wanted (1)");
  await app.press("community-hauls-crew");
  assert.deepEqual([titles(), app.$("community-hauls-crew").getAttribute("aria-pressed")], [["Junior | Small Haul"], "true"]);
  server.close("b2", id, "cancelled");
  await app.wait(2000);
  assert.deepEqual([titles(), app.$("community-hauls-crew").hidden], [["No crew"], true], "the list isn't empty once nobody does");
  assert.equal(document.activeElement.id, "community-hauls-title");
});

const HULL = { id: "hull", name: "Hull", capacity: 64, bays: [{ id: "bay", name: "Bay", capacity: 64, max_container_scu: 32, grids: [] }] };

screen("with an older server there is no trace of crews or suggestions", async () => {
  const server = haulServer({ crews: false });
  post(server, "b2", mission(), [0]);
  post(server, "a1", mission({ title: "Own" }), [0]);
  const app = await looking(member(server, "a1", [mission()], { ship: HULL }));
  await app.wait();
  const seen = (node) => node.hidden ? "" : node.children.map((child) => typeof child === "string" ? child : seen(child)).join("");
  assert.doesNotMatch(seen(app.root), /crew|seat|suited/i);
  for (const haul of server.hauls.keys()) {
    await app.press("haul:" + haul);
    assert.match(seen(app.root), /Part 1/);
    assert.doesNotMatch(seen(app.root), /crew|seat|suited/i);
    await app.press("community-haul-back");
  }
  assert.equal(app.calls.some(([, path]) => path.includes("free-parts")), false);
  assert.deepEqual(app.planned, []);
});

/* Suited to you */

/** What is suggested: each with its title and why. */
const suited = (app) => app.$("community-hauls-suited-part").hidden ? [] :
  app.$("community-hauls-suited").children.map((row) => [row.querySelector("button").textContent, row.firstChild.children[2].textContent]);
const asked = (app) => app.calls.filter(([, path]) => path === "/hauls/free-parts").length;
const going = (...ids) => mission({ title: "Planned", pickups: [stop(ids[0], { cargo: [scu("Tin", 5)] })], deliveries: [stop(ids[1], { cargo: [scu("Tin", 5)] })] });

screen("free parts on the way are suggested with the reason, and nothing is claimed or sent without a press", async () => {
  const server = haulServer();
  const big = mission({ title: "Too big", pickups: [stop("north", { cargo: [scu("Copper", 90)] })] });
  for (const [who, whole] of [["b2", mission({ title: "Theirs" })], ["b2", big], ["a1", mission({ title: "Own" })]]) post(server, who, whole);
  const app = member(server, "a1", [going("north", "depot")], { ship: HULL });
  app.goes = (part) => part.id === "q1";
  assert.equal(suitedText({ here: true, extra: [], fits: true }, String), "Starts where you are, and the rest is on your route.");
  assert.equal(suitedText({ here: true, extra: ["Levski"], fits: true, goes: true }, String), "Starts where you are, with one extra stop: Levski. It goes along with what you have planned.");
  assert.match(suitedText({ here: false, extra: [], fits: true, goes: "again" }, String), /^All stops are on your route\. It goes along, but you'd have to come back to a place\.$/);
  await looking(app);
  const north = "All stops are on your route. It goes along with what you have planned.";
  assert.deepEqual(suited(app), [["Theirs", north], ["Theirs", "One extra stop: South Outpost. It needs another run."]]);
  assert.deepEqual(app.calls.filter(([method, , body]) => method !== "GET" || body), [], "what is suggested is nobody else's business");
  assert.ok(app.calls.every(([, path]) => ["/hauls", "/hauls/free-parts"].includes(path)), "nor is it in an address");

  const [id] = server.hauls.keys();
  await app.press("take:" + id + ":q1");
  await settled();
  assert.equal(app.status(), "You claimed part 1 of Theirs. It is in your plan.");
  assert.equal(document.activeElement.id, "community-hauls-title");
  assert.deepEqual(app.calls.filter(([method]) => method !== "GET"), [["POST", "/hauls/" + id + "/parts/q1/claim", {}]]);
  assert.deepEqual(app.plan.missions.map(({ title }) => title), ["Planned", "Theirs (part 1 of 2)"]);
  assert.equal(app.key("take:" + id + ":q1"), null, "it isn't free any more");
});

screen("without anything planned, what is picked up where the player is suits them", async () => {
  const server = haulServer();
  post(server, "b2");
  const app = await looking(member(server, "a1", [], { ship: HULL }));
  assert.deepEqual(suited(app), []);
  app.start = "south";
  app.hauls.routeChanged();
  await app.wait(300);
  assert.deepEqual(suited(app), [["Junior | Small Haul", "Starts where you are."]]);
  assert.deepEqual(app.planned, [], "there is nothing that it has to go along with");
  app.ship = null;
  app.hauls.routeChanged();
  await app.wait(300);
  assert.deepEqual(suited(app), [], "without a ship nobody knows what fits");
});

screen("what isn't known about the cargo is said", async () => {
  const server = haulServer();
  const { id } = post(server, "b2");
  for (const { pickups, deliveries } of server.hauls.get(id).parts) for (const it of [...pickups, ...deliveries]) it.cargo[0].amount = null;
  const app = await looking(member(server, "a1", [going("north", "depot")], { ship: HULL }));
  assert.match(suited(app)[0][1], /^All stops are on your route\. Not all of its cargo is known/);
  assert.deepEqual(app.planned, []);
});

screen("the free parts are only asked for while the list is in sight and hauls have changed, and not too often", async () => {
  const server = haulServer();
  for (let count = 0; count < 9; count++) post(server, "b2", mission({ title: "Haul " + count }));
  const app = member(server, "a1", [going("north", "depot")], { ship: HULL });
  for (let again = 0; again < 3; again++) await app.wait();
  assert.equal(asked(app), 0, "the window is closed");
  await looking(app);
  for (let again = 0; again < 20; again++) await app.wait(2000);
  assert.equal(asked(app), 1, "nothing has changed");
  assert.equal(suited(app).length, 5);
  assert.equal(app.planned.length, 5, "the planner is asked only about what is shown, and once");
  // Every two seconds somebody does something, for a minute.
  for (let again = 0; again < 30; again++) {
    post(server, "c3", mission({ title: "More " + again, pickups: [stop("nowhere", { cargo: [scu("Tin", 1)] })] }));
    await app.wait(2000);
  }
  assert.ok(asked(app) >= 5 && asked(app) <= 8, "asked " + asked(app) + " times");
  assert.equal(app.planned.length, 5, "what the planner said still counts");
  const before = asked(app);
  await app.press("haul:" + [...server.hauls.keys()].at(-1));
  post(server, "c3");
  for (let again = 0; again < 10; again++) await app.wait(2000);
  assert.equal(asked(app), before, "one haul is looked at");
  await app.press("community-haul-back");
  assert.equal(asked(app), before + 1);
});

screen("a failure isn't asked about over and over", async () => {
  for (const failing of [() => { throw new Error("The app is gone."); }, () => ({ state: "unreachable", revision: null, parts: [] })]) {
    const server = haulServer();
    post(server, "b2");
    const { freeParts } = server;
    server.freeParts = failing;
    const app = await looking(member(server, "a1", [going("north", "depot")], { ship: HULL }));
    for (let again = 0; again < 20; again++) await app.wait(2000);
    assert.deepEqual([asked(app), suited(app), app.status()], [1, [], ""]);
    server.freeParts = freeParts;
    for (let again = 0; again < 12; again++) await app.wait(2000);
    assert.deepEqual([asked(app), suited(app).length], [2, 2]);
    // What was there stays while the community can't be reached.
    server.freeParts = failing;
    post(server, "c3", mission({ title: "Far away", pickups: [stop("nowhere", { cargo: [scu("Tin", 1)] })] }));
    for (let again = 0; again < 8; again++) await app.wait(2000);
    assert.deepEqual([asked(app), suited(app).length], [3, 2]);
  }
});

screen("suggestions follow the ship and the plan, and an answer for the old ones doesn't count", async () => {
  const server = haulServer();
  post(server, "b2");
  const app = member(server, "a1", [going("north", "depot")], { ship: HULL });
  const waiting = [];
  app.goes = () => new Promise((resolve) => waiting.push(resolve));
  await looking(app);
  assert.equal(suited(app)[0][1], "All stops are on your route.", "what is known already doesn't wait for the planner");
  app.key("take:h1:q1").focus();
  app.plan = { ...app.plan, missions: [going("south", "depot")] };
  app.goes = () => false;
  app.hauls.routeChanged();
  app.hauls.routeChanged();
  await app.wait(300);
  const now = [["Junior | Small Haul", "All stops are on your route. It needs another run."], ["Junior | Small Haul", "One extra stop: North Outpost. It needs another run."]];
  assert.deepEqual(suited(app), now);
  assert.equal(document.activeElement, app.key("take:h1:q1"), "although it is in another place now");
  for (const answer of waiting) answer(true);
  await settled();
  assert.deepEqual(suited(app), now);
  assert.equal(app.planned.length, 3);
  app.ship = { ...HULL, name: "Small Hull", capacity: 50, bays: [{ ...HULL.bays[0], capacity: 50 }] };
  app.hauls.routeChanged();
  await app.wait(300);
  assert.equal(suited(app).length, 1, "60 SCU don't fit");
});

screen("a suggestion that raises a question opens the haul and asks there", async () => {
  const server = haulServer();
  const { id } = post(server, "b2", mission({ title: "Bo's words for it" }));
  server.hauls.get(id).contract = { id: "c-1", definition: null };
  const mine = mission({ title: "Mine", log: { id: "c-1" } });
  mine.pickups[1].completed = true;
  const app = await looking(member(server, "a1", [mine], { ship: HULL }));
  await app.press("take:" + id + ":q1");
  assert.equal(document.activeElement, app.key("no:claim:q1"));
  assert.match(app.root.textContent, /cargo from South Outpost aboard/);
  assert.equal(server.get("a1", id).parts[0].holder, null);
  // Somebody else was faster.
  await app.press("community-haul-back");
  const late = app.key("take:" + id + ":q1");
  server.claim("c3", id, "q1");
  late.click();
  await settled();
  assert.equal(app.status(), "Somebody else has just claimed this part.");
  assert.equal(app.key("take:" + id + ":q1"), null);
});

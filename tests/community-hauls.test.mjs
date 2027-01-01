import assert from "node:assert/strict";
import test, { mock } from "node:test";
import { cargoText, countParts, createCommunityHauls, createNewsQueue, hasHauls, haulDelay, haulParty, marksText, partState, partyQuestion, scuText, withHauls } from "../web/community-hauls.js";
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
    const [, id, , part] = path.split("/").slice(1).map(decodeURIComponent);
    if (!id) return method === "POST" ? community.post(me, body) : { ...community.news(me, app.plan.missions.flatMap(({ haul, kept }) => haul?.id ?? kept?.id ?? [])), ...app.extra };
    if (method === "GET") return community.get(me, id);
    if (path.endsWith("/close")) return community.close(me, id, body.outcome);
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
      misfit: (part) => ship ? fitProblem(ship, part) : null,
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

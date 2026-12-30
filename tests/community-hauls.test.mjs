import assert from "node:assert/strict";
import test, { mock } from "node:test";
import { cargoText, countParts, createCommunityHauls, hasHauls, haulDelay, partState, scuText, withHauls } from "../web/community-hauls.js";
import { fitProblem, postKey, tidyHauls } from "../web/hauls.js";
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

/** The two windows of a member, with the community in memory and timers that only run when told. */
function member(community, me = "a1", missions = [], { fail = null, ship = null, placeName = (id) => PLACES[id] ?? "" } = {}) {
  const root = pageWith("community-hauls", "post-dialog");
  const dialog = document.body.children[1];
  dialog.open = false;
  let number = me === "a1" ? 100 : 200;
  const app = {
    root, dialog, plan: { missions, splits: {}, hauls: {}, dismissed: [] }, said: [], undo: null, calls: [], fail, extra: {}, changes: 0,
    $: (id) => root.querySelector("#" + id) ?? dialog.querySelector("#" + id),
    key: (key) => root.querySelector('[data-key="' + key + '"]') ?? dialog.querySelector('[data-key="' + key + '"]'),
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
    root, dialog, settled() {}, changed() { app.changes++; }, openWindow() {},
    async call(path, method, body) {
      app.calls.push([method ?? "GET", path, body]);
      if (app.fail) throw app.fail;
      return structuredClone(answer(path, method, body));
    },
    plan: {
      read: () => app.plan,
      write(next) { app.plan = tidyHauls(next); },
      follow(change) { app.plan = change(app.plan); },
      newId: () => hex(++number), definition: () => null, placeName,
      mission: (id) => app.plan.missions.find((it) => it.id === id),
      postKey(id, fresh) {
        const found = app.plan.missions.find((it) => it.id === id);
        if (fresh || !postKey(found)) found.postKey = hex(++number);
        return postKey(found);
      },
      misfit: (part) => ship ? fitProblem(ship, part) : null,
      announce(text, undo) { app.said.push(text); app.undo = undo; },
    },
  });
  return app;
}

/** Runs with timers that stand still until they are told. */
const screen = (name, run) => test(name, async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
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

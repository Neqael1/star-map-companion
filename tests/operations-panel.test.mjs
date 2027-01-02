// The section for operations as a whole, with a small page and a community in memory.
import assert from "node:assert/strict";
import test, { mock } from "node:test";
import { createNewsPlace, createOperationNews, withOperations } from "../web/community.js";
import { createOperationsPanel, hasOperations, operationFromHash } from "../web/operations-panel.js";
import { fieldsOf } from "../web/operation-text.js";
import { NOW, operationServer } from "./operations-server.mjs";
import { pageWith } from "./small-dom.mjs";

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const ROLES = [{ name: "Gunners", places: 1 }, { name: "Pilots", places: null }];
const settled = async () => { for (let turn = 0; turn < 4; turn++) await new Promise((resolve) => setImmediate(resolve)); };
const storageOf = (kept = new Map()) => ({ kept, getItem: (key) => kept.get(key) ?? null, setItem: (key, value) => { kept.set(key, value); }, removeItem: (key) => { kept.delete(key); } });
const plan = (server, extra) => server.create("a1", { title: "Night", starts_at: server.now + 2 * DAY, roles: ROLES, ...extra });

/** The section on a page of `me`. `fail` may throw instead of an answer, or after it with `after`. */
async function section(server, me = "b2", options = {}) {
  const root = pageWith("community-operations");
  const it = { root, server, fail: null, after: null, hold: null, heard: [], did: [], ticks: 0, storage: storageOf() };
  const call = async (path, method, body) => {
    it.fail?.(path, method);
    const answer = server.answer(me, path, method, body);
    it.after?.(path, method);
    await it.hold?.(method);
    return structuredClone(answer);
  };
  it.panel = createOperationsPanel({
    root, call, storage: it.storage, ticks: () => it.ticks, delay: ({ hidden }) => hidden ? null : 2000,
    async read() {
      try {
        it.fail?.("/operations", "GET");
      } catch {
        return { ...it.heard.at(-1), state: "unreachable" };
      }
      return structuredClone(server.news(me));
    },
    heard: (news) => it.heard.push(news), did: (operation) => it.did.push(operation), ...options,
  });
  it.node = (key) => [...root.querySelectorAll('[data-key="' + key + '"]')].find((node) => node.getClientRects().length);
  it.text = () => [...root.all()].filter((node) => node.getClientRects().length && !node.children.some((child) => typeof child !== "string")).map((node) => node.textContent).join("\n");
  it.press = async (key) => {
    assert.ok(it.node(key), "there is a " + key + " in\n" + it.text());
    it.node(key).focus();
    it.node(key).click();
    await settled();
  };
  it.type = (key, value) => {
    it.node(key).focus();
    it.node(key).value = value;
    it.node(key).dispatchEvent(new Event("input"));
  };
  it.save = async () => {
    root.querySelector(".op-form").dispatchEvent(new Event("submit", { cancelable: true }));
    await settled();
  };
  it.look = async () => {
    await it.panel.look();
    await settled();
  };
  it.show = async (extra) => {
    it.panel.show({ identity: "club " + me, open: true, shown: true, ...extra });
    await settled();
  };
  await it.show();
  return it;
}
const writes = (server) => server.asked.filter(({ method }) => method !== "GET");

test.beforeEach(() => mock.timers.enable({ apis: ["setTimeout"] }));
test.afterEach(() => mock.timers.reset());

test("there is no trace of operations where the server has none", async () => {
  assert.deepEqual(withOperations(["online", "hauls", "account"], { state: "unsupported", server: "club/a", revision: null }), ["online", "hauls", "account"]);
  assert.deepEqual(withOperations(["online", "hauls", "account"], null), ["online", "hauls", "account"]);
  const news = operationServer().news("a1");
  assert.deepEqual(withOperations(["online", "hauls", "account", "members"], news), ["online", "hauls", "operations", "account", "members"]);
  assert.ok(!hasOperations({ ...news, state: "loading", revision: null }), "nor while that isn't known");
  const page = await section(operationServer(), "b2", { read: async () => ({ state: "unsupported", server: "club/a", me: "b2", manage: false, now: null, revision: null, upcoming: [], past: [] }) });
  assert.equal(page.root.hidden, true);
  assert.equal(operationFromHash("#operations/abc"), "abc");
  assert.equal(operationFromHash("#operations"), null);
});

test("one press signs up, and the page says what the server answered", async () => {
  const server = operationServer();
  const it = plan(server);
  const page = await section(server);
  await page.press("open:" + it.id);
  // Somebody was faster, which the page doesn't know yet.
  server.signUp("c3", it.id, { answer: "going", role: it.roles[0].id, starts_at: it.starts_at });
  assert.equal(page.node("sign:" + it.roles[0].id).textContent, "Sign up");
  await page.press("sign:" + it.roles[0].id);
  assert.match(page.text(), /You're number 1 on the reserve list for Gunners\./);
  assert.equal(document.activeElement, page.node("role:" + it.roles[0].id));
  assert.equal(writes(server).length, 1);
  assert.equal(page.did.length, 1);
  assert.equal(page.heard.at(-1).me, "b2");
  // Moving up is seen by itself, and what was said before about the place goes.
  server.takeBack("c3", it.id);
  await page.look();
  assert.match(page.text(), /You're going: Gunners\./);
  assert.doesNotMatch(page.text(), /reserve list/);
  await page.press("say:maybe");
  assert.match(page.text(), /You said maybe\./);
  await page.press("take-back");
  assert.match(page.text(), /You took back your answer\./);
});

test("nothing about the player's ship is suggested or sent unless they typed it", async () => {
  const server = operationServer();
  const it = plan(server);
  const page = await section(server, "b2", { suggest: { ships: async () => [{ name: "Cutlass Black" }] } });
  await page.press("open:" + it.id);
  await page.press("sign:" + it.roles[1].id);
  assert.equal(page.node("ship").value, "");
  assert.equal(writes(server)[0].body.ship, null);
  page.type("ship", "Carrack");
  // News doesn't take away what is being typed.
  server.signUp("c3", it.id, { answer: "maybe", starts_at: it.starts_at });
  await page.look();
  assert.equal(page.node("ship").value, "Carrack");
  await page.press("say:maybe");
  assert.deepEqual([writes(server).at(-1).body.answer, writes(server).at(-1).body.ship], ["maybe", "Carrack"]);
});

test("a moved operation is asked about with both times, and answering is for the new one", async () => {
  const server = operationServer();
  const it = plan(server);
  server.signUp("b2", it.id, { answer: "going", role: it.roles[0].id, starts_at: it.starts_at });
  const page = await section(server);
  await page.press("open:" + it.id);
  server.edit("a1", it.id, { version: 1, title: "Night", starts_at: it.starts_at + DAY, minutes: 60, roles: it.roles });
  await page.look();
  assert.match(page.text(), /The time has changed since you answered\.\nIt was .*\nIt is /);
  assert.equal(page.node("ship"), undefined, "saving it would answer for the new time unasked");
  await page.press("still");
  assert.deepEqual(writes(server).at(-1).body, { answer: "going", role: it.roles[0].id, ship: null, starts_at: it.starts_at + DAY });
  assert.doesNotMatch(page.text(), /has changed since/);
});

test("signing up for what has just been moved shows the new time first", async () => {
  const server = operationServer();
  const it = plan(server);
  const page = await section(server);
  await page.press("open:" + it.id);
  server.edit("a1", it.id, { version: 1, title: "Night", starts_at: it.starts_at + DAY, minutes: 60, roles: it.roles });
  await page.press("sign:" + it.roles[0].id);
  assert.equal(server.get("b2", it.id).mine, null);
  assert.match(page.text(), /changed/);
  await page.press("sign:" + it.roles[0].id);
  assert.equal(server.get("b2", it.id).mine.signed_for, it.starts_at + DAY);
});

test("a PC clock that is wrong changes nothing", async () => {
  const server = operationServer({ now: NOW });
  plan(server, { starts_at: NOW + 3 * HOUR });
  mock.timers.reset();
  mock.timers.enable({ apis: ["setTimeout", "Date"], now: NOW + 400 * DAY });
  const page = await section(server, "a1");
  assert.match(page.text(), /in 3 hours/);
  page.ticks += HOUR; // It goes on between two answers.
  assert.equal(page.panel.now(), NOW + HOUR);
  await page.press("new");
  assert.ok(page.node("edit:date").value.startsWith("2027-01-"), page.node("edit:date").value);
});

test("an evening from a template takes three presses", async () => {
  const server = operationServer();
  const page = await section(server, "a1");
  await page.press("new");
  await page.press("template:Mining");
  await page.save();
  const [it] = server.list("a1").upcoming;
  assert.deepEqual([it.title, it.minutes, it.roles.map(({ name }) => name)], ["Mining evening", 180, ["Miners", "Haulers", "Escort"]]);
  assert.equal(fieldsOf(it.starts_at).time, "20:00");
  assert.match(page.text(), /Created\./);
  assert.equal(page.storage.kept.size, 0);
  const other = await section(server);
  assert.equal(other.node("new"), undefined, "only for those who may");
});

test("what was typed outlives news, a lost connection, closing by mistake and a reload", async () => {
  const server = operationServer();
  const page = await section(server, "a1");
  await page.press("new");
  page.type("edit:title", "My night");
  plan(server);
  await page.look();
  assert.equal(page.node("edit:title").value, "My night");
  page.fail = () => { throw new Error("The community can't be reached."); };
  await page.save();
  assert.equal(page.node("edit:title").value, "My night");
  assert.match(page.text(), /can't be reached/);
  page.fail = null;
  assert.equal(page.panel.holdsBack(), true);
  assert.equal(page.panel.holdsBack(), false, "only once");
  await page.show({ identity: null, open: false, shown: false });
  const again = await section(server, "a1", { storage: page.storage });
  await again.press("resume");
  assert.equal(again.node("edit:title").value, "My night");
  // Nobody else gets to see it.
  const other = await section(server, "c3", { storage: storageOf(new Map(page.storage.kept)) });
  assert.equal(other.node("resume"), undefined);
  again.panel.forgetDraft();
  assert.equal(page.storage.kept.size, 0);
});

test("an operation whose answer was lost isn't created twice", async () => {
  const server = operationServer();
  const page = await section(server, "a1");
  await page.press("new");
  page.type("edit:title", "My night");
  page.after = (path, method) => { if (method === "POST") throw new Error("Lost."); };
  await page.save();
  page.after = null;
  page.type("edit:title", "My better night");
  await page.save();
  assert.deepEqual([...server.all.values()].map(({ title }) => title), ["My better night"]);
});

test("somebody else's change while editing is told, and nothing typed is lost", async () => {
  const server = operationServer();
  const it = plan(server);
  const page = await section(server, "a1");
  await page.press("open:" + it.id);
  await page.press("edit");
  page.type("edit:title", "My title");
  server.edit("a1", it.id, { version: 1, title: "Night", place: "Lyria", starts_at: it.starts_at, minutes: 120, roles: it.roles });
  await page.look();
  await page.save();
  assert.match(page.text(), /The place is now “Lyria”\./);
  assert.equal(page.node("edit:title").value, "My title");
  assert.equal(server.get("a1", it.id).title, "Night");
  await page.save();
  assert.deepEqual([server.get("a1", it.id).title, server.get("a1", it.id).place], ["My title", "Lyria"]);
});

test("removing a role that people signed up for, and cancelling, ask first", async () => {
  const server = operationServer();
  const it = plan(server);
  for (const me of ["b2", "c3"]) server.signUp(me, it.id, { answer: "going", role: it.roles[0].id, starts_at: it.starts_at });
  const page = await section(server, "a1");
  await page.press("open:" + it.id);
  await page.press("edit");
  await page.press("edit:remove:0");
  assert.match(page.text(), /Remove the role Gunners\? 2 members have signed up for it\./);
  await page.press("no:edit:remove:0");
  assert.equal(page.node("edit:role:0").value, "Gunners");
  await page.press("edit:remove:0");
  await page.press("yes0:edit:remove:0");
  await page.save();
  assert.deepEqual(server.get("a1", it.id).roles.map(({ name }) => name), ["Pilots"]);
  assert.match(page.text(), /Needs a role \(2\)/);
  await page.press("cancel");
  assert.equal(server.get("a1", it.id).cancelled_at, null);
  assert.equal(document.activeElement, page.node("no:cancel"));
  await page.press("yes0:cancel");
  assert.match(page.text(), /Cancelled\. It doesn't take place\./);
  assert.equal(page.node("edit"), undefined);
});

test("the keyboard keeps its place while news comes in", async () => {
  const server = operationServer();
  const it = plan(server);
  const page = await section(server);
  page.node("open:" + it.id).focus();
  plan(server, { title: "Another" });
  await page.look();
  assert.match(page.text(), /Another/);
  assert.equal(document.activeElement, page.node("open:" + it.id));
});

test("an answer older than the list doesn't hide what is new, and is asked for again", async () => {
  const server = operationServer();
  const it = plan(server);
  let old = structuredClone(server.get("b2", it.id));
  const page = await section(server, "b2", { call: async (path) => old ?? structuredClone(server.answer("b2", path)) });
  server.signUp("c3", it.id, { answer: "going", role: it.roles[0].id, starts_at: it.starts_at });
  await page.look();
  await page.press("open:" + it.id);
  assert.match(page.text(), /Full: 1 place taken/);
  old = null;
  await page.look();
  assert.match(page.text(), /\nCy/);
});

test("after the restore of a backup, what the server has counts, even with fewer changes", async () => {
  const server = operationServer();
  const it = plan(server);
  const backup = structuredClone(server.all.get(it.id));
  for (const ship of ["A", "B", "C"]) server.signUp("c3", it.id, { answer: "going", role: it.roles[0].id, ship, starts_at: it.starts_at });
  const page = await section(server);
  await page.press("open:" + it.id);
  assert.match(page.text(), /Cy · C/);
  server.all.set(it.id, backup);
  server.epoch = "e2";
  page.ticks += HOUR;
  await page.look();
  assert.doesNotMatch(page.text(), /Cy/);
  assert.match(page.text(), /0 of 1 place taken/);
});

test("what the player did before a restore doesn't count after it", async () => {
  const server = operationServer();
  const it = plan(server);
  const backup = structuredClone(server.all.get(it.id));
  const page = await section(server);
  await page.press("open:" + it.id);
  await page.press("sign:" + it.roles[0].id);
  await page.press("back");
  assert.match(page.text(), /Gunners: full/);
  server.all.set(it.id, backup);
  server.epoch = "e2";
  await page.look();
  assert.match(page.text(), /Gunners: 1 free/);
});

test("news comes without the window ever being opened, and not while nobody can see it", async () => {
  const server = operationServer();
  pageWith("community-operations");
  for (const hidden of [false, true]) {
    document.hidden = hidden;
    const heard = [];
    createOperationsPanel({ root: document.body.firstChild, call: async () => {}, read: async () => server.news("b2"), delay: ({ hidden }) => hidden ? null : 2000, heard: (news) => heard.push(news) });
    await settled();
    mock.timers.tick(2000);
    await settled();
    assert.equal(heard.length, hidden ? 0 : 2);
  }
});

/** Holds back the answer to the next request that changes something, until the returned function is called. */
function slowly(page) {
  let go;
  const waits = new Promise((resolve) => { go = resolve; });
  page.hold = (method) => method !== "GET" && waits;
  return async () => {
    page.hold = null;
    go();
    await settled();
  };
}

test("roles that people signed up for while the form was open aren't deleted unasked", async () => {
  const server = operationServer();
  const it = plan(server);
  const page = await section(server, "a1");
  await page.press("open:" + it.id);
  await page.press("edit");
  const join = (me) => server.signUp(me, it.id, { answer: "going", role: it.roles[0].id, starts_at: it.starts_at });
  join("b2");
  // The list is enough to know that, also if the operation itself can't be read right now.
  page.fail = (path) => { if (path !== "/operations") throw new Error("Not now."); };
  await page.look();
  assert.match(page.text(), /1 member signed up\./);
  page.fail = null;
  await page.press("edit:remove:0");
  await page.press("yes0:edit:remove:0");
  // Another one signs up, which the page doesn't know yet.
  join("c3");
  await page.save();
  assert.match(page.text(), /Remove the role Gunners\? 2 members have signed up/);
  assert.equal(server.get("a1", it.id).roles.length, 2);
  assert.equal(document.activeElement, page.node("no:edit:save"));
  await page.press("yes0:edit:save");
  assert.equal(server.get("a1", it.id).roles.length, 1);
});

test("after a reload, the form knows again who has signed up", async () => {
  const server = operationServer();
  const it = plan(server);
  server.signUp("b2", it.id, { answer: "going", role: it.roles[0].id, starts_at: it.starts_at });
  const page = await section(server, "a1");
  await page.press("open:" + it.id);
  await page.press("edit");
  page.type("edit:title", "Night two");
  const again = await section(server, "a1", { storage: page.storage });
  await again.press("resume");
  await settled();
  assert.match(again.text(), /1 member signed up\./);
  assert.ok(server.asked.some(({ path, method }) => method === "GET" && path === "/operations/" + it.id));
  await again.press("edit:remove:0");
  assert.match(again.text(), /Remove the role Gunners\?/);
});

test("a correction gets through although the page was loaded again while creating", async () => {
  const server = operationServer();
  const page = await section(server, "a1");
  await page.press("new");
  page.type("edit:title", "First title");
  slowly(page);
  await page.save();
  assert.equal(server.all.size, 1);
  const again = await section(server, "a1", { storage: storageOf(new Map(page.storage.kept)) });
  await again.press("resume");
  again.type("edit:title", "Corrected title");
  await again.save();
  assert.deepEqual([...server.all.values()].map(({ title }) => title), ["Corrected title"]);
  assert.match(again.text(), /Created\./);
});

test("a duplicated tab doesn't take another tab's operation for its own", async () => {
  const server = operationServer();
  const page = await section(server, "a1");
  await page.press("new");
  page.type("edit:title", "Tab one");
  const copy = storageOf(new Map(page.storage.kept));
  await page.save();
  const other = await section(server, "a1", { storage: copy });
  await other.press("resume");
  other.type("edit:title", "Tab two");
  await other.save();
  assert.match(other.text(), /already created from this form, maybe in another tab: Tab one\./);
  assert.doesNotMatch(other.text(), /All members can sign up now/);
  assert.equal(other.node("edit:title").value, "Tab two");
  await other.save();
  assert.deepEqual([...server.all.values()].map(({ title }) => title), ["Tab one", "Tab two"]);
});

test("a late answer stays where it belongs", async () => {
  const server = operationServer();
  const [one, two] = [plan(server, { title: "One" }), plan(server, { title: "Two" })];
  const page = await section(server, "a1");
  await page.press("open:" + one.id);
  let answer = slowly(page);
  await page.press("sign:" + one.roles[0].id);
  page.panel.open(two.id);
  await answer();
  assert.equal(page.node("name").textContent, "Two");
  assert.doesNotMatch(page.text(), /You're going/);
  assert.ok(server.get("a1", one.id).mine);
  // What went wrong is said, and with what.
  page.panel.open(one.id);
  await settled();
  answer = slowly(page);
  await page.press("take-back");
  page.fail = (path, method) => { if (method === "DELETE") throw new Error("It didn't work."); };
  page.panel.open(two.id);
  await answer();
  page.fail = null;
  assert.doesNotMatch(page.text(), /You took back/);
  // Creating doesn't pull back either, and the draft is done.
  page.panel.open(null);
  await settled();
  await page.press("new");
  page.type("edit:title", "Three");
  answer = slowly(page);
  await page.save();
  page.panel.open(two.id);
  await answer();
  assert.equal(page.node("name").textContent, "Two");
  assert.equal(server.all.size, 3);
  assert.equal(page.storage.kept.size, 0);
});

test("what went wrong elsewhere is said with what it was", async () => {
  const server = operationServer();
  const [one, two] = [plan(server, { title: "One" }), plan(server, { title: "Two" })];
  const page = await section(server);
  await page.press("open:" + one.id);
  let fail;
  page.hold = (method) => method !== "GET" && new Promise((_, reject) => { fail = () => reject(new Error("It didn't work.")); });
  await page.press("sign:" + one.roles[0].id);
  page.panel.open(two.id);
  fail();
  await settled();
  assert.match(page.text(), /One: It didn't work\./);
});

test("without a role, and with another time, one can still say no, and no ship is asked for", async () => {
  const server = operationServer();
  const it = plan(server);
  server.signUp("b2", it.id, { answer: "going", role: it.roles[0].id, ship: "Cutlass", starts_at: it.starts_at });
  server.edit("a1", it.id, { version: 1, title: "Night", starts_at: it.starts_at, minutes: 60, roles: [it.roles[1]] });
  const page = await section(server);
  await page.press("open:" + it.id);
  assert.match(page.text(), /your role is gone/);
  assert.equal(page.node("ship"), undefined);
  server.edit("a1", it.id, { version: 2, title: "Night", starts_at: it.starts_at + DAY, minutes: 60, roles: [it.roles[1]] });
  await page.look();
  assert.match(page.text(), /The time has changed/);
  await page.press("say:no");
  assert.equal(server.get("b2", it.id).mine.answer, "no");
});

test("saving an edit isn't another step for the browser's Back", async () => {
  const server = operationServer();
  const it = plan(server);
  const steps = [];
  const page = await section(server, "a1", {
    address: (id) => "#operations/" + id,
    goTo(id, replace) {
      steps.push([id, replace]);
      page.panel.show({ identity: "club a1", open: true, shown: true, operation: id });
    },
  });
  await page.show({ operation: it.id });
  await page.press("edit");
  page.type("edit:title", "Edited");
  await page.save();
  assert.deepEqual(steps, [[it.id, true]]);
  await page.show({ operation: null });
  await page.press("new");
  page.type("edit:title", "New one");
  await page.save();
  assert.deepEqual(steps.at(-1)[1], false);
});

test("what is cancelled or over can be removed from the list, after a question", async () => {
  const server = operationServer();
  const it = plan(server);
  const late = plan(server, { title: "Late", starts_at: server.now });
  server.signUp("b2", it.id, { answer: "going", role: it.roles[0].id, starts_at: it.starts_at });
  const page = await section(server, "a1");
  await page.press("open:" + it.id);
  assert.equal(page.node("delete"), undefined, "it has to be cancelled first");
  server.cancel("a1", it.id);
  await page.look();
  const reader = await section(server, "c3");
  await reader.press("open:" + it.id);
  assert.equal(reader.node("delete"), undefined, "not for everybody");
  const again = await section(server, "a1");
  await again.press("open:" + it.id);
  await again.press("delete");
  assert.match(again.text(), /Remove Night from the list for good\? It is deleted for everybody, with its 1 sign-up\./);
  assert.ok(server.all.has(it.id));
  await again.press("no:delete");
  await again.press("delete");
  // The list may not come again for a while.
  again.fail = (path, method) => { if (method === "GET") throw new Error("Not now."); };
  await again.press("yes0:delete");
  again.fail = null;
  assert.ok(!server.all.has(it.id));
  assert.match(again.text(), /Night is removed from the list\./);
  assert.equal(again.node("open:" + it.id), undefined);
  assert.equal(document.activeElement, again.node("title"));
  // One that is over, which somebody else has removed already.
  server.now += DAY;
  await again.look();
  await again.press("past");
  await again.press("open:" + late.id);
  server.remove("a1", late.id);
  await again.press("delete");
  await again.press("yes0:delete");
  assert.match(again.text(), /Late is removed from the list\./);
});

test("one that is removed while it is open, or written about, isn't there any more", async () => {
  const server = operationServer();
  const it = plan(server);
  const reader = await section(server);
  await reader.press("open:" + it.id);
  server.cancel("a1", it.id);
  server.remove("a1", it.id);
  await reader.look();
  assert.match(reader.text(), /Night isn't there any more\./);
  assert.ok(reader.node("title"));
  const other = plan(server);
  const writer = await section(server, "a1");
  await writer.press("open:" + other.id);
  await writer.press("edit");
  writer.type("edit:title", "Mine");
  server.cancel("a1", other.id);
  server.remove("a1", other.id);
  await writer.look();
  assert.match(writer.text(), /isn't there any more\..* can't be saved any more\./);
  assert.equal(writer.node("edit:title").value, "Mine");
  const asked = server.asked.length;
  await writer.look();
  assert.equal(server.asked.length, asked, "it isn't asked for again and again");
});

test("news is said where it can be seen, and waits until then", () => {
  let where = "covered";
  const said = [];
  let box = [];
  const place = createNewsPlace({
    where: () => where, box: (texts) => { box = texts; },
    away: (item) => said.push("toast " + item.text()), section: (item) => { item.said(); },
  });
  const items = ["a", "b", "c", "d"].map((name) => ({ name, holding: true, text: () => name, ids: () => [name], holds() { return this.holding; }, said: () => said.push(name) }));
  place.add(items[0]);
  assert.deepEqual([said, box], [[], []]);
  where = "box";
  for (const item of items.slice(1)) place.add(item);
  // There is no room for the last one, which therefore isn't said yet.
  assert.deepEqual([said, box, place.ids()], [["a", "b", "c"], ["a", "b", "c"], ["a", "b", "c"]]);
  where = "covered";
  place.look();
  assert.deepEqual(box, ["a", "b", "c"], "what is in the box stays");
  where = "box";
  items[0].holding = false;
  place.look();
  assert.deepEqual([said.at(-1), box], ["d", ["b", "c", "d"]]);
  const last = { ...items[0], holding: true, text: () => "e", said: () => said.push("e") };
  place.add(last);
  where = "away";
  place.look();
  assert.deepEqual([said.at(-1), box], ["toast e", []]);
});

/** Windows of one browser, which share a storage. Each says what it is asked to at once, unless `waits`. */
function windows(server, me, count) {
  const storage = storageOf();
  return Array.from({ length: count }, () => {
    const it = { said: [], waiting: [], waits: false, say(item) {
      if (!item.holds()) return;
      it.said.push(item.text());
      item.said();
    } };
    it.news = createOperationNews({ storage, say: (item) => it.waits ? it.waiting.push(item) : it.say(item) });
    it.hear = () => it.news.heard(server.news(me));
    return it;
  });
}

test("news is said once across windows, and not again after a reload", () => {
  const server = operationServer();
  const [one, two, reloaded] = windows(server, "b2", 3);
  one.hear();
  two.hear();
  plan(server);
  one.waits = two.waits = true;
  for (const window of [one, two, one, two]) window.hear();
  assert.deepEqual([one.waiting.length, two.waiting.length], [1, 1]);
  one.say(one.waiting[0]);
  two.say(two.waiting[0]);
  assert.match(one.said[0], /^New operation: Night, /);
  assert.deepEqual(two.said, []);
  reloaded.hear();
  one.hear();
  assert.deepEqual([one.waiting.length, reloaded.said.length], [1, 0]);
});

test("news that waited and isn't so any more stays unsaid, and another account starts anew", () => {
  const server = operationServer();
  const it = plan(server);
  server.signUp("b2", it.id, { answer: "going", role: it.roles[0].id, starts_at: it.starts_at });
  const [one] = windows(server, "b2", 1);
  one.hear();
  server.edit("a1", it.id, { version: 1, title: "Night", starts_at: it.starts_at + DAY, minutes: 60, roles: it.roles });
  one.waits = true;
  one.hear();
  server.cancel("a1", it.id);
  one.waits = false;
  one.hear();
  one.say(one.waiting[0]);
  assert.deepEqual(one.said.map((text) => /is cancelled/.test(text)), [true]);
  plan(server);
  one.news.heard(server.news("c3"));
  assert.equal(one.said.length, 1);
  // What was said and is still on the screen goes once it isn't so any more.
  one.waits = true;
  plan(server, { title: "Short" });
  one.news.heard(server.news("c3"));
  const item = one.waiting.at(-1);
  item.said();
  assert.ok(item.holds());
  for (const { id } of server.list("a1").upcoming.filter(({ cancelled_at }) => !cancelled_at)) server.cancel("a1", id);
  one.news.heard(server.news("c3"));
  assert.ok(!item.holds());
});

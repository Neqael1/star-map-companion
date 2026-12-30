import assert from "node:assert/strict";
import test, { mock } from "node:test";
import { createHaulBoard, groupHauls, haulFromHash, isHaulId, isLastStop, looksAfter, partChoices, progressWith, refusalText } from "../server/src/portal/hauls.js";
import { haulServer } from "./hauls-server.mjs";
import { pageFrom } from "./small-dom.mjs";

const NAMES = { a1: "Ada", b2: "Bo", c3: "Cy" };

/** What was asked for is done once everything that was waiting has run. Nothing here waits for a clock. */
const settled = () => new Promise((resolve) => setImmediate(resolve));

const stop = (id, commodity, amount) => ({ place: { id, name: id[0].toUpperCase() + id.slice(1) }, cargo: [{ commodity, amount }], boxes: [], done: false });
let posts = 0;
/** A haul with a part for each pickup, of which some are the poster's own. */
const post = (community, me, { title = "Metals", note = null, from = ["north", "south"], mine = [] } = {}) => community.post(me, {
  key: String(++posts), title, note, contract: null,
  parts: from.map((place, index) => ({ mine: mine.includes(index), pickups: [stop(place, "Copper", 60)], deliveries: [stop("depot", "Copper", 60)] })),
});

/** The page of a member in a browser, with the community in memory, answers that can be held back, and an address with a history. */
function browser(community, me = "a1", { manage = false, hash = "#hauls" } = {}) {
  const root = pageFrom("server/src/portal/index.html", "hauls-section");
  const page = {
    root, me, manage, hash, account: { id: me, name: NAMES[me] }, epoch: "e1", calls: [], fail: null, held: null, rechecked: 0,
    meanwhile: null, // What others do between the page's last look and its request.
    $: (id) => root.querySelector("#" + id),
    key: (key) => root.querySelector('[data-key="' + key + '"]'),
    said: () => root.querySelector("#hauls-status").textContent,
    questions: () => [...root.all()].filter(({ className }) => className === "community-confirm").length,
    render() {
      page.board.show({ account: page.account, manage: page.manage, shown: Boolean(page.account) && page.hash.startsWith("#hauls"), haul: page.account ? haulFromHash(page.hash) : null });
    },
    async go(to) {
      page.hash = to;
      page.render();
      await settled();
    },
    async press(key) {
      const node = page.key(key) ?? page.$(key);
      node.focus();
      node.click();
      await settled();
    },
    async wait(time = 15_000) {
      mock.timers.tick(time);
      await settled();
    },
    /** From now on answers wait until they are let go, each with what it was made of when it was asked for. */
    hold() {
      const waiting = [];
      page.held = waiting;
      return async (at = 0) => {
        waiting.splice(at, 1)[0]();
        await settled();
      };
    },
    changes: () => page.calls.filter(([method]) => method !== "GET"),
  };
  const answer = (path, method, body) => {
    const [, id, , part] = path.split("/").slice(1).map(decodeURIComponent);
    if (!id) {
      const { revision, open, closed } = community.news(page.me);
      return { revision, open, closed };
    }
    if (method === "GET") return community.get(page.me, id);
    if (path.endsWith("/close")) return community.close(page.me, id, body.outcome);
    if (path.endsWith("/progress")) return community.progress(page.me, id, part, body);
    return method === "POST" ? community.claim(page.me, id, part) : community.free(page.me, id, part, body.claim, body.version);
  };
  page.board = createHaulBoard({
    root,
    recheck() { page.rechecked++; },
    toList() {
      page.hash = "#hauls";
      page.render();
    },
    async call(path, method = "GET", body) {
      page.calls.push([method, path, body]);
      page.meanwhile?.(method);
      let result;
      let error = page.fail;
      try {
        if (!error) result = { epoch: page.epoch, ...structuredClone(answer(path, method, body)) };
      } catch (refusal) {
        error = refusal;
      }
      if (page.held) await new Promise((resolve) => page.held.push(resolve));
      if (error) throw error;
      return result;
    },
  });
  return page;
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

async function opened(page) {
  page.render();
  await settled();
  return page;
}

test("an address leads to one haul or to the list", () => {
  assert.deepEqual(["#hauls/aB3_-x", "#hauls/", "#hauls/a/b", "#hauls", "#members", "", "#haulsx"].map(haulFromHash), ["aB3_-x", "", "a/b", null, null, null, null]);
  assert.deepEqual(["aB3_-x", "", "a/b", "%2e%2e", "a".repeat(81), "a b", "a\n"].map(isHaulId), [true, false, false, false, false, false, false]);
});

test("a haul is in one group only, as it is by now", () => {
  const summary = (id, extra) => ({ id, version: 1, poster: { id: "b2", name: "Bo" }, closed_at: null, outcome: null, parts: 1, free: 1, picked_up: 0, delivered: 0, mine: 0, ...extra });
  const list = { open: [summary("flown", { mine: 1 }), summary("posted", { poster: { id: "a1", name: "Ada" } }), summary("other"), summary("gone", { poster: null })], closed: [summary("old", { closed_at: 5, mine: 1 })] };
  const ids = (known) => Object.fromEntries(Object.entries(groupHauls(list, "a1", known)).map(([kind, hauls]) => [kind, hauls.map(({ id }) => id)]));
  assert.deepEqual(ids(), { yours: ["flown", "posted"], open: ["other", "gone"], closed: ["old"] });
  // The player's own change is newer than the list.
  const part = { id: "q1", holder: { id: "a1", name: "Ada" }, claim: "c", pickups: [{ done: true }], deliveries: [{ done: false }] };
  const other = { id: "other", version: 2, poster: { id: "b2", name: "Bo" }, closed_at: null, outcome: null, parts: [part] };
  assert.deepEqual(ids(new Map([["other", other]])), { yours: ["flown", "posted", "other"], open: ["gone"], closed: ["old"] });
  const { free, picked_up: loaded, mine } = groupHauls(list, "a1", new Map([["other", other]])).yours[2];
  assert.deepEqual([free, loaded, mine], [0, 1, 1]);
  assert.deepEqual(ids(new Map([["other", { ...other, closed_at: 9, outcome: "delivered" }]])).closed, ["other", "old"]);
  assert.deepEqual(ids(new Map([["other", { ...other, version: 1 }]])).open, ["other", "gone"], "nothing newer");
});

test("everybody can do only what is theirs to do", () => {
  const ada = { id: "a1", name: "Ada" };
  const part = (holder, claim, loaded = false, done = false) => ({ id: "q", holder, claim, pickups: [{ done: loaded }], deliveries: [{ done }] });
  const haul = { poster: { id: "b2", name: "Bo" }, closed_at: null };
  const [holder, poster, manager, other] = [{ me: "a1", manage: false }, { me: "b2", manage: false }, { me: "c3", manage: true }, { me: "c3", manage: false }];
  const all = (it, of = haul) => [holder, poster, manager, other].map((who) => partChoices(of, it, who).join(" "));
  assert.deepEqual(all(part(null, null)), ["claim", "claim", "claim", "claim"]);
  assert.deepEqual(all(part(ada, "x")), ["mark back", "free", "free", ""]);
  assert.deepEqual(all(part(ada, "x", true, true)), ["mark back", "", "", ""], "what is delivered can't be freed by others");
  assert.deepEqual(all(part(ada, "x"), { ...haul, closed_at: 5 }), ["", "", "", ""]);
  assert.deepEqual([holder, poster, manager, other].map((who) => looksAfter(haul, who)), [false, true, true, false]);
  assert.equal(looksAfter({ ...haul, closed_at: 5 }, poster), false);
  assert.equal(looksAfter({ ...haul, poster: null }, other), false);
});

test("progress is the whole part, and only the last open stop of all closes the haul", () => {
  const part = (id, ...done) => ({ id, claim: "c" + id, pickups: done.slice(0, -1).map((it) => ({ done: it })), deliveries: [{ done: done.at(-1) }] });
  const own = part("q1", true, false, false);
  assert.deepEqual(progressWith(own, "pickups", 1, true), { claim: "cq1", pickups: [true, true], deliveries: [false] });
  assert.deepEqual(progressWith(own, "pickups", 0, false), { claim: "cq1", pickups: [false, false], deliveries: [false] });
  assert.deepEqual(own, part("q1", true, false, false));
  const last = (...parts) => isLastStop({ closed_at: null, parts }, "q1", "deliveries", 0);
  assert.equal(last(part("q1", true, false)), true);
  assert.equal(last(part("q1", false, false)), false);
  assert.equal(last(part("q1", true, false), part("q2", true, false)), false, "somebody else isn't done");
  assert.equal(last(part("q1", true, false), part("q2", true, true)), true);
  assert.equal(last(part("q1", true, true)), false, "it is done already");
});

test("refusals are told in plain words", () => {
  assert.equal(refusalText({ code: "part_taken", message: "x" }, true), "Somebody else has just claimed this part.");
  assert.equal(refusalText({ code: "part_taken", message: "x" }), "This part isn't yours any more.");
  assert.equal(refusalText({ code: "haul_closed", message: "x" }), "This haul has just been closed.");
  assert.equal(refusalText({ code: "rate_limited", message: "That was too often." }), "That was too often.");
});

screen("the list says how hauls get there, and groups them", async () => {
  const community = haulServer();
  const page = await opened(browser(community));
  assert.match(page.$("hauls-open").textContent, /^No open hauls\. .*Post to community/);
  assert.deepEqual([page.$("hauls-yours-part").hidden, page.$("hauls-closed-part").hidden], [true, true]);
  const own = post(community, "a1", { title: "Mine" });
  await page.wait();
  assert.match(page.$("hauls-yours").textContent, /^MineNorth, South → Depot2 parts: 2 free120 SCU · Posted by you$/);
  assert.equal(page.$("hauls-open").textContent, "No other open hauls.");
  post(community, "b2", { title: "Theirs", mine: [0] });
  community.close("a1", own.id, "cancelled");
  await page.wait();
  assert.equal(page.$("hauls-yours-part").hidden, true);
  assert.match(page.$("hauls-open").textContent, /^Theirs.*2 parts: 1 free, 1 claimed120 SCU · Posted by Bo$/);
  assert.match(page.$("hauls-closed").textContent, /^Mine.*Cancelled /);
  assert.deepEqual(page.calls.map(([, path]) => path), ["/hauls", "/hauls", "/hauls"]);
});

screen("a long list is cut until all of it is wanted", async () => {
  const community = haulServer();
  for (let count = 0; count < 12; count++) post(community, "b2");
  const page = await opened(browser(community));
  const all = page.$("hauls-open-all");
  assert.deepEqual([page.$("hauls-open").children.length, all.hidden, all.textContent], [10, false, "Show all 12"]);
  await page.press("hauls-open-all");
  assert.deepEqual([page.$("hauls-open").children.length, all.textContent], [12, "Show fewer"]);
});

screen("an address leads to a haul and back, and the keyboard follows", async () => {
  const community = haulServer();
  const { id } = post(community, "b2", { note: "Meet at the depot" });
  const page = await opened(browser(community));
  const link = page.key("haul:" + id);
  assert.equal(link.href, "#hauls/" + id);
  link.focus();
  await page.go(link.href);
  assert.equal(document.activeElement.id, "haul-title");
  assert.deepEqual([page.$("hauls-lists").hidden, page.$("haul").hidden, page.$("haul-title").textContent], [true, false, "Metals"]);
  assert.match(page.$("haul-facts").textContent, /^Posted by Bo on .*Meet at the depot$/);
  assert.match(page.$("haul-parts").textContent, /Part 1Free.*Pick upNorth60 SCU of Copper.*DeliverDepot/);
  await page.go("#hauls");
  assert.equal(document.activeElement, page.key("haul:" + id));
  // Whoever goes to another section stays there.
  await page.go("#members");
  assert.equal(page.root.hidden, true);
  const { length } = page.calls;
  await page.wait(60_000);
  assert.equal(page.calls.length, length, "nothing is asked for while nobody looks");
});

screen("an address of a haul that isn't there shows the list with a sentence", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  for (const wrong of ["h999", "", "../me", "a%2Fb"]) {
    const page = await opened(browser(community, "a1", { hash: "#hauls/" + wrong }));
    assert.equal(page.hash, "#hauls", wrong);
    assert.match(page.said(), /^That haul isn't here\./);
    assert.ok(page.key("haul:" + id));
    assert.ok(page.calls.every(([, path]) => ["/hauls", "/hauls/h999"].includes(path)));
    page.render();
    assert.match(page.said(), /^That haul isn't here\./, "it stays until the player goes on");
  }
  // One that is deleted while it is looked at.
  const page = await opened(browser(community, "a1", { hash: "#hauls/" + id }));
  community.hauls.delete(id);
  await page.wait();
  assert.equal(page.hash, "#hauls");
  assert.match(page.said(), /^That haul isn't here\./);
  assert.equal(page.key("haul:" + id), null);
});

screen("a part is claimed, marked and given back", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const page = await opened(browser(community, "a1", { hash: "#hauls/" + id }));
  assert.doesNotMatch(page.root.textContent, /Stops you mark here/);
  await page.press("claim:q2");
  assert.equal(page.said(), "You claimed part 2. You can add it to your plan in the app: Community, Hauls, this haul, Add to plan.");
  assert.equal(document.activeElement, page.key("part:q2"));
  const { claim } = community.get("a1", id).parts[1];
  assert.equal(page.$("haul-parts").textContent.split("Stops you mark here").length, 2, "said once");
  await page.press("stop:q2:pickups:0");
  assert.deepEqual(page.changes().at(-1), ["PUT", "/hauls/" + id + "/parts/q2/progress", { claim, pickups: [true], deliveries: [false], version: 2 }]);
  assert.equal(page.said(), "Marked as picked up: South.");
  assert.equal(document.activeElement, page.key("at:q2:pickups:0"), "not a button, or Enter pressed twice would undo it");
  assert.match(page.$("haul-parts").textContent, /You are on the way/);
  await page.press("stop:q2:pickups:0");
  assert.deepEqual(page.changes().at(-1)[2], { claim, pickups: [false], deliveries: [false], version: 3 });
  assert.equal(page.said(), "No longer marked as picked up: South.");
  await page.press("stop:q2:pickups:0");
  await page.press("back:q2");
  assert.match(page.$("haul-question").textContent, /^Give back part 2\? .*You marked cargo of it as picked up\./);
  assert.equal(document.activeElement, page.key("no:back:q2"));
  await page.press("no:back:q2");
  assert.equal(document.activeElement, page.key("back:q2"));
  await page.press("back:q2");
  await page.press("yes0:back:q2");
  assert.deepEqual(page.changes().at(-1), ["DELETE", "/hauls/" + id + "/parts/q2/claim", { claim, version: 5 }]);
  assert.equal(page.said(), "You gave back part 2.");
  assert.ok(page.key("claim:q2"));
});

screen("only the last open stop of the whole haul asks first, and then closes it", async () => {
  const community = haulServer();
  const { id } = post(community, "a1", { mine: [0] });
  const { claim } = community.claim("b2", id, "q2").parts[1];
  const page = await opened(browser(community, "a1", { hash: "#hauls/" + id }));
  await page.press("stop:q1:pickups:0");
  await page.press("stop:q1:deliveries:0");
  assert.equal(page.questions(), 0, "Bo isn't done");
  await page.press("stop:q1:deliveries:0");
  community.progress("b2", id, "q2", { claim, pickups: [true], deliveries: [true] });
  await page.wait();
  const before = page.changes().length;
  await page.press("stop:q1:deliveries:0");
  assert.match(page.$("haul-question").textContent, /last open stop, so the haul is closed as delivered/);
  assert.equal(page.changes().length, before);
  // Bo wasn't done after all, so the question is no longer true.
  community.progress("b2", id, "q2", { claim, pickups: [true], deliveries: [false] });
  await page.wait();
  assert.deepEqual([page.questions(), page.said()], [0, "Something changed meanwhile, so nothing was done."]);
  assert.equal(document.activeElement, page.key("part:q1"));
  community.progress("b2", id, "q2", { claim, pickups: [true], deliveries: [true] });
  await page.wait();
  await page.press("stop:q1:deliveries:0");
  await page.press("yes0:stop:q1:deliveries:0");
  assert.equal(community.get("a1", id).outcome, "delivered");
  assert.equal(page.said(), "That was the last stop. The haul is closed as delivered.");
  assert.equal([...page.root.all()].some(({ tagName, hidden, dataset }) => tagName === "button" && !hidden && dataset.key), false, "nothing is left to do");
  await page.go("#hauls");
  assert.match(page.$("hauls-closed").textContent, /Metals/);
});

screen("the poster frees parts and closes the haul, but only after a question", async () => {
  const community = haulServer();
  const { id } = post(community, "a1");
  community.claim("b2", id, "q1");
  const page = await opened(browser(community, "a1", { hash: "#hauls/" + id }));
  await page.press("free:q1");
  assert.match(page.$("haul-question").textContent, /^Free part 1\? Bo loses it/);
  // An open question and the keyboard's place in it survive what others do elsewhere.
  community.claim("c3", id, "q2");
  await page.wait();
  assert.equal(document.activeElement, page.key("no:free:q1"));
  // But it is about Bo, not about whoever has the part next.
  community.free("b2", id, "q1");
  community.claim("c3", id, "q1");
  await page.wait();
  assert.deepEqual([page.questions(), page.changes().length], [0, 0]);
  assert.match(page.said(), /nothing was done/);
  await page.press("free:q1");
  await page.press("yes0:free:q1");
  assert.equal(page.said(), "Part 1 is free again.");
  await page.press("close");
  assert.equal(document.activeElement.textContent, "Keep it open");
  assert.match(page.$("haul-question").textContent, /Others still fly 1 part\.$/);
  await page.press("yes1:close");
  assert.deepEqual([community.get("a1", id).outcome, page.said(), document.activeElement.id], ["cancelled", "The haul is cancelled.", "haul-title"]);
  // Somebody without a say in it sees none of this.
  const { id: theirs } = post(community, "b2", { mine: [0] });
  const other = await opened(browser(community, "c3", { hash: "#hauls/" + theirs }));
  assert.deepEqual([other.key("free:q1"), other.key("close")], [null, null]);
  other.manage = true;
  other.render();
  assert.ok(other.key("free:q1") && other.key("close"), "with a new rank");
});

screen("what somebody else did first is said, and shown as it is now", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const page = await opened(browser(community, "a1", { hash: "#hauls/" + id }));
  community.claim("c3", id, "q1");
  await page.press("claim:q1");
  assert.equal(page.said(), "Somebody else has just claimed this part.");
  assert.match(page.$("haul-parts").textContent, /Claimed by Cy/);
  assert.equal(document.activeElement, page.key("part:q1"));
  await page.press("claim:q2");
  community.free("b2", id, "q2");
  await page.press("stop:q2:pickups:0");
  assert.equal(page.said(), "This part isn't yours any more.");
  assert.ok(page.key("claim:q2"));
  community.close("b2", id, "cancelled");
  await page.press("claim:q2");
  assert.equal(page.said(), "This haul has just been closed.");
  assert.match(page.$("haul-facts").textContent, /Cancelled on/);
});

screen("without a connection what is known stays, and it is asked again", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const page = browser(community);
  page.fail = Object.assign(new Error("Can't reach it."), { status: 0 });
  await opened(page);
  assert.deepEqual([page.$("hauls-open").textContent, page.$("hauls-state").textContent], ["This couldn't be loaded.", "Can't reach it."]);
  page.fail = null;
  await page.wait();
  assert.equal(page.$("hauls-state").textContent, "");
  await page.go("#hauls/" + id);
  page.fail = Object.assign(new Error("That was too often. Wait a moment and try again."), { status: 429, code: "rate_limited" });
  await page.press("claim:q1");
  assert.equal(page.said(), "That was too often. Wait a moment and try again.");
  assert.equal(page.$("hauls-state").textContent, "What you see may be out of date.", "the rest is said already");
  assert.match(page.$("haul-parts").textContent, /60 SCU of Copper/);
  page.fail = null;
  await page.wait();
  assert.deepEqual([page.$("hauls-state").textContent, page.said()], ["", "That was too often. Wait a moment and try again."]);
  page.fail = Object.assign(new Error("Can't reach it."), { status: 0 });
  await page.wait();
  assert.equal(page.$("hauls-state").textContent, "Can't reach it. What you see may be out of date.");
  page.fail = Object.assign(new Error("Not for you."), { status: 403, code: "not_allowed" });
  await page.press("claim:q1");
  assert.deepEqual([page.said(), page.rechecked], ["Not for you.", 1]);
});

screen("it is asked every 15 seconds while somebody looks, and nothing is drawn anew without a change", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const page = await opened(browser(community, "a1", { hash: "#hauls/" + id }));
  const part = page.key("part:q1");
  await page.wait(14_999);
  assert.equal(page.calls.length, 1);
  await page.wait(1);
  assert.equal(page.calls.length, 2);
  assert.equal(page.key("part:q1"), part);
  document.hidden = true;
  await page.wait(60_000);
  assert.equal(page.calls.length, 2);
  community.claim("c3", id, "q1");
  document.hidden = false;
  await page.board.refresh();
  assert.match(page.$("haul-parts").textContent, /Claimed by Cy/, "at once when it is seen again");
  await page.wait();
  assert.equal(page.calls.length, 4);
});

screen("an older answer never replaces a newer one", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const page = await opened(browser(community, "a1", { hash: "#hauls/" + id }));
  // Asked before the change, answered after it.
  const old = page.hold();
  await page.wait();
  page.held = null;
  await page.press("claim:q1");
  await old();
  assert.match(page.$("haul-parts").textContent, /Claimed by you/);
  // An answer that is behind, whenever it was asked for.
  const { get } = community;
  const behind = { ...community.get("a1", id), version: 1, parts: community.get("a1", id).parts.map((part) => ({ ...part, holder: null, claim: null })) };
  community.get = () => behind;
  await page.wait();
  assert.match(page.$("haul-parts").textContent, /Claimed by you/);
  // The list that was read before the change doesn't undo it either.
  page.fail = new Error("Can't reach it.");
  await page.go("#hauls");
  await page.go("#hauls/" + id);
  page.fail = null;
  community.get = get;
  await page.wait();
  assert.match(page.$("haul-parts").textContent, /Claimed by you/);
});

screen("after a restore everything that was known is forgotten", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const page = await opened(browser(community));
  await page.go("#hauls/" + id);
  await page.press("claim:q1");
  await page.press("back:q1");
  const before = structuredClone(community.hauls.get(id));
  // The backup is from before the claim, so its versions are lower.
  Object.assign(community.hauls.get(id), { version: 1, parts: before.parts.map((part) => ({ ...part, holder: null, claim: null })) });
  page.epoch = "e2";
  await page.wait();
  assert.equal(page.questions(), 0);
  assert.match(page.said(), /nothing was done/);
  assert.ok(page.key("claim:q1"));
  const letGo = page.hold();
  page.go("#hauls");
  await settled();
  assert.equal(page.$("hauls-open").textContent, "Loading…", "the old list too");
  await letGo();
  assert.match(page.$("hauls-open").textContent, /2 parts: 2 free/);
});

/** A haul of Bo's with a part of Ada's that has two pickups, and one more part. Returns also what others do with it. */
async function flown(manage = false) {
  const community = haulServer();
  const { id } = community.post("b2", { key: String(++posts), title: "Metals", note: null, contract: null, parts: [
    { mine: false, pickups: [stop("north", "Copper", 60), stop("south", "Copper", 60)], deliveries: [stop("depot", "Copper", 120)] },
    { mine: false, pickups: [stop("west", "Quartz", 8)], deliveries: [stop("depot", "Quartz", 8)] },
  ] });
  const { claim } = community.claim("a1", id, "q1").parts[0];
  const other = community.claim("c3", id, "q2").parts[1].claim;
  const page = await opened(browser(community, "a1", { hash: "#hauls/" + id, manage }));
  /** Something that happens once, before the next request of this kind is answered. */
  const before = (method, work) => {
    page.meanwhile = (now) => {
      if (now !== method) return;
      page.meanwhile = null;
      work();
    };
  };
  return {
    community, id, page, before, claim,
    /** Which stops of Ada's part are done. */
    marks() {
      const [{ pickups, deliveries }] = community.get("a1", id).parts;
      return [...pickups, ...deliveries].map(({ done }) => done);
    },
    /** Ada's app, or Cy's, tells how far they are. */
    ada: (...done) => community.progress("a1", id, "q1", { claim, pickups: done.slice(0, 2), deliveries: done.slice(2) }),
    cy: (...done) => community.progress("c3", id, "q2", { claim: other, pickups: done.slice(0, 1), deliveries: done.slice(1) }),
    sent: () => page.changes().map(([method, , { version }]) => method + " " + version),
  };
}

screen("a stop that is marked here undoes nothing that was marked elsewhere", async () => {
  const { page, before, ada, marks, sent } = await flown();
  before("PUT", () => ada(true, false, false));
  await page.press("stop:q1:pickups:1");
  assert.deepEqual(marks(), [true, true, false]);
  assert.deepEqual(sent(), ["PUT 3", "PUT 4"]);
  assert.equal(page.said(), "Marked as picked up: South.");
  assert.equal(document.activeElement, page.key("at:q1:pickups:1"));
  // The same the other way around.
  before("PUT", () => ada(true, true, true));
  await page.press("stop:q1:pickups:0");
  assert.deepEqual(marks(), [false, true, true]);
});

screen("a stop that was marked elsewhere already is marked, and nothing more is sent", async () => {
  const { page, before, ada, marks, sent } = await flown();
  before("PUT", () => ada(true, true, false));
  await page.press("stop:q1:pickups:1");
  assert.deepEqual([marks(), sent()], [[true, true, false], ["PUT 3"]]);
  assert.equal(page.said(), "Marked as picked up: South.");
});

screen("a stop that has become the last one asks before it closes the haul", async () => {
  const { community, id, page, before, ada, cy, marks, sent } = await flown();
  ada(true, true, false);
  await page.wait();
  before("PUT", () => cy(true, true));
  await page.press("stop:q1:deliveries:0");
  assert.deepEqual([marks(), sent().length, community.get("a1", id).closed_at], [[true, true, false], 1, null]);
  assert.match(page.$("haul-question").textContent, /last open stop/);
  assert.equal(document.activeElement, page.key("no:stop:q1:deliveries:0"));
  await page.press("yes0:stop:q1:deliveries:0");
  assert.equal(community.get("a1", id).outcome, "delivered");
});

screen("the last stop isn't marked, nor asked about, once the player looks at something else", async () => {
  const { community, id, page, before, ada, cy } = await flown();
  ada(true, true, false);
  await page.wait();
  before("PUT", () => cy(true, true));
  const letGo = page.hold();
  await page.press("stop:q1:deliveries:0");
  page.held = null;
  await page.go("#hauls");
  await letGo();
  assert.equal(page.said(), "Metals: This is the last open stop by now. Marking it closes the haul, so nothing was done yet.");
  assert.deepEqual([page.questions(), community.get("a1", id).closed_at], [0, null]);
  await page.go("#hauls/" + id);
  assert.equal(page.questions(), 0);
});

screen("closing with the last stop is given up if it isn't the last one any more", async () => {
  for (const undo of ["cy", "ada"]) {
    const { community, id, page, before, ada, cy, marks, sent } = await flown();
    cy(true, true);
    ada(true, true, false);
    await page.wait();
    await page.press("stop:q1:deliveries:0");
    before("PUT", () => undo === "cy" ? cy(true, false) : ada(false, true, false));
    await page.press("yes0:stop:q1:deliveries:0");
    assert.equal(page.said(), "Something changed meanwhile, so nothing was done.", undo);
    assert.deepEqual([marks()[2], sent().length, page.questions(), community.get("a1", id).closed_at], [false, 1, 0, null]);
    assert.match(page.$("haul-parts").textContent, undo === "cy" ? /Cy is on the way/ : /Claimed by you/, "as it is now");
  }
});

screen("a part is given back although the haul changed, but only by the claim that was looked at", async () => {
  const first = await flown();
  await first.page.press("back:q1");
  first.before("DELETE", () => first.ada(true, false, false));
  await first.page.press("yes0:back:q1");
  assert.deepEqual([first.page.said(), first.community.get("a1", first.id).parts[0].holder], ["You gave back part 1.", null]);
  assert.deepEqual(first.sent(), ["DELETE 3", "DELETE 4"]);

  // Another tab gave it back and claimed it again, right after the haul had changed.
  for (const change of ["back", "mark"]) {
    const { community, id, page, before, cy, sent } = await flown();
    const again = () => {
      community.free("a1", id, "q1");
      community.claim("a1", id, "q1");
    };
    if (change === "back") await page.press("back:q1");
    before(change === "back" ? "DELETE" : "PUT", () => {
      cy(true, false);
      before("GET", again);
    });
    await page.press(change === "back" ? "yes0:back:q1" : "stop:q1:pickups:0");
    assert.equal(page.said(), "Something changed meanwhile, so nothing was done.", change);
    assert.deepEqual([community.get("a1", id).parts[0].holder.id, sent().length], ["a1", 1]);
  }
});

screen("freeing a part takes it only from the member that the question named", async () => {
  const kept = await flown(true);
  await kept.page.press("free:q2");
  kept.before("DELETE", () => kept.cy(true, false));
  await kept.page.press("yes0:free:q2");
  assert.deepEqual([kept.page.said(), kept.community.get("a1", kept.id).parts[1].holder], ["Part 2 is free again.", null]);
  assert.deepEqual(kept.sent(), ["DELETE 3", "DELETE 4"]);

  const { community, id, page, before, sent } = await flown(true);
  await page.press("free:q2");
  before("DELETE", () => {
    community.free("c3", id, "q2");
    community.claim("b2", id, "q2");
  });
  await page.press("yes0:free:q2");
  assert.equal(page.said(), "Something changed meanwhile, so nothing was done.");
  assert.deepEqual([community.get("a1", id).parts[1].holder.id, sent().length], ["b2", 1]);
  assert.match(page.$("haul-parts").textContent, /Claimed by Bo/);

  // Given back while the page looks again: that is what was wanted.
  await page.press("free:q2");
  before("DELETE", () => {
    community.free("a1", id, "q1");
    before("GET", () => community.free("b2", id, "q2"));
  });
  await page.press("yes0:free:q2");
  assert.deepEqual([page.said(), sent().length], ["Part 2 is free again.", 2]);
});

screen("a haul that never stands still is left alone after three tries", async () => {
  const { page, cy, marks, sent } = await flown();
  let loaded = false;
  page.meanwhile = (method) => { if (method === "PUT") cy(loaded = !loaded, false); };
  await page.press("stop:q1:pickups:0");
  assert.deepEqual([sent(), marks()], [["PUT 3", "PUT 4", "PUT 5"], [false, false, false]]);
  assert.equal(page.said(), "Others are changing this haul right now, so nothing was done. Try again in a moment.");
  page.meanwhile = null;
  await page.press("stop:q1:pickups:0");
  assert.deepEqual(marks(), [true, false, false]);
});

screen("a question is closed when a new rank takes its answer away", async () => {
  for (const [key, yes] of [["free:q2", "yes0:free:q2"], ["close", "yes1:close"]]) {
    const { page } = await flown(true);
    await page.press(key);
    assert.ok(page.key(yes));
    page.manage = false;
    page.render();
    assert.deepEqual([page.questions(), page.key(yes), page.key(key)], [0, null, null], key);
    assert.match(page.said(), /nothing was done/);
    assert.equal(page.changes().length, 0);
  }
});

screen("one change at a time, whatever is pressed", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const page = await opened(browser(community, "a1", { hash: "#hauls/" + id }));
  const letGo = page.hold();
  await page.press("claim:q1");
  await page.press("claim:q1");
  await page.press("claim:q2");
  assert.equal(page.changes().length, 1);
  assert.equal(page.root.getAttribute("aria-busy"), "true");
  page.held = Object.assign([], { push: (resolve) => resolve() });
  await letGo();
  assert.equal(page.root.getAttribute("aria-busy"), null);
  // The second click of a double-click is on another button already.
  page.key("back:q1").dispatchEvent(Object.assign(new Event("click"), { detail: 2 }));
  assert.equal(page.questions(), 0);
  for (const [repeat, stopped] of [[false, false], [true, true]]) {
    const event = Object.assign(new Event("keydown", { cancelable: true }), { key: "Enter", repeat });
    page.root.dispatchEvent(event);
    assert.equal(event.defaultPrevented, stopped);
  }
});

screen("an answer finds the player where they are by then", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const page = await opened(browser(community));
  await page.go("#hauls/" + id);
  const letGo = page.hold();
  await page.press("claim:q1");
  page.held = null;
  await page.go("#hauls");
  const place = document.activeElement;
  await letGo();
  assert.equal(page.said(), "Metals: You claimed part 1. You can add it to your plan in the app: Community, Hauls, this haul, Add to plan.");
  assert.equal(page.$("haul").hidden, true);
  assert.equal(document.activeElement.dataset.key, place.dataset.key, "the keyboard stays");
  assert.match(page.$("hauls-yours").textContent, /You fly 1 part/);
});

screen("an answer for somebody who is signed out, or somebody else by now, does nothing", async () => {
  const community = haulServer();
  const { id } = post(community, "b2", { title: "For Ada" });
  for (const next of [null, { id: "c3", name: "Cy" }]) {
    for (const change of [true, false]) {
      const page = await opened(browser(community, "a1", { hash: "#hauls/" + id }));
      const letGo = page.hold();
      if (change) await page.press("claim:q1");
      else await page.wait();
      page.held = null;
      const { calls } = page;
      if (next) page.fail = new Error("Can't reach it.");
      page.account = next;
      page.render();
      await settled();
      const { length } = calls;
      const text = page.root.textContent;
      assert.doesNotMatch(text, /Ada|60 SCU/);
      await letGo();
      assert.deepEqual([page.root.textContent, calls.length, page.root.hidden], [text, length, !next]);
      if (!next) assert.deepEqual([page.$("haul-parts").textContent, page.said()], ["", ""]);
      if (change) community.free("a1", id, "q1");
    }
  }
});

screen("an answer for whoever was signed in before isn't remembered, and nothing follows from it", async () => {
  const { community, id, page, before, cy } = await flown();
  before("PUT", () => cy(true, false));
  for (const change of ["stop:q1:pickups:0", "back:q1"]) {
    page.me = "a1";
    page.account = { id: "a1", name: "Ada" };
    await page.go("#hauls/" + id);
    if (change.startsWith("back")) await page.press(change);
    const letGo = page.hold();
    await page.press(change.startsWith("back") ? "yes0:" + change : change);
    page.held = null;
    page.me = "c3";
    page.account = { id: "c3", name: "Cy" };
    await page.go("#hauls");
    const { length } = page.calls;
    await letGo();
    assert.equal(page.calls.length, length, "neither another try nor a look at it");
    page.fail = new Error("Can't reach it.");
    await page.go("#hauls/" + id);
    assert.equal(page.$("haul-parts").textContent, "This couldn't be loaded.", change);
    page.fail = null;
  }
  assert.equal(community.get("a1", id).parts[0].holder, null);
});

screen("a part that another account of this browser got isn't shown as the player's own", async () => {
  const community = haulServer();
  const { id } = post(community, "b2");
  const page = await opened(browser(community, "a1", { hash: "#hauls/" + id }));
  page.me = "c3"; // The cookie is another one, and the page doesn't know yet.
  await page.press("claim:q1");
  assert.match(page.said(), /^This part isn't yours\./);
  assert.equal(page.rechecked, 1);
  assert.equal(page.key("back:q1"), null);
});

screen("what others write is only ever text", async () => {
  const community = haulServer();
  const evil = '<img src=x onerror="alert(1)">';
  community.names.b2 = evil;
  const { id } = community.post("b2", {
    key: "evil", title: evil, note: evil, contract: null,
    parts: [{ mine: true, pickups: [], deliveries: [{ place: { id: "elsewhere", name: evil }, cargo: [{ commodity: evil, amount: 5 }], boxes: [], done: false }] }],
  });
  const page = await opened(browser(community, "a1", { manage: true }));
  const isText = (least) => {
    assert.ok(page.root.textContent.split(evil).length - 1 >= least);
    for (const node of page.root.all()) {
      assert.notEqual(node.tagName, "img");
      assert.doesNotMatch([...node.attributes.values(), node.href, node.id, node.className, ...Object.values(node.dataset)].join(" "), /onerror/);
    }
  };
  isText(3);
  await page.go("#hauls/" + id);
  isText(6);
  await page.press("free:q1");
  isText(7);
});

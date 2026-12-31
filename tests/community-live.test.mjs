import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test, { mock } from "node:test";
import { element, pageWith } from "./small-dom.mjs";

const read = (file) => readFileSync(new URL("../web/" + file, import.meta.url), "utf8");
const source = read("community-live.js");
const { pollDelay, withOnline, countOnline, badgeText, onlineRows, newHauls, partyNews, statusText, shareText, squadGroups, membersOnMap, createCommunityLive } = await import("data:text/javascript," + encodeURIComponent(source));

const news = (online, extra) => ({ connected: true, online, visible: true, party: null, ...extra });
const accounts = [
  { id: "a1", name: "Mira", role: "owner", rank: null },
  { id: "a2", name: "Bo", role: "member", rank: { id: "officer", name: "Officer" } },
  { id: "a3", name: "Ada", role: "member" },
];
const party = (ids, extra) => ({ code: "7KQ2MX", leader: ids[0], members: ids.map((id) => ({ id, name: { a1: "Mira", a2: "Bo", a3: "Ada" }[id], online: true })), ...extra });

test("the section comes first, and only where the community has it", () => {
  const sections = ["account", "members"];
  assert.deepEqual(withOnline(sections, news([])), ["online", "account", "members"]);
  assert.deepEqual(withOnline(sections, null), sections);
  assert.deepEqual(withOnline([], news(["a1"])), [], "signed out, or the community can't be used");
  for (const share of [{ on: true }, { on: false, lingering: true }]) {
    assert.deepEqual(withOnline([], news([], { share })), ["online", "account"], "sharing can be switched off without the server");
  }
});

test("news is asked for often while the window is open, and not at all while nobody sees the page", () => {
  assert.equal(pollDelay({ hidden: false, open: true }), 1000);
  assert.equal(pollDelay({ hidden: false, open: false }), 10_000);
  assert.equal(pollDelay({ hidden: true, open: true }), null);
  assert.equal(pollDelay({ hidden: false, open: false, party: true }), 3000, "the map shows where they are");
  assert.equal(pollDelay({ hidden: true, open: false, party: true }), null);
});

test("who is online is counted in words, and briefly beside the button", () => {
  assert.equal(countOnline(1), "1 member online");
  assert.equal(countOnline(3), "3 members online");
  assert.deepEqual([badgeText(7), badgeText(99), badgeText(100)], ["7", "99", "99+"]);
});

test("the player is listed first, then the others by name with their rank", () => {
  const rows = onlineRows(news(["a1", "a2", "a3"]), accounts, "a2");
  assert.deepEqual(rows.map(({ name, summary }) => [name, summary]), [["Bo", "You · Officer"], ["Ada", "Member"], ["Mira", "Owner"]]);
});

test("a player who appears offline is told so", () => {
  const rows = onlineRows(news(["a1", "a2"], { visible: false }), accounts, "a2");
  assert.deepEqual(rows.map(({ summary }) => summary), ["You · Officer · appearing offline", "Owner"]);
});

test("somebody not yet read has the party's name for them, or none and the last place", () => {
  const rows = onlineRows(news(["a0", "a2", "a3"], { party: party(["a2"]) }), [accounts[2]], "a3");
  assert.deepEqual(rows.map(({ id, name }) => [id, name]), [["a3", "Ada"], ["a2", "Bo"], ["a0", null]]);
});

test("what others change about the party is said once", () => {
  const before = party(["a1", "a2"]);
  assert.equal(partyNews(before, before, "a1"), "");
  assert.equal(partyNews(before, party(["a1", "a2", "a3"]), "a1"), "Ada joined the party.");
  assert.equal(partyNews(before, party(["a2"], { code: "NEWONE" }), "a2"), "Mira is no longer in the party. You lead the party now. The party has a new code.");
  assert.equal(partyNews(before, party(["a1", "a2"], { leader: "a2" }), "a1"), "Bo leads the party now.");
  assert.equal(partyNews(before, null, "a2"), "You are no longer in the party.");
  assert.equal(partyNews(null, before, "a2"), "", "one's own doing");
});

test("members who come and go online aren't announced each time", () => {
  const before = party(["a1", "a2"]);
  const after = structuredClone(before);
  after.members[1].online = false;
  assert.equal(partyNews(before, after, "a1"), "");
});

const inSquads = (squads, places = {}) => {
  const all = party(["a1", "a2", "a3"], { squads });
  for (const member of all.members) member.squad = places[member.id] ?? null;
  return all;
};
const alpha = { id: "s1", name: "Alpha", lead: "a2" };
const bravo = { id: "s2", name: "Bravo", lead: null };

test("what others change about the squads is said once", () => {
  const before = inSquads([alpha], { a2: "s1", a3: "s1" });
  assert.equal(partyNews(before, before, "a3"), "");
  assert.equal(partyNews(before, inSquads([alpha, bravo], { a2: "s1", a3: "s2" }), "a3"), "There is a new squad, Bravo. You are in the squad Bravo now.");
  assert.equal(partyNews(before, inSquads([{ ...alpha, name: "First" }], { a2: "s1", a3: "s1" }), "a3"), "The squad Alpha is called First now.");
  assert.equal(partyNews(before, inSquads([]), "a3"), "The squad Alpha is gone. You are in no squad now.");
  assert.equal(partyNews(before, inSquads([{ ...alpha, lead: "a3" }], { a2: "s1", a3: "s1" }), "a3"), "You lead Alpha now.");
  assert.equal(partyNews(before, inSquads([{ ...alpha, lead: null }], { a2: "s1", a3: "s1" }), "a2"), "You don't lead Alpha any more.");
  assert.equal(partyNews(before, inSquads([alpha], { a2: "s1" }), "a1"), "", "where others are is shown, but not said");
});

const locate = (names) => names.at(-1) === "Teasa Spaceport" ? { id: "lorville", name: "Lorville" } : null;
const flying = (name, place, className = "XX_Mule") => ({ ship: { name, class: className }, place });

test("a ship and a place are said in words", () => {
  assert.equal(statusText(flying("Mule", ["Stanton", "Teasa Spaceport"]), locate), "Mule, at Lorville", "as the map calls it");
  assert.equal(statusText(flying("Mule", ["Stanton", "Far Out"]), locate), "Mule, at Far Out");
  assert.equal(statusText(flying("Mule", ["Stanton"]), locate), "Mule, in Stanton");
  assert.equal(statusText({ ship: null, place: ["Stanton", "Far Out"] }, locate), "At Far Out");
  assert.equal(statusText(flying("Mule", []), locate), "Mule");
  assert.equal(statusText(flying("", ["Stanton"]), locate), "XX Mule, in Stanton");
  assert.equal(statusText({ ship: null, place: [] }, locate), "");
  assert.equal(statusText(null, locate), "");
});

test("the player always reads what the party sees", () => {
  const own = flying("Mule", ["Stanton"]);
  const text = (on, state, seen, connected = true) => shareText({ on, state }, seen, connected, locate);
  assert.equal(text(false, "off", null), "Your party doesn't see your ship or location.");
  assert.equal(text(false, "off", own), "Off on this computer, but your party still sees: Mule, in Stanton.");
  assert.match(text(true, "no_party", null), /^You're not in a party, so nobody sees them/);
  assert.match(text(true, "no_game", null), /^Connect the game to share/);
  assert.match(text(true, "no_game", own), /Your party still sees: Mule, in Stanton\.$/);
  assert.equal(text(true, "sharing", own), "Your party sees: Mule, in Stanton.");
  assert.match(text(true, "sharing", { ship: null, place: [] }), /your party sees neither/);
  assert.match(text(true, "trying", null), /doesn't see them yet/);
  assert.match(text(true, "sharing", null), /doesn't see them yet/, "accepted, but not shown after all");
  assert.match(text(true, "trying", own, false), /^There is no connection.* within 3 minutes/);
  assert.match(text(true, "unsupported", null), /server doesn't have this yet/);
  // It is off, but the server may not know that, or it is another computer that shares.
  const off = (more, seen, connected = true) => shareText({ on: false, state: "off", ...more }, seen, connected, locate);
  assert.match(off({ lingering: true }, own, false), /may still see your ship and location for up to 3 more minutes\.$/);
  assert.equal(off({}, null, false), "This computer doesn't share your ship or location.", "nobody knows what the party sees");
  assert.match(off({ elsewhere: true }, own), /another sign-in of yours.* Your party sees: Mule, in Stanton\.$/);
  assert.match(shareText({ on: true, state: "no_game", elsewhere: true }, own, true, locate), /another sign-in of yours/);
});

test("members are listed by squad, and those without one last", () => {
  const names = (all) => squadGroups(all).map(({ squad, members }) => [squad?.name ?? null, members.map(({ name }) => name)]);
  assert.deepEqual(names(inSquads([alpha, bravo], { a2: "s1", a3: "gone" })), [["Alpha", ["Bo"]], ["Bravo", []], [null, ["Mira", "Ada"]]]);
  assert.deepEqual(names(inSquads([alpha], { a1: "s1", a2: "s1", a3: "s1" })), [["Alpha", ["Mira", "Bo", "Ada"]]]);
  assert.deepEqual(names(party(["a1", "a2"])), [[null, ["Mira", "Bo"]]]);
});

test("the map gets the others whose place it knows", () => {
  const all = party(["a1", "a2", "a3"]);
  const place = ["Stanton", "Teasa Spaceport"];
  all.members[0].status = flying("Mule", place);
  all.members[1].status = { ship: null, place };
  all.members[2].status = flying("Mule", ["Stanton", "Far Out"]);
  assert.deepEqual(membersOnMap(all, "a1", locate), [{ name: "Bo", location: "lorville" }]);
  assert.deepEqual(membersOnMap(null, "a1", locate), []);
});

test("the leader's actions on others ask first, and nothing is read as markup", () => {
  for (const words of [/Make " \+ member\.name \+ " the leader\? /, /Remove " \+ member\.name \+ " from the party\? /]) assert.match(source, words);
  assert.doesNotMatch(source, /innerHTML|outerHTML|insertAdjacentHTML|document\.write/);
});

test("the page says that others see who is online, and has the section first", () => {
  const page = read("index.html").replaceAll(/<span data-when-shared hidden>.*?<\/span>/g, "");
  assert.match(page, /other members see when this app is running, unless you choose to appear offline/);
  assert.ok(page.indexOf('data-section="online"') < page.indexOf('data-section="account"'));
  assert.match(page, /id="community-live" class="community-block" hidden>/);
  assert.match(page, /nothing from the game unless you post or claim a haul, or send a problem report/);
  assert.doesNotMatch(page.match(/id="community-sign-in"[\s\S]*?<\/div>\s*<div/)[0], /location/, "nobody can share theirs for now");
  assert.match(page, /id="community-share" class="community-block" hidden>/);
  assert.doesNotMatch(page.match(/<input[^>]*id="community-share-on"[^>]*>/)[0], /checked/);
});

const turnAround = () => new Promise((done) => setImmediate(done));

/** The section as the page has it, with an app that answers when the test wants. */
function running(first, { locate = () => null } = {}) {
  const root = pageWith("community-live");
  const opener = element("button");
  opener.append(Object.assign(element("span"), { className: "badge" }));
  const asked = [];
  const page = {
    root, asked, now: first, titles: {}, opened: [], heard: 0, looks: 0, said: [], places: [], look() {},
    $: (id) => root.querySelector("#" + id),
    /** What is on its way, apart from the page's own checks. */
    waiting: () => asked.filter(({ settled }) => !settled),
    async choose(id, checked) {
      page.$(id).checked = checked;
      page.$(id).dispatchEvent(new Event("change"));
      await turnAround();
    },
    async click(key) {
      root.querySelector('[data-key="' + key + '"]').click();
      await turnAround();
    },
    async see(next) {
      page.now = next;
      document.dispatchEvent(new Event("visibilitychange"));
      await turnAround();
    },
  };
  const call = (path, method = "GET", body) => {
    if (path === "/live") return Promise.resolve(structuredClone(page.now));
    if (path === "/accounts") return Promise.resolve({ accounts });
    const { promise, resolve, reject } = Promise.withResolvers();
    const request = { path, method, body, settled: false };
    const settle = (how) => async (...value) => {
      request.settled = true;
      how(...value);
      await turnAround();
    };
    asked.push(Object.assign(request, { answer: settle(resolve), fail: settle((text, code) => reject(Object.assign(new Error(text), { code }))) }));
    return promise;
  };
  page.live = createCommunityLive({
    root, opener, call, changed() {}, settled() {}, locate, showPlace() {}, onMap: (members) => page.places = members, connectGame() {},
    haulTitle: (id) => page.titles[id] ?? null, openHaul: (id) => page.opened.push(id), heard: () => page.heard++,
    async lookForHauls() {
      page.looks++;
      page.look();
    },
    announce: ({ text, holds, work, label }) => holds() && page.said.push({ text, work, label }),
  });
  page.live.show({ account: accounts[0], identity: "example a1", open: true, shown: true });
  return page;
}

const inParty = (share, extra) => news(["a1", "a2"], { me: "a1", party: inSquads([alpha, bravo], { a2: "s1" }), share: { on: false, state: "off", lingering: false, elsewhere: false, ...share }, ...extra });
/** Pages go on checking, which would keep the tests from ending. */
const ended = (context) => context.after(() => { document.hidden = true; document.dispatchEvent(new Event("visibilitychange")); });

for (const [id, path, before, sent, after] of [
  ["community-share-on", "/live/share", inParty({ on: true, state: "sharing" }), { on: false }, inParty()],
  ["community-appear-offline", "/live/visible", inParty({}, { visible: true }), { visible: false }, inParty({}, { visible: false })],
]) {
  const off = id === "community-share-on"; // Which position is the private one.
  const isPrivate = (page) => page.$(id).checked === !off;

  test("the private choice is sent at once and stands, whatever else is going on: " + id, async (context) => {
    ended(context);
    const page = running(before);
    await turnAround();
    await page.click("move:a2");
    await page.click("to:s2:a2");
    assert.equal(page.waiting().length, 1, "a slow action");
    await page.choose(id, !off);
    const [slow, request] = page.waiting();
    assert.deepEqual([request?.path, request?.body], [path, sent]);
    page.now = after;
    await request.answer(after);
    assert.ok(isPrivate(page));
    // Its answer is from before the choice.
    await slow.answer(before);
    assert.ok(isPrivate(page), "not undone");
    await page.see(after);
    assert.ok(isPrivate(page));
  });

  test("the last position the player chose is the one that stays: " + id, async (context) => {
    ended(context);
    const page = running(after);
    await turnAround();
    await page.choose(id, off);
    await page.choose(id, !off);
    assert.deepEqual(page.waiting().map(({ body }) => Object.values(body)[0]), Object.values(sent)[0] === false && [true, false], "not after the other");
    const [open, close] = page.waiting();
    await close.answer(after);
    await open.answer(before);
    // Nobody knows which of them got there last.
    const [again] = page.waiting();
    assert.deepEqual(again?.body, sent);
    await page.see(before);
    assert.ok(isPrivate(page), "an answer from before");
    page.now = after;
    await again.answer(after);
    assert.ok(isPrivate(page));
    assert.equal(page.waiting().length, 0);

    // The other way round there is no hurry, so nothing crosses.
    await page.choose(id, off);
    await page.waiting()[0].answer(before);
    await page.choose(id, !off);
    await page.choose(id, off);
    assert.equal(page.waiting().length, 1);
    await page.waiting()[0].answer(after);
    assert.deepEqual(Object.values(page.waiting()[0].body), [true]);
  });
}

test("a switch that couldn't be moved goes back, but off stays off", async (context) => {
  ended(context);
  const page = running(inParty());
  await turnAround();
  await page.choose("community-share-on", true);
  await page.waiting()[0].fail("Could not save the setting.");
  assert.equal(page.$("community-share-on").checked, false);
  assert.equal(page.$("community-live-status").textContent, "Could not save the setting.");

  await page.see(inParty({ on: true, state: "sharing" }));
  await page.choose("community-share-on", false);
  page.now = inParty({ lingering: true }, { connected: false });
  await page.waiting()[0].fail("It may be seen for longer.");
  assert.equal(page.$("community-share-on").checked, false);
  assert.match(page.$("community-share-state").textContent, /up to 3 more minutes/);
  assert.equal(page.$("community-live-status").textContent, "It may be seen for longer.");
  await page.see(inParty());
  assert.equal(page.$("community-live-status").textContent, "Your party doesn't see your ship or location.", "it isn't so any more");
});

test("whoever has sharing on always finds the switch", async (context) => {
  ended(context);
  const page = running(inParty());
  const shows = async (next) => {
    await page.see(next);
    return page.$("community-share-on").getClientRects().length > 0;
  };
  const alone = { party: null };
  const older = { party: party(["a1", "a2"]) };
  const nothing = { party: null, connected: false, visible: null, online: [] };
  for (const extra of [alone, older, nothing, { ...alone, connected: false }]) {
    assert.equal(await shows(inParty({ on: true }, extra)), true);
    assert.equal(await shows(inParty({ on: false }, extra)), false, "as in earlier versions");
  }
  assert.equal(await shows(inParty({ lingering: true }, nothing)), true);
  page.live.show({ account: null, identity: null, open: true, shown: true });
  assert.equal(await shows(inParty({ on: true }, nothing)), true, "before the window knows who is signed in");
  assert.equal(page.$("community-appear-offline").getClientRects().length, 0, "not known");
  assert.equal(page.$("community-party-none").hidden, true, "no party without a connection");
});

test("while sharing is switched off for everybody, one sentence says so and nothing can be pressed for it", async (context) => {
  ended(context);
  const place = { ship: null, place: ["Stanton", "Teasa Spaceport"] };
  const page = running(news(["a1"], { me: "a1", share: { on: false, state: "paused" } }), { locate: () => ({ id: "lorville", name: "Lorville" }) });
  const visible = (id) => page.$(id).getClientRects().length > 0;
  await turnAround();
  assert.equal(visible("community-share"), false, "it only matters in a party");

  const paused = inParty({ state: "paused" });
  for (const member of paused.party.members) member.status = place;
  await page.see(paused);
  assert.equal(page.$("community-share-state").textContent, "Sharing your ship and location is switched off for now, until RSI confirms that players may share game telemetry with each other.");
  assert.equal(visible("community-share-state"), true);
  for (const id of ["community-share-on", "community-share-connect", "community-share-note"]) assert.equal(visible(id), false, id);
  // Somebody else's older app may still tell.
  assert.deepEqual(page.places, []);
  assert.equal(page.root.querySelector('[data-status="a2"]').textContent, "");
  assert.equal(page.root.querySelector('[data-key="map:a2"]'), null);

  await page.click("move:a2");
  const [request] = page.waiting();
  assert.equal(request, undefined);
  page.root.querySelectorAll("button").find((node) => node.dataset.key === "to:s2:a2").click();
  await turnAround();
  await page.waiting()[0].answer(structuredClone(paused));
  await page.see({ ...paused, party: null }); // From before the answer, which counts for a moment.
  assert.deepEqual(page.places, [], "nor in the answer to what the player did");
  assert.equal(page.root.querySelector('[data-status="a2"]').textContent, "");

  await page.see({ ...paused, share: { on: false, state: "off" } });
  assert.equal(visible("community-share-on"), true, "it can come back");
  assert.equal(visible("community-share-note"), true);
  assert.deepEqual(page.places.map(({ name }) => name), ["Bo", "Ada"]);
  assert.notEqual(page.root.querySelector('[data-key="map:a2"]'), null);
});

test("the keyboard keeps its place in an open question when the list changes", async (context) => {
  ended(context);
  const page = running(inParty());
  await turnAround();
  await page.click("move:a2");
  assert.equal(document.activeElement.dataset.key, "no:move:a2");
  const next = inParty();
  next.party.members[2].online = false;
  await page.see(next);
  assert.equal(document.activeElement.dataset.key, "no:move:a2");
  // Unless what it was on is gone.
  next.party = inSquads([alpha, bravo]);
  next.party.members.splice(1, 1);
  await page.see(next);
  assert.equal(document.activeElement.id, "community-party-title");
});

test("the box for a member is named after them, and says what its buttons do", async (context) => {
  ended(context);
  const page = running(inParty());
  await turnAround();
  await page.click("move:a2");
  const box = page.root.querySelector(".community-confirm");
  assert.deepEqual([box.getAttribute("aria-label"), box.firstChild.textContent], ["Bo", "Bo"]);
  const names = [...box.all()].filter(({ tagName }) => tagName === "button").map((button) => button.getAttribute("aria-label") ?? button.textContent);
  assert.deepEqual(names, ["Move Bo to the squad Bravo", "Take Bo out of the squad", "Don't have Bo lead Alpha any more", "Make Bo the leader", "Remove Bo from the party", "Cancel"]);
  assert.match(box.textContent, /^BoMove to squadBravo/);
});

const OFF = { on: false, state: "off", lingering: false, elsewhere: false };

test("the party says which hauls it is for, with a way to each", async (context) => {
  ended(context);
  const page = running(news(["a1", "a2"], { me: "a1", share: OFF, party: party(["a1", "a2"], { hauls: ["h1", "h2"] }), haul_parties: [] }));
  page.titles.h1 = "<b>Quartz</b>";
  await turnAround();
  const box = page.$("community-party-hauls");
  assert.equal(box.textContent, "This party is for<b>Quartz</b>a haul");
  assert.equal([...box.all()].some(({ tagName }) => tagName === "b"), false, "only text");
  page.root.querySelector('[data-key="haul:h2"]').focus();
  // The name comes with the news of hauls.
  page.titles.h2 = "Copper";
  await page.see(page.now);
  assert.match(box.textContent, /Copper$/);
  assert.equal(document.activeElement.dataset.key, "haul:h2");
  await page.click("haul:h2");
  assert.deepEqual(page.opened, ["h2"]);
  for (const hauls of [[], undefined]) {
    await page.see(news(["a1", "a2"], { me: "a1", share: OFF, party: party(["a1", "a2"], { hauls }) }));
    assert.equal(box.hidden, true);
  }
});

test("the party for a haul is started once, and its answer is the news", async (context) => {
  ended(context);
  const page = running(news(["a1"], { me: "a1", share: OFF, haul_parties: [] }));
  await turnAround();
  const going = page.live.forHaul("h1", "start");
  await assert.rejects(page.live.forHaul("h1", "start"), /just being changed/);
  const [request, ...more] = page.waiting();
  assert.deepEqual([request.path, request.method, request.body, more], ["/hauls/h1/party", "POST", { expect: "start" }, []]);
  const before = page.live.mark();
  assert.equal(page.live.knows(before), false);
  const heard = page.heard;
  page.now = news(["a1"], { me: "a1", share: { on: true, state: "sharing" }, party: party(["a1"], { hauls: ["h1"], squads: [] }), haul_parties: [{ haul: "h1", members: 1 }] });
  await request.answer(page.now);
  const { party: now, me, more: also } = await going;
  assert.deepEqual([now.hauls, me, also], [["h1"], "a1", " Its members see your ship and location while you play."]);
  assert.equal(page.live.knows(before), false, "it was asked for before that");
  await page.live.look();
  assert.equal(page.live.knows(before), true);
  assert.deepEqual(page.live.news().party.hauls, ["h1"]);
  assert.ok(page.heard > heard, "the haul's own section is told");
  const failing = page.live.forHaul("h2", "join");
  const refused = assert.rejects(failing, { message: "This haul's party has just changed.", code: "party_changed" });
  await page.waiting()[0].fail("This haul's party has just changed.", "party_changed");
  await refused;
  assert.equal(page.$("community-live-status").textContent, "", "it is said where it was asked");
  const third = page.live.forHaul("h2", "join");
  await page.waiting()[0].answer(page.now);
  await third;
});

test("a party that becomes the one for a haul is news to its members, but not to whoever leads or joins it", () => {
  const with_ = (hauls, more) => party(["a1", "a2"], { leader: "a1", hauls, ...more });
  assert.deepEqual(newHauls(with_(["h1"]), with_(["h1", "h2"]), "a2"), ["h2"]);
  assert.deepEqual(newHauls(with_([]), with_(["h1"]), "a1"), [], "their own doing, on whichever device");
  assert.deepEqual(newHauls(null, with_(["h1"]), "a2"), [], "joined, or read for the first time");
  assert.deepEqual(newHauls(with_([], { code: "OTHERS", leader: "a3" }), with_(["h1"]), "a2"), [], "another party");
  assert.deepEqual(newHauls(with_([], { code: "OLDONE" }), with_(["h1"]), "a2"), ["h1"], "only the code is new");
  assert.deepEqual(newHauls(with_(undefined), with_(["h1"]), "a2"), [], "the server has only just learned of it");
});

test("members are told once that their party is for a haul, wherever they are", async (context) => {
  ended(context);
  const flying = (hauls, more) => news(["a1", "a2"], { me: "a1", share: OFF, party: party(["a2", "a1"], { leader: "a2", hauls }), haul_parties: [], ...more });
  const page = running(flying([]));
  const status = () => page.$("community-live-status").textContent;
  const go = (open, shown) => page.live.show({ account: open ? accounts[0] : null, identity: open ? "example a1" : null, open, shown });
  await turnAround();
  // It was only just posted, so the news of hauls doesn't have its name yet.
  page.look = () => { page.titles.h1 = "Quartz"; };
  await page.see(flying(["h1"]));
  assert.equal(status(), "The party is for Quartz now. Whoever has a part of it can join.");
  assert.equal(page.looks, 1);
  await page.see({ ...flying(["h1"]), connected: false });
  go(true, false);
  await page.see(flying(["h1"]));
  page.titles.h2 = "<b>Copper</b>";
  await page.see(flying(["h1", "h2"]));
  assert.deepEqual(page.said, [], "not behind the window");
  go(false, false);
  await turnAround();
  assert.deepEqual(page.said.map(({ text, label }) => [text, label]), [["The party is for <b>Copper</b> now. Whoever has a part of it can join.", "Show haul"]]);
  page.said[0].work();
  assert.deepEqual(page.opened, ["h2"]);
  await page.see(flying(["h1", "h2", "h3", "h4"]));
  assert.equal(page.said[1].text, "The party is for a haul and a haul now. Whoever has a part of them can join.");
  // Shown again, it was said already.
  go(true, true);
  await turnAround();
  assert.equal(status(), "");
  // One that is over by then isn't said.
  go(true, false);
  await page.see(flying(["h1", "h5"]));
  await page.see(flying(["h1"]));
  go(false, false);
  await turnAround();
  assert.equal(page.said.length, 2);
  go(true, false);
  await page.see(flying(["h1", "h2"]));
  go(true, true);
  assert.equal(status(), "The party is for <b>Copper</b> now. Whoever has a part of it can join.");
  go(false, false);
  await turnAround();
  assert.equal(page.said.length, 2);
});

test("news of a haul doesn't take away who joined at the same time", async (context) => {
  ended(context);
  const page = running(news(["a1"], { me: "a1", share: OFF, party: party(["a1"], { leader: "a2", hauls: [] }), haul_parties: [] }));
  await turnAround();
  page.titles.h1 = "Quartz";
  await page.see(news(["a1"], { me: "a1", share: OFF, party: party(["a1", "a3"], { leader: "a2", hauls: ["h1"] }), haul_parties: [] }));
  assert.equal(page.$("community-live-status").textContent, "Ada joined the party. The party is for Quartz now. Whoever has a part of it can join.");
});

test("a state from before the player joined a party changes nothing, for a moment", async (context) => {
  ended(context);
  mock.timers.enable({ apis: ["Date"], now: 1_000_000 });
  context.after(() => mock.timers.reset());
  const older = news(["a1", "a2"], { me: "a1", share: OFF, party: null, haul_parties: [{ haul: "h1", members: 1 }] });
  const joined = { ...older, party: party(["a2", "a1"], { leader: "a2", hauls: ["h1"] }) };
  const page = running(older);
  await turnAround();
  const status = () => page.$("community-live-status").textContent;
  const going = page.live.forHaul("h1", "join");
  await page.waiting()[0].answer(joined);
  await going;
  await page.see(older);
  assert.deepEqual([page.live.news().party?.hauls, status()], [["h1"], ""]);
  // The party as it was before it became the one for this haul is as old.
  await page.see({ ...joined, party: { ...joined.party, hauls: [] } });
  assert.deepEqual(page.live.news().party.hauls, ["h1"]);
  await page.see(joined);
  await page.see(older);
  assert.deepEqual([page.live.news().party, status()], [null, "You are no longer in the party."], "once the app knew of it, this is news");
  const again = page.live.forHaul("h1", "join");
  await page.waiting()[0].answer(joined);
  await again;
  mock.timers.tick(4000);
  await page.see(older);
  assert.equal(page.live.news().party, null, "and so it is after a while");
});

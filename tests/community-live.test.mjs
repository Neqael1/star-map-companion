import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const read = (file) => readFileSync(new URL("../web/" + file, import.meta.url), "utf8");
const source = read("community-live.js");
const { pollDelay, withOnline, countOnline, badgeText, onlineRows, partyNews, statusText, shareText, squadGroups, membersOnMap } = await import("data:text/javascript," + encodeURIComponent(source));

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
  assert.match(text(true, "trying", own, false), /^The connection was lost/);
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
  const page = read("index.html");
  assert.match(page, /other members see when this app is running, unless you choose to appear offline/);
  assert.ok(page.indexOf('data-section="online"') < page.indexOf('data-section="account"'));
  assert.match(page, /id="community-live" class="community-block" hidden>/);
  assert.match(page, /nothing from the game is sent unless you switch that on for a party/);
  assert.match(page, /id="community-share" class="community-block" hidden>/);
  assert.doesNotMatch(page.match(/<input[^>]*id="community-share-on"[^>]*>/)[0], /checked/);
});

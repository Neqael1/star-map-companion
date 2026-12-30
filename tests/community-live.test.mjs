import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const read = (file) => readFileSync(new URL("../web/" + file, import.meta.url), "utf8");
const source = read("community-live.js");
const { pollDelay, withOnline, countOnline, badgeText, onlineRows, partyNews } = await import("data:text/javascript," + encodeURIComponent(source));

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

test("the leader's actions on others ask first, and nothing is read as markup", () => {
  for (const words of [/Make " \+ member\.name \+ " the leader\? /, /Remove " \+ member\.name \+ " from the party\? /]) assert.match(source, words);
  assert.doesNotMatch(source, /innerHTML|outerHTML|insertAdjacentHTML|document\.write/);
});

test("the page says that others see who is online, and has the section first", () => {
  const page = read("index.html");
  assert.match(page, /other members see when this app is running, unless you choose to appear offline/);
  assert.ok(page.indexOf('data-section="online"') < page.indexOf('data-section="account"'));
  assert.match(page, /id="community-live" class="community-block" hidden>/);
});

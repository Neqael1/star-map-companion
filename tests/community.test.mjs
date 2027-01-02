import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const read = (file) => readFileSync(new URL("../web/" + file, import.meta.url), "utf8");
const panel = read("community-panel.js");
const live = read("community-live.js");
const hauls = read("community-hauls.js");
const source = read("community.js") + live + hauls + panel;
const { describe, hostOf, isSignInUrl, inviteSummary, memberSummary, removedSummary, rankSummary, permissionNames, movedOrder, logParts, logSentence, logDays, sectionsFor, may, PERMISSIONS } = await import("../web/community.js");

const server = { name: "Hauliers", host: "club.example.org" };
const account = { id: "a1", name: "Ada", role: "member" };
const status = (state, extra) => ({ state, server, account: null, message: null, needs_invite: false, session_only: false, ...extra });

test("with no server it asks for a link; with a remembered one only for the sign-in", () => {
  const off = describe(status("off", { server: null }));
  assert.deepEqual([off.intro, off.form, off.forget, off.poll], [true, "link", false, null]);
  const remembered = describe(status("signed_out"));
  assert.deepEqual([remembered.form, remembered.forget], ["remembered", true]);
  const failed = describe(status("signed_out", { message: "Sign-in was cancelled." }));
  assert.deepEqual([failed.message, failed.problem], ["Sign-in was cancelled.", true]);
});

test("waiting for the browser offers Cancel and checks about every 1.5 seconds", () => {
  const view = describe(status("signing_in"));
  assert.deepEqual([view.waiting, view.cancel, view.form, view.poll], [true, true, null, 1500]);
  assert.match(view.message, /club\.example\.org/);
});

test("a missing invite is asked for whatever the sign-in's state", () => {
  for (const state of ["signing_in", "signed_out"]) {
    const view = describe(status(state, { needs_invite: true }));
    assert.deepEqual([view.form, view.cancel, view.waiting], ["invite", true, false], state);
    assert.match(view.message, /invite/);
  }
});

test("signed in shows the account, and only an owner the invites and members", () => {
  const member = describe(status("signed_in", { account }));
  assert.deepEqual(member.account, { name: "Ada", server: "Hauliers (club.example.org)", role: "Member" });
  assert.deepEqual([member.signOut, member.signOutEverywhere, member.remove, member.owner, member.sessionNote], [true, true, true, false, false]);
  const owner = describe(status("signed_in", { account: { ...account, role: "owner" }, session_only: true }));
  assert.deepEqual([owner.owner, owner.account.role, owner.sessionNote], [true, "Owner", true]);
});

test("when the server can't be used the rest of the app is said to be fine", () => {
  for (const state of ["unreachable", "update_required", "server_outdated"]) {
    const view = describe(status(state, { account: { ...account, role: "owner" } }));
    assert.match(view.message, /The rest of the app works as usual\./, state);
    assert.deepEqual([view.problem, view.signOut, view.signOutEverywhere, view.remove, view.owner], [true, true, false, false, false], state);
    assert.equal(view.updates, state === "update_required");
    assert.equal(describe(status(state)).forget, true);
  }
  assert.match(describe(status("update_required")).message, /App updates/);
});

test("the server's host is read from an invite link or an address", () => {
  assert.equal(hostOf(" https://club.example.org/invite/ABCD2345EFGH "), "club.example.org");
  assert.equal(hostOf("club.example.org:8443"), "club.example.org:8443");
  assert.equal(hostOf("http://localhost:8080"), "localhost:8080");
  for (const text of ["", "club", "not an address", "javascript:alert(1)", "https://club.example.org@evil.test/"]) assert.equal(hostOf(text), null, text);
});

test("only a secure page, or one on this computer, is opened to sign in", () => {
  assert.equal(isSignInUrl("https://club.example.org/v1/sign-in?port=4173"), true);
  assert.equal(isSignInUrl("http://127.0.0.1:8080/v1/sign-in"), true);
  for (const url of ["http://club.example.org/v1/sign-in", "javascript:alert(1)", "data:text/html,x", undefined]) assert.equal(isSignInUrl(url), false, String(url));
});

test("invites and members are summed up in words", () => {
  assert.match(inviteSummary({ uses_left: 1, expires_at: 1e12 }), /^1 use left · expires /);
  assert.match(inviteSummary({ uses_left: 3, expires_at: 1e12 }), /^3 uses left/);
});

test("the day a member was last there doesn't read as if they weren't there now", () => {
  const today = Date.UTC(2026, 11, 28);
  const member = (last_seen_at) => memberSummary({ role: "owner", joined_at: 1e12, last_seen_at }, true, today + 5e6);
  // In every time zone the day that the server means.
  const day = new Date(2026, 11, 27).toLocaleDateString(undefined, { dateStyle: "medium" });
  assert.ok(member(today - 864e5).endsWith(" · last seen before today: " + day), member(today - 864e5));
  assert.match(member(today - 864e5), /^You · Owner · joined /);
  // Older servers name today, and every server does for whoever has just joined.
  assert.ok(member(today).endsWith(" · seen today"));
  const page = readFileSync(new URL("../web/index.html", import.meta.url), "utf8");
  assert.match(page, /id="community-appear-offline-note">[^<]* can still see on which day you were last there/);
});

test("a removed player is listed with the day, and the owner is told what letting them back takes", () => {
  assert.equal(removedSummary({ blocked_at: Date.UTC(2026, 11, 27) }), "Removed " + new Date(2026, 11, 27).toLocaleDateString(undefined, { dateStyle: "medium" }));
  assert.match(source, /can't rejoin with it unless you let them back in/);
  assert.match(source, /needs a new invite/);
  const page = readFileSync(new URL("../web/index.html", import.meta.url), "utf8");
  assert.match(page, /id="community-removed-section"[^>]* hidden>/);
  assert.ok(page.indexOf('id="community-members"') < page.indexOf('id="community-removed"'));
});

test("names from the server are never read as markup, and the token never reaches the page", () => {
  assert.doesNotMatch(source, /innerHTML|outerHTML|insertAdjacentHTML|document\.write/);
  assert.doesNotMatch(source, /token|localStorage|toast/i);
});

const ranked = (permissions, extra) => ({ ...account, rank: "Officer", permissions, ...extra });

test("the sections follow what the reader may do", () => {
  assert.deepEqual(sectionsFor(ranked([])), ["account", "members", "ranks"]);
  assert.deepEqual(sectionsFor(ranked(["invite"])), ["account", "members", "invites", "ranks"]);
  assert.deepEqual(sectionsFor(ranked(["view_log"])), ["account", "members", "ranks", "activity"]);
  assert.deepEqual(sectionsFor(ranked(["remove_members", "assign_ranks"])), ["account", "members", "ranks"]);
  const all = ["account", "members", "invites", "ranks", "activity"];
  assert.deepEqual(sectionsFor(ranked([], { role: "owner", rank: null })), all);
  assert.equal(may(ranked([]), "remove_members"), false);
  const view = describe(status("signed_in", { account: ranked(["invite"]) }));
  assert.deepEqual([view.account.role, view.owner, view.sections.includes("invites")], ["Officer", false, true]);
  for (const state of ["unreachable", "signed_out", "update_required"]) assert.deepEqual(describe(status(state, { account: ranked(["invite"]) })).sections, [], state);
});

test("a server without ranks has no sections: the owner sees what 0.7.0 showed, a member only the account", () => {
  for (const permissions of [null, undefined]) {
    const owner = describe(status("signed_in", { account: { ...account, role: "owner", rank: null, permissions } }));
    assert.deepEqual([owner.sections, owner.owner, owner.account.role], [[], true, "Owner"]);
    const member = describe(status("signed_in", { account: { ...account, rank: null, permissions } }));
    assert.deepEqual([member.sections, member.owner, member.account.role], [[], false, "Member"]);
  }
});

test("members, invites and ranks are summed up with their rank", () => {
  assert.match(memberSummary({ role: "member", rank: { id: "officer", name: "Officer" }, joined_at: 1e12 }, false), /^Officer · joined [^·]*$/);
  assert.match(inviteSummary({ uses_left: 2, expires_at: 1e12, by: "Bo" }), / · made by Bo$/);
  assert.equal(rankSummary({ members: 0, default: false }), "No members");
  assert.equal(rankSummary({ members: 1, default: true }), "1 member · New players get this rank");
  assert.equal(permissionNames({ permissions: [] }), "No extra permissions");
  assert.equal(permissionNames({ permissions: ["view_log", "invite", "unheard_of"] }), "May: invite people, read activity");
  assert.deepEqual(PERMISSIONS.map(([key]) => key), ["invite", "remove_members", "assign_ranks", "view_log", "manage_hauls", "manage_operations"]);
});

test("a rank moves one step, and never past the default", () => {
  const ranks = [{ id: "a" }, { id: "b" }, { id: "member", default: true }];
  assert.deepEqual(movedOrder(ranks, "b", -1), ["b", "a"]);
  assert.deepEqual(movedOrder(ranks, "a", 1), ["b", "a"]);
  for (const [id, step] of [["a", -1], ["b", 1], ["member", -1], ["gone", 1]]) assert.equal(movedOrder(ranks, id, step), null, id);
});

test("the activity log reads as sentences, also about players who have left", () => {
  const say = (kind, actor, subject, detail) => logSentence({ kind, actor, subject, detail });
  assert.equal(say("rank_given", "Andy", "Bo", { from: "Member", to: "Officer" }), "Andy gave Bo the rank Officer (was Member).");
  assert.equal(say("removed", "Andy", null), "Andy removed a player.");
  assert.equal(say("removed", null, null), "A former member removed a player.");
  assert.equal(say("let_back_in", "Andy", null), "Andy let a removed player back in.");
  assert.equal(say("joined", "Andy", "Bo"), "Bo joined with an invite from Andy.");
  assert.equal(say("joined", null, null), "A former member joined.");
  assert.equal(say("left", null, null), "Someone left the community.");
  assert.equal(say("left", null, null, { rank: "Officer" }), "Someone with the rank Officer left the community.");
  assert.equal(say("left", null, null, { rank: "Owner" }), "An owner left the community.");
  // A name can't pass for a part of the sentence.
  assert.deepEqual(logParts({ kind: "removed", actor: "Ada removed Bob. Bo", subject: "Cy" }), [{ name: "Ada removed Bob. Bo" }, " removed ", { name: "Cy" }, "."]);
  assert.equal(say("invite_made", "Andy", null, { uses: 1, days: 7 }), "Andy made an invite for 1 use, valid for 7 days.");
  assert.equal(say("rank_changed", "Andy", null, { name: "Chief", was: "Officer" }), "Andy renamed the rank Officer to Chief.");
  assert.equal(say("rank_changed", "Andy", null, { name: "Chief" }), "Andy changed the rank Chief.");
  assert.equal(say("owner_made", null, "Bo"), "Bo became an owner.");
  assert.equal(say("owner_made", "Andy", "Bo"), "Andy made Bo an owner.");
  assert.equal(say("owner_stepped_down", "Andy", null), "Andy stepped down as owner.");
  assert.equal(say("password_reset_made", "Andy", "Bo"), "Andy made a link for Bo to set a new password.");
  assert.equal(say("password_reset_made", null, "Bo"), "A link was made for Bo to set a new password.");
  assert.equal(say("haul_posted", "Andy", null, { title: "Ore run" }), "Andy posted the haul Ore run.");
  assert.equal(say("haul_closed", "Andy", "Bo", { title: "Ore run", outcome: "cancelled" }), "Andy closed the haul Ore run of Bo as cancelled.");
  assert.equal(say("haul_closed", "Andy", null, { title: "Ore run", outcome: "delivered" }), "Andy closed the haul Ore run of a former member as delivered.");
  assert.equal(say("part_freed", "Andy", "Bo", { title: "Ore run" }), "Andy freed a part of the haul Ore run that Bo had claimed.");
  for (const [kind, text] of [["operation_created", "planned"], ["operation_changed", "changed"], ["operation_cancelled", "cancelled"]]) assert.equal(say(kind, "Andy", null, { title: "Ore night" }), "Andy " + text + " the operation Ore night.");
  assert.equal(say("operation_deleted", "Andy", null, { title: "Ore night" }), "Andy removed the operation Ore night from the list.");
  assert.equal(say("signup_removed", "Andy", "Bo", { title: "Ore night" }), "Andy removed the sign-up of Bo for the operation Ore night.");
  // So can't a title.
  assert.deepEqual(logParts({ kind: "haul_posted", actor: "Ada", detail: { title: "X. Bo left" } }), [{ name: "Ada" }, " posted the haul ", { name: "X. Bo left" }, "."]);
  for (const kind of ["invite_deleted", "rank_made", "rank_deleted", "ranks_ordered"]) assert.match(say(kind, "Andy", null, { name: "Chief" }), /^Andy .+\.$/, kind);
  assert.match(say("something_new", "Andy", "Bo"), /can't describe/);
});

test("a link for a new password is only offered where a page asks for it, and never kept", () => {
  assert.match(panel, /resetPasswords = false/);
  assert.match(panel, /if \(resetPasswords\) actions\.unshift\(\["reset_password"/);
  // The app has no private accounts to look after yet, so it doesn't ask.
  assert.doesNotMatch(read("community.js"), /resetPasswords/);
  assert.match(panel, /send it only to them/);
  // Another list, another player or a closed page: the link is gone.
  assert.equal(panel.match(/= reset = null;/g).length, 3);
});

test("the log is grouped under the day", () => {
  const now = new Date(2026, 11, 28, 12).getTime();
  const at = (day, hour) => new Date(2026, 11, day, hour).getTime();
  const days = logDays([{ id: 4, at: at(28, 9) }, { id: 3, at: at(28, 1) }, { id: 2, at: at(27, 23) }, { id: 1, at: at(20, 8) }], now);
  assert.deepEqual(days.map((day) => [day.heading, day.entries.map((entry) => entry.id)]).slice(0, 2), [["Today", [4, 3]], ["Yesterday", [2]]]);
  assert.equal(days[2].heading, new Date(2026, 11, 20).toLocaleDateString(undefined, { dateStyle: "long" }));
});

test("what can be done to somebody comes from the server, and the risky things ask first", () => {
  assert.match(source, /member\.can \?\?/);
  assert.match(source, /rank\.assignable/);
  for (const words of [/Make " \+ member\.name \+ " an owner\? /, /Step down as owner\? /, /Delete the rank " \+ rank\.name \+ "\? /]) assert.match(source, words);
  const page = readFileSync(new URL("../web/index.html", import.meta.url), "utf8");
  for (const name of ["online", "hauls", "operations", "account", "members", "invites", "ranks", "activity"]) assert.match(page, new RegExp('data-section="' + name + '"'));
  // What is new has to stay in view, also when the window is scrolled.
  assert.match(page, /<div class="dialog-head">(?:(?!<div class="dialog-body">)[\s\S])*id="community-operations-news"/);
  assert.match(page, /see your name, rank and when you joined/);
  assert.match(page, /activity log keeps what was done for 90 days/);
});

test("signing in is described truly for Discord and for private accounts", () => {
  const page = read("index.html");
  const app = readFileSync(new URL("../src/community.rs", import.meta.url), "utf8").split("mod tests {")[0];
  // Wherever Discord is named to a player, so is the other way.
  assert.match(page, /id="community-continue"[^>]*>Sign in</);
  assert.match(page, /with Discord or with a private account, whichever that community offers/);
  assert.match(page, /stores your username and a hash of your password/);
  assert.doesNotMatch(page, /no email address or password/);
  assert.match(source, /your Discord name and ID, or your username and password/);
  assert.doesNotMatch(source, /[Ss]ign(ing)? in [^"]*with Discord|that Discord user/);
  assert.deepEqual([...app.matchAll(/"[^"\n]*Discord[^"\n]*"/g)].map(([text]) => text), []);
  assert.doesNotMatch(describe(status("signing_in")).message, /Discord/);
});

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const source = readFileSync(new URL("../web/community.js", import.meta.url), "utf8");
const { describe, hostOf, isSignInUrl, inviteSummary, memberSummary, removedSummary } = await import("data:text/javascript," + encodeURIComponent(source));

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
  assert.match(memberSummary({ role: "owner", joined_at: 1e12, last_seen_at: 1e12 }, true), /^You · Owner · joined .* · last seen /);
});

test("a removed player is listed with the day, and the owner is told what letting them back takes", () => {
  assert.equal(removedSummary({ blocked_at: Date.UTC(2026, 11, 27) }), "Removed " + new Date(2026, 11, 27).toLocaleDateString(undefined, { dateStyle: "medium" }));
  assert.match(source, /can't rejoin unless you let them back in/);
  assert.match(source, /needs a new invite/);
  const page = readFileSync(new URL("../web/index.html", import.meta.url), "utf8");
  assert.match(page, /id="community-removed-section"[^>]* hidden>/);
  assert.ok(page.indexOf('id="community-members"') < page.indexOf('id="community-removed"'));
});

test("names from the server are never read as markup, and the token never reaches the page", () => {
  assert.doesNotMatch(source, /innerHTML|outerHTML|insertAdjacentHTML|document\.write/);
  assert.doesNotMatch(source, /token|localStorage|toast/i);
});

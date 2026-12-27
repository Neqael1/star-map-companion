import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";

const at = (path) => new URL("../" + path, import.meta.url);
const read = (path) => readFileSync(at(path), "utf8");
const module = (text) => "data:text/javascript," + encodeURIComponent(text);
const panel = read("server/src/portal/community-panel.js");
const script = read("server/src/portal/portal.js");
const page = read("server/src/portal/index.html");
const style = read("server/src/portal/portal.css");
const { problemText, inviteFromPath, pastedInvite, isSignInUrl, portalSections, sectionFor, roleName, shareData } =
  await import(module(script.replaceAll('"./community-panel.js"', JSON.stringify(module(panel)))));

test("the portal's copy of the shared lists is the same as the app's", () => {
  assert.ok(panel === read("web/community-panel.js"), "server/src/portal/community-panel.js differs from web/community-panel.js. Run scripts/copy-community-panel.sh.");
});

test("the page has no script or style of its own, which its content policy would refuse", () => {
  assert.doesNotMatch(page, /<style|\sstyle=|\son[a-z]+=|javascript:/i);
  for (const [tag] of page.matchAll(/<script\b[^>]*>[^<]*<\/script>/g)) assert.match(tag, /^<script type="module" src="\/portal\.js"><\/script>$/);
  assert.equal(page.match(/<script\b/g).length, 1);
});

test("the server fills in three things and nothing else", () => {
  assert.deepEqual([...new Set(page.match(/\{[^{}\n]*\}/g))].sort(), ["{community}", "{description}", "{title}"]);
  assert.match(page, /<meta property="og:title" content="\{title\}">/);
  assert.match(page, /<meta property="og:description" content="\{description\}">/);
  assert.match(page, /<noscript>[\s\S]*paste[\s\S]*<\/noscript>/);
});

test("the scripts find their elements, and every file the page asks for is there", () => {
  const ids = [...page.matchAll(/\sid="([^"]+)"/g)].map(([, id]) => id);
  assert.deepEqual(ids.filter((id, index) => ids.indexOf(id) !== index), []);
  for (const text of [script, panel]) {
    const wanted = [...text.matchAll(/(?:\$|getElementById)\("([^"]+)"\)/g)].map(([, id]) => id);
    assert.deepEqual([...new Set(wanted)].filter((id) => !ids.includes(id)), []);
  }
  for (const view of ["loading", "down", "sign-in", "welcome", "app"]) assert.ok(ids.includes("view-" + view), view);
  for (const [, file] of style.matchAll(/url\("\/(fonts\/[^"]+)"\)/g)) assert.ok(existsSync(at("server/src/portal/" + file)), file);
});

test("nothing from the server is read as markup, and no sign-in is kept by the page", () => {
  for (const text of [script, panel]) {
    assert.doesNotMatch(text, /innerHTML|outerHTML|insertAdjacentHTML|document\.write|eval\(|new Function/);
    assert.doesNotMatch(text, /localStorage|document\.cookie|Authorization|token/i);
  }
  // Only the invite being used is remembered, for a sign-in that didn't get through.
  assert.deepEqual([...new Set([...script.matchAll(/sessionStorage\.\w+Item\("([^"]+)"/g)].map(([, key]) => key))], ["invite"]);
});

test("only the server's fixed words say what went wrong", () => {
  for (const code of ["cancelled", "failed", "invite_required", "invite_invalid", "blocked"]) assert.ok(problemText(code, "BGN"), code);
  assert.match(problemText("invite_required", "BGN"), /BGN/);
  for (const code of ["", "Your account was stolen", "constructor", "__proto__", "toString", null]) assert.equal(problemText(code, "BGN"), null, String(code));
});

test("an invite is read from the address, or from what was pasted for this community", () => {
  assert.equal(inviteFromPath("/invite/ABCD2345EFGH"), "ABCD2345EFGH");
  for (const path of ["/", "/invite/", "/invite/a/b"]) assert.equal(inviteFromPath(path), null, path);
  const host = "club.example.org";
  for (const text of ["ABCD2345EFGH", "abcd-2345-efgh", " https://club.example.org/invite/ABCD2345EFGH ", "club.example.org/invite/ABCD2345EFGH/"]) {
    assert.ok(pastedInvite(text, host).invite, text);
  }
  assert.match(pastedInvite("https://other.example.org/invite/ABCD2345EFGH", host).problem, /another community, at other\.example\.org/);
  for (const text of ["", "hello", "https://club.example.org/", "javascript:alert(1)"]) assert.ok(pastedInvite(text, host).problem, text);
});

test("only a secure page, or one on this computer, is gone to for signing in", () => {
  assert.equal(isSignInUrl("https://discord.com/oauth2/authorize?x=1"), true);
  for (const url of ["http://discord.com/", "javascript:alert(1)", "/?problem=failed", undefined]) assert.equal(isSignInUrl(url), false, String(url));
});

test("whoever may invite starts at Invites, others at Members", () => {
  const member = { role: "member", rank: { id: "member", name: "Member" }, permissions: [] };
  const inviter = { ...member, permissions: ["invite"] };
  const owner = { role: "owner", rank: null, permissions: [] };
  assert.deepEqual(portalSections(member), ["members", "ranks", "account"]);
  assert.deepEqual(portalSections(owner), ["invites", "members", "ranks", "activity", "account"]);
  assert.equal(sectionFor("", inviter), "invites");
  assert.equal(sectionFor("", member), "members");
  assert.equal(sectionFor("#account", member), "account");
  // An address for something not allowed leads to the start instead.
  for (const hash of ["#invites", "#activity", "#nonsense"]) assert.equal(sectionFor(hash, member), "members", hash);
  assert.deepEqual([roleName(owner), roleName(member)], ["Owner", "Member"]);
  assert.deepEqual(shareData("BGN", "https://x.example/invite/a"), { title: "Star Map Companion", text: "Join BGN on Star Map Companion", url: "https://x.example/invite/a" });
});

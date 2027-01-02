import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";

const at = (path) => new URL("../" + path, import.meta.url);
const read = (path) => readFileSync(at(path), "utf8");
const module = (text) => "data:text/javascript," + encodeURIComponent(text);
const panel = read("server/src/portal/community-panel.js");
const hauls = read("server/src/portal/hauls.js");
const haulText = read("server/src/portal/haul-text.js");
const operations = read("server/src/portal/operations-panel.js");
const operationText = read("server/src/portal/operation-text.js");
const script = read("server/src/portal/portal.js");
const page = read("server/src/portal/index.html");
const style = read("server/src/portal/portal.css");
const forms = read("server/src/portal/private-account.js");
const signIn = { page: read("server/src/portal/sign-in.html"), script: read("server/src/portal/sign-in.js"), name: "sign-in" };
const reset = { page: read("server/src/portal/reset.html"), script: read("server/src/portal/reset.js"), name: "reset" };
const pages = [{ page, script, name: "portal" }, signIn, reset];
/** A script whose imports are part of it. */
const whole = (text, files) => module(Object.entries(files).reduce((all, [name, address]) => all.replaceAll('"./' + name + '"', JSON.stringify(address)), text));
const load = (text) => import(whole(text, { "community-panel.js": module(panel), "private-account.js": module(forms), "hauls.js": whole(hauls, { "haul-text.js": module(haulText) }),
  "operations-panel.js": whole(operations, { "haul-text.js": module(haulText), "operation-text.js": whole(operationText, { "haul-text.js": module(haulText) }) }),
}));
const { problemText, inviteFromPath, pastedInvite, portalSections, sectionFor, roleName, shareData } = await load(script);
const { isSignInUrl, talkTo, formProblem, refusal, bindForm } = await load(forms);
const { appFrom, isAppAddress } = await load(signIn.script);
const { resetFromPath } = await load(reset.script);

test("the portal's copies of what it shares are the same as the app's", () => {
  for (const [name, copy] of [["community-panel.js", panel], ["haul-text.js", haulText], ["operations-panel.js", operations], ["operation-text.js", operationText]]) {
    assert.ok(copy === read("web/" + name), "server/src/portal/" + name + " differs from web/" + name + ". Run scripts/copy-community-panel.sh.");
  }
});

test("every script that the pages load is served", () => {
  const server = read("server/src/portal.rs");
  for (const text of [script, panel, hauls, haulText, operations, operationText, forms, signIn.script, reset.script]) {
    for (const [, file] of text.matchAll(/from "\.\/([\w-]+\.js)"/g)) assert.ok(server.includes('include_bytes!("portal/' + file + '")'), file);
  }
});

test("no page has a script or style of its own, which the content policy would refuse", () => {
  for (const { page, name } of pages) {
    assert.doesNotMatch(page, /<style|\sstyle=|\son[a-z]+=|javascript:/i);
    assert.deepEqual(page.match(/<script\b[^>]*>[^<]*<\/script>/g), ['<script type="module" src="/' + name + '.js"></script>']);
    assert.equal(page.match(/<script\b/g).length, 1);
    assert.doesNotMatch(page, /<form[^>]* (action|method)=/);
  }
});

test("the server fills in a few things and nothing else", () => {
  const filled = (page) => [...new Set(page.match(/\{[^{}\n]*\}/g))].sort();
  assert.deepEqual(filled(page), ["{community}", "{description}", "{private}", "{title}"]);
  for (const other of [signIn, reset]) assert.deepEqual(filled(other.page), ["{community}", "{description}", "{title}"]);
  assert.match(page, /<meta property="og:title" content="\{title\}">/);
  assert.match(page, /<meta property="og:description" content="\{description\}">/);
  assert.match(page, /<meta name="private-accounts" content="\{private\}">/);
  assert.match(page, /<noscript>[\s\S]*paste[\s\S]*<\/noscript>/);
  for (const other of [signIn, reset]) assert.match(other.page, /<noscript>[\s\S]*needs JavaScript[\s\S]*<\/noscript>/);
});

test("the scripts find their elements, and every file the pages ask for is there", () => {
  for (const { page, script, name } of pages) {
    const ids = [...page.matchAll(/\sid="([^"]+)"/g)].map(([, id]) => id);
    assert.deepEqual(ids.filter((id, index) => ids.indexOf(id) !== index), []);
    for (const text of name === "portal" ? [script, panel, hauls] : [script]) {
      const wanted = [...text.matchAll(/(?:\$|getElementById)\("([^"]+)"\)/g)].map(([, id]) => id);
      assert.deepEqual([...new Set(wanted)].filter((id) => !ids.includes(id)), [], name);
    }
    const named = [...page.matchAll(/aria-(?:describedby|labelledby|controls)="([^"]+)"/g)].flatMap(([, list]) => list.split(" "));
    assert.deepEqual(named.filter((id) => !ids.includes(id)), [], name);
  }
  for (const view of ["loading", "down", "sign-in", "create", "welcome", "app"]) assert.match(page, new RegExp('id="view-' + view + '"'));
  for (const [, file] of style.matchAll(/url\("\/(fonts\/[^"]+)"\)/g)) assert.ok(existsSync(at("server/src/portal/" + file)), file);
});

test("nothing from the server is read as markup, and no sign-in is kept by the pages", () => {
  for (const text of [script, panel, hauls, haulText, operations, operationText, forms, signIn.script, reset.script]) {
    assert.doesNotMatch(text, /innerHTML|outerHTML|insertAdjacentHTML|document\.write|eval\(|new Function/);
    assert.doesNotMatch(text, /localStorage|document\.cookie|Authorization|token|console\./i);
  }
  // Only the invite being used is remembered, for a sign-in that didn't get through, and the haul or operation that a link led to.
  assert.deepEqual([...new Set([...script.matchAll(/sessionStorage\.\w+Item\("([^"]+)"/g)].map(([, key]) => key))].sort(), ["invite", "link"]);
  for (const text of [hauls, forms, signIn.script, reset.script]) assert.doesNotMatch(text, /sessionStorage/);
});

test("password managers can fill in and keep every private account", () => {
  const form = (page, id) => new RegExp('<form id="' + id + '"[\\s\\S]*?</form>').exec(page)[0];
  const kinds = (text) => [...text.matchAll(/<input name="(\w+)" type="(\w+)" autocomplete="([\w-]+)"/g)].map((match) => match.slice(1).join(" "));
  const known = ["username text username", "current password current-password"];
  const made = ["password password new-password", "again password new-password"];
  assert.deepEqual(kinds(form(page, "private-form")), known);
  assert.deepEqual(kinds(form(page, "create-form")), [known[0], ...made]);
  assert.deepEqual(kinds(form(page, "password-form")), [...known, ...made]);
  assert.deepEqual(kinds(form(reset.page, "reset-form")), made);
  // The same forms on the page the app opens.
  const plain = (text) => text.replace(/^ +/gm, "").replace(" hidden>", ">");
  for (const id of ["private-form", "create-form"]) assert.equal(plain(form(signIn.page, id)), plain(form(page, id)));
  for (const text of [form(page, "private-form"), form(page, "create-form"), form(page, "password-form"), form(reset.page, "reset-form")]) {
    assert.match(text, /<button type="button"[^>]* data-show>/);
    assert.match(text, /role="alert"/);
  }
  assert.doesNotMatch(forms + script + signIn.script + reset.script, /"paste",.*preventDefault|onpaste/);
});

test("the pages say what each way of signing in stores, and that no email can help", () => {
  const stored = /With Discord, this community's server stores your Discord name and ID\. With a private account, it stores your username and a hash of your password/;
  assert.match(script, stored);
  assert.match(signIn.page, stored);
  // Where private accounts are turned off, the old words are still right.
  assert.match(page, /This community's server stores your Discord name and ID\. It gets no email address or password/);
  for (const text of [page, signIn.page]) assert.match(text, /doesn't know your email address, so if you forget the password, only an owner/);
});

test("only the server's fixed words say what went wrong", () => {
  for (const code of ["cancelled", "failed", "invite_required", "invite_invalid", "blocked"]) assert.ok(problemText(code, "Ada's Org"), code);
  assert.match(problemText("invite_required", "Ada's Org"), /Ada's Org/);
  for (const code of ["", "Your account was stolen", "constructor", "__proto__", "toString", null]) assert.equal(problemText(code, "Ada's Org"), null, String(code));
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

test("whoever may invite starts at Invites, others at Hauls", () => {
  const member = { role: "member", rank: { id: "member", name: "Member" }, permissions: [] };
  const inviter = { ...member, permissions: ["invite"] };
  const owner = { role: "owner", rank: null, permissions: [] };
  assert.deepEqual(portalSections(member), ["hauls", "operations", "members", "ranks", "account"]);
  assert.deepEqual(portalSections(owner), ["invites", "hauls", "operations", "members", "ranks", "activity", "account"]);
  assert.equal(sectionFor("", inviter), "invites");
  assert.equal(sectionFor("", member), "hauls");
  // Whatever comes after it is for the hauls to say something about.
  for (const hash of ["#hauls", "#hauls/abc_-9", "#hauls/", "#hauls/%zz/x"]) assert.equal(sectionFor(hash, inviter), "hauls", hash);
  for (const hash of ["#operations", "#operations/abc_-9", "#operations/"]) assert.equal(sectionFor(hash, inviter), "operations", hash);
  assert.equal(sectionFor("#account", member), "account");
  // An address for something not allowed leads to the start instead.
  for (const hash of ["#invites", "#activity", "#nonsense", "#haulsx/1"]) assert.equal(sectionFor(hash, member), "hauls", hash);
  assert.deepEqual([roleName(owner), roleName(member)], ["Owner", "Member"]);
  assert.deepEqual(shareData("Ada's Org", "https://x.example/invite/a"), { title: "Star Map Companion", text: "Join Ada's Org on Star Map Companion", url: "https://x.example/invite/a" });
});

test("what is wrong with a form is said before it is sent", () => {
  assert.equal(formProblem({ username: "ada", current: "x" }), null);
  assert.equal(formProblem({ username: " ", current: "x" }).field, "username");
  assert.equal(formProblem({ username: "ada", current: "" }).field, "current");
  const made = (username, password, again = password) => formProblem({ username, password, again })?.field ?? null;
  assert.equal(made(" Ada.L-1_ ", "correct horse battery"), null);
  for (const name of ["ab", "a".repeat(25), "_ada", "a da", "adä", "ada@b"]) assert.equal(made(name, "correct horse battery"), "username", name);
  // Characters count, not how they are stored.
  assert.equal(made("ada", "\u{1f680}é".repeat(5)), null);
  assert.equal(made("ada", "\u{1f680}".repeat(9)), "password");
  assert.equal(made("ada", "\u{1f680}é".repeat(64)), null);
  assert.equal(made("ada", "x".repeat(129)), "password");
  assert.equal(made("ada", "correct horse battery", "correct horse batterY"), "again");
  assert.equal(made("ada", "correct horse battery", "correct horse battery "), "again");
  assert.equal(formProblem({ username: "Ada", current: "", password: "correct horse battery", again: "correct horse battery" }).field, "current");
  assert.equal(formProblem({ password: "correct horse battery", again: "correct horse battery" }), null);
  assert.deepEqual(refusal({ code: "username_taken", message: "Start again." }).field, "username");
  assert.deepEqual(refusal({ code: "wrong_password", message: "No." }), { field: "current", text: "No." });
  assert.deepEqual(refusal({ code: undefined, message: "Can't reach it." }), { field: null, text: "Can't reach it." });
});

/** Just enough of a form for `bindForm`. */
function fakeForm(names) {
  const element = (name) => ({
    name, type: name === "username" ? "text" : "password", value: "", textContent: "", attributes: {}, heard: {},
    setAttribute(key, value) { this.attributes[key] = value; },
    removeAttribute(key) { delete this.attributes[key]; },
    addEventListener(kind, listener) { this.heard[kind] = listener; },
    focus() { form.focused = name; },
  });
  const inputs = names.map(element);
  const [problem, show] = [element("problem"), element("show")];
  const form = Object.assign(element("form"), {
    inputs, problem, show, elements: Object.fromEntries(inputs.map((input) => [input.name, input])),
    querySelector: (wanted) => wanted === "[data-show]" ? show : problem,
    querySelectorAll: () => inputs,
    submit: () => form.heard.submit({ preventDefault() {} }),
  });
  return form;
}

test("a form is sent once, as it was typed, and forgets its passwords", async () => {
  const window = { heard: {}, addEventListener(kind, listener) { this.heard[kind] = listener; } };
  globalThis.window = window;
  try {
    const form = fakeForm(["username", "password", "again"]);
    const sent = [];
    let answer;
    bindForm(form, (values) => {
      sent.push(values);
      return new Promise((resolve, reject) => { answer = { resolve, reject }; });
    });
    const { username, password, again } = form.elements;
    await form.submit();
    assert.deepEqual([sent.length, form.focused, username.attributes["aria-invalid"]], [0, "username", "true"]);

    Object.assign(username, { value: "Ada" });
    form.heard.input();
    assert.deepEqual([form.problem.textContent, username.attributes], ["", {}]);
    password.value = again.value = " correct horse ";
    form.show.heard.click();
    assert.deepEqual([password.type, again.type, form.show.textContent], ["text", "text", "Hide passwords"]);
    const first = form.submit();
    // A second press while the first is on its way does nothing.
    await form.submit();
    assert.deepEqual(sent, [{ username: "Ada", password: " correct horse ", again: " correct horse " }]);
    // Shown passwords are hidden again, or a browser might remember them as text.
    assert.deepEqual([password.type, form.show.textContent, form.attributes["aria-busy"]], ["password", "Show passwords", "true"]);
    answer.reject(Object.assign(new Error("x"), { code: "username_taken" }));
    await first;
    assert.match(form.problem.textContent, /already has this username/);
    assert.deepEqual([form.focused, form.attributes], ["username", {}]);

    window.heard.pagehide();
    assert.deepEqual([password.value, again.value, form.problem.textContent], ["", "", ""]);
  } finally {
    delete globalThis.window;
  }
});

test("a password is only ever sent in the body, and the server's words come back", async () => {
  const { fetch } = globalThis;
  const asked = [];
  let answer = () => Response.json({ url: "/" });
  globalThis.fetch = async (url, options) => {
    asked.push([url, options]);
    return answer();
  };
  try {
    const api = talkTo("Ada's Org");
    assert.deepEqual(await api("/web/private/sign-in", "POST", { password: "secret words" }), { url: "/" });
    const [[url, options]] = asked;
    assert.equal(url, "/v1/web/private/sign-in");
    assert.deepEqual([options.method, options.body, options.cache], ["POST", '{"password":"secret words"}', "no-store"]);
    assert.deepEqual(options.headers, { "x-star-map-api": "1", "Content-Type": "application/json" });
    answer = () => new Response(null, { status: 204 });
    assert.deepEqual(await api("/web/private/password", "POST", {}), {});
    answer = () => Response.json({ error: "wrong_password", message: "No." }, { status: 403 });
    await assert.rejects(api("/me"), { message: "No.", status: 403, code: "wrong_password" });
    answer = () => new Response("<h1>Bad gateway</h1>", { status: 502 });
    await assert.rejects(api("/me"), { message: "Ada's Org can't be reached right now.", status: 502 });
    answer = () => { throw new TypeError("offline"); };
    await assert.rejects(api("/me"), { message: "Can't reach Ada's Org. Check your connection and try again.", status: 0 });
  } finally {
    globalThis.fetch = fetch;
  }
});

test("the page the app opens goes back only to that app", () => {
  const secret = "s".repeat(43);
  assert.deepEqual(appFrom("?port=4173&state=" + secret + "&challenge=c"), { port: 4173, state: secret, challenge: "c" });
  assert.equal(isAppAddress("http://127.0.0.1:4173/signed-in?code=x&state=y", 4173), true);
  for (const url of ["http://127.0.0.1:4174/signed-in", "https://127.0.0.1:4173/", "http://localhost:4173/", "http://127.0.0.1:4173@evil.example/", "javascript:alert(1)", undefined]) {
    assert.equal(isAppAddress(url, 4173), false, String(url));
  }
});

test("a link for a new password is read from the address, and only a whole one", () => {
  const code = "aB3-_".repeat(9).slice(0, 43);
  assert.equal(resetFromPath("/reset/" + code), code);
  assert.equal(resetFromPath("/reset/" + code + "/"), code);
  for (const path of ["/reset/", "/reset/" + code.slice(1), "/reset/" + code + "x", "/reset/" + code + "/x", "/invite/" + code]) assert.equal(resetFromPath(path), null, path);
});

test("the pages say that a cookie is kept for a year after a password", () => {
  for (const text of [script, signIn.page]) assert.match(text, /With a password, an?(?:other)? cookie lets the server know this browser for a year/);
});

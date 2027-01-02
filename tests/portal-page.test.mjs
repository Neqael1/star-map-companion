// The portal's page as a whole: start() of portal.js with a small page, an address, and the community in memory.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test, { mock } from "node:test";
import { talkTo } from "../server/src/portal/private-account.js";
import { haulServer } from "./hauls-server.mjs";
import { NOW, operationServer } from "./operations-server.mjs";
import { pageFrom } from "./small-dom.mjs";

const FOLDER = new URL("../server/src/portal/", import.meta.url);
const script = readFileSync(new URL("portal.js", FOLDER), "utf8").replaceAll(/from "\.\/([\w-]+\.js)"/g, (_, file) => "from " + JSON.stringify(new URL(file, FOLDER).href));
const HOST = "https://club.example.org";
const REFUSED = { operation_over: 409, operation_changed: 409, not_allowed: 403, part_taken: 409, haul_closed: 409, haul_changed: 409, not_found: 404 };

/** What was asked for is done once everything that was waiting has run. Nothing here waits for a clock. */
const settled = () => new Promise((resolve) => setImmediate(resolve));
let runs = 0;

/** One browser tab: what it keeps when a page is left, and who the server takes it for. */
function tab(community = haulServer(), me = null) {
  const kept = new Map();
  const it = {
    community, operations: operationServer(), me, kept, permissions: ["invite"], asked: [], left: [],
    hang: null, // Tells of a request whether its answer never comes.
    hold: null, // Tells of a request whether its answer waits in `held`.
    held: [],
    $: (id) => document.body.querySelector("#" + id),
    hauls: () => it.asked.filter((line) => line.includes("/hauls")),
    async key(key) {
      const node = document.body.querySelector('[data-key="' + key + '"]');
      node.focus();
      node.click();
      await settled();
    },
    async wait(time) {
      mock.timers.tick(time);
      await settled();
    },
    async go(hash) {
      location.href = new URL(hash, location.href).href;
      window.dispatchEvent(new Event("hashchange"));
      await settled();
    },
    async signIn() {
      const form = it.$("private-form");
      form.elements.username.value = "ada";
      form.elements.current.value = "secret words";
      form.dispatchEvent(new Event("submit", { cancelable: true }));
      await settled();
    },
    /** Opens an address, as a new page with nothing of the one before but what the tab keeps. */
    async open(address) {
      pageFrom("server/src/portal/index.html", "banner", "view-loading", "view-down", "view-sign-in", "view-create", "view-welcome", "view-app");
      const { body } = document;
      const meta = { community: "Test Community", "private-accounts": "on" };
      Object.assign(document, {
        visibilityState: "visible",
        getElementById: it.$,
        querySelector: (selector) => ({ content: meta[/^meta\[name="(.*)"\]$/.exec(selector)[1]] }),
        querySelectorAll: (selector) => body.querySelectorAll(selector),
      });
      const url = (part) => new URL(it.address)[part];
      it.address = HOST + address;
      const place = { assign: (to) => { it.left.push(to); } };
      for (const part of ["origin", "host", "pathname", "search", "hash"]) Object.defineProperty(place, part, { get: () => url(part) });
      Object.defineProperty(place, "href", { get: () => it.address, set: (to) => { it.address = to; } });
      const globals = {
        location: place, window: new EventTarget(), fetch: answer,
        history: Object.fromEntries(["replaceState", "pushState"].map((name) => [name, (state, title, to) => { it.address = new URL(to, it.address).href; }])),
        sessionStorage: { getItem: (key) => kept.get(key) ?? null, setItem: (key, value) => { kept.set(key, value); }, removeItem: (key) => { kept.delete(key); } },
      };
      for (const [name, value] of Object.entries(globals)) Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
      // Another address each time, or it would only run once.
      await import("data:text/javascript," + encodeURIComponent(script + "\n// " + ++runs));
      await settled();
    },
  };

  function reply(path, method, body) {
    if (path === "/web/private/sign-in") return { url: "/" };
    if (path === "/web/sign-in") return { url: "https://discord.example/authorize" };
    if (!it.me) throw { status: 401, code: "signed_out" };
    if (path === "/me") return { id: it.me, name: community.names[it.me], role: "member", rank: null, permissions: it.permissions, sign_in: "private" };
    if (path.startsWith("/operations")) return it.operations.answer(it.me, path, method, body ?? undefined);
    if (!path.startsWith("/hauls")) return { invites: [], accounts: [], ranks: [], blocked: [], entries: [], more: false };
    const [, , id, , part, what] = path.split("/").map(decodeURIComponent);
    if (!id) return community.news(it.me);
    if (method === "GET") return community.get(it.me, id);
    return what === "progress" ? community.progress(it.me, id, part, body) : community.claim(it.me, id, part);
  }

  async function answer(address, { method, body, signal }) {
    const path = address.slice("/v1".length);
    const line = method + " " + path;
    it.asked.push(line);
    if (it.hang?.(line)) {
      // As fetch does it: only giving up ends it.
      await new Promise((_, reject) => signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError"))));
    }
    let status = 200;
    let result;
    try {
      result = { epoch: "e1", ...reply(path, method, body && JSON.parse(body)) };
    } catch (error) {
      status = error.status ?? REFUSED[error.code] ?? 500;
      result = { error: error.code, message: error.message ?? "You are signed out." };
    }
    if (it.hold?.(line)) await new Promise((resolve) => it.held.push(resolve));
    return { ok: status < 300, status, json: async () => structuredClone(result) };
  }
  return it;
}

const stop = (id) => ({ place: { id, name: id }, cargo: [], boxes: [], done: false });
const posted = (community) => community.post("b2", { key: "k", title: "Metals", note: null, contract: null, parts: [{ mine: false, pickups: [stop("north")], deliveries: [stop("depot")] }] }).id;

/** Runs with timers that stand still until they are told, and puts back what the page finds around it. */
const portal = (name, run) => test(name, async () => {
  const names = ["location", "window", "fetch", "history", "sessionStorage", "document"];
  const before = names.map((each) => Object.getOwnPropertyDescriptor(globalThis, each));
  mock.timers.enable({ apis: ["setTimeout", "setInterval"] });
  try {
    await run();
  } finally {
    mock.timers.reset();
    names.forEach((each, index) => {
      delete globalThis[each];
      if (before[index]) Object.defineProperty(globalThis, each, before[index]);
    });
  }
});

portal("a link to a haul is opened as it is", async () => {
  const community = haulServer();
  const id = posted(community);
  const page = tab(community, "a1");
  await page.open("/#hauls/" + id);
  assert.equal(location.hash, "#hauls/" + id);
  assert.deepEqual([page.$("view-app").hidden, page.$("hauls-section").hidden, page.$("haul").hidden, page.$("haul-title").textContent], [false, false, false, "Metals"]);
  assert.equal(page.$("community-panels").hidden, true, "nothing else shows beside it");
  assert.deepEqual(document.body.querySelectorAll("a").filter((link) => link.getAttribute("aria-current")).map((link) => link.dataset.section), ["hauls"]);
  // Asking who one is leaves it alone too.
  await page.wait(60_000);
  assert.equal(location.hash, "#hauls/" + id);
  await page.go("#members");
  assert.deepEqual([page.$("hauls-section").hidden, page.$("community-panels").hidden], [true, false]);
  await page.go("#hauls");
  assert.deepEqual([page.$("haul").hidden, page.$("hauls-lists").hidden, page.$("community-panels").hidden], [true, false, true]);
  await page.go("#hauls/a/b");
  assert.equal(location.hash, "#hauls");
  assert.match(page.$("hauls-status").textContent, /^That haul isn't here/);
  await page.go("#nonsense");
  assert.equal(location.hash, "#invites");
});

portal("a link to a haul is still there after signing in, once", async () => {
  for (const way of ["password", "discord"]) {
    const community = haulServer();
    const id = posted(community);
    const page = tab(community);
    await page.open("/#hauls/" + id);
    assert.equal(page.$("view-sign-in").hidden, false);
    if (way === "password") await page.signIn();
    else {
      page.$("sign-in").click();
      await settled();
    }
    assert.deepEqual(page.left, [way === "password" ? "/" : "https://discord.example/authorize"]);
    page.me = "a1";
    await page.open("/");
    assert.equal(location.hash, "#hauls/" + id, way);
    assert.equal(page.$("haul-title").textContent, "Metals");
    assert.equal(page.kept.size, 0, "it isn't kept any longer");
    await page.open("/");
    assert.equal(location.hash, "");
    assert.equal(page.$("hauls-section").hidden, true);
  }
});

portal("the board is asked for at once when the page is seen again or online again", async () => {
  const community = haulServer();
  const id = posted(community);
  const page = tab(community, "a1");
  await page.open("/#hauls/" + id);
  for (const [where, event] of [[() => document, "visibilitychange"], [() => window, "online"]]) {
    community[event === "online" ? "claim" : "free"]("c3", id, "q1");
    const { length } = page.hauls();
    where().dispatchEvent(new Event(event));
    await settled();
    assert.equal(page.hauls().length, length + 1, event);
  }
  assert.match(page.$("haul-parts").textContent, /Claimed by Cy/);
  // Not while nobody sees it.
  document.visibilityState = "hidden";
  const { length } = page.asked;
  document.dispatchEvent(new Event("visibilitychange"));
  await settled();
  assert.equal(page.asked.length, length);
});

portal("a sign-in that has ended ends here, but not that of whoever came after", async () => {
  const community = haulServer();
  const id = posted(community);
  const page = tab(community, "a1");
  await page.open("/#hauls/" + id);
  // Ada's sign-in ends, and before the page hears of that, Cy signs in in another tab.
  page.me = null;
  page.hold = (line) => line.includes("/claim");
  await page.key("claim:q1");
  page.me = "c3";
  await page.wait(60_000);
  assert.match(page.$("who").textContent, /^Cy/);
  page.held.pop()();
  await settled();
  assert.deepEqual([page.$("view-app").hidden, page.$("view-sign-in").hidden], [false, true]);
  assert.match(page.$("who").textContent, /^Cy/);
  // Cy's own does.
  page.hold = null;
  page.me = null;
  await page.key("claim:q1");
  assert.deepEqual([page.$("view-app").hidden, page.$("view-sign-in").hidden, page.$("sign-notice").textContent], [true, false, "Your sign-in has ended. Sign in again."]);
  assert.equal(page.$("haul-parts").textContent, "");
});

portal("an answer that never comes doesn't stop the board", async () => {
  const community = haulServer();
  const id = posted(community);
  const page = tab(community, "a1");
  await page.open("/#hauls/" + id);
  page.hang = (line) => line.startsWith("POST");
  await page.key("claim:q1");
  const { length } = page.hauls();
  await page.wait(19_999);
  assert.deepEqual([page.hauls().length, page.$("hauls-status").textContent], [length, ""]);
  await page.wait(1);
  assert.equal(page.$("hauls-status").textContent, "Can't reach Test Community. Check your connection and try again.");
  assert.equal(page.hauls().at(-1), "GET /hauls/" + id, "and it is looked at again");
  page.hang = null;
  await page.key("claim:q1");
  assert.match(page.$("hauls-status").textContent, /^You claimed this haul\./);
  // Nor does a look at it.
  page.hang = (line) => line.startsWith("GET /hauls");
  await page.wait(15_000);
  await page.wait(20_000);
  assert.equal(page.$("hauls-state").textContent, "Can't reach Test Community. Check your connection and try again. What you see may be out of date.");
  page.hang = null;
  await page.wait(15_000);
  assert.equal(page.$("hauls-state").textContent, "");
});

portal("only what has a time limit is given up, also halfway through its answer", async () => {
  const signals = [];
  let whole = null;
  globalThis.fetch = async (_, { signal }) => {
    signals.push(signal);
    return { ok: true, status: 200, json: () => new Promise((resolve, reject) => {
      whole = resolve;
      signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")));
    }) };
  };
  const api = talkTo("Test Community");
  const half = assert.rejects(api("/hauls", "GET", undefined, 20_000), { message: "Can't reach Test Community. Check your connection and try again.", status: 0 });
  await settled();
  mock.timers.tick(20_000);
  await half;
  // One that came in time isn't touched afterwards.
  const quick = api("/hauls", "GET", undefined, 20_000);
  await settled();
  whole({ open: [] });
  assert.deepEqual(await quick, { open: [] });
  mock.timers.tick(20_000);
  assert.equal(signals[1].aborted, false);
  // Forms wait for as long as it takes.
  const slow = api("/web/private/sign-in", "POST", {});
  await settled();
  mock.timers.tick(600_000);
  whole({ url: "/" });
  assert.deepEqual(await slow, { url: "/" });
  assert.equal(signals[2], undefined);
});

const evening = (operations) => operations.create("a1", { title: "Metal night", starts_at: NOW + 48 * 3_600_000, roles: [{ name: "Gunners", places: 1 }] });

portal("a link to an operation is still there after signing in, and one press signs up", async () => {
  const page = tab();
  const it = evening(page.operations);
  await page.open("/#operations/" + it.id);
  await page.signIn();
  page.me = "b2";
  await page.open("/");
  assert.equal(location.hash, "#operations/" + it.id);
  const section = page.$("operations-section");
  assert.match(section.textContent, /Metal night/);
  assert.equal(page.kept.size, 0);
  await page.key("sign:" + it.roles[0].id);
  await settled();
  assert.match(section.textContent, /You're going: Gunners\./);
  await page.go("#operations");
  assert.match(section.textContent, /Your next operation/);
  await page.go("#operations/nothing");
  await settled();
  assert.equal(location.hash, "#operations");
  await page.go("#members");
  assert.equal(section.hidden, true);
  // Nobody asks for them while they aren't shown.
  page.asked.length = 0;
  await page.wait(60_000);
  assert.ok(!page.asked.some((line) => line.includes("/operations")), page.asked.join());
});

portal("the list of operations is led to after signing in too, and stays while the server can't be reached", async () => {
  const page = tab();
  evening(page.operations);
  await page.open("/#operations");
  await page.signIn();
  page.me = "b2";
  await page.open("/");
  assert.equal(location.hash, "#operations");
  const section = page.$("operations-section");
  assert.match(section.textContent, /Metal night/);
  page.operations.answer = () => { throw new Error("no"); };
  await page.wait(15_000);
  assert.match(section.textContent, /What you see may be out of date\./);
  assert.match(section.textContent, /Metal night/);
});

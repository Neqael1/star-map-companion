import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test, { mock } from "node:test";
import {
  cleanError, createErrorMemory, createFeedback, describeError, fitPicture, kindFor, paint, pictureProblem, pieces, publicAddress, readable, updateProblem, usualPieces, watchErrors, KINDS,
} from "../web/feedback.js";
import { pageWith } from "./small-dom.mjs";

/* The page's own errors */

test("an error is kept without addresses, keys and names in paths", () => {
  const origin = "http://127.0.0.1:4173";
  const cleaned = {
    "Couldn't load http://127.0.0.1:4173/map.js?v=2": "Couldn't load /map.js",
    "No answer from https://club.example.org/v1/live": "No answer from (address)",
    "No answer from wss://club.example.org:8443/x": "No answer from (address)",
    "Can't connect to 192.168.1.20:4173": "Can't connect to (address)",
    "Game.log at /home/ada/Games/LIVE/Game.log": "Game.log at /home/…/Games/LIVE/Game.log",
    "Game.log at C:\\Users\\Ada Lovelace\\Games\\Game.log": "Game.log at C:\\Users\\…\\Games\\Game.log",
    "Mail ada@example.org": "Mail (address)",
    "key 0123456789abcdef0123456789abcdef is wrong": "key (key) is wrong",
    "Unexpected token 'A', \"Ada's plan\" is not valid JSON": "Text that is not valid JSON",
    "at renderMissions /app.js:12:5": "at renderMissions /app.js:12:5",
  };
  for (const [text, clean] of Object.entries(cleaned)) assert.equal(cleanError(text, origin), clean);
  assert.equal(cleanError("a\u202eb\u0000c  d"), "abc d");
  assert.equal([...cleanError("é".repeat(900))].length, 500);
  assert.equal(cleanError(null), "");
});

test("an error says where in the page it came from, whatever the browser", () => {
  const origin = "http://10.0.0.2:4173";
  const error = Object.assign(new TypeError("x is undefined"), { stack: "TypeError: x is undefined\n    at renderMissions (http://10.0.0.2:4173/app.js:12:5)\n    at http://10.0.0.2:4173/app.js:3:1\n    at spy (https://elsewhere.example/a.js:1:1)" });
  assert.equal(cleanError(describeError(error, origin), origin), "TypeError: x is undefined\nat renderMissions /app.js:12:5\nat /app.js:3:1");
  error.stack = "renderMissions@http://10.0.0.2:4173/app.js:12:5\n@http://10.0.0.2:4173/app.js:3:1";
  assert.equal(cleanError(describeError(error, origin), origin), "TypeError: x is undefined\nat renderMissions /app.js:12:5\nat /app.js:3:1");
  assert.equal(describeError({ secret: "x" }), "Unknown error");
});

test("the memory keeps the last 20 errors, and one that comes again only once", () => {
  let time = 0;
  const memory = createErrorMemory({ now: () => ++time });
  memory.add("The first");
  for (let turn = 0; turn < 5000; turn++) memory.add("Try " + turn + " failed");
  assert.deepEqual(memory.list(), [{ at: 1, text: "The first" }, { at: 5001, text: "Try 4999 failed (5000 times)" }]);
  for (let each = 0; each < 30; each++) memory.add("Error " + "x".repeat(each + 1));
  assert.equal(memory.list().length, 20);
  assert.equal(memory.list().at(-1).text, "Error " + "x".repeat(30));
  memory.add("");
  memory.add(undefined);
  assert.equal(memory.list().length, 20);
  const long = createErrorMemory();
  for (let turn = 0; turn < 3; turn++) long.add("y".repeat(600));
  assert.equal(long.list()[0].text.length, 500);
  assert.match(long.list()[0].text, /\(3 times\)$/);
});

test("what nothing else in the page catches is remembered, but not the noise of others", () => {
  const page = new EventTarget();
  const memory = createErrorMemory({ now: () => 7, origin: "http://a.example" });
  watchErrors(memory, page);
  const send = (type, fields) => {
    const event = Object.assign(new Event(type), Object.fromEntries(Object.entries(fields).filter(([name]) => name !== "target")));
    if (fields.target) Object.defineProperty(event, "target", { value: fields.target });
    page.dispatchEvent(event);
  };
  send("error", { message: "SyntaxError: Unexpected identifier", filename: "http://a.example/map.js", lineno: 1, colno: 6 });
  send("error", { message: "ResizeObserver loop limit exceeded" });
  send("error", { message: "x", filename: "moz-extension://abc/a.js" });
  send("unhandledrejection", { reason: "no" });
  assert.deepEqual(memory.list().map(({ text }) => text), ["SyntaxError: Unexpected identifier\nat /map.js:1:6", "Unhandled: no"]);
});

/* What is filled in */

test("the kind follows from the screen, and what goes along from the kind", () => {
  assert.deepEqual(["plan", "map", "cargo", "missions", "missions, recent missions", "missions, community", "earnings", "start"].map(kindFor),
    ["route", "route", "cargo", "mission", "mission", "community", "other", "other"]);
  assert.deepEqual(usualPieces("mission"), { plan: true, log: true, errors: true, from: false });
  assert.deepEqual(usualPieces("idea"), { plan: false, log: true, errors: false, from: false });
  for (const kind of Object.keys(KINDS)) assert.equal(usualPieces(kind).from, false, "nobody is named unless they ask for it");
});

test("a report is told in words, piece by piece", () => {
  const report = {
    format: 1, id: "r".repeat(16), kind: "mission", what: "It's <b>gone</b>", expected: "Not gone", app: { version: "0.12.0", system: "windows", device: "phone", browser: "Firefox" },
    screen: "missions", ship: "Hermes", fingerprint: null, mission: { title: "Junior", pickups: [{ location: "north", completed: true, cargo: [{ commodity: "Copper", amount: 60, unit: "SCU" }] }], deliveries: [{ location: "far", completed: false }] },
    plan: { start: "north", end: "", missions: [] }, errors: [{ at: 0, text: "Oh" }], log: { contract: "c", lines: ["one", "two"] }, from: "Ada",
  };
  const told = Object.fromEntries(readable(report, (id) => id === "north" ? "North Outpost" : ""));
  assert.deepEqual(told["What happened"], ["It's <b>gone</b>"]);
  assert.deepEqual(told.App, ["Version 0.12.0 on Windows, seen on a phone or tablet", "Firefox"]);
  assert.deepEqual(told.Mission, ["Junior", "Pick up at North Outpost: 60 SCU of Copper (done)", "Deliver to far"]);
  assert.deepEqual(told.Plan, ["Start: North Outpost", "No missions"]);
  assert.deepEqual([told["Game log"], told["Your name"], told.Ship, told["What you expected"]], [["one", "two"], ["Ada"], ["Hermes"], ["Not gone"]]);
  assert.match(told.Errors[0], / Oh$/);
  assert.equal(pieces(report, {}), "what you wrote, the app's version, your system, the mission, your plan, 2 lines of the game's log, 1 error, the picture and your name");
  const bare = { ...report, kind: "idea", expected: null, ship: null, mission: null, plan: null, errors: [], log: null, from: null };
  assert.deepEqual(readable(bare).map(([name]) => name), ["About", "The idea", "App", "Screen"]);
  assert.equal(pieces(bare), "what you wrote, the app's version and your system");
  assert.doesNotThrow(() => readable({ kind: "new", what: "x", app: null, plan: { missions: [null, { pickups: "odd" }, { deliveries: [null] }] }, log: {}, mission: {} }));
});

test("a public report only ever opens the form for a new issue on GitHub", () => {
  assert.equal(publicAddress("https://github.com/owner/name/issues/new?title=a&body=b").searchParams.get("body"), "b");
  for (const wrong of [
    "http://github.com/owner/name/issues/new", "https://github.com.example.org/owner/name/issues/new", "https://user@github.com/owner/name/issues/new",
    "https://github.com/owner/name/issues", "https://github.com/login?return_to=/owner/name/issues/new", "javascript:alert(1)", "", null, undefined, "https://github.com:444/o/n/issues/new",
  ]) assert.equal(publicAddress(wrong), null, String(wrong));
});

/* The picture */

test("a picture is written anew with at most 1920 px and 1 MB", async () => {
  const tried = [];
  const writer = (bytes) => async ({ width, height }, quality) => {
    tried.push([width, height, quality]);
    return { size: Math.round(width * height * quality * bytes) };
  };
  const small = await fitPicture({ width: 800, height: 600 }, writer(.1));
  assert.deepEqual([small.width, small.height, tried.length], [800, 600, 1], "a small one is never made larger");
  assert.deepEqual(await fitPicture({ width: 3840, height: 2160 }, writer(.1)).then(({ width, height }) => [width, height]), [1920, 1080]);
  assert.deepEqual(await fitPicture({ width: 10, height: 50_000 }, writer(.1)).then(({ width, height }) => [width, height]), [1, 1920]);
  const heavy = await fitPicture({ width: 3840, height: 2160 }, writer(3));
  assert.ok(heavy.blob.size <= 1_000_000 && heavy.width < 1920);
  await assert.rejects(fitPicture({ width: 100, height: 100 }, async () => null), /couldn't write/);
  await assert.rejects(fitPicture({ width: 100, height: 100 }, async () => ({ size: 2_000_000 })), /small enough/);
});

test("files that aren't pictures are refused before they are read", () => {
  assert.equal(pictureProblem({ type: "image/png", size: 5 }), "");
  for (const [type, size] of [["text/html", 5], ["image/svg+xml", 5], ["", 5], ["image/png", 0], ["image/png", 50_000_000]]) assert.notEqual(pictureProblem({ type, size }), "", type + size);
});

test("see-through parts of a picture become white, not black", () => {
  const drawn = [];
  const context = { fillRect: (...at) => drawn.push(["fill", context.fillStyle, ...at]), drawImage: (...at) => drawn.push(["picture", ...at]) };
  paint(context, "picture", { width: 30, height: 20 });
  assert.deepEqual(drawn, [["fill", "#fff", 0, 0, 30, 20], ["picture", "picture", 0, 0, 30, 20]]);
});

test("a failed update is reported in its own words, and only if the app can be at fault", () => {
  const failed = (message) => updateProblem({ state: "failed", message });
  assert.equal(failed("Could not save the new version: no space"), "Updating the app failed: Could not save the new version: no space");
  assert.equal(failed(null), "The update couldn't be installed.");
  for (const state of ["current", "available", "off", "installed"]) assert.equal(updateProblem({ state, message: "Could not save" }), "");
  // Every message of the updater: `Later` is what isn't the app's fault.
  const source = readFileSync(new URL("../src/update.rs", import.meta.url), "utf8").split("mod tests")[0];
  const messages = [...source.matchAll(/(?:Failure|Self)::(Later|Refused|Local)\(\s*(?:format!\(\s*)?"([^"]+)"/g)];
  const kinds = Map.groupBy(messages, ([, kind]) => kind);
  assert.ok(kinds.get("Later").length >= 4 && kinds.get("Refused").length >= 5 && kinds.get("Local").length >= 3);
  for (const [, kind, message] of messages) assert.equal(Boolean(failed(message)), kind !== "Later", message);
});

/* The window */

const settled = () => new Promise((resolve) => setImmediate(resolve));
const refusal = (message, code, status = 503) => Object.assign(new Error(message), { code, status });
const waiting = () => {
  let answer;
  const promise = new Promise((resolve, reject) => { answer = { resolve, reject }; });
  return { promise, ...answer };
};

/** The window with an app that makes reports as agreed, and timers that only run when told. */
function reporter({ community = "Hauliers", missions = [{ id: "m1", title: "Junior" }, { id: "m2", title: "Senior" }], storage = null, screen = "missions", planner } = {}) {
  const dialog = pageWith("feedback-dialog");
  dialog.open = false;
  dialog.dataset = {};
  const known = new Map();
  let number = 0;
  const app = {
    dialog, calls: [], sent: [], said: [], saved: [], ways: { community, public: true }, fail: null, hold: null, errors: [], shrink: async (file) => ({ blob: new Blob([file.name]), width: 10, height: 10 }),
    $: (id) => dialog.querySelector("#" + id),
    shown: () => app.$("feedback-raw-text").textContent && JSON.parse(app.$("feedback-raw-text").textContent),
    status: () => app.$("feedback-status").textContent,
    press(id, { from = "click" } = {}) {
      const node = app.$(id);
      node.focus();
      if (from === "pointer") node.dispatchEvent(new Event("pointerdown"));
      node.click();
      return settled();
    },
    write(text, id = "feedback-what") {
      app.$(id).value = text;
      app.$(id).dispatchEvent(new Event("input"));
    },
    choose(id, value) {
      const node = app.$(id);
      if (typeof value === "boolean") node.checked = value;
      else node.value = value;
      node.dispatchEvent(new Event("change"));
      return settled();
    },
    async pause(time = 400) {
      mock.timers.tick(time);
      await settled();
    },
    /** What the app forgets when it is started again. */
    restart: () => known.clear(),
    paste(file, target = app.$("feedback-title")) {
      const event = Object.assign(new Event("paste", { cancelable: true }), { clipboardData: { files: file ? [file] : [], getData: () => "" } });
      Object.defineProperty(event, "target", { value: target });
      dialog.dispatchEvent(event);
      return settled();
    },
  };
  const call = async (path, method = "GET", body) => {
    app.calls.push([path, body]);
    const { fail, hold } = app;
    if (hold) await hold.promise;
    if (path === "/draft") {
      if (fail) throw fail;
      const report = {
        format: 1, id: "report-" + String(++number).padStart(12, "0"), kind: body.kind, what: body.what, expected: body.expected, app: { version: "0.12.0", system: "linux", device: body.device, browser: body.browser },
        screen: body.screen, ship: body.ship, fingerprint: null, mission: body.mission ? { title: missions.find(({ id }) => id === body.mission).title } : null,
        plan: body.with.plan ? { missions: [] } : null, errors: body.with.errors ? body.errors : [], log: body.with.log ? { contract: "c", lines: ["line"] } : null, from: body.with.from ? "Ada" : null,
      };
      known.set(report.id, report);
      return structuredClone({ report, ways: app.ways, left_out: app.cut });
    }
    const id = path === "/send" ? body.id : path.split("/")[1];
    if (!known.has(id)) throw refusal("Not here", "not_found", 404);
    if (path === "/send") {
      app.sent.push({ report: known.get(id), screenshot: body.screenshot });
      if (fail) throw fail;
      return { sent: true };
    }
    return { url: app.address ?? "https://github.com/owner/name/issues/new?title=T&body=" + encodeURIComponent(known.get(id).what) };
  };
  Object.assign(app, createFeedback({
    dialog, call, storage, device: "computer", browser: "Test", screen: () => screen, memory: { list: () => app.errors }, shrink: (file) => app.shrink(file), encode: async (blob) => "data:" + await blob.text(),
    planner: planner ?? (() => ({ plan: { start: "north", missions }, missions, ship: "Hermes", placeName: () => "", announce: (text, action) => app.said.push([text, action]) })),
    save: async (id) => {
      if (app.fail) throw app.fail;
      if (!known.has(id)) throw refusal("Not here", "not_found", 404);
      app.saved.push(known.get(id));
    },
  }));
  return app;
}

const screen = (name, run) => test(name, async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    await run();
  } finally {
    mock.timers.reset();
  }
});

screen("from a mission it takes two presses, and what was shown is what is sent", async () => {
  const app = reporter();
  app.open({ kind: "mission", mission: "m2", what: "The planner couldn't place 1 pickup." });
  await settled();
  const shown = app.shown();
  assert.deepEqual([shown.kind, shown.mission.title, shown.what, shown.ship], ["mission", "Senior", "The planner couldn't place 1 pickup.", "Hermes"]);
  assert.match(app.$("feedback-who").textContent, /Only the people who look after Star Map Companion for Hauliers/);
  assert.equal(app.$("feedback-send").textContent, "Send privately");
  await app.press("feedback-send", { from: "pointer" });
  assert.deepEqual(app.sent, [{ report: shown, screenshot: null }]);
  assert.equal(document.activeElement, app.$("feedback-title"), "Enter pressed twice doesn't do anything else");
  assert.match(app.$("feedback-sent").textContent, /was sent to the people who look after Star Map Companion for Hauliers.*no answer comes back/s);
});

screen("nothing is asked while the player types, and nothing at all by itself", async () => {
  const app = reporter();
  app.open();
  await app.pause(60_000);
  assert.equal(app.calls.length, 0, "there is nothing to report yet");
  for (const text of ["T", "Th", "The"]) {
    app.write(text);
    await app.pause(300);
  }
  assert.equal(app.calls.length, 0);
  await app.pause();
  assert.equal(app.calls.length, 1);
  await app.choose("feedback-what", "The");
  await app.pause(600_000);
  assert.equal(app.calls.length, 1);
  const slow = app.hold = waiting();
  app.write("The end");
  await app.pause();
  await app.choose("feedback-what", "The end");
  slow.resolve();
  await settled();
  assert.equal(app.calls.length, 2, "leaving the field doesn't ask for the same again");
});

screen("a report that changed since it was shown isn't sent", async () => {
  const app = reporter();
  app.open();
  app.write("One");
  await app.pause();
  app.write("Two");
  assert.equal(app.$("feedback-send").getAttribute("aria-disabled"), "true");
  assert.equal(app.$("feedback-shown").getAttribute("data-old"), "true");
  // The field is left with the same press, so the new report comes before the press is over.
  app.$("feedback-send").dispatchEvent(new Event("pointerdown"));
  await app.choose("feedback-what", "Two");
  assert.equal(app.shown().what, "Two");
  await app.press("feedback-send");
  assert.equal(app.sent.length, 0);
  assert.match(app.status(), /Check it, then press the button again/);
  await app.press("feedback-send", { from: "pointer" });
  assert.deepEqual(app.sent.map(({ report }) => report.what), ["Two"]);
});

screen("a slow answer to an older report is dropped", async () => {
  const app = reporter();
  app.open();
  const slow = app.hold = waiting();
  app.write("Old");
  await app.pause();
  app.hold = null;
  app.write("New");
  await app.pause();
  assert.equal(app.shown().what, "New");
  slow.resolve();
  await settled();
  assert.equal(app.shown().what, "New");
  await app.press("feedback-send");
  assert.deepEqual(app.sent.map(({ report }) => report.what), ["New"]);
});

screen("two quick presses send once, and nothing changes meanwhile", async () => {
  const app = reporter();
  app.open({ what: "Once" });
  await settled();
  const hold = app.hold = waiting();
  void app.press("feedback-send");
  assert.equal(app.$("feedback-fields").inert, true);
  void app.press("feedback-send");
  void app.press("feedback-public");
  void app.press("feedback-file");
  hold.resolve();
  await settled();
  await settled();
  assert.equal(app.sent.length, 1);
  assert.equal(app.calls.filter(([path]) => path !== "/draft").length, 1);
  assert.equal(app.$("feedback-fields").inert, false);
});

screen("after a failed send the same report goes out again, also from the reopened window", async () => {
  const app = reporter();
  app.open();
  app.write("Lost");
  await app.pause();
  app.fail = refusal("The community can't be reached.", "unreachable");
  await app.press("feedback-send");
  assert.match(app.status(), /^The community can't be reached\. .*can't arrive twice.*save it as a file/);
  app.dialog.close();
  app.errors = [{ at: 1, text: "New" }];
  app.open();
  await settled();
  assert.equal(app.$("feedback-kept").hidden, false);
  app.fail = null;
  await app.press("feedback-send");
  assert.equal(app.sent.length, 2);
  assert.deepEqual(app.sent[1], app.sent[0]);
});

screen("a refusal that won't go away isn't called a reason to try again", async () => {
  const app = reporter();
  app.open({ what: "Many" });
  await settled();
  app.fail = refusal("You sent 10 reports today.", "rate_limited", 429);
  await app.press("feedback-send");
  assert.equal(app.status(), "You sent 10 reports today.");
});

screen("a report that the app has forgotten is made and shown again before it is sent", async () => {
  const app = reporter();
  app.open({ what: "Again" });
  await settled();
  const { id } = app.shown();
  app.restart();
  await app.press("feedback-send");
  await settled();
  assert.equal(app.sent.length, 0);
  assert.notEqual(app.shown().id, id);
  assert.match(app.status(), /Check it, then press the button again/);
  await app.press("feedback-send");
  assert.deepEqual(app.sent.map(({ report }) => report.id), [app.sent[0].report.id]);
});

screen("the public way shows its text and a warning first, and never opens by itself", async () => {
  const app = reporter();
  const link = () => app.$("feedback-public-link").getAttribute("href");
  app.open({ what: "Secret?" });
  await settled();
  assert.equal(app.$("feedback-others").contains(app.$("feedback-public")), true, "apart from the private way");
  await app.press("feedback-public");
  assert.deepEqual([app.$("feedback-write").hidden, app.$("feedback-public-step").hidden], [true, false]);
  assert.match(app.$("feedback-public-step").textContent, /Everybody on the internet can read this/);
  assert.equal(app.$("feedback-public-text").textContent, "T\n\nSecret?");
  assert.equal(document.activeElement, app.$("feedback-title"));
  assert.match(link(), /^https:\/\/github\.com\/owner\/name\/issues\/new\?/);
  assert.equal(app.sent.length, 0);
  await app.press("feedback-back");
  assert.equal(link(), null);
  app.address = "https://evil.example/issues/new";
  await app.press("feedback-public");
  assert.deepEqual([link(), app.$("feedback-public-step").hidden], [null, true]);
  assert.match(app.status(), /isn't opened/);
  // Closed there, it opens with the fields again.
  app.address = undefined;
  await app.press("feedback-public");
  app.dialog.close();
  app.open();
  assert.deepEqual([link(), app.$("feedback-write").hidden], [null, false]);
});

screen("the player is told when something was too long for the report", async () => {
  const app = reporter();
  app.open({ what: "Where" });
  await settled();
  const note = () => app.$("feedback-shown-note").textContent;
  assert.match(note(), /leave out\.$/);
  app.cut = ["The plan is very long, so a part of it is left out."];
  app.write("Where to");
  await app.pause();
  assert.match(note(), /This is the whole report\..* The plan is very long, so a part of it is left out\.$/);
});

screen("the ways are never mixed up when a community comes or goes", async () => {
  const app = reporter();
  app.open({ what: "Where" });
  await settled();
  app.ways = { community: null, public: true };
  app.$("feedback-send").focus();
  app.write("Where to");
  await app.pause();
  assert.equal(app.$("feedback-send").hidden, true);
  assert.equal(document.activeElement, app.$("feedback-title"), "the keyboard isn't left on what takes the button's place");
  assert.match(app.$("feedback-who").textContent, /public page on GitHub/);
  await app.press("feedback-send");
  assert.equal(app.sent.length, 0);
  app.ways = { community: null, public: false };
  app.write("Nowhere");
  await app.pause();
  assert.deepEqual([app.$("feedback-public").hidden, app.$("feedback-file").hidden], [true, false]);
  await app.press("feedback-file");
  assert.deepEqual(app.saved, [app.shown()]);
});

screen("each piece can be left out, and the player's name goes along only if they ask for it", async () => {
  const app = reporter();
  app.errors = [{ at: 1, text: "Oh" }];
  app.open({ mission: "m1", what: "All" });
  await settled();
  assert.deepEqual([app.shown().plan, app.shown().log.lines, app.shown().errors.length, app.shown().from], [{ missions: [] }, ["line"], 1, null]);
  for (const piece of ["plan", "log", "errors"]) await app.choose("feedback-with-" + piece, false);
  await app.choose("feedback-mission", "");
  const { plan, log, errors, ship, mission } = app.shown();
  assert.deepEqual([plan, log, errors, ship, mission], [null, null, [], null, null]);
  assert.equal(app.calls.at(-1)[1].plan, null, "it doesn't even reach the app");
  await app.choose("feedback-with-from", true);
  assert.equal(app.shown().from, "Ada");
  await app.choose("feedback-kind", "idea");
  assert.equal(app.shown().expected, null);
  await app.press("feedback-send");
  assert.match(app.$("feedback-sent").textContent, /it is from you/);
});

screen("typed text stays until it is sent, even if another report is begun or the page is loaded again", async () => {
  const kept = new Map();
  const storage = { getItem: (key) => kept.get(key) ?? null, setItem: (key, value) => kept.set(key, value), removeItem: (key) => kept.delete(key) };
  const app = reporter({ storage });
  app.open({ mission: "m1", what: "Filled in" });
  await settled();
  app.dialog.close();
  app.open({ mission: "m2", what: "Another" });
  assert.deepEqual([app.$("feedback-what").value, app.$("feedback-kept").hidden], ["Another", true], "nobody has touched the first one");
  app.write("My own words");
  app.dialog.close();
  app.open({ mission: "m1", what: "Third" });
  assert.deepEqual([app.$("feedback-what").value, app.$("feedback-mission").value, app.$("feedback-kept").hidden], ["My own words", "m2", false]);
  const loaded = reporter({ storage });
  loaded.open();
  await settled();
  assert.deepEqual([loaded.shown().what, loaded.shown().mission.title], ["My own words", "Senior"]);
  await loaded.press("feedback-send");
  assert.equal(kept.size, 0);
  loaded.dialog.close();
  loaded.open();
  assert.deepEqual([loaded.$("feedback-what").value, loaded.$("feedback-kept").hidden], ["", true]);
  await app.press("feedback-new");
  assert.deepEqual([app.$("feedback-what").value, app.$("feedback-mission").value], ["Third", "m1"], "what was asked for");
});

screen("it works when the planner doesn't", async () => {
  for (const planner of [() => null, () => ({}), () => ({ plan: { missions: "odd" }, missions: [] })]) {
    const app = reporter({ planner, screen: "start" });
    app.open();
    app.write("Nothing there");
    await app.pause();
    await app.press("feedback-send");
    assert.deepEqual([app.sent.length, app.sent[0].report.kind, app.sent[0].report.mission], [1, "other", null]);
  }
});

screen("without the app it says so, keeps the text, and goes on once the app is back", async () => {
  const app = reporter();
  app.fail = refusal("Star Map Companion isn't running.", "app_offline", undefined);
  app.open();
  app.write("Help");
  await app.pause();
  assert.equal(app.status(), "Star Map Companion isn't running.");
  app.fail = null;
  await app.press("feedback-send");
  assert.equal(app.sent.length, 0);
  assert.match(app.status(), /Check it/);
  await app.press("feedback-send");
  assert.equal(app.sent[0].report.what, "Help");
});

screen("an empty report asks for words", async () => {
  const app = reporter();
  app.open();
  await app.press("feedback-send");
  assert.equal(app.status(), "Write what happened first.");
  assert.equal(document.activeElement, app.$("feedback-what"));
  app.write("   ");
  await app.pause();
  await app.press("feedback-send");
  assert.equal(app.calls.length, 0);
});

screen("the picture that is shown is the one that is sent", async () => {
  const app = reporter();
  app.open({ what: "Look" });
  await settled();
  // The first one takes longer than the second.
  const slow = waiting();
  const quick = app.shrink;
  app.shrink = async (file) => {
    await slow.promise;
    return quick(file);
  };
  await app.paste({ type: "image/png", name: "first" });
  await app.press("feedback-send");
  assert.equal(app.sent.length, 0);
  assert.match(app.status(), /still being read/);
  app.shrink = quick;
  await app.paste({ type: "image/png", name: "second" });
  slow.resolve();
  await settled();
  assert.equal(app.$("feedback-picture").hidden, false);
  app.fail = refusal("No answer.", "too_slow");
  await app.press("feedback-send");
  assert.deepEqual(app.sent[0].screenshot, { type: "image/jpeg", data: "data:second" });
  // That may have arrived, so without its picture it is another report.
  app.fail = null;
  await app.press("feedback-unpick");
  await app.press("feedback-send");
  assert.equal(app.sent[1].screenshot, null);
  assert.notEqual(app.sent[1].report.id, app.sent[0].report.id);
});

screen("a picture that can't be read changes nothing, and pasted words stay words", async () => {
  const app = reporter();
  app.open({ what: "Look" });
  await settled();
  app.shrink = async () => { throw new Error("That picture can't be read. It may be broken."); };
  await app.paste({ type: "image/png", name: "broken" });
  assert.match(app.status(), /can't be read/);
  assert.equal(app.$("feedback-picture").hidden, true);
  await app.paste(null);
  await app.press("feedback-send");
  assert.equal(app.sent[0].screenshot, null);
});

screen("a window that was closed while sending tells how it went", async () => {
  for (const [fail, said] of [[null, "Your report was sent. Thank you."], [refusal("No.", "unreachable"), "Your report wasn't sent yet."]]) {
    const app = reporter();
    app.open();
    app.write("Bye");
    await app.pause();
    const hold = app.hold = waiting();
    app.fail = fail;
    void app.press("feedback-send");
    app.dialog.close();
    hold.resolve();
    await settled();
    assert.deepEqual(app.said.map(([text]) => text), [said]);
    app.said[0][1]?.();
    assert.equal(app.dialog.open, Boolean(fail), "it can be opened again to try once more");
    assert.equal(app.$("feedback-what").value, fail ? "Bye" : "");
  }
});

const store = () => {
  const kept = new Map();
  return { getItem: (key) => kept.get(key) ?? null, setItem: (key, value) => kept.set(key, value), removeItem: (key) => kept.delete(key), size: () => kept.size };
};
const note = (app) => app.$("feedback-kept").hidden ? null : app.$("feedback-kept-text").textContent;

screen("what a button filled in stays too, until the player comes from another one", async () => {
  const storage = store();
  const app = reporter({ storage });
  const first = { kind: "mission", mission: "m2", what: "Couldn't place 1 pickup." };
  const shown = (it = app) => [it.$("feedback-what").value, it.$("feedback-mission").value];
  app.open(first);
  await settled();
  app.dialog.close();
  app.open();
  await settled();
  assert.deepEqual(shown(), [first.what, "m2"], "closed by accident");
  assert.match(note(app), /haven't sent this report yet/);
  const loaded = reporter({ storage });
  loaded.open();
  assert.deepEqual(shown(loaded), [first.what, "m2"], "the page was loaded again");
  app.dialog.close();
  app.open({ ...first });
  assert.deepEqual([...shown(), note(app)], [first.what, "m2", null], "the same button, nothing to explain");
  app.dialog.close();
  // Once it was tried, another button doesn't take it away without a word.
  app.open(first);
  await settled();
  const hold = app.hold = waiting();
  app.fail = refusal("No.", "unreachable");
  void app.press("feedback-send");
  app.dialog.close();
  hold.resolve();
  await settled();
  app.said.at(-1)[1]();
  assert.deepEqual(shown(), [first.what, "m2"], "through Open it");
  app.dialog.close();
  app.open({ mission: "m1", what: "Another" });
  assert.deepEqual(shown(), [first.what, "m2"]);
  assert.match(note(app), /earlier report/);
  assert.equal(app.dialog.getAttribute("aria-describedby"), "feedback-kept-text", "a screen reader says it with the window");
  assert.equal(app.$("feedback-new").textContent, "Begin the new report instead");
  app.fail = app.hold = null;
  await app.press("feedback-new");
  assert.deepEqual([...shown(), note(app), app.dialog.getAttribute("aria-describedby")], ["Another", "m1", null, null]);
});

screen("the report goes on from where it was after the page is loaded again", async () => {
  const storage = store();
  const app = reporter({ storage });
  app.errors = [{ at: 1, text: "Oh" }];
  app.open({ mission: "m1" });
  app.write("Mine");
  await app.pause();
  for (const [piece, is] of [["plan", false], ["log", false], ["from", true]]) await app.choose("feedback-with-" + piece, is);
  await app.paste({ type: "image/png", name: "shot" });
  const loaded = reporter({ storage });
  loaded.errors = app.errors;
  loaded.open();
  await settled();
  assert.deepEqual(["plan", "log", "errors", "from"].map((piece) => loaded.$("feedback-with-" + piece).checked), [false, false, true, true]);
  assert.deepEqual([loaded.shown().plan, loaded.shown().log, loaded.shown().from], [null, null, "Ada"]);
  assert.match(note(loaded), /picture is gone.*Add it again/);
  assert.doesNotMatch(note(loaded), /may have arrived/);
  // What was unticked stays so, whatever it is about.
  await loaded.choose("feedback-kind", "route");
  assert.equal(loaded.$("feedback-with-plan").checked, false);
  loaded.dialog.close();
  loaded.open();
  assert.match(note(loaded), /picture is gone/, "until there is one");
  await loaded.paste({ type: "image/png", name: "shot" });
  assert.doesNotMatch(note(loaded), /picture/);
  loaded.fail = refusal("No.", "too_slow");
  await loaded.press("feedback-send");
  const third = reporter({ storage });
  third.open();
  assert.match(note(third), /may have arrived already.*picture is gone/);
  third.fail = null;
  await settled();
  await third.press("feedback-send");
  assert.equal(storage.size(), 0);
});

screen("a community that can't be reached is still the first way", async () => {
  const app = reporter();
  app.ways = { community: "Hauliers", state: "unknown", public: true };
  app.open({ what: "Down" });
  await settled();
  assert.match(app.$("feedback-who").textContent, /can't be reached right now.*is kept.*try again/);
  assert.deepEqual([app.$("feedback-send").hidden, app.$("feedback-send").textContent, app.$("feedback-public").className], [false, "Send privately", "button"]);
  assert.equal(app.$("feedback-others").contains(app.$("feedback-public")), true);
  app.fail = refusal("Your community can't be reached.", "unreachable");
  await app.press("feedback-send");
  assert.match(app.status(), /Press the button to try again/);
  app.fail = null;
  await app.press("feedback-send");
  assert.equal(app.sent.length, 2);
  assert.equal(app.$("feedback-sent").hidden, false);
});

screen("a window that is opened again asks again for the community, unless the report may have arrived", async () => {
  for (const before of [{ community: null, state: "none", public: true }, { community: "Hauliers", state: "unknown", public: true }]) {
    const app = reporter();
    app.ways = before;
    app.open();
    app.write("Later");
    await app.pause();
    app.dialog.close();
    app.ways = { community: "Hauliers", state: "takes", public: true };
    app.open();
    assert.equal(app.$("feedback-public").getAttribute("aria-disabled"), "true", "not while the ways can change");
    await settled();
    assert.match(app.$("feedback-who").textContent, /Only the people who look after/);
    await app.press("feedback-send");
    assert.equal(app.sent.length, 1);
  }
  const app = reporter();
  app.ways = { community: "Hauliers", state: "unknown", public: true };
  app.open({ what: "Tried" });
  await settled();
  const { id } = app.shown();
  app.fail = refusal("No answer.", "too_slow");
  await app.press("feedback-send");
  app.dialog.close();
  app.fail = null;
  app.open();
  await settled();
  assert.equal(app.shown().id, id);
});

screen("the player is told why a report can't be sent privately any more", async () => {
  const app = reporter();
  app.open({ what: "Gone" });
  await settled();
  app.restart();
  app.ways = { community: null, state: "none", public: true };
  await app.press("feedback-send");
  await settled();
  assert.equal(app.$("feedback-send").hidden, true);
  assert.match(app.status(), /^This can't be sent privately any more, because you aren't signed in to a community that takes reports now\. Save it as a file, or report it in public\.$/);
  // The button that was pressed is still there.
  app.restart();
  await app.press("feedback-file");
  await settled();
  assert.match(app.status(), /press the button again/);
  assert.equal(app.saved.length, 0);
  // The same when the text was changed right before.
  const other = reporter();
  other.open({ what: "One" });
  await settled();
  other.ways = { community: null, state: "none", public: false };
  other.write("Two");
  await other.press("feedback-send");
  await settled();
  assert.match(other.status(), /can't be sent privately any more.*Save it as a file\.$/);
});

screen("a closed window also tells of a report that has to be made again", async () => {
  const app = reporter();
  app.open({ what: "Bye" });
  await settled();
  app.restart();
  void app.press("feedback-send");
  app.dialog.close();
  await settled();
  await settled();
  assert.deepEqual(app.said.map(([text]) => text), ["Your report wasn't sent yet."]);
});

screen("the game changes the plan, but not a report about it", async () => {
  const missions = [{ id: "m1", title: "Junior", log: {} }, { id: "m2", title: "Senior", log: {} }];
  const plan = { start: "north", missions };
  const app = reporter({ missions, planner: () => ({ plan, missions, ship: "Hermes", placeName: () => "" }) });
  app.open({ mission: "m1", what: "Wrong order" });
  await settled();
  app.fail = refusal("No answer.", "too_slow");
  await app.press("feedback-send");
  // The follower of the log writes into the same objects.
  missions[0].log.ended = "complete";
  plan.start = "south";
  app.fail = null;
  await app.press("feedback-send");
  assert.equal(app.sent.length, 2, "without another check, as nothing was changed by the player");
  assert.equal(app.sent[1].report.id, app.sent[0].report.id);
});

screen("the public way says when the file to attach has the player's name", async () => {
  const app = reporter();
  app.open({ what: "Who" });
  await settled();
  await app.press("feedback-public");
  assert.match(app.$("feedback-public-missing").textContent, /save the report as a file, and attach that/);
  assert.equal(app.$("feedback-public-name").hidden, true);
  await app.press("feedback-back");
  await app.choose("feedback-with-from", true);
  await app.press("feedback-public");
  assert.equal(app.$("feedback-public-name").hidden, false);
  assert.match(app.$("feedback-public-name").textContent, /has your name in it/);
});

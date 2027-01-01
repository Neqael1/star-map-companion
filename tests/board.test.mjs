import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test, { mock } from "node:test";
import { changePage, createAside, createBoard } from "../web/board.js";
import { element, pageWith } from "./small-dom.mjs";

const hulls = [
  { id: "hammerhead", name: "Aegis Hammerhead", manufacturer: "Aegis", classes: ["AEGS_Hammerhead"], model: "/models/hammerhead.glb", shield: "quadrant" },
  { id: "cutter", name: "Drake Cutter", manufacturer: "Drake", classes: ["DRAK_Cutter"], model: "/models/cutter.glb", shield: "bubble" },
  { id: "cyclone", name: "Tumbril Cyclone", manufacturer: "Tumbril", classes: ["TMBL_Cyclone"], model: "/models/cyclone.glb", shield: null },
];
const flying = (vehicle, player) => ({
  vehicle: { name: "Aegis Hammerhead", class: "AEGS_Hammerhead", kind: "ship", health: 87, shields: { level: 70, faces: [100, 80, 0, 45] }, warnings: [], landed: false, mode: "scm", ...vehicle },
  player: { health: 100, oxygen: 98, hunger: 60, thirst: 55, condition: "up", seat: "pilot", ...player },
});
const member = (id, state = null, extra = {}) => ({ id, name: id.toUpperCase(), online: true, me: id === "me", leader: false, squad: null, card: state ? { ship: { id: "cutter", name: "Drake Cutter" }, state, at: 1000 } : null, vitals: null, ...extra });
const party = (...members) => ({ cards: true, squads: [{ id: "s1", name: "Alpha" }], members: [member("me"), ...members] });

const memory = (kept = new Map()) => ({ kept, getItem: (key) => kept.get(key) ?? null, setItem: (key, value) => void kept.set(key, value) });
/** What was asked for is done once everything that was waiting has run. Nothing here waits for a clock. */
const settled = () => new Promise((resolve) => setImmediate(resolve));

/** The board as the page has it, with an app that answers a question once there is something new, and timers that only run when told. */
async function board(first, { paired = false, storage = memory(), shown = true, stageFails = false, hullsFail = false, cargoShip = () => null, loads = async () => {} } = {}) {
  const root = pageWith("status-board");
  const page = {
    root, storage, gap: shown ? 150 : 2000, revision: 1, now: { revision: 1, game: "live", me: null, party: null, card: null, shared_telemetry: false, ...first }, waiting: [], asked: [], puts: [], said: [], trouble: null, opened: 0, alone: false, shared: null, tiles: [], paused: null, down: false, silent: false, hullsFail, locks: 0, rechecks: 0, aside: "",
    $: (id) => root.querySelector("#" + id),
    text: (id) => root.querySelector("#" + id).textContent,
    visible: (id) => root.querySelector("#" + id).getClientRects().length > 0,
    state: (id) => page.$("board-states").children.find(({ dataset }) => dataset.state === id),
    pressed: () => page.$("board-states").children.filter((node) => node.getAttribute("aria-pressed") === "true").map(({ dataset }) => dataset.state),
    names: () => page.$("board-tiles").children.map((tile) => tile.querySelector("h4").textContent),
    tile: (name) => page.$("board-tiles").children.find((tile) => tile.querySelector("h4").textContent === name),
    /** The app has something new. */
    async see(change) {
      await page.wait(page.gap); // It doesn't ask again at once.
      page.now = { ...page.now, ...change, revision: ++page.revision };
      for (const { answer } of page.waiting.splice(0)) answer(structuredClone(page.now));
      if (!shown) await page.wait(page.gap); // Then nothing waits for it.
      await page.loaded();
    },
    /** The holograms come one after the other. */
    async loaded() {
      for (let i = 0; i < 6; i++) await page.wait(1);
    },
    async wait(ms) {
      mock.timers.tick(ms);
      await settled();
    },
    async press(id) {
      page.state(id).click();
      await settled();
    },
  };
  Object.assign(document, { documentElement: { requestFullscreen: async () => { document.fullscreenElement = document.documentElement; } }, fullscreenElement: null,
    exitFullscreen: async () => { document.fullscreenElement = null; }, querySelector: () => null });
  globalThis.window = globalThis;
  globalThis.innerHeight = 800;
  Object.defineProperty(globalThis, "navigator", { configurable: true, value: { wakeLock: { async request() {
    page.locks += 1;
    return Object.assign(new EventTarget(), { async release() { page.locks -= 1; } });
  } } } });
  const stage = {
    add(canvas, options) {
      const tile = { options, states: [], removed: false, ready: loads(options.model), update: (state) => tile.states.push(state), hit() {}, remove: () => tile.removed = true };
      page.tiles.push(tile);
      return tile;
    },
    pause: () => page.paused = true, resume: () => page.paused = false,
  };
  page.board = createBoard({
    root, storage, paired, cargoShip,
    ask(path, { method = "GET", body, signal } = {}) {
      if (path === "/api/hulls") return page.hullsFail ? Promise.reject(new Error("gone")) : Promise.resolve({ hulls });
      if (method === "PUT") {
        const { promise, resolve, reject } = Promise.withResolvers();
        page.puts.push({ path, body, async answer(board = null) { resolve(board); await settled(); }, async fail(text, status = 409) { reject(Object.assign(new Error(text), { status })); await settled(); } });
        signal?.addEventListener("abort", () => reject(new Error("aborted")));
        return promise;
      }
      page.asked.push(path);
      if (page.down) return Promise.reject(Object.assign(new Error("gone"), { status: page.status }));
      if (page.silent) return new Promise((_, fail) => signal.addEventListener("abort", () => fail(new Error("aborted"))));
      if (path !== "/api/board?after=" + page.revision) return Promise.resolve(structuredClone(page.now));
      return new Promise((answer, fail) => {
        page.waiting.push({ answer });
        // Without news, it says so after a while.
        setTimeout(() => {
          if (page.silent) return;
          page.waiting = page.waiting.filter((one) => one.answer !== answer);
          answer(structuredClone(page.now));
        }, 5000);
        signal.addEventListener("abort", () => {
          page.waiting = page.waiting.filter((one) => one.answer !== answer);
          fail(new Error("aborted"));
        });
      });
    },
    loadStage: async () => { if (stageFails) throw new Error("no hologram"); return stage; },
    announce: (news) => page.said.push({ ...news, now: news.text, text: typeof news.text === "function" ? news.text() : news.text }), recheck: () => page.rechecks++, aside: (text) => page.aside = text,
    open: async () => { page.opened++; await page.opening; }, trouble: (number) => page.trouble = number,
    connectGame: () => page.opened = "game", openCommunity: () => page.opened = "community",
    aloneChanged: (on) => page.alone = on, sharedChanged: (on) => page.shared = on,
  });
  page.board.show(shown);
  await settled();
  await page.loaded();
  return page;
}

/** With timers of its own, so that no page goes on asking after its test. */
const screen = (name, run) => test(name, async (context) => {
  mock.timers.enable({ apis: ["setTimeout", "setInterval", "Date"], now: 2_000_000 });
  mock.method(console, "error", () => {});
  context.after(() => {
    document.hidden = true;
    document.dispatchEvent(new Event("visibilitychange"));
    mock.timers.reset();
    mock.restoreAll();
  });
  await run(context);
});

screen("the player's ship is shown with every side of its shield, in words and as a hologram", async () => {
  const page = await board({ me: flying({ warnings: ["missile"], decoys: 40, weapons: { ready: 5, total: 6 } }) });
  assert.equal(page.text("board-ship-name"), "Aegis Hammerhead");
  assert.equal(page.text("board-flight"), "SCM mode");
  assert.equal(page.text("board-warnings"), "Missile incoming");
  assert.deepEqual(page.$("board-shields").children.map((box) => box.textContent), ["Front100%", "Back80%", "Left0%", "Right45%", "Hull87%"]);
  assert.equal(page.text("board-stores"), "Weapons ready5 of 6Decoys40");
  assert.equal(page.text("board-vitals"), "Health100%Oxygen98%");
  const [ship] = page.tiles;
  assert.deepEqual(ship.options, { model: "/models/hammerhead.glb", layout: "quadrant", detail: "large", interactive: true });
  assert.deepEqual(ship.states.at(-1), { health: 87, faces: [100, 80, 0, 45], warnings: ["missile"], tone: "ok" });

  const left = page.$("board-shields").children[2];
  await page.see({ me: flying({ shields: { level: 70, faces: [100, 80, 60, 45] } }) });
  assert.equal(page.$("board-shields").children[2], left, "the numbers change in their place");
  assert.equal(left.textContent, "Left60%");
  assert.equal(page.tiles.length, 1);
  await page.see({ me: flying({ shields: { level: 70, faces: [70] } }) });
  assert.deepEqual([page.tiles.length, page.tiles.at(-1).options.layout], [2, "bubble"], "the game knows better than the list of hulls");
  await page.see({ me: flying({ name: "Drake Cutter", class: "DRAK_Cutter", shields: { level: 50, faces: [50] }, health: null }) });
  assert.deepEqual(page.$("board-shields").children.map((box) => box.textContent), ["Shield50%", "HullNot known"]);
  assert.equal(ship.removed, true);
  assert.deepEqual([page.tiles[2].options.model, page.tiles[2].options.layout], ["/models/cutter.glb", "bubble"]);
});

screen("a ship without a hologram has a plain shape and its numbers, and a ground vehicle says what isn't told", async () => {
  const page = await board({ me: flying({ name: "Nova", class: "XX_Nova" }) });
  assert.equal(page.tiles[0].options.model, null);
  assert.match(page.text("board-untold"), /no hologram/);
  assert.equal(page.visible("board-shields"), true);
  await page.see({ me: flying({ name: "Tumbril Cyclone", class: "TMBL_Cyclone", kind: "ground", health: null, shields: null }) });
  assert.match(page.text("board-untold"), /ground vehicles/);
  assert.equal(page.visible("board-shields"), false);
  assert.equal(page.tiles[1].states.at(-1).faces, null);
});

screen("the board works where no hologram can be drawn", async () => {
  const page = await board({ me: flying(), party: party(member("a", "ready")) }, { stageFails: true });
  assert.equal(page.text("board-ship-name"), "Aegis Hammerhead");
  assert.equal(page.visible("board-ship"), false);
  assert.deepEqual(page.names(), ["A"]);
});

screen("models are read one after the other, the player's own first, and one that doesn't come holds up nobody", async () => {
  const reads = [];
  const page = await board({ me: flying(), party: party(member("a", "ready"), member("b", "ready", { card: { ship: { id: "hammerhead", name: "Aegis Hammerhead" }, state: "ready", at: 1 } })) }, {
    loads: (model) => new Promise((done, fail) => reads.push({ model, done, fail })),
  });
  const read = () => reads.map(({ model }) => model);
  assert.deepEqual(read(), ["/models/hammerhead.glb"]);
  await page.see({ me: flying({ health: 50 }) });
  assert.equal(page.tiles[0].states.at(-1).health, 50, "it is kept up to date all the same");
  reads[0].fail(new Error("no model"));
  await page.loaded();
  assert.deepEqual(read().slice(1), ["/models/cutter.glb"]);
  // Somebody has gone, and somebody else changed, before it was their turn.
  const cyclone = (state) => member("c", state, { card: { ship: { id: "cyclone", name: "Tumbril Cyclone" }, state, at: 1 } });
  await page.see({ party: party(member("a", "ready"), cyclone("need-help")) });
  await page.see({ party: party(member("a", "ready"), cyclone("damaged")) });
  await page.wait(3000);
  await page.loaded();
  assert.deepEqual(read().slice(2), ["/models/cyclone.glb"]);
  assert.equal(page.tiles.length, 3);
  assert.equal(page.tiles[2].states[0].tone, "warning");
});

screen("a tile that can be seen gets its model before those further down", async () => {
  const reads = [];
  const ship = (id) => member(id, "ready", { card: { ship: { id, name: id }, state: "ready", at: 1 } });
  const page = await board({ me: flying(), party: party(ship("cutter"), ship("cyclone")) }, {
    loads: (model) => new Promise((done) => reads.push({ model, done })),
  });
  const place = (name) => page.tile(name).querySelector(".board-tile-ship");
  place("CUTTER").rect = { top: 900, bottom: 1000 };
  place("CYCLONE").rect = { top: 700, bottom: 820 };
  for (let i = 0; i < 2; i++) {
    reads[i].done();
    await page.loaded();
  }
  assert.deepEqual(reads.map(({ model }) => model), ["/models/hammerhead.glb", "/models/cyclone.glb", "/models/cutter.glb"]);
});

screen("a ship has the hologram of the module that was chosen for it, where the game doesn't tell", async () => {
  const asked = [];
  // The player plans with one that is a Cutter, the member chose one that is a Hammerhead.
  const page = await board({ me: flying(), party: party(member("a", "ready", { vitals: flying({ class: "AEGS_Hammerhead" }) }), member("b", null, { vitals: flying({ class: "TMBL_Cyclone" }) })) }, {
    cargoShip(vehicle, chosen) {
      asked.push([vehicle.class, chosen]);
      return chosen === undefined || chosen === "cutter" ? "cutter" : null;
    },
  });
  assert.deepEqual(asked.slice(-3), [["AEGS_Hammerhead", undefined], ["AEGS_Hammerhead", "cutter"], ["TMBL_Cyclone", null]]);
  assert.deepEqual(page.tiles.map(({ options }) => options.model), ["/models/cutter.glb", "/models/cutter.glb", "/models/cyclone.glb"]);
  assert.deepEqual(page.puts, [], "and none of it is told to the party");
});

screen("without a ship it says why, and only the computer can connect the game", async () => {
  const page = await board({ game: "off" });
  assert.equal(page.text("board-missing-title"), "The game isn't connected");
  page.$("board-connect").click();
  assert.equal(page.opened, "game");
  await page.see({ game: "live", me: { vehicle: null, player: { health: 100, condition: "up", seat: null } } });
  assert.equal(page.visible("board-connect"), false);
  assert.equal(page.visible("board-ship-words"), false);
  assert.equal(page.text("board-condition"), "", "the game doesn't say where");
  await page.see({ me: flying() });
  assert.equal(page.visible("board-missing"), false);
  await page.see({ me: null });
  assert.equal(page.tiles[0].removed, true);

  const phone = await board({ game: "off" }, { paired: true });
  assert.equal(phone.visible("board-connect"), false);
  assert.equal(phone.visible("board-community"), false);
  assert.match(phone.text("board-party-none-text"), /on your computer/);
});

screen("a member's tile shows what they chose, and pretends to know nothing else", async () => {
  const page = await board({ party: party(member("a", "ready", { squad: "s1", leader: true }), member("b", null, { online: false }), member("c", "dancing", { card: { ship: { id: "new", name: "Something New" }, state: "dancing", at: 1 } })) });
  assert.equal(page.tile("A").textContent, "ADrake CutterReady16 min agoLeader · Alpha");
  assert.equal(page.tile("B").textContent, "BNo ship chosenOffline");
  assert.equal(page.tile("C").textContent, "CSomething New", "a state and a ship from a newer app");
  assert.equal(page.names().includes("ME"), false);
  assert.equal(page.tiles.length, 2);
  for (const tile of page.tiles) assert.deepEqual([tile.states.at(-1).faces, tile.states.at(-1).health], [null, null]);
  await page.see({ party: party(member("b")) });
  assert.deepEqual(page.names(), ["B"]);
  assert.equal(page.tiles.every(({ removed }) => removed), true);
  await page.see({ party: { ...party(member("a")), cards: undefined } });
  assert.equal(page.visible("board-party-old"), true);
  assert.equal(page.visible("board-card"), false);
  assert.equal(page.tile("A").textContent, "A");
});

screen("tiles stay where they are while somebody points at them", async () => {
  const page = await board({ party: party(member("a", "ready"), member("b", "ready")) });
  const tile = page.tile("B");
  page.$("board-tiles").dispatchEvent(new Event("pointermove"));
  await page.see({ party: party(member("a", "ready"), member("b", "need-help")) });
  assert.deepEqual(page.names(), ["A", "B"]);
  assert.equal(page.text("board-trouble"), "B needs help.", "it is said above them all the same");
  await page.wait(5001);
  assert.deepEqual(page.names(), ["B", "A"]);
  assert.equal(page.tile("B"), tile);
});

screen("who needs the party is said once for each time they press it, also after a reload", async () => {
  const page = await board({ party: party(member("a", "need-help"), member("b", "damaged")) }, { shown: false });
  assert.deepEqual(page.said.map(({ text }) => text), ["A needs help."]);
  assert.equal(page.trouble, 1);
  await page.see({ party: party(member("a", "need-help"), member("b", "under-attack")) });
  assert.deepEqual(page.said.map(({ text }) => text), ["A needs help.", "B is under attack."]);
  assert.equal(page.said[0].holds(), true);
  page.said[0].said();
  page.said[0].work();
  assert.equal(page.opened, 1);

  const later = await board({ party: party(member("a", "need-help"), member("b", "under-attack")) }, { storage: page.storage, shown: false });
  assert.deepEqual(later.said.map(({ text }) => text), ["B is under attack."], "that one was never said");
  await later.see({ party: party(member("a", "need-help", { card: { ship: null, state: "need-help", at: 2000 } }), member("b", "ready")) });
  assert.deepEqual(later.said.map(({ text }) => text), ["B is under attack.", "A needs help."], "pressed again");
  assert.equal(later.said[0].holds(), false);
});

screen("what was said is looked at again with all that is new, and names only who still needs help", async () => {
  const page = await board({ party: party(member("a", "need-help"), member("b", "downed")) }, { shown: false });
  const [news] = page.said, before = page.rechecks;
  assert.match(news.text, /A.*B/);
  await page.see({ party: party(member("a", "ready"), member("b", "downed")) });
  assert.ok(page.rechecks > before);
  assert.equal(news.now(), "B is downed.");
});

screen("what an open window says can be read to its end, also if another window of the app says it too", async () => {
  const calls = party(member("a", "need-help"));
  const page = await board({ party: calls }, { shown: false });
  assert.equal(page.aside, "A needs help.");
  page.said[0].said();
  await page.see({ me: flying() });
  assert.equal(page.aside, "A needs help.");
  await page.see({ party: party(member("a", "ready")) });
  assert.equal(page.aside, "", "but not if it isn't true any more");
  await page.see({ party: calls });
  await page.wait(12_000);
  await page.see({ me: null });
  assert.equal(page.aside, "", "and not for ever");
});

screen("what is said leads to its place only once the view is there", async () => {
  const page = await board({ party: party(member("a", "need-help")) }, { shown: false });
  await page.press("ready");
  await page.puts[0].fail("No.");
  for (const [news, place, focused] of [[page.said[0], "board-party-title", "board-party-title"], [page.said[1], "board-failed", "board-again"]]) {
    const { promise, resolve } = Promise.withResolvers();
    page.opening = promise;
    page.board.show(true);
    let scrolled = 0;
    page.$(place).scrollIntoView = () => scrolled++;
    const done = news.work();
    await settled();
    assert.deepEqual([scrolled, document.activeElement === page.$(focused)], [0, false], "nothing hidden gets the focus");
    resolve();
    await done;
    assert.deepEqual([scrolled, document.activeElement === page.$(focused)], [1, true]);
  }
});

screen("a failure is told in another view, wherever its box would be, and one after the app was lost isn't sent", async () => {
  const page = await board({ party: party() }, { shown: false });
  page.root.rect = { top: 56, bottom: 580 };
  page.$("board-failed").rect = { top: 120, bottom: 200 };
  await page.press("ready");
  await page.puts[0].fail("No.");
  assert.equal(page.said.length, 1);

  const gone = await board({ party: party() });
  gone.down = true;
  await gone.wait(150);
  await gone.wait(8000);
  await gone.press("need-help");
  assert.equal(gone.puts.length, 0);
  assert.equal(gone.text("board-card-status"), "Your party wasn't told that you need help. The app can't be reached.");
});

screen("ships that couldn't be read are asked for when the app is back", async () => {
  const page = await board({ me: flying() }, { hullsFail: true });
  assert.equal(page.tiles.length, 0);
  page.hullsFail = false;
  page.down = true;
  await page.wait(150);
  await page.wait(5000);
  page.down = false;
  await page.wait(10_000);
  await page.loaded();
  assert.equal(page.tiles[0]?.options.model, "/models/hammerhead.glb");
});

screen("the player isn't told of their own trouble", async () => {
  const page = await board({ party: { ...party(), members: [member("me", "need-help")] } });
  assert.deepEqual([page.said, page.trouble], [[], 0]);
});

screen("a press tells the party at once, with the ship from the last time, and a second one takes it back", async () => {
  const storage = memory(new Map([["star-map-companion-card-ship", '{"id":"cutter","name":"Drake Cutter"}']]));
  const page = await board({ me: flying(), party: party() }, { storage });
  assert.match(page.text("board-card-seen"), /sees no ship or state of you yet\. Press a state, and it sees the Drake Cutter too\.$/);
  assert.equal(page.puts.length, 0, "nothing is told that nobody pressed");
  await page.press("need-help");
  assert.deepEqual([page.pressed(), page.state("need-help").dataset.sending, page.text("board-card-seen")], [[], "yes", "Telling your party…"], "nobody has seen it yet");
  assert.deepEqual(page.puts.map(({ path, body }) => [path, body]), [["/api/board/card", { state: "need-help" }]]);
  await page.puts[0].answer();
  assert.deepEqual(page.puts[1].body, { ship: { id: "cutter", name: "Drake Cutter" } });
  assert.deepEqual([page.pressed(), page.text("board-card-seen")], [["need-help"], "Your party sees: Need help. Telling it about your ship…"]);
  await page.puts[1].answer();
  assert.equal(page.text("board-card-seen"), "Your party sees: Drake Cutter, Need help.");
  await page.wait(1000);
  await page.press("need-help");
  assert.deepEqual([page.pressed(), page.state("need-help").dataset.sending], [["need-help"], "yes"], "the party still sees it");
  assert.deepEqual(page.puts[2].body, { state: null });
  await page.puts[2].answer();
  assert.deepEqual(page.pressed(), []);
  assert.equal(page.text("board-card-seen"), "Your party sees: Drake Cutter.");
  assert.equal(page.puts.length, 3);
});

const pickHammerhead = async (page) => {
  const field = page.$("board-picker").querySelector("input");
  field.dispatchEvent(new Event("focus"));
  field.value = "hammer";
  field.dispatchEvent(new Event("input"));
  page.$("board-picker").querySelectorAll(".location-option")[0].click();
  await settled();
};

screen("a ship that another device just chose isn't replaced by the one from the last time", async () => {
  const storage = memory(new Map([["star-map-companion-card-ship", '{"id":"cutter","name":"Drake Cutter"}']]));
  const page = await board({ party: party() }, { storage });
  await page.press("ready");
  await page.puts[0].answer({ card: { ship: { id: "hammerhead", name: "Aegis Hammerhead" }, state: "ready", at: 1 } });
  assert.equal(page.puts.length, 1);
  assert.equal(page.text("board-card-seen"), "Your party sees: Aegis Hammerhead, Ready.");

  // Nor by one that the player chose on this device meanwhile, or took off.
  for (const [work, bodies] of [[pickHammerhead, [{ state: "ready" }, { ship: { id: "hammerhead", name: "Aegis Hammerhead" } }]], [async (page) => page.$("board-no-ship").click(), [{ state: "ready" }, { ship: null }]]]) {
    const other = await board({ party: party() }, { storage: memory(new Map(storage.kept)) });
    await other.press("ready");
    await work(other);
    await other.puts[0].answer();
    await other.puts[1].answer();
    assert.deepEqual(other.puts.map(({ body }) => body), bodies);
  }
});

screen("only what the player changed is sent, and none of it is lost on the way", async () => {
  const page = await board({ party: party() });
  await pickHammerhead(page);
  await page.press("ready");
  assert.equal(page.puts.length, 1);
  assert.equal(page.text("board-card-seen"), "Telling your party…");
  await page.puts[0].answer();
  const ship = { id: "hammerhead", name: "Aegis Hammerhead" };
  assert.deepEqual(page.puts.map(({ body }) => body), [{ ship }, { state: "ready" }]);
  await page.puts[1].answer();

  // What didn't get there goes along with what came after it.
  const other = await board({ party: party() });
  await pickHammerhead(other);
  await other.press("ready");
  await other.puts[0].fail("The community can't be reached.");
  assert.deepEqual(other.puts[1].body, { ship, state: "ready" });
  await other.press("damaged");
  await other.press("ready");
  await other.puts[1].answer();
  assert.equal(other.puts.length, 2, "the party sees that already");
  assert.deepEqual(other.pressed(), ["ready"]);
  assert.equal(other.text("board-card-seen"), "Your party sees: Aegis Hammerhead, Ready.");
  await other.press("damaged");
  assert.deepEqual(other.puts[2].body, { state: "damaged" });
});

screen("the ship flown in the game is never put on the card", async () => {
  const page = await board({ me: flying(), party: party() });
  assert.doesNotMatch(page.$("board-card").textContent, /Hammerhead/);
  assert.equal(page.$("board-picker").querySelector("input").value, "");
  await page.press("ready");
  assert.deepEqual(page.puts[0].body, { state: "ready" });
  await page.puts[0].answer();
  assert.equal(page.puts.length, 1);
});

screen("what was pressed last counts, however quickly", async () => {
  const page = await board({ party: party() });
  for (const id of ["ready", "damaged", "retreating"]) await page.press(id);
  assert.equal(page.puts.length, 1);
  await page.puts[0].answer();
  assert.deepEqual(page.puts.map(({ body }) => body.state), ["ready", "retreating"]);
  assert.deepEqual([page.pressed(), page.state("retreating").dataset.sending], [["ready"], "yes"]);
  await page.puts[1].fail("You're no longer in a party.");
  assert.equal(page.text("board-card-status"), "Your party wasn't told “Retreating”. You're no longer in a party.");
  assert.deepEqual(page.pressed(), ["ready"], "what the party still sees");
});

screen("whoever presses twice, again and again or for long still calls for help", async () => {
  const page = await board({ party: party() });
  await page.press("need-help");
  await page.wait(5000);
  await page.press("need-help");
  await page.wait(1000);
  await page.puts[0].answer();
  assert.deepEqual([page.puts.length, page.pressed()], [1, ["need-help"]], "while the party is told");
  for (let i = 0; i < 4; i++) {
    await page.wait(600);
    await page.press("need-help");
  }
  // The first of these came late enough to take it back, and those after it don't count.
  assert.deepEqual(page.puts.slice(1).map(({ body }) => body), [{ state: null }]);
  const quick = await board({ party: party() });
  await quick.press("need-help");
  await quick.puts[0].answer();
  for (let i = 0; i < 4; i++) {
    await quick.wait(600);
    await quick.press("need-help");
  }
  assert.equal(quick.puts.length, 1);
  await quick.press("ready");
  assert.deepEqual(quick.puts[1].body, { state: "ready" }, "another button counts at once");
  const held = Object.assign(new Event("keydown", { cancelable: true, bubbles: true }), { key: "Enter", repeat: true });
  Object.defineProperty(held, "target", { value: quick.state("ready") });
  quick.root.dispatchEvent(held);
  assert.equal(held.defaultPrevented, true);
});

screen("a call that doesn't get there can't be missed, and is sent again", async () => {
  const page = await board({ party: party() });
  page.root.rect = { top: 56, bottom: 580 };
  page.$("board-alone").rect = { top: 64, bottom: 108 };
  page.$("board-failed").rect = { top: 120, bottom: 200 };
  await page.press("need-help");
  await page.wait(9999);
  assert.equal(page.visible("board-failed"), false);
  await page.wait(1);
  assert.equal(page.text("board-card-status"), "There was no answer. It isn't known whether your party was told that you need help.");
  assert.deepEqual([page.visible("board-failed"), page.state("need-help").dataset.sending, page.state("need-help").textContent, page.pressed()], [true, "lost", "Need helpNo answer", []]);
  assert.deepEqual([page.said, page.aside], [[], page.text("board-card-status")], "it is on the screen, unless a window is open");
  page.$("board-again").click();
  await settled();
  assert.deepEqual([page.puts[1].body, page.visible("board-failed")], [{ state: "need-help" }, false]);
  await page.puts[1].fail("Your community doesn't answer.");
  assert.equal(page.text("board-card-status"), "Your party wasn't told that you need help. Your community doesn't answer.");
  assert.equal(page.state("need-help").textContent, "Need helpNot told");
  // It got there after all.
  await page.see({ card: { ship: null, state: "need-help", at: 5 } });
  assert.deepEqual([page.visible("board-failed"), page.pressed()], [false, ["need-help"]]);

  for (const rect of [{ top: 570, bottom: 660 }, { top: 90, bottom: 180 }, { top: 900, bottom: 1000 }]) {
    page.said = [];
    page.$("board-failed").rect = rect;
    await page.press("downed");
    await page.puts.at(-1).fail("fetch failed", null);
    assert.deepEqual(page.said.map(({ text }) => text), ["Your party wasn't told that you're downed. The app can't be reached."], "it can't be read there, or not all of it");
    await page.wait(1000);
  }
  assert.equal(page.said.at(-1).holds(), true);
  await page.said.at(-1).work();
  assert.equal(document.activeElement, page.$("board-again"));
  await page.press("ready");
  assert.equal(page.said.at(-1).holds(), false);
});

screen("without the community the buttons stay and say why, and nobody is said to be in no party", async () => {
  const page = await board({ community: "connecting" });
  assert.equal(page.text("board-party-none-text"), "Connecting to the community…");
  assert.equal(page.visible("board-card"), false, "whether there is a party is known in a moment");
  await page.see({ community: "connected", party: party(member("a", "ready")) });
  assert.equal(page.state("ready").getAttribute("aria-disabled"), "false");
  await page.see({ community: "lost" });
  assert.equal(page.text("board-old"), "No connection to the communityThis is how your party was last.");
  assert.equal(page.$("board-party").dataset.old, "yes");
  assert.equal(page.tiles[0].states.at(-1).tone, "offline");
  assert.equal(page.state("ready").getAttribute("aria-disabled"), "true");
  assert.equal(page.text("board-card-seen"), "There is no connection to the community. Your party can't be told anything now.");
  await page.press("need-help");
  assert.equal(page.puts.length, 0);
  assert.equal(page.text("board-card-status"), "Your party wasn't told that you need help. There is no connection to the community.");
  await page.see({ party: null });
  assert.equal(page.visible("board-card"), true);
  assert.match(page.text("board-party-none-text"), /^No connection to the community\./);
  assert.equal(page.visible("board-community"), false);
  await page.see({ community: "connected", party: null });
  assert.equal(page.visible("board-card"), false);
  assert.match(page.text("board-party-none-text"), /^You aren't in a party\./);
  await page.see({ community: "lost" });
  assert.equal(page.visible("board-card"), false, "there was no party before either");

  const later = await board({ community: "lost" });
  assert.equal(later.visible("board-card"), true, "there may be one");
  assert.doesNotMatch(later.root.textContent, /aren't in a party/);
});

screen("the ship is found by typing, remembered, and can be taken off", async () => {
  const page = await board({ party: party() });
  const field = page.$("board-picker").querySelector("input");
  const options = () => page.$("board-picker").querySelectorAll(".location-option");
  field.dispatchEvent(new Event("focus"));
  assert.equal(options().length, 3, "all of them, before anything is typed");
  field.value = "hammer";
  field.dispatchEvent(new Event("input"));
  assert.deepEqual(options().map((node) => node.textContent), ["Aegis Hammerhead"]);
  options()[0].click();
  await settled();
  assert.deepEqual(page.puts[0].body, { ship: { id: "hammerhead", name: "Aegis Hammerhead" } });
  assert.equal(JSON.parse(page.storage.getItem("star-map-companion-card-ship")).id, "hammerhead");
  await page.puts[0].answer();
  await page.loaded();
  assert.equal(page.tiles.at(-1).options.model, "/models/hammerhead.glb");
  field.value = "nonsense";
  field.dispatchEvent(new Event("input"));
  assert.equal(options()[0].textContent, "No matching ship");
  field.dispatchEvent(new Event("blur"));
  await page.wait(200);
  assert.equal(field.value, "Aegis Hammerhead", "leaving it changes nothing");
  page.$("board-no-ship").click();
  await settled();
  assert.deepEqual(page.puts[1].body, { ship: null });
  assert.equal(document.activeElement, page.$("board-card-title"), "not the field, whose list would open");
  await page.puts[1].answer({ card: null });
  await page.press("ready");
  await page.puts[2].answer();
  assert.deepEqual(page.puts.slice(2).map(({ body }) => body), [{ state: "ready" }], "it doesn't come back with a state");
});

screen("the app is asked for what is newer, often only while the board is looked at, and not by a hidden page", async () => {
  const page = await board({ me: flying() });
  assert.deepEqual(page.asked.filter((path) => path !== "/api/board"), []);
  await page.wait(150);
  assert.equal(page.asked.at(-1), "/api/board?after=1");
  assert.equal(page.waiting.length, 1);
  await page.see({ me: flying({ health: 50 }) });
  await page.wait(150);
  page.waiting.splice(0)[0].answer({ ...page.now, revision: ++page.revision });
  await settled();
  await page.wait(150);
  assert.equal(page.waiting.length, 1);
  page.waiting.splice(0)[0].answer({ ...page.now, revision: ++page.revision });
  await settled();
  assert.equal(page.waiting.length, 0, "not at once again");
  await page.wait(150);
  assert.equal(page.asked.at(-1), "/api/board?after=4");
  assert.equal(page.waiting.length, 1);
  page.board.show(false);
  await settled();
  assert.equal(page.paused, true);
  await page.see({ me: flying({ health: 40 }) });
  const before = page.asked.length;
  await page.wait(1500);
  assert.equal(page.asked.length, before);
  await page.wait(600);
  assert.equal(page.asked.length, before + 1);
  assert.equal(page.asked.at(-1), "/api/board");
  assert.equal(page.waiting.length, 0, "it keeps no connection for it");
  document.hidden = true;
  document.dispatchEvent(new Event("visibilitychange"));
  await settled();
  assert.equal(page.waiting.length, 0);
  await page.wait(60_000);
  assert.equal(page.asked.length, before + 1);
});

screen("when the app is gone, what was last known stays and is said to be old, and it is found again after a restart", async () => {
  const page = await board({ me: flying() });
  await page.wait(150);
  page.down = true;
  await page.see({});
  await page.wait(150);
  assert.match(page.text("board-old"), /^Old values, from .*\d.*The app can't be reached\. Trying again…$/);
  assert.equal(page.root.dataset.stale, "yes");
  assert.equal(page.text("board-ship-name"), "Aegis Hammerhead");
  page.down = false;
  Object.assign(page, { revision: 1, now: { ...page.now, revision: 1, me: flying({ health: 11 }) } }); // It counts from the beginning again.
  await page.wait(1000);
  assert.equal(page.asked.at(-1), "/api/board");
  assert.equal(page.root.dataset.stale, "no");
  assert.equal(page.$("board-shields").children.at(-1).textContent, "Hull11%");
});

screen("an app that says nothing any more is given up, and nothing looks as if it were still so", async () => {
  const page = await board({ me: flying({ warnings: ["missile"] }), party: party(member("a", "need-help")) });
  await page.wait(150);
  assert.equal(page.waiting.length, 1);
  page.silent = true;
  await page.wait(7999);
  assert.deepEqual([page.root.dataset.stale, page.text("board-old").trim()], ["no", ""]);
  await page.wait(1);
  assert.equal(page.root.dataset.stale, "yes");
  assert.match(page.text("board-old"), /^Old values, from /);
  const [mine, theirs] = page.tiles;
  assert.deepEqual([mine.states.at(-1).tone, mine.states.at(-1).warnings, theirs.states.at(-1).tone], ["offline", [], "offline"]);
  await page.wait(1000);
  await page.wait(8000);
  assert.equal(page.root.dataset.stale, "yes", "also while it is asked again");
  page.silent = false;
  await page.wait(2000);
  assert.deepEqual([page.root.dataset.stale, page.text("board-old").trim(), mine.states.at(-1).tone], ["no", "", "ok"]);
});

screen("a page that was away says that its values are old, unless there are newer ones at once", async () => {
  const page = await board({ me: flying() });
  const show = (hidden) => {
    document.hidden = hidden;
    document.dispatchEvent(new Event("visibilitychange"));
  };
  show(true);
  await page.wait(60_000);
  show(false);
  await settled();
  await page.wait(300);
  assert.equal(page.root.dataset.stale, "no");
  show(true);
  await page.wait(60_000);
  page.silent = true;
  show(false);
  await page.wait(300);
  assert.equal(page.root.dataset.stale, "yes");
  assert.match(page.text("board-old"), /Asking the app…$/);
});

screen("a phone says that sharing has ended, and doesn't pretend to try", async () => {
  const page = await board({ me: flying() }, { paired: true });
  await page.wait(150);
  Object.assign(page, { down: true, status: 401 });
  await page.see({});
  await page.wait(150);
  assert.match(page.text("board-old"), /^Old values, from .*Phone sharing ended\. Open a new code from your computer\.$/);
  page.status = undefined;
  await page.wait(1000);
  assert.match(page.text("board-old"), /Phone sharing ended/, "the computer can't be reached after that either");
  page.down = false;
  await page.wait(2000);
  assert.equal(page.text("board-old").trim(), "");
  page.down = true;
  await page.wait(150);
  await page.wait(5000);
  assert.match(page.text("board-old"), /Your computer can't be reached\. Trying again…$/, "shared again, so it says what is so now");

  const computer = await board({ me: flying() });
  Object.assign(computer, { down: true, status: 403 });
  await computer.wait(150);
  assert.doesNotMatch(computer.text("board-old"), /Phone/);
});

screen("one window waits for news, and the others ask now and then", async () => {
  const names = [];
  let taken = true;
  const page = await board({ me: flying() });
  navigator.locks = { request: async (name, { ifAvailable }, run) => {
    names.push([name, ifAvailable]);
    return run(taken ? null : { name });
  } };
  await page.wait(150);
  assert.deepEqual([names.length, page.asked.at(-1), page.waiting.length], [1, "/api/board", 0]);
  await page.wait(499);
  assert.equal(names.length, 1);
  taken = false;
  await page.wait(1);
  assert.deepEqual(names, Array(2).fill(["star-map-companion-board", true]));
  assert.deepEqual([page.asked.at(-1), page.waiting.length], ["/api/board?after=1", 1]);
});

screen("warnings are read out once, and numbers never", async () => {
  const page = await board({ me: flying({ shields: { level: 100, faces: [100, 100, 100, 100] } }) });
  const see = (vehicle) => page.see({ me: flying(vehicle) });
  assert.equal(page.text("board-said"), "");
  await see({ shields: { level: 90, faces: [60, 100, 100, 100] } });
  assert.equal(page.text("board-said"), "");
  await see({ warnings: ["hit"], shields: { level: 90, faces: [0, 100, 100, 100] } });
  assert.equal(page.text("board-said"), "Taking hits. Front shield down.");
  page.$("board-said").textContent = "";
  await see({ shields: { level: 90, faces: [10, 100, 100, 100] } });
  await see({ warnings: ["hit"], shields: { level: 90, faces: [0, 100, 100, 100] } });
  assert.equal(page.text("board-said"), "", "a light that flashes, and a shield that is hit again and again");
  await see({ shields: { level: 90, faces: [30, 100, 100, 100] } });
  await page.wait(2000);
  await see({ warnings: ["hit"], shields: { level: 90, faces: [0, 100, 100, 100] } });
  assert.equal(page.text("board-said"), "Front shield down.", "lost again, which matters again");
  await see({ shields: { level: 90, faces: [10, 100, 100, 100] } });
  await page.wait(15_000);
  await see({ warnings: ["hit"], shields: { level: 90, faces: [10, 100, 100, 100] } });
  assert.equal(page.text("board-said"), "Taking hits.");
  page.$("board-said").textContent = "";
  await page.wait(16_000);
  await see({ warnings: ["hit"], health: 80, shields: { level: 90, faces: [10, 100, 100, 100] } });
  assert.equal(page.text("board-said"), "", "it was on all the time");
  await page.see({ me: flying({ shields: null }, { condition: "downed" }) });
  assert.equal(page.text("board-said"), "Downed.");
  await page.see({ me: flying({ shields: null }, { condition: "dead" }) });
  assert.equal(page.text("board-said"), "Dead.");
});

screen("alone on a screen it keeps the screen on, and Escape or another view brings the rest back", async () => {
  const page = await board({ me: flying() });
  page.$("board-alone").click();
  await settled();
  assert.deepEqual([page.alone, page.locks, Boolean(document.fullscreenElement), page.text("board-alone-label")], [true, 1, true, "Leave full screen"]);
  document.fullscreenElement = null;
  document.dispatchEvent(new Event("fullscreenchange"));
  await settled();
  assert.deepEqual([page.alone, page.locks], [false, 0]);

  document.documentElement.requestFullscreen = undefined;
  navigator.wakeLock = undefined;
  page.$("board-alone").click();
  await settled();
  assert.equal(page.alone, true, "also where the browser has neither");
  document.dispatchEvent(Object.assign(new Event("keydown"), { key: "Escape" }));
  assert.equal(page.alone, false);
  page.$("board-alone").click();
  page.board.show(false);
  assert.equal(page.alone, false);
});

screen("live status isn't offered while the app can't share it", async () => {
  const page = await board({ me: flying(), party: party(member("a", "ready")) });
  assert.equal(page.visible("board-share"), false);
  assert.equal(page.shared, false);
});

screen("live status is shared only by a choice of its own, and off doesn't wait", async () => {
  const seen = { vehicle: { name: "Aegis Hammerhead", class: "AEGS_Hammerhead", health: 28, shields: { faces: [0, 30, 0, 12] }, warnings: [] }, player: { health: 100, condition: "up" } };
  const page = await board({ shared_telemetry: true, sharing: false, party: party(member("a", "ready", { vitals: seen })) });
  assert.equal(page.shared, true);
  assert.equal(page.$("board-share-on").checked, false);
  assert.equal(page.$("board-share-about").open, true, "what the party sees can be read first");
  assert.equal(page.puts.length, 0);
  assert.equal(page.tile("A").textContent, "AAegis HammerheadBadly damagedHull 28% · Front 0% · Back 30% · Left 0% · Right 12% · Health 100%");
  assert.deepEqual(page.tiles[0].states.at(-1).faces, [0, 30, 0, 12]);
  const choose = async (on) => {
    page.$("board-share-on").checked = on;
    page.$("board-share-on").dispatchEvent(new Event("change"));
    await settled();
  };
  await choose(true);
  assert.deepEqual([page.puts[0].path, page.puts[0].body], ["/api/board/sharing", { on: true }]);
  await choose(false);
  assert.deepEqual(page.puts.map(({ body }) => body.on), [true, false], "sent while the other one was on its way");
  await page.puts[1].answer();
  assert.equal(page.$("board-share-on").checked, false);
  await page.see({ sharing: true, party: null });
  assert.equal(page.visible("board-share"), true, "whoever has it on can switch it off");
  await page.see({ sharing: false });
  assert.equal(page.visible("board-share"), false);
});

screen("a paired phone can only switch live status off", async () => {
  const page = await board({ shared_telemetry: true, sharing: false, party: party() }, { paired: true });
  assert.equal(page.visible("board-share"), false);
  await page.see({ sharing: true });
  assert.deepEqual([page.visible("board-share"), page.visible("board-share-computer"), page.$("board-share-on").checked], [true, true, true]);
  page.$("board-share-on").checked = false;
  page.$("board-share-on").dispatchEvent(new Event("change"));
  await settled();
  assert.deepEqual(page.puts.map(({ body }) => body), [{ on: false }]);
  assert.equal(page.visible("board-share"), true, "until the computer has done it");
  await page.puts[0].answer();
  assert.equal(page.visible("board-share"), false);

  const computer = await board({ shared_telemetry: true, sharing: false, party: party() });
  assert.deepEqual([computer.visible("board-share"), computer.visible("board-share-computer")], [true, false]);
});

test("a view counts as shown once an animation has put it there, or was given up", async () => {
  pageWith("status-board");
  const done = [];
  const change = (name, isAnimated) => changePage(() => done.push(name), isAnimated).then(() => done.push(name + " shown"));
  await change("without", true);
  assert.deepEqual(done.splice(0), ["without", "without shown"], "the browser has no animations");
  let run;
  document.startViewTransition = (apply) => ({ ready: Promise.reject(new Error("skipped")), updateCallbackDone: new Promise((resolve, reject) => { run = (error) => error ? reject(error) : resolve(apply()); }) });
  const shown = change("later", true);
  await settled();
  assert.deepEqual(done, []);
  run();
  await shown;
  assert.deepEqual(done.splice(0), ["later", "later shown"]);
  const failed = change("failed", true);
  run(new Error("no"));
  await failed;
  assert.deepEqual(done.splice(0), ["failed shown"]);
  await change("still", false);
  assert.deepEqual(done, ["still", "still shown"]);
});

screen("what can't wait is said in the window that is open, without taking the focus", async () => {
  pageWith("status-board");
  const [first, second] = [element("dialog"), element("dialog")];
  document.body.append(first, second);
  let open = null;
  const aside = createAside(() => open);
  aside("Mira needs help.");
  assert.equal(document.body.textContent.includes("Mira"), false, "without a window, the page says it");
  open = first;
  aside("Mira needs help.");
  const [line] = first.children;
  assert.deepEqual([line.getAttribute("role"), line.textContent], ["status", ""]);
  mock.timers.tick(50);
  assert.equal(line.textContent, "Mira needs help.");
  assert.equal(document.activeElement, document.body);
  aside("Mira needs help. Bo is downed.");
  mock.timers.tick(50);
  assert.deepEqual([first.children.length, line.textContent], [1, "Mira needs help. Bo is downed."]);
  mock.timers.tick(12_000);
  assert.equal(first.children.length, 0);
  aside("Mira needs help. Bo is downed.");
  assert.equal(first.children.length, 0, "once in each window");
  open = second;
  aside("Bo is downed.");
  mock.timers.tick(50);
  assert.equal(second.textContent, "Bo is downed.");
  aside("");
  assert.equal(second.children.length, 0, "it isn't true any more");
});

test("the page says whose project this is, and reads nothing of others as markup", () => {
  const read = (file) => readFileSync(new URL("../web/" + file, import.meta.url), "utf8");
  assert.match(read("index.html"), /independent project\. It is neither endorsed nor supported by Roberts Space Industries or Cloud Imperium Games\./);
  for (const file of ["board.js", "board-text.js", "hulls.js", "location-picker.js"]) assert.doesNotMatch(read(file), /innerHTML|outerHTML|insertAdjacentHTML|document\.write/, file);
  for (const [, attributes] of read("index.html").matchAll(/<\w+([^>]*data-when-shared[^>]*)>/g)) assert.match(attributes, / hidden/);
});

// The status board: the player's own ship and body as the game tells them, what the party's members say of themselves,
// and what the player tells the party.
import { STATES, alertsOf, bodyOf, conditionOf, facesOf, flightText, hullTone, layoutOf, levelTone, memberState, percent, shipMissing, sidesOf, sinceText, stateOf, storesOf, tileOrder, troubleKey, troubleText, untold, warningsOf } from "./board-text.js";
import { findHull, hullChoices } from "./hulls.js";
import { createLocationPicker } from "./location-picker.js";

const OPEN_GAP = 150; // The app answers as soon as something changed, so this is what a fight asks of it at most.
const CLOSED_GAP = 2000;
const FIRST_RETRY = 1000;
const LONGEST_RETRY = 10_000;
const HELD = 5000; // For this long after the pointer or a finger moved over the tiles, they stay where they are.
const ALERT_AGAIN = 15_000; // A light that flashes is said once.
const TIMES_EVERY = 20_000;
const MANY = 6; // With more members, the tiles are smaller.
const SLOW_MODEL = 3000;
const TOLD_KEY = "star-map-companion-party-trouble";
const SHIP_KEY = "star-map-companion-card-ship";
const TOLD_LIMIT = 50;
const VERTICAL = new Set(["Left", "Right"]);

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text !== undefined) node.textContent = text;
  if (className) node.className = className;
  return node;
}

/** Changes text only if it is another one, so that a screen reader doesn't repeat it. */
const write = (node, text) => {
  if (node.textContent !== text) node.textContent = text;
};
const mark = (node, name, value) => {
  if (node.dataset[name] !== value) node.dataset[name] = value;
};

/** Something that this device remembers, also in its other tabs and after a reload. Without storage, only this page does. */
function kept(storage, key, otherwise) {
  let last = otherwise;
  return {
    read() {
      try {
        const value = storage.getItem(key);
        return value === null ? last : JSON.parse(value) ?? otherwise;
      } catch {
        return last;
      }
    },
    write(value) {
      last = value;
      try {
        storage.setItem(key, JSON.stringify(value));
      } catch { /* See above. */ }
    },
  };
}

/** A number with a bar for it, such as one side of a shield. The bar only repeats what the words say. */
function gauge(name, className) {
  const box = element("div", undefined, className);
  const value = element("strong");
  const bar = element("i");
  bar.setAttribute("aria-hidden", "true");
  box.append(element("span", name), value, bar);
  return {
    box,
    show(level, tone) {
      write(value, percent(level) || "Not known");
      mark(box, "tone", tone);
      bar.style.setProperty("--level", String((level ?? 0) / 100));
    },
  };
}

/** What a hologram shows of a vehicle. Without one, it is only the hull, in the colour of what was pressed. */
const looks = (vehicle, tone) => ({
  health: vehicle?.health ?? null, faces: facesOf(vehicle).length ? facesOf(vehicle) : null, warnings: vehicle?.warnings ?? [], tone: tone === "calm" ? "unknown" : tone,
});

const onScreen = (node) => {
  const { top, bottom } = node.getBoundingClientRect();
  return bottom > 0 && top < window.innerHeight;
};

/**
 * Reading a ship's model holds up the page for a moment, so there is one at a time, and room for other things between.
 * What the player sees comes first.
 */
function oneByOne() {
  const waiting = [];
  let busy = false;
  return async (place, load) => {
    waiting.push({ place, load });
    if (busy) return;
    busy = true;
    while (waiting.length) {
      let timer;
      const [next] = waiting.splice(Math.max(0, waiting.findIndex(({ place }) => onScreen(place))), 1);
      // One that doesn't come doesn't hold up the others.
      await Promise.race([next.load(), new Promise((done) => { timer = setTimeout(done, SLOW_MODEL); })]);
      clearTimeout(timer);
      if (waiting.length) await new Promise((done) => setTimeout(done, 0));
    }
    busy = false;
  };
}

/** One hologram on the page. It is made anew for another ship or another kind of shield. `load` is told when to, see oneByOne. */
function hologram(place, load, { detail, interactive = false }) {
  let tile = null;
  let made = null; // What it shows or is about to: {key, state}.
  function clear() {
    tile?.remove();
    tile = made = null;
    place.replaceChildren();
    place.hidden = true;
  }
  return {
    clear,
    /** `stage` is null until the holograms can be drawn, and stays so where they can't. */
    show(stage, hull, layout, state) {
      if (!stage) return clear();
      const model = hull?.model ?? null; // Without one, it is a plain shape.
      const key = model + " " + layout;
      if (made?.key === key) {
        made.state = state;
        tile?.update(state);
        return;
      }
      clear();
      const mine = made = { key, state };
      const canvas = element("canvas");
      place.append(canvas);
      place.hidden = false;
      void load(place, async () => {
        if (made !== mine) return;
        tile = stage.add(canvas, { model, layout, detail, interactive });
        tile.update(mine.state);
        // It shows a plain shape if there is no model, and everything is in words beside it.
        await tile.ready.catch(() => {});
      });
    },
  };
}

/**
 * `ask(path, options)` asks the app and throws what to say. `loadStage()` gives the holograms' stage, `storage` is the
 * browser's or null, `announce(news)` says something wherever the player is, see createNewsQueue, `open()` shows this
 * view, `trouble(number)` is told how many members need the others, and `sharedChanged(on)` whether this version of the
 * app can share what the game tells. `cargoShip(vehicle, chosen)` gives the id of the cargo ship that a vehicle is, which
 * may be one with a module that the game doesn't tell: the one with the id `chosen`, or else the one that the player plans
 * with. `connectGame` and `openCommunity` lead to those windows, which a paired phone
 * doesn't have.
 */
export function createBoard({ root, ask, loadStage, storage, paired, announce, open, trouble, sharedChanged, cargoShip, connectGame, openCommunity, aloneChanged }) {
  const $ = (id) => root.querySelector("#" + id);
  let news = null;
  let failed = 0;
  let turn = 0; // Only the newest round of questions goes on.
  let request = null;
  let wake = null; // Ends the pause between two questions.
  let shown = false;
  let alone = false;
  let hulls = null;
  let readingHulls = null;
  let stage = null;
  let startingStage = false;
  let heldUntil = 0;
  let heldTimer;
  let timesTimer;
  let order = [];
  let picker = null;
  let drawnShip = null; // What the field shows.
  let heardAlerts = new Map(); // When each was said last.
  let wasAlert = new Set();
  let lock = null;
  let shared;
  let wasSharing = null;
  const telling = new Set();
  const tiles = new Map();
  const told = kept(storage, TOLD_KEY, []);
  const lastShip = kept(storage, SHIP_KEY, null);
  const load = oneByOne();
  const ownShip = hologram($("board-ship"), load, { detail: "large", interactive: true });
  const cardShip = hologram($("board-card-ship"), load, { detail: "small" });
  const sides = { made: "", gauges: [] };
  const hull = gauge("Hull", "board-hull");
  $("board-shields").append(hull.box);

  /* The app's news */

  const pause = (delay) => new Promise((done) => {
    const timer = setTimeout(done, delay);
    wake = () => {
      clearTimeout(timer);
      done();
    };
  });

  async function follow() {
    const mine = ++turn;
    request?.abort();
    wake?.();
    while (mine === turn && !document.hidden) {
      const began = Date.now();
      request = new AbortController();
      let next;
      try {
        // After a failure the app may have been started again, and counts from the beginning.
        next = await ask("/api/board" + (news && !failed ? "?after=" + news.revision : ""), { signal: request.signal });
      } catch {
        if (mine !== turn) return;
        failed += 1;
        draw();
        await pause(Math.min(FIRST_RETRY * 2 ** (failed - 1), LONGEST_RETRY));
        continue;
      }
      if (mine !== turn) return;
      failed = 0;
      take(next);
      await pause(Math.max(0, (shown ? OPEN_GAP : CLOSED_GAP) - (Date.now() - began)));
    }
  }

  function take(next) {
    news = next;
    if (shared !== next.shared_telemetry) sharedChanged(shared = Boolean(next.shared_telemetry));
    tellTrouble();
    draw();
  }

  /** What the others need is said once for each time they press it, wherever the player is, and not again after a reload. */
  function tellTrouble() {
    const members = news.party?.members ?? [];
    trouble(members.filter(troubleKey).length);
    const before = new Set(told.read());
    const fresh = members.filter((member) => troubleKey(member) && !before.has(troubleKey(member)) && !telling.has(troubleKey(member)));
    if (!fresh.length) return;
    const keys = fresh.map(troubleKey);
    for (const key of keys) telling.add(key);
    const still = () => (news?.party?.members ?? []).filter((member) => keys.includes(troubleKey(member)));
    announce({
      group: "party-trouble",
      text: troubleText(fresh),
      holds: () => still().length > 0,
      label: "Show",
      work() {
        open();
        $("board-party-title").scrollIntoView({ block: "start" });
        $("board-party-title").focus({ preventScroll: true });
      },
      said() {
        told.write([...told.read().filter((key) => !keys.includes(key)), ...keys].slice(-TOLD_LIMIT));
        for (const key of keys) telling.delete(key);
      },
    });
  }

  /* What is only needed while somebody looks */

  async function readHulls() {
    if (hulls || readingHulls) return;
    readingHulls = ask("/api/hulls");
    try {
      ({ hulls } = await readingHulls);
      makePicker();
      draw();
    } catch { /* It is tried again when the view is opened the next time. The board works without holograms. */ }
    readingHulls = null;
  }

  async function startStage() {
    if (stage || startingStage) return;
    startingStage = true;
    try {
      stage = await loadStage();
      if (!shown || document.hidden) stage.pause();
      draw();
    } catch (error) {
      console.error(error);
    }
    startingStage = false;
  }

  /** The hull of what somebody flies, in the version that they chose if the game leaves that open. */
  function hullOf(vehicle, chosen) {
    if (!hulls || !vehicle) return null;
    const id = cargoShip(vehicle, chosen);
    return hulls.find((hull) => hull.id === id) ?? findHull(hulls, vehicle.class);
  }

  /* The player's own ship */

  function drawSides(vehicle) {
    const faces = facesOf(vehicle);
    const names = sidesOf(faces);
    const key = names.join();
    const box = $("board-shields");
    if (sides.made !== key) {
      sides.made = key;
      sides.gauges = names.map((name) => gauge(name, "board-side" + (VERTICAL.has(name) ? " upright" : "")));
      sides.gauges.forEach(({ box }, index) => box.dataset.side = names[index].toLowerCase().replace(" ", "-"));
      box.replaceChildren(...sides.gauges.map(({ box }) => box), hull.box);
      box.dataset.sides = String(names.length);
    }
    faces.forEach((face, index) => sides.gauges[index].show(face, levelTone(face)));
    hull.show(vehicle?.health, hullTone(vehicle?.health));
  }

  function drawRows(id, rows) {
    const list = $(id);
    const key = rows.map(([name]) => name).join();
    if (list.dataset.rows !== key) {
      list.dataset.rows = key;
      list.replaceChildren(...rows.flatMap(([name]) => [element("dt", name), element("dd")]));
    }
    rows.forEach(([, value, tone], index) => {
      const node = list.children[index * 2 + 1];
      write(node, value);
      mark(node, "tone", tone ?? "ok");
    });
    list.hidden = !rows.length;
  }

  function drawMine() {
    const vehicle = news.me?.vehicle ?? null;
    const player = news.me?.player ?? null;
    const missing = shipMissing(news, paired);
    const known = hullOf(vehicle);
    mark($("board-mine"), "ship", vehicle ? "yes" : "no");
    $("board-missing").hidden = !missing;
    write($("board-missing-title"), missing?.title ?? "");
    write($("board-missing-text"), missing?.text ?? "");
    $("board-connect").hidden = !missing?.connect;
    $("board-ship-words").hidden = $("board-shields").hidden = !vehicle;
    write($("board-ship-name"), vehicle ? vehicle.name || known?.name || vehicle.class?.replaceAll("_", " ") || "Unknown ship" : "");
    write($("board-flight"), flightText(vehicle));
    const warnings = warningsOf(vehicle);
    const list = $("board-warnings");
    const key = warnings.map(({ id }) => id).join();
    if (list.dataset.rows !== key) {
      list.dataset.rows = key;
      list.replaceChildren(...warnings.map(({ text, tone }) => {
        const item = element("li", text);
        item.dataset.tone = tone;
        return item;
      }));
    }
    drawSides(vehicle);
    const note = untold(vehicle);
    // Without a single number there is nothing for them to stand in.
    if (note) $("board-shields").hidden = true;
    write($("board-untold"), [note, vehicle && hulls && !known && "There is no hologram of it yet."].filter(Boolean).join(" "));
    drawRows("board-stores", storesOf(vehicle));
    const condition = conditionOf(player);
    $("board-body").hidden = !player;
    write($("board-condition"), condition.text);
    mark($("board-condition"), "tone", condition.tone);
    drawRows("board-vitals", bodyOf(player).map(({ name, text, tone }) => [name, text, tone]));
    if (!vehicle) ownShip.clear();
    else ownShip.show(hulls && stage, known, layoutOf(vehicle, known), looks(vehicle, hullTone(vehicle.health)));
  }

  /** Says what is new, but neither numbers nor a light that goes on and off. */
  function sayAlerts() {
    const now = Date.now();
    const alerts = alertsOf(news.me);
    const fresh = alerts.filter(({ id }) => !wasAlert.has(id) && !(now - heardAlerts.get(id) < ALERT_AGAIN));
    wasAlert = new Set(alerts.map(({ id }) => id));
    if (!fresh.length) return;
    for (const { id } of fresh) heardAlerts.set(id, now);
    $("board-said").textContent = fresh.map(({ text }) => text + ".").join(" ");
  }

  /* The party */

  const isHeld = () => Date.now() < heldUntil || $("board-tiles").contains(document.activeElement);

  function hold() {
    heldUntil = Date.now() + HELD;
    clearTimeout(heldTimer);
    heldTimer = setTimeout(draw, HELD + 1);
  }

  function makeTile() {
    const node = element("li", undefined, "board-tile");
    const place = element("div", undefined, "board-tile-ship");
    place.setAttribute("aria-hidden", "true");
    const words = element("div", undefined, "board-tile-words");
    const name = element("h4");
    const ship = element("p", undefined, "board-tile-hull");
    const state = element("p", undefined, "board-state");
    const since = element("span", undefined, "board-since");
    const said = element("strong");
    const about = element("p", undefined, "note");
    const numbers = element("p", undefined, "board-tile-numbers");
    state.append(said, since);
    words.append(name, ship, state, numbers, about);
    node.append(place, words);
    return { node, name, ship, state, said, since, about, numbers, holo: hologram(place, load, { detail: "small" }) };
  }

  /** The numbers of another player's ship and body in a line, where they share them. */
  function numbersOf(vitals) {
    const { vehicle, player } = vitals ?? {};
    const faces = facesOf(vehicle);
    const names = sidesOf(faces);
    return [
      percent(vehicle?.health) && "Hull " + percent(vehicle.health),
      ...faces.map((face, index) => percent(face) && names[index] + " " + percent(face)),
      percent(player?.health) && "Health " + percent(player.health),
    ].filter(Boolean).join(" · ");
  }

  function drawTile(tile, member, party) {
    const { card, vitals, online } = member;
    const { text, tone } = memberState(member);
    const vehicle = vitals?.vehicle;
    const squad = party.squads?.find(({ id }) => id === member.squad);
    const known = vehicle ? hullOf(vehicle, card?.ship?.id ?? null) : hulls?.find(({ id }) => id === card?.ship?.id) ?? null;
    mark(tile.node, "tone", online ? tone : "offline");
    write(tile.name, member.name ?? "A member");
    write(tile.ship, vehicle?.name || card?.ship?.name || (party.cards ? "No ship chosen" : ""));
    mark(tile.ship, "known", vehicle || card?.ship ? "yes" : "no");
    write(tile.said, text);
    // The time is that of what they pressed, not of what the game tells.
    write(tile.since, stateOf(card)?.name === text ? sinceText(card.at, Date.now()) : "");
    tile.state.hidden = !text;
    write(tile.about, [!online && "Offline", member.leader && "Leader", squad?.name].filter(Boolean).join(" · "));
    write(tile.numbers, numbersOf(vitals));
    if (!vehicle && !card?.ship) tile.holo.clear();
    else tile.holo.show(hulls && stage, known, layoutOf(vehicle, known), looks(vehicle, online ? tone : "offline"));
  }

  function drawParty() {
    const { party } = news;
    const others = party?.members.filter(({ me }) => !me) ?? [];
    $("board-party-none").hidden = Boolean(party);
    $("board-community").hidden = paired;
    write($("board-party-none-text"), "You aren't in a party. Start or join one " + (paired ? "in Community on your computer" : "in Community") + ", and its members show here.");
    $("board-party-old").hidden = !party || party.cards === true;
    $("board-party-empty").hidden = !party || others.length > 0;
    write($("board-trouble"), troubleText(others));
    write($("board-party-count"), party ? party.members.length + (party.members.length === 1 ? " member" : " members") : "");
    const list = $("board-tiles");
    mark(list, "many", others.length > MANY ? "yes" : "no");
    const next = tileOrder(others, order, isHeld());
    for (const [id, tile] of tiles) if (!next.includes(id)) {
      tile.holo.clear();
      tiles.delete(id);
    }
    for (const id of next) if (!tiles.has(id)) tiles.set(id, makeTile());
    if (next.join() !== order.join() || list.children.length !== next.length) {
      order = next;
      list.replaceChildren(...next.map((id) => tiles.get(id).node));
    }
    for (const member of others) drawTile(tiles.get(member.id), member, party);
    list.hidden = !others.length;
  }

  /* What the player tells the party */

  /** What the party sees of the player, with what they have just chosen. */
  function card() {
    const changes = cardChoice.now(null);
    return changes ? { ship: null, state: null, ...news?.card, ...changes } : news?.card ?? null;
  }
  // The ship from the last time, while the party is told of the first state that is pressed. See below.
  let offered = null;

  function makePicker() {
    if (picker) return;
    picker = createLocationPicker($("board-picker"), hullChoices(hulls), {
      label: "Ship you're flying", placeholder: "Search ships", none: "No matching ship", browse: true,
      onSelect(choice) {
        const ship = choice && { id: choice.id, name: choice.name };
        if (!ship) return;
        lastShip.write(ship);
        offered = null;
        cardChoice.choose({ ship });
      },
    });
  }

  for (const state of STATES) {
    const button = element("button", state.name, "board-press");
    button.type = "button";
    button.dataset.state = state.id;
    button.dataset.tone = state.tone;
    button.setAttribute("aria-pressed", "false");
    button.addEventListener("click", () => {
      const now = card();
      // The first press also shows the ship that is still chosen from the last time, unless another device just chose one.
      if (!cardChoice.now(null)) offered = now ? null : lastShip.read();
      cardChoice.choose({ state: now?.state === state.id ? null : state.id });
    });
    $("board-states").append(button);
  }

  /**
   * Sends what the player chose last, however quickly they choose. `known(value, answer)` follows once the app has it,
   * and `urgent(value)` tells what doesn't even wait for the one before. Of a choice with `fields`, only those are sent
   * that the player changed and the app doesn't have yet, since another device may have changed the others.
   */
  function choice(path, status, { body = (value) => value, known, urgent = () => false, fields = false }) {
    let wanted = null; // {value}, until the app has it.
    let running = null;
    function left(sent) {
      if (wanted === sent) return null;
      if (!fields) return wanted;
      const value = Object.fromEntries(Object.entries(wanted.value).filter(([name, it]) => !(name in sent.value) || sent.value[name] !== it));
      return Object.keys(value).length ? { value } : null;
    }
    async function go() {
      let problem = "";
      while (wanted && !problem) {
        const sent = wanted;
        running = new AbortController();
        try {
          const answer = await ask(path, { method: "PUT", body: body(sent.value), signal: running.signal });
          wanted = left(sent);
          known(sent.value, answer);
        } catch (error) {
          if (wanted === sent) problem = error.message;
        }
      }
      wanted = running = null;
      write($(status), problem);
      draw();
    }
    return {
      now: (known) => wanted ? wanted.value : known,
      choose(value) {
        const waiting = Boolean(running);
        wanted = { value: fields ? { ...wanted?.value, ...value } : value };
        write($(status), "");
        draw();
        if (!waiting) void go();
        else if (urgent(value)) running.abort();
      },
    };
  }
  const cardChoice = choice("/api/board/card", "board-card-status", {
    fields: true,
    known(value, answer) {
      if (news) news = { ...news, card: answer?.card !== undefined ? answer.card : { ship: null, state: null, ...news.card, ...value } };
      const ship = offered;
      offered = null;
      if (ship && !news?.card?.ship) cardChoice.choose({ ship });
    },
  });
  const shareChoice = choice("/api/board/sharing", "board-share-status", {
    body: (on) => ({ on }), urgent: (on) => !on,
    known(on) { if (news) news = { ...news, sharing: on }; },
  });
  $("board-share-on").addEventListener("change", (event) => shareChoice.choose(event.target.checked));

  /** How the player and their ship are doing is only shared where the app can do that, and by their own choice. */
  function drawShare() {
    const on = shareChoice.now(Boolean(news.sharing));
    $("board-share").hidden = !news.shared_telemetry || !news.party && !on;
    $("board-share-on").checked = on;
    // It is there to be read before it is switched on, and makes room afterwards.
    if (wasSharing !== on) $("board-share-about").open = !on;
    wasSharing = on;
  }

  function drawCard() {
    const party = news.party;
    $("board-card").hidden = !party || party.cards !== true;
    if ($("board-card").hidden) return cardShip.clear();
    const now = card();
    const state = stateOf(now);
    const ship = now ? now.ship ?? offered : lastShip.read();
    for (const button of $("board-states").children) {
      const pressed = String(button.dataset.state === state?.id);
      if (button.getAttribute("aria-pressed") !== pressed) button.setAttribute("aria-pressed", pressed);
    }
    // The field is left alone while the player types in it.
    if (picker && drawnShip !== (ship?.id ?? "") && !picker.root.contains(document.activeElement)) {
      drawnShip = ship?.id ?? "";
      picker.value = drawnShip;
    }
    $("board-no-ship").hidden = !now?.ship;
    const sees = [now?.ship?.name, state?.name].filter(Boolean).join(", ");
    write($("board-card-seen"), sees ? "Your party sees: " + sees + "." : "Your party sees no ship or state of you yet." + (ship ? " Press a state, and it sees the " + ship.name + " too." : ""));
    const known = hulls?.find(({ id }) => id === ship?.id) ?? null;
    if (!ship) cardShip.clear();
    else cardShip.show(hulls && stage, known, known?.shield ?? null, looks(null, state?.tone ?? "unknown"));
  }

  /* All of it */

  function draw() {
    if (!shown) return;
    write($("board-connection"), !failed ? "" : news ? (paired ? "Your computer can't be reached. This is how it was last. Trying again…" : "The app can't be reached. This is how it was last. Trying again…") :
      failed > 1 ? (paired ? "Your computer can't be reached. Trying again…" : "The app can't be reached. Trying again…") : "");
    mark(root, "stale", failed ? "yes" : "no");
    $("board-loading").hidden = Boolean(news);
    $("board-body-all").hidden = !news;
    if (!news) return;
    drawMine();
    drawParty();
    drawCard();
    drawShare();
    sayAlerts();
  }

  function rest() {
    const resting = !shown || document.hidden;
    if (resting) stage?.pause();
    else stage?.resume();
    clearInterval(timesTimer);
    if (!resting) timesTimer = setInterval(draw, TIMES_EVERY);
  }

  /* Only the board, such as on a second screen */

  async function keepAwake() {
    if (!alone || lock || document.hidden) return;
    try {
      const mine = await navigator.wakeLock.request("screen");
      if (!alone) return void mine.release();
      lock = mine;
      // The browser takes it back when the page is hidden.
      mine.addEventListener("release", () => { if (lock === mine) lock = null; });
    } catch { /* Not every browser has it, nor every address, and a low battery can forbid it. */ }
  }

  function setAlone(on, asked = true) {
    if (alone === on) return;
    alone = on;
    aloneChanged(on);
    write($("board-alone-label"), on ? "Leave full screen" : "Full screen");
    if (on) {
      // Without it, such as on an iPhone, the board still has the whole page.
      document.documentElement.requestFullscreen?.()?.catch(() => {});
      void keepAwake();
    } else {
      if (asked && document.fullscreenElement) document.exitFullscreen().catch(() => {});
      void lock?.release();
      lock = null;
    }
  }

  $("board-alone").addEventListener("click", () => setAlone(!alone));
  document.addEventListener("fullscreenchange", () => {
    if (!document.fullscreenElement) setAlone(false, false);
  });
  document.addEventListener("keydown", (event) => {
    if (alone && event.key === "Escape" && !event.defaultPrevented && !document.querySelector("dialog[open]")) setAlone(false);
  });
  for (const event of ["pointermove", "pointerdown", "focusin"]) $("board-tiles").addEventListener(event, hold);
  $("board-no-ship").addEventListener("click", () => {
    offered = null;
    cardChoice.choose({ ship: null });
    picker?.focus();
  });
  $("board-connect").addEventListener("click", () => connectGame());
  $("board-community").addEventListener("click", () => openCommunity());
  document.addEventListener("visibilitychange", () => {
    rest();
    void follow();
    void keepAwake();
  });
  void follow();

  return {
    /** Whether the view is on the page. */
    show(next) {
      if (next === shown) return;
      shown = next;
      if (!shown) setAlone(false);
      rest();
      if (shown) {
        void readHulls();
        void startStage();
        draw();
      }
      // What changed meanwhile isn't waited for.
      void follow();
    },
  };
}

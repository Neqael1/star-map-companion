import assert from "node:assert/strict";
import test from "node:test";
import { STATES, alertsOf, bodyOf, conditionOf, facesOf, flightText, hullTone, layoutOf, memberState, oldText, percent, shipMissing, sidesOf, sinceText, stateOf, storesOf, tileOrder, troubleKey, troubleText, untold, warningsOf } from "../web/board-text.js";

const member = (id, state, extra) => ({ id, name: id.toUpperCase(), online: true, me: false, card: state ? { ship: null, state, at: 1000 } : null, vitals: null, ...extra });
const ship = (extra) => ({ name: "Gladius", class: "AEGS_Gladius", kind: "ship", health: 100, shields: { level: 100, faces: [100] }, warnings: [], ...extra });

test("the states are those that were agreed on, and an unknown one is none", () => {
  assert.deepEqual(STATES.map(({ id }) => id), ["ready", "not-ready", "need-help", "under-attack", "shields-down", "damaged", "out-of-ammo", "repairing", "retreating", "downed"]);
  assert.equal(stateOf({ state: "damaged" }).name, "Badly damaged");
  for (const card of [null, undefined, { state: null }, { state: "dancing" }]) assert.equal(stateOf(card), null);
});

test("without any news yet, it says what is wrong only if something is", () => {
  const nothing = { from: "", old: false, failed: 0, ended: false, news: null };
  assert.equal(oldText(nothing, true), null);
  assert.equal(oldText({ ...nothing, failed: 1 }, false), null, "it may just be starting");
  assert.equal(oldText({ ...nothing, failed: 2 }, false).title, "The app can't be reached");
  assert.deepEqual(oldText({ ...nothing, failed: 1, ended: true }, true), { title: "Phone sharing ended", text: "Open a new code from your computer." });
});

test("what the game doesn't tell is never shown as nothing left", () => {
  assert.deepEqual([percent(0), percent(null), percent(undefined)], ["0%", "", ""]);
  assert.equal(hullTone(null), "unknown");
  assert.deepEqual(storesOf(ship()), []);
  assert.deepEqual(storesOf(ship({ decoys: 0, weapons: { ready: 0, total: 0 } })), [["Decoys", "0"]]);
  assert.deepEqual(storesOf(ship({ decoys: 40, noise: 5, weapons: { ready: 5, total: 6 } })), [["Weapons ready", "5 of 6"], ["Decoys", "40"], ["Noise", "5"]]);
  assert.deepEqual(bodyOf({ health: 100 }).map(({ name }) => name), ["Health"]);
  assert.deepEqual(bodyOf(null), []);
});

test("a shield has the sides that the game sends", () => {
  assert.deepEqual(sidesOf([1]), ["Shield"]);
  assert.deepEqual(sidesOf([1, 1]), ["Front", "Back"]);
  assert.deepEqual(sidesOf([1, 1, 1, 1]), ["Front", "Back", "Left", "Right"]);
  assert.deepEqual([sidesOf(null), sidesOf([])], [[], []]);
  assert.equal(layoutOf(ship({ shields: { faces: [1, 1] } }), { shield: "quadrant" }), "front-back", "the game knows better");
  assert.deepEqual(facesOf(ship({ shields: { level: 40, faces: null } })), [40]);
  assert.deepEqual(facesOf(ship({ shields: { level: null, faces: null } })), []);
  assert.equal(layoutOf(null, { shield: "quadrant" }), "quadrant");
  assert.equal(layoutOf(null, null), null);
});

test("warnings are in words, the urgent ones first", () => {
  assert.deepEqual(warningsOf(ship({ warnings: ["radar", "missile", "sparkles", "hit"] })).map(({ text }) => text), ["Missile incoming", "Taking hits", "Radar problem"]);
  assert.deepEqual(warningsOf(null), []);
  for (const id of ["missile", "hit", "proximity", "power", "weapons", "thrusters", "shields", "cooling", "quantum", "radar"]) assert.equal(warningsOf({ warnings: [id] }).length, 1, id);
});

test("what the ship is doing is said in a few words", () => {
  const travel = (state, eta = null) => ship({ mode: "nav", quantum: { state, destination: "Daymar", eta } });
  assert.equal(flightText(travel("traveling", 62)), "Quantum travel to Daymar, 1:02 left");
  assert.equal(flightText(travel("traveling")), "Quantum travel to Daymar");
  assert.equal(flightText(travel("aligning")), "Lining up for quantum travel to Daymar");
  assert.equal(flightText(travel("cooldown")), "NAV mode, quantum drive cooling down");
  assert.equal(flightText(travel("idle")), "NAV mode");
  assert.equal(flightText(ship({ landed: true, mode: "scm" })), "Landed");
  assert.equal(flightText(ship()), "");
  assert.equal(flightText(null), "");
});

test("food and water only show when they run low", () => {
  const rows = (player) => bodyOf({ health: 100, oxygen: 98, ...player }).map(({ name, text, tone }) => [name, text, tone]);
  assert.deepEqual(rows({ hunger: 60, thirst: 26 }), [["Health", "100%", "ok"], ["Oxygen", "98%", "ok"]]);
  assert.deepEqual(rows({ hunger: 25, thirst: 10 }).slice(2), [["Food", "25%", "warning"], ["Water", "10%", "danger"]]);
  assert.deepEqual([conditionOf({ condition: "downed", seat: "pilot" }).text, conditionOf({ condition: "dead" }).text, conditionOf({ condition: "up", seat: "gunner" }).text, conditionOf({ condition: "up", seat: null }).text, conditionOf(null).text],
    ["Downed", "Dead", "In a gunner's seat", "", ""]);
});

test("without a ship, the board says why, and what helps", () => {
  assert.equal(shipMissing({ game: "live", me: { vehicle: ship() } }, false), null);
  assert.equal(shipMissing({ game: "off", me: null }, false).connect, true);
  assert.equal(shipMissing({ game: "off", me: null }, true).connect, false, "a phone can't connect it");
  assert.match(shipMissing({ game: "off", me: null }, true).text, /on your computer/);
  assert.match(shipMissing({ game: "waiting", me: null }, false).title, /^Waiting for the game/);
  for (const seat of [null, "gunner", "crew"]) assert.match(shipMissing({ game: "live", me: { vehicle: null, player: { seat } } }, false).text, /The game only tells whoever flies the ship/);
  assert.equal(untold(ship({ kind: "ground", health: null, shields: null })), "At the moment, the game doesn't seem to say how ground vehicles are doing.");
  assert.equal(untold(ship({ shields: null })), "");
  assert.equal(untold(ship({ health: null })), "");
});

test("since when is told without counting seconds, also with a clock that is ahead", () => {
  const now = 10_000_000;
  const ago = (seconds) => sinceText(now / 1000 - seconds, now);
  assert.deepEqual([ago(-30), ago(59), ago(60), ago(3599), ago(3600), ago(90_000)], ["just now", "just now", "1 min ago", "59 min ago", "1 h ago", "over a day ago"]);
  assert.equal(sinceText(undefined, now), "");
});

test("a member's state is what they pressed, or what their ship tells if that is worse", () => {
  const vitals = (vehicle, player) => ({ vehicle: vehicle && ship(vehicle), player: { condition: "up", ...player } });
  const text = (state, seen, extra) => memberState(member("a", state, { vitals: seen, ...extra }));
  assert.deepEqual(text("ready", null), { text: "Ready", tone: "ok" });
  assert.deepEqual(text(null, null), { text: "", tone: "unknown" }, "nothing is made up");
  assert.deepEqual(text(null, null, { online: false }), { text: "", tone: "offline" });
  assert.equal(text("ready", vitals({ health: 20 })).text, "Badly damaged");
  assert.equal(text("ready", vitals({ health: 100 })).text, "Ready");
  assert.equal(text("ready", vitals({ shields: { faces: [100, 0] } })).text, "Shields down");
  assert.equal(text("need-help", vitals({ health: 100 })).text, "Need help");
  assert.equal(text("ready", vitals(null, { condition: "downed" })).text, "Downed");
});

test("those in trouble come first, and nobody moves while somebody reads", () => {
  const calm = [member("d"), member("me", "need-help", { me: true }), member("c", null, { online: false }), member("b", "ready"), member("a", "repairing")];
  assert.deepEqual(tileOrder(calm), ["a", "b", "d", "c"]);
  const trouble = calm.map((each) => ({ d: member("d", "under-attack"), b: member("b", "shields-down"), c: member("c", "need-help") })[each.id] ?? each);
  assert.deepEqual(tileOrder(trouble), ["c", "d", "b", "a"]);
  assert.deepEqual(tileOrder(trouble, ["a", "b", "d", "c"], true), ["a", "b", "d", "c"]);
  assert.deepEqual(tileOrder([...trouble.slice(1), member("e", "need-help")], ["a", "b", "d", "c"], true), ["a", "b", "c", "e"], "only who is new or gone changes something");
});

test("who needs the others is named, and not the player", () => {
  const all = [member("a", "under-attack"), member("b", "need-help"), member("me", "need-help", { me: true }), member("c", "damaged"), member("d", "downed"), member("e", "need-help")];
  assert.equal(troubleText(all.slice(0, 4)), "B needs help. A is under attack.");
  assert.equal(troubleText(all), "B needs help. E needs help. D is downed. And 1 more.");
  assert.equal(troubleText([member("a", "ready")]), "");
  assert.equal(troubleKey(all[2]), null);
  assert.equal(troubleKey(all[3]), null);
  assert.notEqual(troubleKey(all[0]), troubleKey({ ...all[0], card: { ...all[0].card, at: 1001 } }), "pressed again");
});

test("only warnings are worth hearing, not numbers", () => {
  const said = (vehicle, player) => alertsOf({ vehicle, player }).map(({ text }) => text);
  assert.deepEqual(said(ship({ health: 60, shields: { faces: [90, 40, 10, 1] } })), []);
  assert.deepEqual(said(ship({ shields: { faces: [90, 40, 0, 1] }, warnings: ["missile"] })), ["Missile incoming", "Left shield down"]);
  assert.deepEqual(said(ship({ shields: { faces: [0, 0] }, health: 30 })), ["Shields down", "Hull badly damaged"]);
  assert.deepEqual(said(ship({ shields: { faces: [0, 0] }, landed: true })), [], "only switched off");
  assert.deepEqual(said(null, { condition: "downed", oxygen: 20 }), ["Downed", "Oxygen low"]);
  assert.deepEqual(alertsOf(null), []);
});

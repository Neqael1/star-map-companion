import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { earningId, recordCompleted } from "../web/earnings.js";
import {
  answerWhole, coveredContracts, coversTracked, divideDraft, draftProblem, dropPart, enterLoad, fitProblem, followLog, followNews, hasCargoAboard, haulNews, haulRequest, haulsToClose,
  isAsSent, isPaidByGame, joinDraft, loadAmount, loggedDefinition, loseCrew, lostCrews, missingParts, nearParts, ownDoing, partFits, partNote, partOf, partProgress, payDelivered, payEnded, payFinished, postKey, postReason, putParts, restoreWhole, rewardText, sameContractHauls,
  stopsFromPart, strayCargo, strayParts, suggestParts, takePart, tidyHauls, wholeQuestion, wrongTotals,
} from "../web/hauls.js";
import { cargoLots } from "../web/mission-cargo.js";
import { createMissionSync } from "../web/mission-sync.js";
import { mergePlans } from "../web/plan-sync.js";
import { followContract, joinParts, splitMission } from "../web/runs.js";
import { haulServer, reportProgress } from "./hauls-server.mjs";

const { locations } = JSON.parse(readFileSync(new URL("../data/map.json", import.meta.url), "utf8"));
const { ships } = JSON.parse(readFileSync(new URL("../data/cargo-ships.json", import.meta.url), "utf8"));
const shipById = (id) => ships.find((ship) => ship.id === id);
const sync = (newId) => createMissionSync({ cargoLocations: locations.filter(({ kind }) => kind !== "body"), newId });
const counter = (prefix) => { let next = 0; return () => prefix + ++next; };
const scu = (commodity, amount) => ({ commodity, amount, unit: "SCU" });
const stop = (location, extra = {}) => ({ location, completed: false, ...extra });
const place = (id) => ({ id, name: "The " + id });
const emptyPlan = (missions = [], rest = {}) => ({ missions, splits: {}, hauls: {}, dismissed: [], ...rest });

function freeze(value) {
  if (value && typeof value === "object") Object.values(Object.freeze(value)).forEach(freeze);
  return value;
}

/** A shared contract as the game's log gives it: four pickups without cargo, and the total at the end. */
const marker = (location, completed = false, objective = null) => ({ location, options: [], completed, objective });
const loggedHaul = (extra = {}) => ({
  id: "contract-1", definition: "def-1", title: "Senior | Small Haul | to Levski", system: null,
  objective: "Deliver 0/120 SCU of Copper to Levski",
  pickups: ["everus", "baijini", "seraphim", "tressler"].map((id) => marker(id)),
  deliveries: [marker("levski", false, "Deliver 0/120 SCU of Copper to Levski")], ...extra,
});
function imported(haul = loggedHaul(), id = "whole") {
  const queue = [];
  sync(() => id).importHauls(queue, { hauls: [haul], ended: [] }, new Set());
  return { ...queue[0], included: true };
}

/** Cargo by kind, ends, state and box size of some missions or requests, to compare before and after. */
function tally(missions) {
  const counts = {};
  const { lots, unresolved } = cargoLots(missions);
  assert.deepEqual(unresolved, []);
  for (const lot of lots) {
    for (const { size, count } of lot.boxes ?? [{ size: "loose", count: lot.amount }]) {
      const key = [lot.commodity.toLowerCase(), lot.pickup, lot.delivery, lot.aboard, size].join("/");
      counts[key] = (counts[key] ?? 0) + count;
    }
  }
  return counts;
}
const asMissions = (request) => request.parts.map((part, index) => ({ id: "x" + index, ...stopsFromPart(part) }));
const request = (mission, draft, extra) => haulRequest(mission, draft, { key: "k", note: "", place, ...extra });

test("a contract from the log becomes one part for each pickup, with what is known of its cargo", () => {
  const mission = freeze(imported());
  const draft = suggestParts(mission);
  assert.deepEqual(draft.parts.map(({ mine, loads }) => [mine, loads.map(({ commodity, amount, pickup, delivery }) => [commodity, amount, pickup, delivery])]),
    ["everus", "baijini", "seraphim", "tressler"].map((id) => [false, [["Copper", null, id, "levski"]]]));
  const { parts, title, contract, note } = request(mission, draft, { definition: "def-1" });
  assert.deepEqual([title, contract, note], ["Senior | Small Haul | to Levski", { id: "contract-1", definition: "def-1" }, null]);
  assert.deepEqual(parts[0], {
    pickups: [{ place: place("everus"), cargo: [{ commodity: "Copper", amount: null }], boxes: [], done: false }],
    deliveries: [{ place: place("levski"), cargo: [{ commodity: "Copper", amount: null }], boxes: [], done: false }], mine: false,
  });
});

test("what only telemetry knows of a contract isn't posted", () => {
  const telemetry = { key: "secret key", definition: "secret definition", title: "secret title", objective: "secret objective", completed: 77, total: 88 };
  const mission = freeze({ ...imported(), telemetry });
  const logged = [loggedHaul({ id: "contract-2", definition: "def-2" }), loggedHaul()];
  assert.equal(loggedDefinition(mission, logged), "def-1");
  assert.equal(loggedDefinition(mission, []), null, "a log that doesn't have it any more");
  assert.equal(loggedDefinition(mission, [loggedHaul({ definition: "" })]), null);
  assert.equal(loggedDefinition({ ...mission, log: undefined }, logged), null);
  for (const definition of [undefined, null, loggedDefinition(mission, [])]) {
    const sent = request(mission, suggestParts(mission), { definition });
    assert.deepEqual(sent.contract, { id: "contract-1", definition: null });
    assert.doesNotMatch(JSON.stringify(sent), /secret|telemetry|77|88/);
  }
  // One that was never in the log has no ID of the game either.
  assert.equal(request({ ...mission, log: undefined }, suggestParts(mission)).contract, null);
});

test("a contract that says nothing of its cargo can be posted all the same", () => {
  const silent = loggedHaul({ objective: null, pickups: [marker("everus"), marker("baijini", true), marker("seraphim", true)], deliveries: [marker("levski")] });
  const mission = imported(silent);
  const draft = suggestParts(mission);
  // What was picked up is aboard the player's ship, so nobody else can fly it.
  assert.deepEqual(draft.parts.map(({ mine }) => mine), [false, true, true]);
  assert.equal(takePart(draft, draft.parts[1].id, false).parts[1].mine, true);
  const { parts } = request(mission, draft);
  assert.deepEqual(parts.map(({ pickups, deliveries }) => [pickups[0].done, pickups[0].cargo, deliveries[0].cargo]), [[false, [], []], [true, [], []], [true, [], []]]);
  assert.equal(draftProblem(draft), "");
});

test("amounts can be typed in, the last one follows, and a sum that is wrong is pointed out", () => {
  let draft = suggestParts(imported());
  const ids = draft.parts.map(({ loads }) => loads[0].id);
  for (const [index, amount] of [[0, 40], [1, 30], [2, 20]]) draft = enterLoad(draft, ids[index], { amount });
  const last = draft.parts[3].loads[0];
  assert.deepEqual([last.amount, loadAmount(draft, last)], [null, 30]);
  assert.deepEqual(wrongTotals(draft), []);
  const sent = request(imported(), draft).parts.map(({ deliveries }) => deliveries[0].cargo[0].amount);
  assert.deepEqual(sent, [40, 30, 20, 30]);
  assert.equal(wrongTotals(enterLoad(draft, ids[3], { amount: 50 }))[0].entered, 140);
  assert.equal(wrongTotals(enterLoad(draft, ids[0], { amount: 100 }))[0].entered, 150);
  assert.equal(loadAmount(enterLoad(draft, ids[0], { amount: null }), last), null);
  for (const amount of [0, -1, 1.5, 1e9, NaN]) assert.deepEqual(enterLoad(draft, ids[0], { amount }), draft, "ignored");
});

test("the total counts again once everything that it covers is in one part", () => {
  let draft = suggestParts(imported());
  while (draft.parts.length > 1) {
    const joined = joinDraft(draft, draft.parts[0].id, draft.parts[1].id);
    assert.equal(joined.reason, null);
    draft = joined.draft;
  }
  const [part] = request(imported(), draft).parts;
  assert.equal(part.pickups.length, 4);
  assert.deepEqual(part.deliveries.map(({ cargo }) => cargo), [[{ commodity: "Copper", amount: 120 }]]);
  assert.deepEqual(stopsFromPart(part).deliveries, [{ location: "levski", completed: false, cargo: [scu("Copper", 120)] }]);
});

test("cargo whose pickup or delivery isn't known stays together, and none of it is left out", () => {
  const mission = {
    id: "m", title: "Mixed", pickups: [stop("everus", { cargo: [scu("Copper", 10)] }), stop("baijini"), stop("seraphim", { cargo: [scu("Copper", 5)] })],
    deliveries: [stop("levski", { cargo: [scu("Copper", 9)] }), stop("tressler", { cargo: [scu("Copper", 6)] })],
  };
  const draft = suggestParts(mission);
  assert.equal(draft.parts.length, 1);
  const [part] = request(mission, draft).parts;
  assert.deepEqual(part.pickups.map(({ place, cargo }) => [place.id, cargo.map(({ amount }) => amount)]), [["everus", [10]], ["seraphim", [5]], ["baijini", []]]);
  assert.deepEqual(part.deliveries.map(({ place, cargo }) => [place.id, cargo.map(({ amount }) => amount)]), [["levski", [9]], ["tressler", [6]]]);
  assert.match(divideDraft(draft, "p1", { [draft.parts[0].loads[0].id]: true }).reason, /both ends/);
  // A delivery can also name something that no pickup has.
  const extra = { id: "m", title: "X", pickups: [stop("everus", { cargo: [scu("Copper", 10)] }), stop("baijini", { cargo: [scu("Copper", 5)] })], deliveries: [stop("levski", { cargo: [scu("Copper", 15), scu("Tin", 4)] })] };
  const all = request(extra, suggestParts(extra)).parts.flatMap(({ deliveries }) => deliveries).flatMap(({ cargo }) => cargo);
  assert.deepEqual(all.map(({ commodity, amount }) => [commodity, amount]), [["Copper", 10], ["Copper", 5], ["Tin", 4]]);
});

test("what is delivered already isn't posted, nor is what the game counts as done of a delivery", () => {
  const mission = {
    id: "m", title: "Two", pickups: [stop("everus", { completed: true, cargo: [scu("Copper", 30)] })],
    deliveries: [stop("levski", { completed: true, cargo: [scu("Copper", 10)] }), stop("tressler", { cargo: [scu("Copper", 20)] })],
  };
  const [part, ...others] = request(mission, suggestParts(mission)).parts;
  assert.equal(others.length, 0);
  assert.deepEqual([part.mine, part.deliveries.map(({ place, cargo }) => [place.id, cargo[0].amount])], [true, [["tressler", 20]]]);
  const partly = imported(loggedHaul({ deliveries: [marker("levski", false, "Deliver 50/120 SCU of Copper to Levski")] }));
  assert.equal(suggestParts(partly).totals[0].items[0].amount, 70);
});

test("a part is divided by SCU or whole boxes, never by more than there is", () => {
  const loose = { id: "m", title: "L", pickups: [stop("everus", { cargo: [scu("Copper", 100)] })], deliveries: [stop("levski", { cargo: [scu("Copper", 100)] })] };
  const draft = suggestParts(loose);
  const [{ id, loads: [load] }] = draft.parts;
  for (const amount of [101, 1.5, -4, "5"]) assert.match(divideDraft(draft, id, { [load.id]: amount }).reason, /whole SCU/, String(amount));
  assert.match(divideDraft(draft, id, {}).reason, /Choose what/);
  assert.match(divideDraft(draft, id, { [load.id]: true }).reason, /Leave something/);
  assert.match(divideDraft(draft, id, { [load.id]: 100 }).reason, /Leave something/);
  const { draft: two } = divideDraft(draft, id, { [load.id]: 36 });
  assert.deepEqual(two.parts.map(({ loads }) => loads[0].amount), [64, 36]);
  assert.deepEqual(tally(asMissions(request(loose, two))), tally([loose]));
  assert.deepEqual(joinDraft(two, two.parts[0].id, two.parts[1].id).draft.parts.map(({ loads }) => loads.map(({ amount }) => amount)), [[100]]);

  const boxed = { id: "m", title: "B", pickups: [stop("everus", { boxes: [{ commodity: "Tin", counts: { 8: 3, 16: 1 }, delivery: "levski" }] })], deliveries: [stop("levski")] };
  const boxes = suggestParts(boxed);
  const boxLoad = boxes.parts[0].loads[0].id;
  for (const counts of [{ 8: 4 }, { 8: -1 }, { 8: 0.5 }]) assert.match(divideDraft(boxes, "p1", { [boxLoad]: counts }).reason, /whole boxes/);
  const divided = divideDraft(boxes, "p1", { [boxLoad]: { 8: 2 } }).draft;
  assert.deepEqual(request(boxed, divided).parts.map(({ pickups }) => pickups[0].boxes), [[{ size: 8, count: 1 }, { size: 16, count: 1 }], [{ size: 8, count: 2 }]]);
  assert.deepEqual(tally(asMissions(request(boxed, divided))), tally([boxed]));

  const unknown = suggestParts(imported());
  assert.match(divideDraft(unknown, "p1", { l1: 5 }).reason, /Enter how much/);
});

test("limits of the community are kept", () => {
  const mission = { id: "m", title: "L", pickups: [stop("everus", { cargo: [scu("Copper", 900)] })], deliveries: [stop("levski", { cargo: [scu("Copper", 900)] })] };
  let draft = suggestParts(mission);
  for (let count = 1; count < 50; count++) draft = divideDraft(draft, "p1", { l1: 1 }).draft;
  assert.equal(draft.parts.length, 50);
  assert.match(divideDraft(draft, "p1", { l1: 1 }).reason, /50 parts/);
  assert.deepEqual(tally(asMissions(request(mission, draft))), tally([mission]));
  const wide = { id: "m", title: "W", pickups: Array.from({ length: 13 }, (_, index) => stop("p" + index)), deliveries: [stop("levski")] };
  let joined = suggestParts(wide);
  for (let count = 1; count < 12; count++) joined = joinDraft(joined, "p1", joined.parts[1].id).draft;
  assert.match(joinDraft(joined, "p1", joined.parts[1].id).reason, /12 pickups/);
  assert.equal(request({ ...mission, title: "x".repeat(300) }, draft, { note: "n".repeat(300) }).note.length, 200);
});

let seed = 7;
const random = (limit) => (seed = (seed * 48271) % 2147483647) % limit;
const pick = (list) => list[random(list.length)];
const SITES = ["everus", "baijini", "seraphim", "tressler", "levski", "orison"];

/** A mission whose cargo is fully known, in one of the forms that the app has. */
function knownMission(id = "m") {
  const pickups = [];
  const deliveries = [];
  const several = random(2);
  if (random(2)) {
    for (let index = 0; index <= random(3); index++) {
      const target = "d" + (several ? index : 0);
      const boxes = [{ commodity: "C" + (random(2) ? index : 0), counts: { [pick([1, 2, 4])]: 1 + random(9), [pick([8, 16, 32])]: 1 + random(5) }, delivery: target }];
      pickups.push(stop("p" + index, { completed: random(4) === 0, boxes }));
      if (several || !index) deliveries.push(stop(target));
    }
  } else if (random(2)) {
    const amounts = Array.from({ length: 1 + random(3) }, () => 1 + random(300));
    pickups.push(stop("p", { cargo: [scu("Ore", amounts.reduce((a, b) => a + b))], completed: random(4) === 0 }));
    amounts.forEach((amount, index) => deliveries.push(stop("d" + index, { cargo: [scu("Ore", amount)] })));
  } else {
    const amounts = Array.from({ length: 1 + random(3) }, () => 1 + random(300));
    amounts.forEach((amount, index) => pickups.push(stop("p" + index, { cargo: [scu("Ore", amount), ...(index ? [] : [scu("Gas", 7)])], completed: random(4) === 0 })));
    deliveries.push(stop("d", { cargo: [scu("Ore", amounts.reduce((a, b) => a + b)), scu("Gas", 7)] }));
  }
  return { id, title: "Random", included: true, pickups, deliveries };
}

/** Join and divide a draft at random. */
function shuffleDraft(draft) {
  for (let step = 0; step < 8; step++) {
    const part = pick(draft.parts);
    if (random(3) && draft.parts.length > 1) ({ draft } = joinDraft(draft, part.id, pick(draft.parts).id));
    else {
      const take = Object.fromEntries(part.loads.map((load) => [load.id, !random(3) ? true : !random(3) ? 0 :
        load.boxes ? Object.fromEntries(load.boxes.map(({ size, count }) => [size, random(count + 1)])) : random((load.amount ?? 1) + 1)]));
      ({ draft } = divideDraft(draft, part.id, take));
    }
  }
  return draft;
}

test("joining and dividing in any order keep every box and every SCU at both ends", () => {
  let divided = 0;
  for (let round = 0; round < 400; round++) {
    const mission = freeze(knownMission());
    const draft = shuffleDraft(suggestParts(mission));
    const { parts } = request(mission, draft);
    if (draft.parts.length > suggestParts(mission).parts.length) divided++;
    // By place and kind, since a joined part can have several pickups and deliveries of one kind.
    const ends = (list) => {
      const counts = {};
      for (const [role, stops] of list) for (const { id, cargo, boxes = [], done } of stops) {
        for (const { commodity, amount } of cargo) counts[[role, id, commodity, done]] = (counts[[role, id, commodity, done]] ?? 0) + amount;
        if (role === "pickup") for (const { size, count } of boxes) counts[[role, id, size]] = (counts[[role, id, size]] ?? 0) + count;
      }
      return Object.entries(counts).sort(([a], [b]) => a < b ? -1 : 1);
    };
    const { lots } = cargoLots([mission]);
    const wanted = ends([
      ["pickup", lots.map((lot) => ({ id: lot.pickup, cargo: [lot], boxes: lot.boxes, done: lot.aboard }))],
      ["delivery", lots.map((lot) => ({ id: lot.delivery, cargo: [lot], done: false }))],
    ]);
    const got = ends(parts.flatMap(({ pickups, deliveries }) => [["pickup", pickups], ["delivery", deliveries]])
      .map(([role, stops]) => [role, stops.map(({ place, ...rest }) => ({ id: place.id, ...rest }))]));
    assert.deepEqual(got, wanted);
    for (const part of parts) assert.equal(part.mine, part.pickups.some(({ done }) => done) || part.mine);
    // A part with one pickup or one delivery is exactly what the planner reads back.
    const clear = parts.every(({ pickups, deliveries }) => new Set(pickups.map(({ place }) => place.id)).size === 1 || new Set(deliveries.map(({ place }) => place.id)).size === 1);
    if (clear) assert.deepEqual(tally(asMissions({ parts })), tally([mission]));
  }
  assert.ok(divided > 60, "only " + divided);
});

/** A player with a plan, in a community. */
function player(community, me, plan = emptyPlan()) {
  const newId = counter(me + "-");
  const it = {
    me, plan, newId,
    post(id, edit = (draft) => draft, log) {
      const mission = it.plan.missions.find((mission) => mission.id === id);
      const sent = haulRequest(mission, edit(suggestParts(mission)), { key: postKey(mission) ?? mission.id, note: "", definition: "def-1", place });
      const haul = community.post(me, sent);
      it.plan = putParts(freeze(it.plan), haul, { me, server: community.server, newId, original: mission, log: log ?? mission.log?.id }).plan;
      return haul;
    },
    claim(haul, part, options) {
      const answer = community.claim(me, haul, part);
      it.plan = putParts(freeze(it.plan), answer, { me, server: community.server, newId, parts: [part], ...options }).plan;
    },
    hear() { it.plan = followNews(freeze(it.plan), community.news(me, Object.keys(it.plan.hauls)), newId); },
    read(log) {
      sync(newId).importHauls(it.plan.missions = structuredClone(it.plan.missions), log, new Set([...it.plan.dismissed, ...coveredContracts(it.plan)]));
      it.plan = followLog(it.plan, log).plan;
      it.plan = { ...it.plan, missions: followContract(it.plan.missions, log.ended).missions };
    },
    report() { reportProgress(community, me, it.plan); },
    done(index, key = "pickups") { it.plan = structuredClone(it.plan); it.plan.missions[index][key][0].completed = true; },
  };
  return it;
}
const pickupsOf = (plan) => plan.missions.map(({ pickups }) => pickups.map(({ location }) => location));
const mineFirst = (draft) => takePart(draft, draft.parts[0].id, true);

test("posting leaves the poster's own parts in the plan, and the log doesn't bring the whole back", () => {
  const community = haulServer();
  const whole = imported();
  const other = { id: "o", title: "Other", pickups: [stop("orison")], deliveries: [stop("levski")] };
  const ada = player(community, "a1", emptyPlan([whole, other]));
  const haul = ada.post("whole", mineFirst);
  assert.deepEqual(pickupsOf(ada.plan), [["everus"], ["orison"]]);
  const [own] = ada.plan.missions;
  assert.deepEqual([own.title, own.included, own.contract, own.haul], [whole.title + " (part 1 of 4)", true, "contract-1", { id: haul.id, part: "q1", claim: haul.parts[0].claim, server: "club/a" }]);
  assert.deepEqual(ada.plan.dismissed, ["contract-1"], "so that a page of an older version leaves it alone too");
  ada.read({ hauls: [loggedHaul()], ended: [] });
  assert.equal(ada.plan.missions.length, 2);
  // Without a part of one's own it leaves the plan, and is still kept for putting it back.
  const bo = player(community, "b2", emptyPlan([imported()]));
  bo.post("whole");
  assert.deepEqual(bo.plan.missions, []);
  bo.read({ hauls: [loggedHaul()], ended: [] });
  assert.deepEqual(bo.plan.missions, []);
});

test("posting again after a lost answer finds the same haul, also when the page was closed in between", () => {
  const community = haulServer();
  const ada = player(community, "a1", emptyPlan([imported()]));
  const mission = ada.plan.missions[0];
  const sent = haulRequest(mission, mineFirst(suggestParts(mission)), { key: postKey(mission) ?? mission.id, note: "", place });
  const lost = community.post("a1", sent);
  assert.equal(ada.post("whole").id, lost.id);
  assert.deepEqual([community.hauls.size, pickupsOf(ada.plan)], [1, [["everus"]]], "as it was sent the first time");
  assert.ok(isAsSent(lost, sent));
  assert.ok(!isAsSent(lost, { ...sent, note: "Another" }));

  const later = player(community, "a1", emptyPlan([imported(loggedHaul(), "whole")]));
  later.hear();
  assert.deepEqual(pickupsOf(later.plan), [["everus"]], "finished from the community's news");
  assert.equal(later.plan.hauls[lost.id].original.id, "whole");
});

test("a part with cargo aboard is posted as the poster's, and is still aboard afterwards", () => {
  const community = haulServer();
  const whole = imported(loggedHaul({ pickups: [marker("everus", true), marker("baijini")] }));
  const ada = player(community, "a1", emptyPlan([whole]));
  ada.post("whole");
  assert.deepEqual(ada.plan.missions.map(({ pickups }) => [pickups[0].location, pickups[0].completed]), [["everus", true]]);
  assert.ok(hasCargoAboard(ada.plan.missions));
});

test("the whole mission can be put back after closing, with what was done, and posted anew", () => {
  const community = haulServer();
  const whole = imported();
  const ada = player(community, "a1", emptyPlan([{ id: "o", title: "O", pickups: [], deliveries: [stop("levski")] }, whole]));
  const haul = ada.post("whole", mineFirst);
  let back = restoreWhole(ada.plan, haul.id, community.close("a1", haul.id, "cancelled"), ada.newId);
  assert.equal(back.reason, null);
  assert.deepEqual(back.plan.missions.map(({ id }) => id), ["o", "whole"]);
  assert.deepEqual([back.plan.hauls, back.plan.dismissed], [{}, []]);
  const { postKey: key, undone, ...same } = back.plan.missions[1];
  assert.deepEqual([same, undone], [whole, [haul.id]]);
  ada.plan = back.plan;
  ada.hear();
  assert.equal(ada.plan.missions[1].id, "whole", "the closed haul doesn't take it out again");
  assert.notEqual(ada.post("whole").id, haul.id);
  assert.ok(key && key !== "whole");

  // Cargo that is partly on the way can't be told by one mission.
  const bo = player(community, "b2", emptyPlan([imported(loggedHaul({ id: "c2" }), "w2")]));
  const mixed = bo.post("w2", (draft) => takePart(joinDraft(divided(draft), "p1", "p2").draft, "p1", true));
  bo.done(0);
  back = restoreWhole(bo.plan, mixed.id, community.close("b2", mixed.id, "cancelled"), bo.newId);
  assert.match(back.reason, /some hasn't/);
  assert.equal(back.plan, bo.plan);
});
/** The first pickup's cargo in two parts. */
function divided(draft) {
  const known = enterLoad(draft, "l1", { amount: 40 });
  return divideDraft(known, "p1", { l1: 10 }).draft;
}

test("claiming replaces the whole contract, whichever came first, and takes over what was done", () => {
  for (const first of ["log", "claim"]) {
    const community = haulServer();
    const haul = player(community, "a1", emptyPlan([imported()])).post("whole");
    const bo = player(community, "b2");
    const log = { hauls: [loggedHaul()], ended: [] };
    if (first === "log") {
      bo.read(log);
      bo.done(0);
      assert.deepEqual(strayCargo(bo.plan, haul, ["q2"]), ["everus"], "aboard, but not in that part");
      assert.deepEqual(strayCargo(bo.plan, haul, ["q1"]), []);
    }
    bo.claim(haul.id, "q1");
    bo.read(log);
    assert.deepEqual(pickupsOf(bo.plan), [["everus"]], first);
    assert.equal(bo.plan.missions[0].pickups[0].completed, first === "log");
    bo.claim(haul.id, "q3");
    bo.claim(haul.id, "q3");
    assert.deepEqual(pickupsOf(bo.plan), [["everus"], ["seraphim"]]);
    assert.equal(new Set(bo.plan.missions.map(earningId)).size, 1);
  }
});

test("a whole contract with cargo aboard that no part has isn't dropped without asking", () => {
  const community = haulServer();
  const haul = player(community, "a1", emptyPlan([imported()])).post("whole");
  const bo = player(community, "b2");
  bo.read({ hauls: [loggedHaul()], ended: [] });
  bo.done(0);
  bo.claim(haul.id, "q2");
  assert.equal(bo.plan.missions.length, 2);
  const whole = bo.plan.missions.find((mission) => !partOf(mission));
  assert.deepEqual(wholeQuestion(bo.plan, whole), { haul: haul.id, title: haul.title, stray: ["everus"] });
  // Claiming that part as well answers it.
  const both = player(community, "b2", structuredClone(bo.plan));
  both.claim(haul.id, "q1");
  assert.deepEqual(both.plan.missions.map(({ pickups }) => [pickups[0].location, pickups[0].completed]).sort(), [["baijini", false], ["everus", true]]);
  const only = answerWhole(freeze(bo.plan), whole, haul.id, true);
  assert.deepEqual([pickupsOf(only), only.dismissed], [[["baijini"]], ["contract-1"]]);
  // What the game says was picked up may be somebody else's.
  const cy = player(community, "c3");
  cy.read({ hauls: [loggedHaul({ pickups: loggedHaul().pickups.map((it) => ({ ...it, completed: it.location === "everus" })) })], ended: [] });
  cy.claim(haul.id, "q4");
  assert.deepEqual(pickupsOf(cy.plan), [["tressler"]]);
});

test("a contract with another ID is asked about, not guessed", () => {
  const community = haulServer();
  const haul = player(community, "a1", emptyPlan([imported()])).post("whole");
  const theirs = loggedHaul({ id: "contract-2" });
  const claimed = () => {
    const bo = player(community, "b2");
    bo.claim(haul.id, "q1");
    bo.read({ hauls: [theirs], ended: [] });
    return bo;
  };
  const bo = claimed();
  const whole = bo.plan.missions.find((mission) => !partOf(mission));
  assert.deepEqual(wholeQuestion(bo.plan, whole, "def-1"), { haul: haul.id, title: haul.title, stray: [] });
  assert.equal(wholeQuestion(bo.plan, whole, "def-9"), null, "another definition");
  assert.equal(wholeQuestion(bo.plan, { ...whole, telemetry: { definition: "def-9" } }), null, "telemetry may tell it here, as nothing is sent");
  assert.equal(wholeQuestion(bo.plan, { ...whole, title: "Junior" }, "def-1"), null);
  assert.equal(wholeQuestion(bo.plan, { ...whole, pickups: whole.pickups.slice(1) }, "def-1"), null);

  const other = answerWhole(freeze(bo.plan), whole, haul.id, false);
  assert.equal(other.missions.length, 2);
  assert.equal(wholeQuestion(other, other.missions.find((mission) => !partOf(mission)), "def-1"), null, "asked once");

  bo.plan = answerWhole(bo.plan, whole, haul.id, true);
  bo.read({ hauls: [theirs], ended: [] });
  assert.deepEqual(pickupsOf(bo.plan), [["everus"]]);
  bo.claim(haul.id, "q2");
  bo.read({ hauls: [], ended: [{ id: "contract-2", outcome: "Complete" }] });
  assert.deepEqual(bo.plan.missions.map(({ log }) => log.ended), ["complete", "complete"], "it now follows the game's own ID");
  // Once the log has shown the haul's own ID, a second contract of the same kind is certainly another one.
  const cy = player(community, "c3");
  cy.claim(haul.id, "q4");
  cy.read({ hauls: [loggedHaul(), theirs], ended: [] });
  assert.deepEqual(cy.plan.missions.map((mission) => wholeQuestion(cy.plan, mission, "def-1")), [null, null]);
});

test("a mission tracked in the game but not in its log is covered too", () => {
  const community = haulServer();
  const { log, ...tracked } = imported();
  const ada = player(community, "a1", emptyPlan([{ ...tracked, telemetry: { key: "k", definition: "def-1", title: tracked.title } }]));
  const haul = ada.post("whole");
  assert.ok(coversTracked(ada.plan, "k"));
  assert.equal(haul.contract, null);
  assert.ok(!coversTracked(ada.plan, "other"));
});

test("news from the log ticks a stop once, and only where it can mean this part", () => {
  const community = haulServer();
  const haul = player(community, "a1", emptyPlan([imported()])).post("whole", divided);
  assert.deepEqual(haul.parts.map(({ pickups }) => pickups[0].place.id), ["everus", "everus", "baijini", "seraphim", "tressler"]);
  const bo = player(community, "b2");
  bo.claim(haul.id, "q1");
  bo.claim(haul.id, "q3");
  const log = { hauls: [loggedHaul({ pickups: loggedHaul().pickups.map((it) => ({ ...it, completed: true })) })], ended: [] };
  bo.read(log);
  assert.deepEqual(bo.plan.missions.map(({ pickups }) => pickups[0].completed), [false, true], "two parts load at the first place");
  bo.plan = structuredClone(bo.plan);
  bo.plan.missions[1].pickups[0].completed = false;
  bo.read(log);
  assert.equal(bo.plan.missions[1].pickups[0].completed, false, "undone by the player");
  assert.equal(followLog(freeze(bo.plan), log).changed, false);
});

test("the contract's end closes the parts, pays once, and closes the poster's haul", () => {
  const community = haulServer();
  const ada = player(community, "a1", emptyPlan([imported()]));
  const haul = ada.post("whole", (draft) => takePart(mineFirst(draft), "p2", true));
  const bo = player(community, "b2");
  bo.claim(haul.id, "q3");
  const ended = { hauls: [], ended: [{ id: "contract-1", outcome: "Complete" }] };
  for (const it of [ada, bo]) it.read(ended);
  assert.ok([...ada.plan.missions, ...bo.plan.missions].every(({ log, pickups, deliveries }) => log.ended === "complete" && [...pickups, ...deliveries].every(({ completed }) => completed)));
  let earnings = [];
  for (const mission of ada.plan.missions) earnings = recordCompleted(earnings, mission, { at: 5, earned: 900 });
  assert.deepEqual(earnings, [{ id: "contract-1", title: loggedHaul().title, at: 5, amount: 900, source: "game" }]);
  assert.deepEqual(haulsToClose(ada.plan, community.news("a1")), [{ id: haul.id, outcome: "delivered" }]);
  assert.deepEqual(haulsToClose(bo.plan, community.news("b2")), [], "it is the poster's");
  community.close("a1", haul.id, "delivered");
  assert.deepEqual(haulsToClose(ada.plan, community.news("a1", [haul.id])), []);
  const cy = player(community, "c3", emptyPlan([imported()]));
  cy.post("whole");
  cy.read({ hauls: [], ended: [{ id: "contract-1", outcome: "Abandon" }] });
  assert.equal(haulsToClose(cy.plan, community.news("c3"))[0].outcome, "cancelled");
});

test("a part that was freed or whose haul was closed stays, and says so", () => {
  const community = haulServer();
  const haul = player(community, "a1", emptyPlan([imported()])).post("whole");
  const bo = player(community, "b2");
  bo.claim(haul.id, "q1");
  bo.done(0);
  bo.hear();
  assert.equal(partNote(bo.plan.missions[0]), "");
  community.free("a1", haul.id, "q1");
  const before = bo.plan;
  bo.plan = followNews(before, community.news("b2"), bo.newId, null);
  assert.equal(bo.plan, before, "one answer isn't enough, since another tab may know more");
  bo.hear();
  assert.equal(bo.plan.missions[0].haulState, "freed");
  assert.match(partNote(bo.plan.missions[0]), /was freed.*picked up/);

  // Kept: a mission of the player's own, without the whole contract coming back beside it.
  const kept = dropPart(freeze(bo.plan), haul.id, "q1", { keep: true });
  assert.deepEqual([kept.missions[0].haul, kept.missions[0].haulState, kept.missions[0].pickups[0].completed], [undefined, undefined, true]);
  const again = player(community, "b2", structuredClone(kept));
  again.read({ hauls: [loggedHaul()], ended: [] });
  again.hear();
  assert.deepEqual([pickupsOf(again.plan), partNote(again.plan.missions[0])], [[["everus"]], ""]);
  again.claim(haul.id, "q1");
  assert.equal(again.plan.missions.length, 1, "claimed again, it is the same mission");
  assert.ok(again.plan.missions[0].haul.claim && !again.plan.missions[0].kept && again.plan.missions[0].pickups[0].completed);

  // Held again, but under a claim that this plan doesn't have.
  bo.hear();
  assert.equal(bo.plan.missions[0].haulState, "again");
  community.close("a1", haul.id, "cancelled");
  bo.hear();
  assert.equal(bo.plan.missions[0].haulState, "cancelled");
  assert.deepEqual(dropPart(bo.plan, haul.id, "q1").missions, []);
  assert.deepEqual(dropPart(bo.plan, haul.id, "q1").hauls, {});
  community.hauls.clear();
  bo.hear();
  assert.equal(bo.plan.missions[0].haulState, "gone");
});

test("nothing is concluded without news, or from another community's", () => {
  const community = haulServer();
  const haul = player(community, "a1", emptyPlan([imported()])).post("whole");
  const bo = player(community, "b2");
  bo.claim(haul.id, "q1");
  const elsewhere = haulServer({ server: "club/b" });
  for (const news of [null, { state: "unreachable" }, { ...community.news("b2"), state: "loading" }, elsewhere.news("b2")]) assert.equal(followNews(bo.plan, news, bo.newId), bo.plan);
  // Its details may not have been read yet.
  assert.equal(followNews(bo.plan, { ...community.news("b2"), mine: [] }, bo.newId), bo.plan);
});

test("parts claimed elsewhere can be put into the plan with their progress", () => {
  const community = haulServer();
  const haul = player(community, "a1", emptyPlan([imported()])).post("whole");
  const { claim } = community.claim("b2", haul.id, "q1").parts[0];
  community.progress("b2", haul.id, "q1", { claim, pickups: [true], deliveries: [false] });
  const bo = player(community, "b2");
  assert.deepEqual(missingParts(bo.plan, community.get("b2", haul.id), "b2").map(({ id }) => id), ["q1"]);
  bo.claim(haul.id, "q1");
  assert.equal(bo.plan.missions[0].pickups[0].completed, true);
  assert.deepEqual(missingParts(bo.plan, community.get("b2", haul.id), "b2"), []);
});

test("another haul with the same contract is pointed out", () => {
  const community = haulServer();
  const one = player(community, "a1", emptyPlan([imported()])).post("whole");
  const two = player(community, "c3", emptyPlan([imported()])).post("whole");
  const bo = player(community, "b2");
  assert.deepEqual(sameContractHauls(bo.plan, two), []);
  bo.claim(one.id, "q1");
  assert.deepEqual(sameContractHauls(bo.plan, two), [one.title]);
  assert.deepEqual(sameContractHauls(bo.plan, one), []);
});

test("a part too big for the ship can be flown in trips, which tell the community together", () => {
  const community = haulServer();
  const big = { id: "m", title: "Big", pickups: [stop("everus", { cargo: [scu("Copper", 300)] })], deliveries: [stop("levski", { cargo: [scu("Copper", 300)] })] };
  const haul = player(community, "a1", emptyPlan([big])).post("m");
  const ship = shipById("freelancer-max");
  assert.equal(partFits(ship, haul.parts[0]), false);
  const bo = player(community, "b2");
  bo.claim(haul.id, "q1");
  const [mission] = bo.plan.missions;
  assert.equal(mission.title, "Big");
  const { parts } = splitMission(mission, null, ship, bo.newId);
  assert.ok(parts.every((trip) => trip.haul.claim === mission.haul.claim && earningId(trip) === earningId(mission)));
  bo.plan = { ...bo.plan, missions: parts, splits: { [mission.id]: mission } };
  assert.equal(tidyHauls(bo.plan), bo.plan);
  bo.done(0);
  bo.report();
  assert.equal(community.hauls.get(haul.id).parts[0].pickups[0].done, false, "the other trip still has to load");
  for (let index = 0; index < parts.length; index++) bo.done(index);
  bo.report();
  assert.equal(community.hauls.get(haul.id).parts[0].pickups[0].done, true);
  // Freed meanwhile: the trips know, and so does the mission they become again.
  community.free("a1", haul.id, "q1");
  bo.hear();
  const joined = joinParts(bo.plan.missions, bo.plan.splits, mission.id);
  assert.deepEqual([joined.missions.length, joined.missions[0].haulState], [1, "freed"]);
  assert.deepEqual(dropPart(bo.plan, haul.id, "q1"), emptyPlan([], { dismissed: bo.plan.dismissed }));
  // A page of an older version makes trips that don't say so.
  const older = { ...bo.plan, missions: parts.map(({ haul, ...trip }) => trip) };
  assert.ok(tidyHauls(freeze(older)).missions.every((trip) => trip.haul.claim === mission.haul.claim));
});

test("whether a part fits the ship is told where it can be", () => {
  const part = (amount, boxes = []) => ({
    pickups: [{ place: place("everus"), cargo: [{ commodity: "Copper", amount }], boxes, done: false }],
    deliveries: [{ place: place("levski"), cargo: [{ commodity: "Copper", amount }], boxes: [], done: false }],
  });
  const ship = shipById("cutlass-black");
  assert.equal(partFits(ship, part(ship.capacity)), true);
  assert.equal(partFits(ship, part(ship.capacity + 1)), false);
  assert.equal(partFits(ship, part(null)), null);
  assert.equal(partFits(shipById("avenger-titan"), part(32, [{ size: 32, count: 1 }])), false, "too big a box");
  assert.equal(fitProblem(ship, part(ship.capacity)), null);
  assert.equal(fitProblem(ship, part(null)), null);
  assert.deepEqual(fitProblem(ship, part(ship.capacity + 1)), { text: "It doesn't fit your " + ship.name + " in one trip.", trips: true });
  assert.deepEqual(fitProblem(ship, part(16, [{ size: 16, count: 1 }])), { text: "Your " + ship.name + " can't take its 16 SCU boxes.", trips: false });
});

test("the state of a part follows its stops", () => {
  const part = (holder, pickup, delivery) => ({ holder: holder && { id: "a", name: "A" }, claim: null, pickups: [{ done: pickup }], deliveries: [{ done: delivery }] });
  assert.deepEqual([part(false, false, false), part(true, false, false), part(true, true, false), part(true, true, true), part(false, true, true)].map(partProgress),
    ["free", "claimed", "picked_up", "delivered", "delivered"]);
});

test("only missions that can still be flown are offered for posting", () => {
  assert.equal(postReason(imported()), "");
  assert.match(postReason({ ...imported(), part: { of: "x", number: 1, count: 2 } }), /Join the trips/);
  for (const extra of [{ log: { ended: "fail" } }, { log: { needsReview: true } }, { haul: {} }, { kept: {} }, { pickups: [], deliveries: [] }, { pickups: [], deliveries: [stop("levski", { completed: true })] }]) {
    assert.equal(postReason({ ...imported(), ...extra }), null);
  }
});

test("a mission that only telemetry knows of can only be posted where that may be shared", () => {
  const telemetry = { key: "k", definition: "def-1", title: "Haul" };
  const { log, ...unlogged } = imported();
  const tracked = { ...unlogged, telemetry };
  assert.match(postReason(tracked), /^This contract only came from the game's telemetry, which can't be shared for now\. /);
  assert.match(postReason({ ...tracked, followObjective: false }), /telemetry/, "also with stops that the player saved");
  assert.equal(postReason(tracked, false), postReason(tracked, undefined));
  assert.equal(postReason(tracked, true), "");
  assert.equal(postReason({ ...tracked, log }), "", "the log has it too");
  assert.equal(postReason(unlogged), "", "the player added it");
  assert.equal(postReason({ ...tracked, pickups: [], deliveries: [] }), null);
});

test("what the community would refuse is left out or asked for first", () => {
  const mission = imported();
  const long = { ...mission, log: { ...mission.log, id: "x".repeat(101) } };
  assert.equal(request(long, suggestParts(long)).contract, null);
  assert.equal(request(mission, suggestParts(mission), { definition: "d".repeat(201) }).contract.definition, null);
  assert.equal(postKey({ id: "0123456789abcdef0123456789abcdef" }), "0123456789abcdef0123456789abcdef");
  assert.equal(postKey({ id: "mission-1" }), null, "another mission may have had it");
  assert.equal(postKey({ id: "mission-1", postKey: "k" }), "k");
});

/** A mission entered by hand: 10 SCU of gold and 20 SCU of tin, each with a pickup and a delivery of its own. */
const twoLegs = (extra = {}, done = {}) => ({
  id: "0".repeat(31) + "1", title: "By hand", reward: 100_000, included: true,
  pickups: [stop("everus", { cargo: [scu("Gold", 10)], ...done }), stop("baijini", { cargo: [scu("Tin", 20)] })],
  deliveries: [stop("levski", { cargo: [scu("Gold", 10)], ...done }), stop("tressler", { cargo: [scu("Tin", 20)] })], ...extra,
});

test("a leg that was delivered by hand doesn't keep the whole mission in the plan", () => {
  for (const log of [undefined, { id: "contract-1" }]) {
    for (const edit of [(draft) => draft, mineFirst]) {
      const ada = player(haulServer(), "a1", emptyPlan([twoLegs({ log }, { completed: true })]));
      ada.post(twoLegs().id, edit);
      assert.deepEqual(pickupsOf(ada.plan), edit === mineFirst ? [["baijini"]] : []);
    }
  }
  // Somebody else has the same contract in the plan, and claims a part.
  const community = haulServer();
  const haul = player(community, "a1", emptyPlan([twoLegs({ log: { id: "contract-1" } })])).post(twoLegs().id);
  const claiming = (mission) => {
    const bo = player(community, "b2", emptyPlan([{ ...mission, id: "bos", log: { id: "contract-1" } }]));
    const stray = strayCargo(bo.plan, haul, ["q2"]);
    bo.claim(haul.id, "q2");
    community.free("b2", haul.id, "q2");
    return [stray, pickupsOf(bo.plan)];
  };
  assert.deepEqual(claiming(twoLegs({}, { completed: true })), [[], [["baijini"]]]);
  // What is still aboard, or may be, isn't dropped without asking.
  const stays = [["everus"], [["baijini"], ["everus", "baijini"]]];
  const loaded = twoLegs();
  loaded.pickups[0].completed = true;
  assert.deepEqual(claiming(loaded), stays);
  const same = twoLegs({}, { completed: true });
  same.deliveries[1].cargo = [scu("Tin", 20), scu("gold", 5)];
  assert.deepEqual(claiming(same), stays, "more of the same cargo is on its way");
  const unknown = twoLegs({}, { completed: true });
  delete unknown.pickups[0].cargo;
  assert.deepEqual(claiming(unknown), stays, "nobody knows what was picked up");
  const boxed = twoLegs({}, { completed: true });
  Object.assign(boxed.pickups[0], { cargo: undefined, boxes: [{ commodity: "Tin", counts: { 2: 5 }, delivery: "levski" }] });
  assert.deepEqual(claiming(boxed), [[], [["baijini"]]], "boxes say where they went");
});

/** The player's earnings, kept as the page does it. */
function wallet(it, earnings = []) {
  const take = (paid) => {
    earnings = paid.earnings;
    it.plan = {
      ...it.plan, missions: it.plan.missions.map((mission) => paid.missions.includes(mission.id) ? { ...mission, paid: true } : mission),
      hauls: { ...it.plan.hauls, ...Object.fromEntries(paid.hauls.map((id) => [id, { ...it.plan.hauls[id], paid: true }])) },
    };
  };
  return {
    list: () => earnings.map(({ id, title, at, amount, source }) => [id, title, at, amount, source]),
    /** Fly missions of the plan to the end. */
    fly(at, wanted = () => true) {
      const ids = it.plan.missions.filter(wanted).map(({ id }) => id);
      const done = (stops) => stops.map((each) => ({ ...each, completed: true }));
      it.plan = { ...it.plan, missions: it.plan.missions.map((mission) => ids.includes(mission.id) ? { ...mission, pickups: done(mission.pickups), deliveries: done(mission.deliveries) } : mission) };
      take(payFinished(freeze(it.plan), freeze(earnings), ids, at));
      it.report();
    },
    hear() {
      it.hear();
      take(payDelivered(freeze(it.plan), freeze(earnings)));
      it.plan = tidyHauls(it.plan);
    },
    read(log) {
      it.read(log);
      take(payEnded(freeze(it.plan), freeze(earnings), log.ended, 99));
      it.plan = tidyHauls(it.plan);
    },
  };
}
const { id: handId } = twoLegs();

test("a mission of the player's own that was posted earns once, for all of it, when the haul is delivered", () => {
  const community = haulServer();
  const ada = player(community, "a1", emptyPlan([twoLegs()]));
  const [hers, bo] = [wallet(ada), player(community, "b2")];
  const his = wallet(bo);
  const haul = ada.post(handId, mineFirst);
  hers.fly(5);
  assert.deepEqual(hers.list(), [], "the rest of it isn't delivered yet");
  bo.claim(haul.id, "q2");
  his.fly(6);
  assert.deepEqual(his.list(), [["haul-" + haul.id, "By hand", 6, null, null]], "the reward is the poster's, and nobody else sees it");
  for (let again = 0; again < 3; again++) hers.hear();
  assert.deepEqual(hers.list(), [[handId, "By hand", 2, 100_000, "entered"]], "at the time when it was delivered");
  ada.plan = dropPart(ada.plan, haul.id, "q1");
  hers.hear();
  assert.deepEqual([hers.list().length, ada.plan.hauls], [1, {}]);
});

test("a mission that was put back is paid once, also after a part of it was flown", () => {
  const community = haulServer();
  const ada = player(community, "a1", emptyPlan([twoLegs()]));
  const hers = wallet(ada);
  const haul = ada.post(handId, mineFirst);
  hers.fly(5);
  community.close("a1", haul.id, "cancelled");
  hers.hear();
  assert.deepEqual(hers.list(), []);
  ada.plan = restoreWhole(ada.plan, haul.id, community.get("a1", haul.id), ada.newId).plan;
  hers.fly(8);
  hers.hear();
  assert.deepEqual(hers.list(), [[handId, "By hand", 8, 100_000, "entered"]]);
});

test("the reward that the poster entered counts, also when others fly all of it", () => {
  const community = haulServer();
  const ada = player(community, "a1", emptyPlan([twoLegs()]));
  const [hers, bo] = [wallet(ada), player(community, "b2")];
  const haul = ada.post(handId);
  assert.deepEqual(ada.plan.missions, []);
  for (const part of ["q1", "q2"]) bo.claim(haul.id, part);
  wallet(bo).fly(6);
  hers.hear();
  assert.deepEqual(hers.list(), [[handId, "By hand", 2, 100_000, "entered"]]);
  assert.deepEqual(ada.plan.hauls, {}, "nothing is kept that isn't needed");

  // One of the game's contracts is paid when the game says so, and once.
  const ended = { hauls: [], ended: [{ id: "contract-1", outcome: "Complete", at: 7, earned: 880 }] };
  for (const edit of [(draft) => draft, mineFirst]) {
    const cy = player(haulServer(), "c3", emptyPlan([{ ...imported(), reward: 900 }]));
    const theirs = wallet(cy);
    cy.post("whole", edit);
    if (edit === mineFirst) theirs.fly(5);
    assert.deepEqual(theirs.list(), []);
    for (let again = 0; again < 3; again++) theirs.read(ended);
    assert.deepEqual(theirs.list(), [["contract-1", loggedHaul().title, 7, 900, "entered"]]);
  }
  // Without one, the balance says it, which can be later than the end.
  const cy = player(haulServer(), "c3", emptyPlan([imported()]));
  const theirs = wallet(cy);
  cy.post("whole");
  theirs.read({ hauls: [], ended: [{ ...ended.ended[0], earned: null }] });
  assert.deepEqual(theirs.list(), [["contract-1", loggedHaul().title, 7, null, null]]);
  theirs.read(ended);
  assert.deepEqual(theirs.list(), [["contract-1", loggedHaul().title, 7, 880, "game"]]);
});

test("a contract that the game says nothing more about is paid before its haul is forgotten", () => {
  const community = haulServer();
  const ada = player(community, "a1", emptyPlan([{ ...imported(), reward: 900 }]));
  const hers = wallet(ada);
  const haul = ada.post("whole");
  community.close("b2", haul.id, "delivered");
  hers.hear();
  assert.deepEqual([hers.list(), Object.keys(ada.plan.hauls)], [[], [haul.id]], "the game may still say it");
  assert.equal(coveredContracts(ada.plan).size, 0);
  community.hauls.clear();
  hers.hear();
  assert.deepEqual(hers.list(), [["contract-1", loggedHaul().title, 1, 900, "entered"]]);
  assert.deepEqual(ada.plan.hauls, {}, "nothing is kept forever");
});

test("a poster who flew all of a haul that was cancelled is paid for it", () => {
  const community = haulServer();
  for (const all of [true, false]) {
    const ada = player(community, "a1", emptyPlan([twoLegs({ postKey: "k" + all })]));
    const hers = wallet(ada);
    const haul = ada.post(handId, (draft) => all ? takePart(mineFirst(draft), "p2", true) : mineFirst(draft));
    community.close("a1", haul.id, "cancelled");
    hers.hear();
    hers.fly(5);
    assert.deepEqual(hers.list(), all ? [[handId, "By hand", 5, 100_000, "entered"]] : []);
  }
});

test("a reward that was corrected in a part counts, and is told as the whole contract's", () => {
  const community = haulServer();
  const ada = player(community, "a1", emptyPlan([twoLegs()]));
  const haul = ada.post(handId, mineFirst);
  assert.equal(rewardText(ada.plan.missions[0]), "100,000 aUEC for the whole contract");
  assert.equal(rewardText(dropPart(ada.plan, haul.id, "q1", { keep: true }).missions[0]), "100,000 aUEC for the whole contract");
  assert.deepEqual([rewardText(twoLegs()), rewardText({ reward: 5, part: {} }), rewardText({})], ["100,000 aUEC", "5 aUEC for the whole contract", ""]);
  ada.plan = structuredClone(ada.plan);
  ada.plan.missions[0].reward = 120_000;
  const closed = community.close("a1", haul.id, "cancelled");
  assert.equal(restoreWhole(ada.plan, haul.id, closed, ada.newId).plan.missions[0].reward, 120_000);
});

test("whether the game says when a part is paid depends on the player's own log", () => {
  const community = haulServer();
  const other = player(community, "c3", emptyPlan([imported()])).post("whole");
  const bo = player(community, "b2");
  bo.claim(other.id, "q1");
  assert.equal(isPaidByGame(bo.plan, bo.plan.missions[0]), false, "it isn't in this player's log");
  bo.read({ hauls: [loggedHaul()], ended: [] });
  assert.equal(isPaidByGame(bo.plan, bo.plan.missions[0]), true);
  assert.equal(isPaidByGame(bo.plan, { contract: "c" }), true, "a trip of a contract");
});

test("what others do with a haul is told in words, once", () => {
  const community = haulServer();
  const haul = player(community, "a1", emptyPlan([imported()])).post("whole");
  const told = (me, act) => {
    const before = community.news(me);
    act();
    const after = community.news(me);
    assert.deepEqual(haulNews(after, after), []);
    return haulNews(before, after);
  };
  const title = haul.title;
  let claim;
  assert.deepEqual(told("a1", () => { ({ claim } = community.claim("b2", haul.id, "q2").parts[1]); }), ["Bo claimed part 2 of " + title + "."]);
  assert.deepEqual(told("a1", () => community.progress("b2", haul.id, "q2", { claim, pickups: [true], deliveries: [true] })), ["Bo delivered part 2 of " + title + "."]);
  assert.deepEqual(told("b2", () => community.free("a1", haul.id, "q2")), ["Your part of " + title + " was freed."]);
  community.claim("b2", haul.id, "q2");
  assert.deepEqual(told("a1", () => community.free("b2", haul.id, "q2")), ["Part 2 of " + title + " is free again."]);
  community.claim("b2", haul.id, "q2");
  assert.deepEqual(told("b2", () => community.claim("c3", haul.id, "q3")), [], "it isn't theirs");
  assert.deepEqual(told("b2", () => community.close("a1", haul.id, "cancelled")), ["The haul " + title + " was cancelled."]);
  assert.deepEqual(haulNews(null, community.news("a1")), []);
  assert.deepEqual(haulNews({ ...community.news("a1"), state: "loading" }, community.news("a1")), []);
});

test("nothing but the haul is sent", () => {
  const mission = { ...imported(), reward: 125_000, run: 2, paid: true, telemetry: { key: "secret", objective: "secret" }, included: true };
  const sent = haulRequest(mission, suggestParts(mission), { key: "k", note: "Bring a tractor beam", place });
  assert.deepEqual(Object.keys(sent).sort(), ["contract", "key", "note", "parts", "title"]);
  for (const part of sent.parts) {
    assert.deepEqual(Object.keys(part).sort(), ["deliveries", "mine", "pickups"]);
    for (const it of [...part.pickups, ...part.deliveries]) assert.deepEqual(Object.keys(it).sort(), ["boxes", "cargo", "done", "place"]);
  }
  assert.doesNotMatch(JSON.stringify(sent), /secret|125|run|paid/);
});

test("a plan without hauls is left exactly as it is", () => {
  const plan = freeze({ missions: [imported()], splits: {} });
  assert.equal(tidyHauls(plan), plan);
  assert.equal(followLog(plan, { hauls: [loggedHaul()], ended: [] }).changed, false);
  assert.equal(coveredContracts(plan).size, 0);
  assert.equal(wholeQuestion(plan, plan.missions[0]), null);
});

/* Crews */

/** Ada posts a contract that the game shares with everybody in her party, and flies its first part with two seats. */
function crewed(seats = 2) {
  const community = haulServer();
  const ada = player(community, "a1", emptyPlan([imported()]));
  const haul = ada.post("whole", mineFirst);
  community.seats("a1", haul.id, "q1", { claim: haul.parts[0].claim, seats });
  return { community, ada, haul };
}
const join = (community, me, haul, part = "q1", holder = "a1") => community.join(me, haul.id, part, { role: "loading", holder });
const add = (it, answer, part = "q1") => {
  it.plan = putParts(freeze(it.plan), answer, { me: it.me, server: "club/a", newId: it.newId, parts: [part] }).plan;
};
const permutations = (items) => items.length < 2 ? [items] : items.flatMap((item, index) => permutations(items.toSpliced(index, 1)).map((rest) => [item, ...rest]));

test("a crew member's plan has the cargo once, whatever comes first: the log, the crew, a stop, a phone, or taking it out and back", () => {
  const log = { hauls: [loggedHaul()], ended: [] };
  const shape = ({ dismissed, ...plan }) => ({ ...plan, dismissedHauls: dismissed });
  const orders = permutations(["log", "add", "tick", "remove", "undo", "phone"]).filter((order) =>
    order.indexOf("add") < order.indexOf("remove") && order.indexOf("remove") < order.indexOf("undo"));
  assert.equal(orders.length, 120);
  for (const order of orders) {
    const { community, haul } = crewed();
    const bo = player(community, "b2");
    let taken;
    let ticked = false;
    const first = () => bo.plan.missions.flatMap(({ pickups }) => pickups).filter(({ location }) => location === "everus");
    const steps = {
      log: () => bo.read(log),
      add: () => add(bo, join(community, "b2", haul)),
      tick() {
        bo.plan = structuredClone(bo.plan);
        for (const it of first()) ticked = it.completed = true;
      },
      remove() {
        taken = bo.plan;
        bo.plan = dropPart(bo.plan, haul.id, "q1");
      },
      undo() {
        const part = taken.missions.filter((mission) => partOf(mission));
        bo.plan = tidyHauls({ ...bo.plan, missions: [...bo.plan.missions, ...part], hauls: { ...bo.plan.hauls, [haul.id]: taken.hauls[haul.id] } });
      },
      // It has read the log by itself, and only now hears of the rest.
      phone() {
        const { dismissedHauls, ...plan } = mergePlans(shape(emptyPlan()), shape(bo.plan), shape(emptyPlan([imported(loggedHaul(), "phone")])));
        bo.plan = { splits: {}, hauls: {}, ...plan, dismissed: dismissedHauls };
      },
    };
    for (const step of order) {
      steps[step]();
      assert.ok(first().length < 2, "twice after " + step + " in " + order);
    }
    bo.read(log);
    assert.deepEqual(pickupsOf(bo.plan), [["everus"]], String(order));
    assert.equal(first()[0].completed, ticked, "what was picked up is kept in " + order);
    assert.deepEqual(bo.plan.missions[0].haul, { id: haul.id, part: "q1", claim: haul.parts[0].claim, server: "club/a", crew: true });
  }
});

test("the holder's plan has the cargo once as well while the crew flies along with the same contract", () => {
  const { community, ada, haul } = crewed();
  const log = { hauls: [loggedHaul()], ended: [] };
  const bo = player(community, "b2");
  bo.read(log);
  add(bo, join(community, "b2", haul));
  for (let again = 0; again < 2; again++) for (const it of [ada, bo]) {
    it.plan = structuredClone(it.plan);
    it.read(log);
    it.hear();
    assert.deepEqual(pickupsOf(it.plan), [["everus"]], it.me);
  }
});

test("cargo of the whole contract that isn't in the crew's part isn't dropped without asking", () => {
  const { community, haul } = crewed();
  const bo = player(community, "b2");
  bo.read({ hauls: [loggedHaul()], ended: [] });
  bo.plan = structuredClone(bo.plan);
  bo.plan.missions[0].pickups[1].completed = true;
  const answer = join(community, "b2", haul);
  assert.deepEqual(strayCargo(bo.plan, answer, ["q1"]), ["baijini"]);
  add(bo, answer);
  const whole = bo.plan.missions.find((mission) => !partOf(mission));
  assert.deepEqual(wholeQuestion(bo.plan, whole), { haul: haul.id, title: haul.title, stray: ["baijini"] });
});

test("somebody out of the crew keeps the mission with a note, and decides about it", () => {
  const { community, ada, haul } = crewed();
  const bo = player(community, "b2");
  add(bo, join(community, "b2", haul));
  bo.done(0);
  for (let again = 0; again < 2; again++) bo.hear();
  assert.equal(partNote(bo.plan.missions[0]), "");
  const late = { ...community.news("b2"), mine: [] };
  assert.equal(followNews(bo.plan, late, bo.newId, late), bo.plan, "the list says that they are in it, so the rest is still to come");
  community.unseat("a1", haul.id, "q1", "b2");
  for (let again = 0; again < 2; again++) bo.hear();
  const out = "You aren't in the crew of this part any more. Cargo of it is marked as picked up. Keep it in your plan if you still fly it.";
  assert.equal(partNote(bo.plan.missions[0]), out);
  assert.equal(bo.plan.missions[0].pickups[0].completed, true);
  const kept = dropPart(bo.plan, haul.id, "q1", { keep: true });
  assert.deepEqual(kept.missions[0].kept, { id: haul.id, part: "q1", server: "club/a", crew: true });
  assert.ok(coveredContracts(kept).has("contract-1"), "so the log doesn't bring the whole beside it");
  assert.deepEqual(dropPart(bo.plan, haul.id, "q1").missions, []);

  // Who leaves with cargo aboard sees the same at once.
  const cy = player(community, "c3");
  add(cy, join(community, "c3", haul));
  cy.done(0);
  community.unseat("c3", haul.id, "q1", "c3");
  cy.plan = loseCrew(freeze(cy.plan), haul.id, "q1");
  assert.equal(partNote(cy.plan.missions[0]), out);
  // Back in the crew it goes on, and with another holder the player has to say so.
  add(cy, join(community, "c3", haul));
  assert.equal(partNote(cy.plan.missions[0]), "");
  community.free("a1", haul.id, "q1");
  const { claim } = community.claim("b2", haul.id, "q1").parts[0];
  community.seats("b2", haul.id, "q1", { claim, seats: 1 });
  const answer = join(community, "c3", haul, "q1", "b2");
  cy.done(0);
  cy.hear();
  assert.equal(partNote(cy.plan.missions[0]), "You're in the crew of this part again. Nobody sees what you do here until you go on with it. Cargo of it is marked as picked up. Its stops are marked as in the community then.");
  add(cy, answer);
  assert.deepEqual([cy.plan.missions.length, cy.plan.missions[0].haul.claim, partNote(cy.plan.missions[0])], [1, claim, ""]);
  assert.equal(ada.plan.missions.length, 1);
});

/** Somebody else has the part now, with seats. */
const passOn = (community, haul, to) => {
  community.free("a1", haul.id, "q1");
  const { claim } = community.claim(to, haul.id, "q1").parts[0];
  community.seats(to, haul.id, "q1", { claim, seats: 2 });
};
const isDone = ({ pickups, deliveries }) => [...pickups, ...deliveries].map(({ completed }) => Boolean(completed));

test("marks belong to a claim: whoever goes on in a crew, or takes its part over, takes what is done from the community", () => {
  const marked = () => {
    const { community, haul } = crewed();
    const bo = player(community, "b2");
    add(bo, join(community, "b2", haul));
    bo.done(0);
    return { community, haul, bo };
  };
  const logged = (bo) => { bo.plan.missions[0].pickups[0].loggedComplete = true; };
  const cases = {
    "the crew of another holder"({ community, haul, bo }) {
      passOn(community, haul, "c3");
      add(bo, join(community, "b2", haul, "q1", "c3"));
    },
    "claimed by themselves"({ community, haul, bo }) {
      community.free("a1", haul.id, "q1");
      add(bo, community.claim("b2", haul.id, "q1"));
    },
    "kept after leaving, and back with the same holder"({ community, haul, bo }) {
      community.unseat("b2", haul.id, "q1", "b2");
      bo.plan = dropPart(loseCrew(freeze(bo.plan), haul.id, "q1"), haul.id, "q1", { keep: true });
      add(bo, join(community, "b2", haul));
    },
    "left without deciding, and back"({ community, haul, bo }) {
      community.unseat("b2", haul.id, "q1", "b2");
      bo.plan = loseCrew(freeze(bo.plan), haul.id, "q1");
      add(bo, join(community, "b2", haul));
    },
    "the same on the web page"({ community, haul, bo }) {
      community.unseat("b2", haul.id, "q1", "b2");
      bo.plan = loseCrew(freeze(bo.plan), haul.id, "q1");
      join(community, "b2", haul);
      bo.hear();
    },
  };
  for (const [name, happens] of Object.entries(cases)) {
    for (const byGame of [false, true]) {
      const it = marked();
      if (byGame) logged(it.bo);
      happens(it);
      assert.deepEqual([partNote(it.bo.plan.missions[0]), isDone(it.bo.plan.missions[0])], ["", [byGame, false]], name + (byGame ? ", and the game says so" : ""));
    }
  }

  // What others marked comes along.
  const { community, haul, bo } = marked();
  passOn(community, haul, "c3");
  const { claim } = community.get("c3", haul.id).parts[0];
  community.progress("c3", haul.id, "q1", { claim, pickups: [true], deliveries: [false] });
  add(bo, join(community, "b2", haul, "q1", "c3"));
  assert.deepEqual(isDone(bo.plan.missions[0]), [true, false]);
  // The part isn't relinked by what comes again, so what wasn't sent yet stays.
  bo.done(0, "deliveries");
  add(bo, community.get("b2", haul.id));
  assert.deepEqual(isDone(bo.plan.missions[0]), [true, true]);
});

test("a holder who has their part again keeps their marks, but doesn't bring them into the crew of somebody else", () => {
  for (const again of [true, false]) {
    const { community, haul, ada } = crewed();
    ada.done(0);
    passOn(community, haul, "c3");
    if (again) community.free("c3", haul.id, "q1");
    add(ada, again ? community.claim("a1", haul.id, "q1") : join(community, "a1", haul, "q1", "c3"));
    assert.deepEqual(isDone(ada.plan.missions[0]), [again, false]);
  }
});

test("a crew's part in trips is marked as in the community again on all of them, and on the whole they are joined to", () => {
  const { community, haul } = crewed();
  const bo = player(community, "b2");
  add(bo, join(community, "b2", haul));
  bo.plan = structuredClone(bo.plan);
  const [mission] = bo.plan.missions;
  mission.pickups[0].cargo = mission.deliveries[0].cargo = [scu("Copper", 100)];
  const { parts } = splitMission(mission, null, 40, bo.newId);
  for (const it of [...parts, mission]) it.pickups[0].completed = true;
  const split = { ...bo.plan, missions: parts, splits: { [mission.id]: mission } };
  assert.match(partNote(joinParts(loseCrew(split, haul.id, "q1").missions, split.splits, mission.id).missions[0]), /^You aren't in the crew/);
  community.unseat("b2", haul.id, "q1", "b2");
  for (const onPage of [true, false]) {
    bo.plan = loseCrew(freeze(split), haul.id, "q1");
    const answer = join(community, "b2", haul);
    if (onPage) add(bo, answer);
    else bo.hear();
    assert.ok([...bo.plan.missions, ...Object.values(bo.plan.splits)].every((it) => !isDone(it).includes(true)));
  }
});

test("a page from before there were crews doesn't change the plan back and forth with this one", () => {
  const { community, haul } = crewed();
  const bo = player(community, "b2");
  add(bo, join(community, "b2", haul));
  // It knows only the holder, so it takes a crew's part for lost.
  const older = () => { bo.plan = { ...bo.plan, missions: bo.plan.missions.map((mission) => mission.haul?.crew && mission.haulState !== "freed" ? { ...mission, haulState: "freed" } : mission) }; };
  const rest = () => {
    for (let again = 0; again < 2; again++) {
      older();
      bo.hear();
    }
    const { plan } = bo;
    older();
    bo.hear();
    assert.equal(bo.plan.missions[0], plan.missions[0], "both leave it as it is");
    return partNote(plan.missions[0]);
  };
  assert.equal(rest(), "");
  community.unseat("a1", haul.id, "q1", "b2");
  assert.match(rest(), /^You aren't in the crew/);
  passOn(community, haul, "c3");
  join(community, "b2", haul, "q1", "c3");
  assert.match(rest(), /^You're in the crew of this part again/);
});

test("who has a part now or only flies along is known after a change on the web page", () => {
  const { community, haul } = crewed();
  const bo = player(community, "b2");
  const hear = () => { for (let again = 0; again < 2; again++) bo.hear(); };
  add(bo, join(community, "b2", haul));
  community.free("a1", haul.id, "q1");
  const { claim } = community.claim("b2", haul.id, "q1").parts[0];
  hear();
  assert.match(partNote(bo.plan.missions[0]), /^You hold this part yourself now\. Nobody sees/);

  // And the other way around, where what they typed for the whole contract isn't theirs any more.
  add(bo, community.get("b2", haul.id));
  bo.plan = structuredClone(bo.plan);
  Object.assign(bo.plan.missions[0], { reward: 900_000, contract: "own" });
  bo.plan.hauls[haul.id].log = undefined;
  community.free("b2", haul.id, "q1", claim);
  passOn(community, haul, "c3");
  join(community, "b2", haul, "q1", "c3");
  hear();
  const [mission] = bo.plan.missions;
  assert.match(partNote(mission), /^You're in the crew of this part now\. Nobody sees/);
  assert.equal(rewardText(mission), "");
  const his = wallet(bo);
  his.fly(5);
  assert.deepEqual(his.list(), []);
});

test("a typed reward waits while somebody is only crew, and is back once the part is theirs", () => {
  const { community, haul } = crewed();
  const bo = player(community, "b2", emptyPlan([{ ...imported(), reward: 900_000 }]));
  add(bo, join(community, "b2", haul));
  const reward = () => bo.plan.missions[0].reward ?? null;
  assert.equal(reward(), null);
  community.free("a1", haul.id, "q1");
  add(bo, community.claim("b2", haul.id, "q1"));
  assert.equal(reward(), 900_000);
  // What they corrected meanwhile counts.
  bo.plan = structuredClone(bo.plan);
  bo.plan.missions[0].reward = 800_000;
  community.free("b2", haul.id, "q1");
  passOn(community, haul, "c3");
  add(bo, join(community, "b2", haul, "q1", "c3"));
  assert.equal(reward(), null);
  community.free("c3", haul.id, "q1");
  add(bo, community.claim("b2", haul.id, "q1"));
  assert.equal(reward(), 800_000);
  // Another part of the contract, which comes into the plan later.
  add(bo, community.claim("b2", haul.id, "q2"), "q2");
  assert.deepEqual(bo.plan.missions.map((mission) => mission.reward), [800_000, 800_000]);
});

test("what the player did is no news, and what others did at the same moment is", () => {
  const { community, haul } = crewed(3);
  const title = haul.title;
  const during = (me, own, happens) => {
    const before = community.news(me);
    happens();
    const after = community.news(me);
    assert.deepEqual(lostCrews(before, after, new Set(own)), []);
    return haulNews(before, after, () => community.get(me, haul.id), new Set(own));
  };
  const seat = (me) => ownDoing.unseat(haul.id, "q1", me);
  for (const me of ["b2", "c3"]) join(community, me, haul);
  assert.deepEqual(during("a1", [seat("b2")], () => {
    community.unseat("a1", haul.id, "q1", "b2");
    community.unseat("c3", haul.id, "q1", "c3");
  }), ["Cy isn't in your crew for part 1 of " + title + " any more."]);
  join(community, "c3", haul);
  assert.deepEqual(during("c3", [seat("c3")], () => community.unseat("c3", haul.id, "q1", "c3")), []);
  const free = ownDoing.free(haul.id, "q1");
  assert.deepEqual(during("a1", [free], () => community.free("a1", haul.id, "q1")), []);
  community.claim("a1", haul.id, "q1");
  assert.deepEqual(during("a1", [free], () => {
    community.free("a1", haul.id, "q1");
    community.claim("c3", haul.id, "q1");
  }), ["Cy claimed part 1 of " + title + "."]);
  assert.deepEqual(during("a1", [free], () => community.free("a1", haul.id, "q1")), [], "freed for somebody who doesn't come back");
  assert.deepEqual(during("a1", [ownDoing.close(haul.id)], () => community.close("a1", haul.id, "cancelled")), []);
});

test("trips of a crew's part stay the crew's, also once they are joined", () => {
  const { community, haul } = crewed();
  const bo = player(community, "b2");
  add(bo, join(community, "b2", haul));
  bo.plan = structuredClone(bo.plan);
  const [mission] = bo.plan.missions;
  mission.pickups[0].cargo = mission.deliveries[0].cargo = [scu("Copper", 100)];
  const { parts } = splitMission(mission, null, 40, bo.newId);
  assert.deepEqual([...new Set(parts.map(({ haul }) => haul.crew))], [true]);
  assert.equal(joinParts(parts, { [mission.id]: mission }, mission.id).missions[0].haul.crew, true);
});

test("nothing is earned for flying along, unless the game pays it", () => {
  const { community, haul } = crewed();
  const bo = player(community, "b2", emptyPlan([{ ...imported(), reward: 900_000 }]));
  add(bo, join(community, "b2", haul));
  assert.equal(rewardText(bo.plan.missions[0]), "", "the whole contract's reward isn't theirs");
  const his = wallet(bo);
  his.fly(5);
  assert.deepEqual(his.list(), []);
  const ended = (earned) => ({ hauls: [], ended: [{ id: "contract-1", outcome: "Complete", at: 7, earned }] });
  for (const earned of [null, 0]) his.read(ended(earned));
  assert.deepEqual(his.list(), [], "the game paid somebody else");
  bo.plan = structuredClone(bo.plan);
  bo.plan.missions[0].reward = 900_000;
  for (const earned of [220_000, 220_000]) his.read(ended(earned));
  assert.deepEqual(his.list(), [["contract-1", loggedHaul().title, 7, 220_000, "game"]], "what the game paid, once");

  // A part that they have themselves counts as always, and doesn't wait for the one they fly along on.
  const second = crewed();
  const cy = player(second.community, "c3");
  add(cy, join(second.community, "c3", second.haul));
  cy.claim(second.haul.id, "q2");
  const theirs = wallet(cy);
  theirs.fly(8, ({ haul: { crew } }) => !crew);
  assert.deepEqual(theirs.list(), [["contract-1", loggedHaul().title, 8, null, null]]);
});

test("a poster in the crew of a part of their own haul is paid for the whole, once", () => {
  const community = haulServer();
  const ada = player(community, "a1", emptyPlan([twoLegs()]));
  const hers = wallet(ada);
  const haul = ada.post(handId);
  for (const part of ["q1", "q2"]) {
    const { claim } = community.claim("b2", haul.id, part).parts.find(({ id }) => id === part);
    community.seats("b2", haul.id, part, { claim, seats: 1 });
  }
  add(ada, join(community, "a1", haul, "q1", "b2"));
  hers.fly(5);
  assert.deepEqual(hers.list(), []);
  const bo = player(community, "b2");
  add(bo, community.get("b2", haul.id), "q2");
  const his = wallet(bo);
  his.fly(6);
  for (let again = 0; again < 2; again++) hers.hear();
  assert.deepEqual(hers.list(), [[handId, "By hand", 2, 100_000, "entered"]]);
});

test("parts of the crew's are offered like held ones, and called what they are", () => {
  const { community, haul } = crewed();
  const answer = join(community, "b2", haul);
  const offers = strayParts(emptyPlan(), community.news("b2"), (id) => community.get("b2", id));
  assert.deepEqual(offers, [{ claim: haul.parts[0].claim, haul: haul.id, part: "q1", title: haul.title, number: 1, parts: 4, crew: true }]);
  assert.deepEqual(missingParts(emptyPlan(), answer, "b2").map(({ id }) => id), ["q1"]);
  assert.deepEqual(missingParts(emptyPlan(), community.get("c3", haul.id), "c3"), []);
});

test("who joins or leaves a crew is told to whoever has the part, and who is out of it to them, each once", () => {
  const { community, haul } = crewed(3);
  const { title } = haul;
  const told = (me, act, newest) => {
    const before = community.news(me);
    act();
    const after = community.news(me);
    assert.deepEqual(haulNews(after, after), []);
    return haulNews(before, after, newest);
  };
  const look = (me) => (id) => community.get(me, id);
  assert.deepEqual(told("a1", () => join(community, "b2", haul)), ["Bo joined your crew for part 1 of " + title + " (loading)."]);
  assert.deepEqual(told("b2", () => join(community, "c3", haul)), [], "others in the crew don't hear of it");
  assert.deepEqual(told("a1", () => community.join("c3", haul.id, "q1", { role: "escort", holder: "a1" })), [], "nor is a new role news");
  assert.deepEqual(told("a1", () => community.unseat("c3", haul.id, "q1", "c3")), ["Cy isn't in your crew for part 1 of " + title + " any more."]);
  // Claimed anew on another device, the part has a crew of its own.
  const held = community.news("a1");
  const anew = structuredClone(held);
  Object.assign(anew.mine[0].parts[0], { claim: "another", crew: [] });
  assert.deepEqual(haulNews(held, anew), []);
  const before = community.news("b2");
  assert.deepEqual(told("b2", () => community.unseat("a1", haul.id, "q1", "b2"), look("b2")), ["You aren't in the crew of part 1 of " + title + " any more."]);
  assert.deepEqual(lostCrews(before, community.news("b2")), [haul.id]);
  join(community, "c3", haul);
  assert.deepEqual(told("c3", () => community.free("a1", haul.id, "q1"), look("c3")), ["Part 1 of " + title + " was given back or freed, so you aren't in its crew any more."]);
  assert.deepEqual(lostCrews(null, community.news("c3")), []);
});

test("free parts near the route come in order, each with the reason", () => {
  const stops = (...ids) => ids.map((id) => ({ place: place(id), cargo: [], boxes: [], done: false }));
  const part = (id, from, to, rest) => ({ haul: "h", title: "Other " + id, poster: { id: "b2", name: "Bo" }, number: 1, of: 1, part: { id, holder: null, pickups: stops(...from), deliveries: stops(...to) }, ...rest });
  const free = [
    part("one", ["everus"], ["area18"]), part("far", ["orison"], ["area18"]), part("none", ["everus"], ["levski"]), part("end", ["everus"], ["home"]),
    part("own", ["everus"], ["levski"], { poster: { id: "a1", name: "Ada" } }), part("unknown", ["everus"], ["nowhere"]),
    part("same", ["everus"], ["levski"], { title: "Mine" }),
  ];
  const near = (route, missions = []) => nearParts(free, { start: "orison", end: null, stops: [], ...route }, { me: "a1", missions, knows: (id) => id !== "nowhere" })
    .map(({ part, extra, here }) => [part.id, extra, here]);
  assert.deepEqual(near({ stops: ["everus", "levski"], end: "home" }, [{ id: "m", title: "Mine (trip 1 of 2)", pickups: [stop("everus")], deliveries: [stop("levski")] }]),
    [["none", [], false], ["end", [], false], ["one", ["area18"], false], ["far", ["area18"], true]], "and not what the plan has already");
  assert.deepEqual(near({}), [["far", [], true]], "without a plan, only where the player is");
  const ids = (...missions) => near({ stops: ["everus", "area18"] }, missions).map(([id]) => id);
  const rest = ids().filter((id) => id !== "one");
  assert.equal(rest.length, ids().length - 1);
  for (const key of ["haul", "kept"]) {
    assert.deepEqual(ids({ id: "m", title: "Else", [key]: { id: "h", part: "one" }, pickups: [stop("everus")], deliveries: [stop("area18")] }), rest, "it is in the plan, as " + key);
  }
  assert.deepEqual(near({ stops: ["baijini"] }), [["far", ["area18"], true]], "a pickup where the player is isn't an extra stop");
  assert.deepEqual(near({ stops: ["area18"] })[0], ["far", [], true]);
  assert.deepEqual(near({ stops: ["baijini"], start: "ruin" }), []);
});

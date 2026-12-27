import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { cargoLots } from "../web/mission-cargo.js";
import { buildLoadingPlan } from "../web/loading-plan.js";
import {
  activeRun, assignRuns, clearRuns, followContract, joinParts, routeLoads, runGroups, runSummary, splitMission, verifyRuns,
} from "../web/runs.js";

const { ships } = JSON.parse(readFileSync(new URL("../data/cargo-ships.json", import.meta.url), "utf8"));
const shipById = (id) => ships.find((ship) => ship.id === id);
const ids = () => { let next = 0; return () => "part" + ++next; };
const scu = (commodity, amount) => ({ commodity, amount, unit: "SCU" });
const stop = (location, extra = {}) => ({ location, completed: false, ...extra });

const haul = (extra = {}) => ({
  id: "m1", title: "Potassium haul", included: true,
  pickups: [stop("mine", { cargo: [scu("Potassium", 200)] })],
  deliveries: [stop("hub", { cargo: [scu("Potassium", 200)] })],
  ...extra,
});

/** Cargo per commodity, route, state and box size, to compare before and after. */
function tally(missions) {
  const counts = {};
  for (const lot of cargoLots(missions).lots) {
    for (const { size, count } of lot.boxes ?? [{ size: "loose", count: lot.amount }]) {
      const key = [lot.commodity, lot.pickup, lot.delivery, lot.aboard, size].join("/");
      counts[key] = (counts[key] ?? 0) + count;
    }
  }
  return counts;
}

function assertEachPartFits(parts, ship) {
  for (const part of parts) {
    const { lots, unresolved } = cargoLots([part]);
    assert.deepEqual(unresolved, []);
    const actions = [
      ...part.pickups.filter((s) => !s.completed).map(({ location }) => ({ mission: 0, action: "pickup", location })),
      ...part.deliveries.map(({ location }) => ({ mission: 0, action: "delivery", location })),
    ];
    assert.deepEqual(buildLoadingPlan(ship, lots, [{ number: 1, actions }]).unassigned, []);
  }
}

test("routeLoads gives each stop its SCU and each mission what is aboard", () => {
  const mission = {
    id: "a", title: "A",
    pickups: [stop("p1", { completed: true, cargo: [scu("Ore", 5)] }), stop("p2", { cargo: [scu("Gas", 7)] })],
    deliveries: [stop("d", { cargo: [scu("Ore", 5), scu("Gas", 7)] })],
  };
  const missions = [null, mission];
  assert.deepEqual(routeLoads(missions, cargoLots(missions).lots), [null, {
    pickups: [{ location: "p1", completed: true, load: 0 }, { location: "p2", completed: false, load: 7 }],
    deliveries: [{ location: "d", completed: false, load: 12 }],
    aboard: 5,
  }]);
});

test("splits a mission bigger than the ship into trips that each fit", () => {
  const ship = shipById("cutlass-black");
  const mission = haul({ log: { id: "contract-1" }, telemetry: { key: "k" }, reward: 90000 });
  const before = structuredClone(mission);
  const { parts, reason } = splitMission(mission, cargoLots([mission]).lots, ship, ids());
  assert.equal(reason, null);
  assert.equal(parts.length, 5);
  assert.deepEqual(parts[0].part, { of: "m1", number: 1, count: 5 });
  assert.equal(parts[0].title, "Potassium haul (trip 1 of 5)");
  assert.equal(parts[0].contract, "contract-1");
  assert.equal(parts[0].reward, 90000);
  assert.equal("log" in parts[0] || "telemetry" in parts[0], false);
  assert.deepEqual(tally(parts), tally([mission]));
  assertEachPartFits(parts, ship);
  assert.deepEqual(mission, before);
  assert.equal(splitMission(mission, null, 100, ids()).parts.length, 2);
});

test("keeps boxes whole and aboard cargo on the first trip", () => {
  const ship = shipById("freelancer-max");
  const mission = {
    id: "b", title: "Boxes",
    pickups: [
      stop("a", { completed: true, boxes: [{ commodity: "Gold", counts: { 16: 3 }, delivery: "x" }] }),
      stop("b", { boxes: [{ commodity: "Tin", counts: { 32: 5, 1: 9 }, delivery: "y" }] }),
    ],
    deliveries: [stop("x"), stop("y")],
  };
  const { parts, reason } = splitMission(mission, null, ship, ids());
  assert.equal(reason, null);
  assert.deepEqual(tally(parts), tally([mission]));
  assert.equal(parts[0].pickups.find(({ location }) => location === "a").completed, true);
  assert.equal(parts.slice(1).some((part) => part.pickups.some(({ location }) => location === "a")), false);
  assertEachPartFits(parts, ship);
});

test("refuses to split with a plain reason", () => {
  const refuse = (mission, ship) => {
    const { parts, reason } = splitMission(mission, null, ship, ids());
    assert.equal(parts, null);
    return reason;
  };
  const cutlass = shipById("cutlass-black");
  assert.match(refuse(haul(), shipById("c2-herc")), /already fits/);
  assert.match(refuse(haul({ pickups: [stop("mine")], deliveries: [stop("hub")] }), cutlass), /unknown/);
  assert.match(refuse(haul({ pickups: [stop("mine", { boxes: [{ commodity: "Tin", counts: { 32: 3 } }] })],
    deliveries: [stop("hub")] }), cutlass), /32 SCU boxes don't fit/);
  assert.match(refuse(haul({ pickups: [stop("mine", { completed: true, cargo: [scu("Potassium", 200)] })] }),
    cutlass), /already aboard/);
  assert.match(refuse(haul({ part: { of: "z" } }), cutlass), /already one trip/);
});

function split() {
  const mission = haul({ log: { id: "contract-1" }, run: 1 });
  const { parts } = splitMission(mission, null, 100, ids());
  return { mission, parts, splits: { m1: mission }, missions: [{ id: "other" }, ...parts] };
}

test("joining restores the original and carries progress that every trip shares", () => {
  const { mission, parts, splits, missions } = split();
  const back = joinParts(missions, splits, "m1");
  assert.equal(back.reason, null);
  assert.deepEqual(back.splits, {});
  const { run, ...original } = mission;
  assert.deepEqual(back.missions, [{ id: "other" }, original]);

  const collected = missions.map((m) => m.part ?
    { ...m, pickups: m.pickups.map((s) => ({ ...s, completed: true })) } : m);
  assert.equal(joinParts(collected, splits, "m1").missions[1].pickups[0].completed, true);
  assert.equal(parts.length, 2);
});

test("refuses to join when that would lose information", () => {
  const { splits, missions } = split();
  const change = (edit) => {
    const copy = structuredClone(missions);
    edit(copy);
    const result = joinParts(copy, splits, "m1");
    assert.equal(result.missions, copy);
    return result.reason;
  };
  assert.match(change((m) => { m[1].deliveries[0].completed = true; }), /Only some trips have delivered/);
  assert.match(change((m) => m.splice(2, 1)), /removed/);
  assert.match(change((m) => { m[1].deliveries[0].cargo[0].amount = 90; m[1].pickups[0].cargo[0].amount = 90; }),
    /changed/);
  assert.match(change((m) => m[1].deliveries.push(stop("elsewhere"))), /didn't have/);
  assert.match(change((m) => { m[1].log = { ended: "abandon" }; }), /ended/);
  assert.match(joinParts(missions, {}, "m1").reason, /no longer saved/);
});

test("a finished contract closes every trip", () => {
  const { missions, splits } = split();
  const done = followContract(missions, [{ id: "contract-1", outcome: "Complete" }]);
  assert.equal(done.changed, true);
  assert.equal(done.missions.slice(1).every((m) => m.log.ended === "complete" &&
    [...m.pickups, ...m.deliveries].every((s) => s.completed)), true);
  assert.equal(joinParts(done.missions, splits, "m1").missions[1].log.ended, "complete");
  assert.equal(followContract(done.missions, [{ id: "contract-1", outcome: "Complete" }]).changed, false);
  const dropped = followContract(missions, [{ id: "contract-1", outcome: "Abandon" }]).missions[1];
  assert.equal(dropped.log.ended, "abandon");
  assert.equal(dropped.deliveries[0].completed, false);
});

test("runs are numbered, summarised and followed in order", () => {
  const missions = [haul({ id: "a" }), haul({ id: "b" }), haul({ id: "c" }), haul({ id: "d", included: false })];
  const numbered = assignRuns(missions, [[0], [1]]);
  assert.deepEqual(numbered.map(({ run }) => run), [1, 2, undefined, undefined]);
  assert.equal(activeRun(numbered), 1);
  assert.deepEqual(runSummary(numbered), [
    { run: 1, ids: ["a", "c"], count: 2, finished: 0, scu: 400, active: true },
    { run: 2, ids: ["b"], count: 1, finished: 0, scu: 200, active: false },
  ]);
  numbered[0].deliveries = [stop("hub", { completed: true })];
  numbered[0].pickups = [stop("mine", { completed: true })];
  assert.equal(activeRun(numbered), 2);
  assert.deepEqual(clearRuns(numbered).map(({ run }) => run), [undefined, undefined, undefined, undefined]);
  assert.equal(activeRun(missions), null);
  assert.deepEqual(runSummary(missions), []);
});

const limitCheck = (sizes, capacity) => async (run) => {
  let used = 0;
  const failed = run.filter((index) => {
    if (used + sizes[index] > capacity) return true;
    used += sizes[index];
    return false;
  });
  return { fits: !failed.length, failed };
};

test("verifyRuns moves what doesn't fit and reports what never can", async () => {
  const result = await verifyRuns({ runs: [[0, 1, 2], [3]], check: limitCheck([6, 6, 20, 4], 10) });
  assert.deepEqual(result, { runs: [[0], [1, 3]], tooLarge: [2], unverified: [] });
});

test("verifyRuns keeps aboard missions in the first run", async () => {
  const result = await verifyRuns({ runs: [[0, 1]], fixed: [1], check: limitCheck([6, 6], 10) });
  assert.deepEqual(result.runs, [[1], [0]]);
  const stuck = await verifyRuns({ runs: [[0]], fixed: [0], check: limitCheck([20], 10) });
  assert.deepEqual(stuck, { runs: [[0]], tooLarge: [], unverified: [0] });
});

let seed = 5;
const random = (limit) => (seed = (seed * 48271) % 2147483647) % limit;

test("verifyRuns always ends and never loses a mission", async () => {
  for (let round = 0; round < 500; round++) {
    const sizes = Array.from({ length: 1 + random(9) }, () => 1 + random(12));
    const all = sizes.map((_, index) => index);
    const check = random(3) ? limitCheck(sizes, 10) :
      async (run) => ({ fits: random(3) === 0, failed: run.filter(() => random(2)) });
    const maxRounds = random(4) ? undefined : random(5);
    const fixed = random(3) ? [] : [0];
    const { runs, tooLarge } = await verifyRuns({ runs: [all.slice(0, 4), all.slice(4)], check, maxRounds, fixed });
    assert.deepEqual([...runs.flat(), ...tooLarge].sort((a, b) => a - b), all);
  }
});

test("random splits keep every box and each trip fits; joining gives the mission back", () => {
  const names = ["cutlass-black", "freelancer-max", "nomad", "c1-spirit", "caterpillar", "moth", "avenger-titan"];
  let splitCount = 0;
  for (let round = 0; round < 150; round++) {
    const ship = shipById(names[random(names.length)]);
    const several = random(2);
    const pickups = [];
    const deliveries = [];
    if (random(2)) {
      for (let p = 0; p <= random(2); p++) {
        const counts = { [[1, 2, 4, 8, 16, 32][random(6)]]: 1 + random(12), [[1, 2, 4][random(3)]]: 1 + random(8) };
        pickups.push(stop("p" + p, { completed: random(5) === 0,
          boxes: [{ commodity: "C" + p, counts, delivery: "d" + (several ? p : 0) }] }));
        if (several || !p) deliveries.push(stop("d" + (several ? p : 0)));
      }
    } else {
      const amounts = [1 + random(300), 1 + random(300)];
      pickups.push(stop("p", { cargo: [scu("Ore", several ? amounts[0] + amounts[1] : amounts[0])] }));
      deliveries.push(stop("d0", { cargo: [scu("Ore", amounts[0])] }));
      if (several) deliveries.push(stop("d1", { cargo: [scu("Ore", amounts[1])] }));
    }
    const mission = { id: "r", title: "Random", included: true, pickups, deliveries };
    const { parts, reason } = splitMission(mission, null, ship, ids());
    if (!parts) {
      assert.match(reason, /already|don't fit|more than|aboard/);
      continue;
    }
    splitCount++;
    assert.deepEqual(tally(parts), tally([mission]));
    assertEachPartFits(parts, ship);
    assert.equal(joinParts(parts, { r: mission }, "r").reason, null);
  }
  assert.ok(splitCount > 30, "only " + splitCount + " splits");
});

test("every mission is listed, ticked or not, whatever run it is in", () => {
  const done = (mission) => ({ ...mission, pickups: [stop("mine", { completed: true })], deliveries: [stop("hub", { completed: true })] });
  const missions = [haul({ id: "a", run: 1 }), haul({ id: "b", run: 2, included: false }), haul({ id: "c", run: 3 }), haul({ id: "new" })];
  const groups = runGroups(missions);
  assert.deepEqual(groups.map(({ run, indices }) => [run, indices]), [[1, [0, 3]], [2, [1]], [3, [2]]]);
  assert.equal(groups[1].summary, null);
  const finished = [...missions.slice(0, 3).map(done), haul({ id: "new" })];
  assert.deepEqual(runGroups(finished).map(({ run, indices }) => [run, indices]), [[1, [0]], [2, [1]], [3, [2]], [null, [3]]]);
});

test("joining the trips of a paid contract remembers that it was recorded", () => {
  const mission = haul({ id: "m1", pickups: [stop("mine", { cargo: [scu("Potassium", 300)] })], deliveries: [stop("hub", { cargo: [scu("Potassium", 300)] })] });
  const { parts } = splitMission(mission, null, 192, ids());
  assert.equal(joinParts(parts.map((part) => ({ ...part, paid: true })), { m1: mission }, "m1").missions[0].paid, true);
});

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { canRoute, createMissionSync } from "../web/mission-sync.js";

const { locations } = JSON.parse(readFileSync(new URL("../data/map.json", import.meta.url), "utf8"));
const cargoLocations = locations.filter(({ kind }) => kind !== "body");

function setup() {
  let next = 0;
  return createMissionSync({ cargoLocations, newId: () => "m" + ++next });
}
const stop = (location, completed = false, objective = null) => ({ location, completed, objective });
const haul = (id, { pickups = [stop("everus")], deliveries = [stop("levski")], ...rest } = {}) =>
  ({ id, definition: "def-" + id, title: "Haul " + id, objective: null, pickups, deliveries, ...rest });
const log = (hauls, ended = []) => ({ hauls, ended });
const completion = (mission) => [...mission.pickups, ...mission.deliveries].map(({ completed }) => completed);

test("imports a haul once, unselected, and reports later reads as unchanged", () => {
  const sync = setup();
  const queue = [];
  assert.equal(sync.importHauls(queue, log([haul("a")]), new Set()), true);
  assert.equal(queue.length, 1);
  assert.equal(queue[0].included, false);
  assert.equal(sync.importHauls(queue, log([haul("a")]), new Set()), false);
  assert.equal(queue.length, 1);
});

test("a contract completed in game leaves the route with every stop done", () => {
  const sync = setup();
  const queue = [];
  sync.importHauls(queue, log([haul("a")]), new Set());
  assert.equal(canRoute(queue[0]), true);
  // The final delivery and the contract can both finish between two reads.
  assert.equal(sync.importHauls(queue, log([], [{ id: "a", outcome: "Complete" }]), new Set()), true);
  assert.deepEqual(completion(queue[0]), [true, true]);
  assert.equal(canRoute(queue[0]), false);
  assert.equal(sync.importHauls(queue, log([], [{ id: "a", outcome: "Complete" }]), new Set()), false);
});

test("an abandoned or failed contract leaves the route without marking cargo delivered", () => {
  for (const outcome of ["Abandon", "Fail", ""]) {
    const sync = setup();
    const queue = [];
    sync.importHauls(queue, log([haul("a", { pickups: [stop("everus", true)] })]), new Set());
    sync.importHauls(queue, log([], [{ id: "a", outcome }]), new Set());
    assert.deepEqual(completion(queue[0]), [true, false]);
    assert.equal(canRoute(queue[0]), false);
  }
});

test("ended contracts do not affect manual missions or join the queue", () => {
  const sync = setup();
  const manual = { id: "x", title: "Manual", pickups: [], deliveries: [{ location: "levski", completed: false }] };
  const queue = [manual];
  assert.equal(sync.importHauls(queue, log([], [{ id: "a", outcome: "Complete" }]), new Set()), false);
  assert.deepEqual(queue, [manual]);
  assert.equal(canRoute(manual), true);
});

test("removed hauls stay removed until restored, and are forgotten once they end", () => {
  const sync = setup();
  const dismissed = new Set(["a"]);
  const queue = [];
  sync.importHauls(queue, log([haul("a"), haul("b")]), dismissed);
  assert.deepEqual(queue.map(({ log }) => log.id), ["b"]);
  dismissed.delete("a");
  sync.importHauls(queue, log([haul("a"), haul("b")]), dismissed);
  assert.deepEqual(queue.map(({ log }) => log.id), ["b", "a"]);
  const ended = new Set(["c", "d"]);
  sync.importHauls([], log([], [{ id: "c", outcome: "Abandon" }]), ended);
  assert.deepEqual([...ended], ["d"]);
});

test("logged completions apply once so an undone stop stays undone", () => {
  const sync = setup();
  const queue = [];
  const collected = haul("a", { pickups: [stop("everus", true)] });
  sync.importHauls(queue, log([haul("a")]), new Set());
  sync.importHauls(queue, log([collected]), new Set());
  assert.deepEqual(completion(queue[0]), [true, false]);
  queue[0].pickups[0].completed = false;
  sync.importHauls(queue, log([collected]), new Set());
  assert.deepEqual(completion(queue[0]), [false, false]);
});

test("a stop the player completed stays complete while the log lags behind", () => {
  const sync = setup();
  const queue = [];
  sync.importHauls(queue, log([haul("a")]), new Set());
  queue[0].pickups[0].completed = true;
  sync.importHauls(queue, log([haul("a")]), new Set());
  assert.deepEqual(completion(queue[0]), [true, false]);
});

test("reviewed stops and edited cargo survive further log reads", () => {
  const sync = setup();
  const queue = [];
  const partial = haul("a", { deliveries: [stop(null)] });
  sync.importHauls(queue, log([partial]), new Set());
  assert.equal(queue[0].log.needsReview, true);
  assert.equal(canRoute(queue[0]), false);
  const cargo = [{ commodity: "Tin", amount: 4, unit: "SCU" }];
  queue[0].deliveries = [{ location: "levski", completed: false, cargo, cargoEdited: true }];
  queue[0].log.reviewed = true;
  sync.importHauls(queue, log([partial]), new Set());
  assert.equal(canRoute(queue[0]), true);
  assert.deepEqual(queue[0].deliveries[0].cargo, cargo);
});

test("the tracked contract joins its logged haul instead of duplicating it", () => {
  const sync = setup();
  const queue = [];
  const hauls = [haul("a")];
  const snapshot = { contract_id: "DEF-A", title: "Haul a", objective: null, completed: 0, total: 2 };
  sync.importHauls(queue, log(hauls), new Set());
  assert.ok(sync.trackContract(queue, "key", snapshot, hauls, new Set()));
  assert.equal(queue.length, 1);
  assert.equal(queue[0].telemetry.key, "key");
  assert.equal(sync.trackContract(queue, "key", snapshot, hauls, new Set()), null);

  // Telemetry can arrive before the log is read.
  const early = [];
  assert.deepEqual(sync.trackContract(early, "key", snapshot, [], new Set()), { replan: true });
  sync.importHauls(early, log(hauls), new Set());
  assert.equal(early.length, 1);
  assert.equal(early[0].log.id, "a");
});

test("tracking a removed haul in game does not bring it back", () => {
  const sync = setup();
  const queue = [];
  const snapshot = { contract_id: "def-a", title: "Haul a", objective: "Deliver 0/4 SCU of Tin to Levski" };
  assert.equal(sync.trackContract(queue, "key", snapshot, [haul("a")], new Set(["a"])), null);
  assert.deepEqual(queue, []);
});

const GATEWAYS = ["pyro-stanton-gateway", "pyro-nyx-gateway"];
const unsure = (objective = null) => ({ ...stop(null, false, objective), options: GATEWAYS });

test("a tracked objective tells which of the places that fit it is", () => {
  const track = (marker, system, name) => {
    const sync = setup();
    const queue = [];
    const logged = haul("a", { pickups: [stop("rats-nest"), marker], deliveries: [stop("gaslight")], system });
    sync.importHauls(queue, log([logged]), new Set());
    assert.equal(canRoute(queue[0]), false);
    const objective = "Collect Waste from Rat's Nest.\nCollect Waste from " + name + ".";
    sync.trackContract(queue, "k", { contract_id: "def-a", title: "Haul a", objective, completed: 0, total: 1 }, [logged], new Set());
    return queue[0].pickups.map(({ location }) => location);
  };
  assert.deepEqual(track(unsure(), null, "Stanton Gateway"), ["rats-nest", "pyro-stanton-gateway"]);
  assert.deepEqual(track(unsure(), null, "Nyx Gateway"), ["rats-nest", "pyro-nyx-gateway"]);
  // Of an unknown spot, the system is enough.
  assert.deepEqual(track(stop(null), "Nyx", "Stanton Gateway"), ["rats-nest", "nyx-stanton-gateway"]);
  assert.deepEqual(track(stop(null), null, "Stanton Gateway"), ["rats-nest"]);
});

test("the text of a stop tells which of the places that fit it is", () => {
  const sync = setup();
  const queue = [];
  const logged = haul("a", { deliveries: [unsure("Deliver 0/96 SCU of Waste to Nyx Gateway")], system: "Pyro" });
  sync.importHauls(queue, log([logged]), new Set());
  assert.deepEqual(queue[0].deliveries.map(({ location }) => location), ["pyro-nyx-gateway"]);
  assert.equal(canRoute(queue[0]), true);
});

test("the player chooses between the places that fit, and the choice stays", () => {
  const sync = setup();
  const queue = [];
  const logged = haul("a", { pickups: [stop("rats-nest"), unsure()], deliveries: [unsure()] });
  sync.importHauls(queue, log([logged]), new Set());
  const [mission] = queue;
  assert.deepEqual(mission.log.choices.map(({ role, options }) => [role, options]), [["pickup", GATEWAYS], ["delivery", GATEWAYS]]);
  const choice = mission.log.choices[0];
  sync.chooseStop(mission, choice, "levski");
  assert.equal(mission.pickups.length, 1);
  sync.chooseStop(mission, choice, "pyro-nyx-gateway");
  assert.equal(canRoute(mission), false);
  sync.chooseStop(mission, mission.log.choices[0], "pyro-stanton-gateway");
  assert.equal(canRoute(mission), true);
  assert.equal(mission.log.choices, undefined);
  // Neither the next read nor the pickup being done brings the question back.
  for (const completed of [false, true]) {
    const pickups = [stop("rats-nest"), { ...unsure(), completed }];
    sync.importHauls(queue, log([{ ...logged, pickups }]), new Set());
    assert.equal(canRoute(mission), true);
    assert.deepEqual(mission.pickups.map((entry) => [entry.location, entry.completed]), [["rats-nest", false], ["pyro-nyx-gateway", completed]]);
    assert.deepEqual(mission.deliveries.map(({ location }) => location), ["pyro-stanton-gateway"]);
  }
  assert.equal(sync.importHauls(queue, log([{ ...logged, pickups: [stop("rats-nest"), { ...unsure(), completed: true }] }]), new Set()), false);
});

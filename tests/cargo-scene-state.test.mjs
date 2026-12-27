import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { buildCargoSceneState } from "../web/cargo-scene-state.js";
import { buildLoadingPlan } from "../web/loading-plan.js";

const ship = { id: "test-hauler", bays: [{
  id: "bay", name: "Cargo bay", capacity: 8, grids: [{ width: 2, height: 1, length: 4 }],
}] };
const action = (mission, type, location) => ({ mission, action: type, location });
const visit = (number, location, ...actions) => ({ number, location, actions });
const lot = (id, mission, pickup, delivery, aboard = false) => ({
  id,
  mission,
  commodity: id,
  amount: 4,
  unit: "SCU",
  pickup,
  delivery,
  aboard,
  boxes: [{ size: 4, count: 1 }],
});

test("selects the first pending visit and marks it reached only at its location", () => {
  const cargo = lot("carbon", 0, "pickup", "drop");
  const visits = [
    visit(1, "pickup", action(0, "pickup", "pickup")),
    visit(2, "drop", action(0, "delivery", "drop")),
  ];
  const plan = buildLoadingPlan(ship, [cargo], visits);

  const atLaterStop = buildCargoSceneState(plan, visits, { locationId: "drop", followGame: true });
  assert.equal(atLaterStop.visit.location, "pickup");
  assert.equal(atLaterStop.reached, false);
  const atFirstStop = buildCargoSceneState(plan, visits, { locationId: "pickup", followGame: true });
  assert.equal(atFirstStop.reached, true);
  assert.equal(atFirstStop.stages[0].action, "pickup");
  assert.equal(atFirstStop.stages[0].load.length, 1);
});

test("separates actual cargo, simulated earlier loads, and same-stop cell reuse by action stage", () => {
  const remembered = lot("remembered", 0, "old-pickup", "mixed", true);
  const newCargo = lot("new", 1, "mixed", "later-drop");
  const secondPickup = lot("second", 2, "mixed", "second-drop");
  const visits = [
    visit(1, "mixed", action(0, "delivery", "mixed"), action(1, "pickup", "mixed"), action(2, "pickup", "mixed")),
    visit(2, "later-drop", action(1, "delivery", "later-drop")),
    visit(3, "second-drop", action(2, "delivery", "second-drop")),
  ];
  const plan = buildLoadingPlan(ship, [remembered, newCargo, secondPickup], visits);
  const scene = buildCargoSceneState(plan, visits);

  assert.equal(scene.stages.length, 3);
  const [unloadStage, loadStage, laterLoadStage] = scene.stages;
  assert.equal(unloadStage.unload[0].lot.id, "remembered");
  assert.equal(unloadStage.aboard.length, 0);
  assert.equal(unloadStage.planned.length, 0);
  assert.equal(loadStage.load[0].lot.id, "new");
  assert.equal(loadStage.planned.length, 0);
  assert.deepEqual(
    unloadStage.unload[0].placement.position,
    loadStage.load[0].placement.position,
    "the later stage may reuse a cell after the earlier unload stage",
  );
  assert.deepEqual(laterLoadStage.planned.map(({ lot: entry }) => entry.id), ["new"]);
  assert.equal(scene.aboard[0].lot.id, "remembered");
  assert.equal(scene.overview, null, "mixed action stops retain their ordered stage previews");
});

test("combines same-stop pickups into one overview without duplicating prior pickups as context", () => {
  const first = lot("potassium", 0, "pickup", "drop-a");
  const second = lot("titanium", 1, "pickup", "drop-b");
  const visits = [visit(1, "pickup", action(0, "pickup", "pickup"), action(1, "pickup", "pickup"))];
  const plan = buildLoadingPlan(ship, [first, second], visits);
  const scene = buildCargoSceneState(plan, visits);

  assert.equal(scene.overview.action, "pickup");
  assert.equal(scene.overview.mission, undefined);
  assert.deepEqual(scene.overview.load.map(({ lot: entry }) => entry.id), ["potassium", "titanium"]);
  assert.deepEqual(scene.overview.planned, []);
  assert.deepEqual(scene.overview.aboard, []);
  assert.deepEqual(scene.overview.unload, []);
});

test("combines same-stop deliveries using the first layout snapshot and distinct targets", () => {
  const potassium = lot("potassium", 0, "old", "drop");
  const titanium = lot("titanium", 1, "old", "drop");
  const visits = [
    visit(1, "pickup-a", action(0, "pickup", "old")),
    visit(2, "pickup-b", action(1, "pickup", "old")),
    visit(3, "drop", action(0, "delivery", "drop"), action(1, "delivery", "drop")),
  ];
  const plan = buildLoadingPlan(ship, [potassium, titanium], visits);
  const scene = buildCargoSceneState(plan, visits.slice(2));

  assert.equal(scene.overview.action, "delivery");
  assert.deepEqual(scene.overview.unload.map(({ lot: entry }) => entry.id), ["potassium", "titanium"]);
  assert.deepEqual(scene.overview.unload.map(({ placement }) => placement.crateId).sort(),
    [...new Set(scene.overview.unload.map(({ placement }) => placement.crateId))].sort());
  assert.deepEqual(scene.overview.aboard, []);
});

test("keeps Potassium and Titanium on separate levels of the Caterpillar front bay", () => {
  const caterpillar = JSON.parse(readFileSync(new URL("../data/cargo-ships.json", import.meta.url), "utf8"))
    .ships.find(({ id }) => id === "caterpillar");
  const potassium = lot("potassium", 0, "pickup", "drop", true);
  const titanium = lot("titanium", 1, "pickup", "drop", true);
  const saved = (cargo, gridIndex) => [{ bay: "front", amount: 4, placements: [{
    crateId: JSON.stringify([cargo.id, 4, 0]), bayId: "front", gridIndex,
    position: { x: 0, y: 0, z: 0 }, dimensions: { width: 2, height: 1, length: 2 }, rotated: false,
  }] }];
  const visits = [visit(1, "drop", action(0, "delivery", "drop"), action(1, "delivery", "drop"))];
  const plan = buildLoadingPlan(caterpillar, [potassium, titanium], visits, {
    potassium: saved(potassium, 0), titanium: saved(titanium, 1),
  });
  const scene = buildCargoSceneState(plan, visits);

  assert.deepEqual(scene.overview.unload.map(({ lot: entry, bay, placement }) =>
    [entry.commodity, bay, placement.gridIndex]), [["potassium", "front", 0], ["titanium", "front", 1]]);
  assert.deepEqual(scene.overview.unload, scene.aboard);
});

test("keeps volume-only cargo unpositioned and separates simulated context", () => {
  const remembered = { ...lot("remembered", 0, "old", "drop", true), boxes: undefined };
  const next = { ...lot("next", 1, "drop", "next-drop"), boxes: undefined };
  const visits = [
    visit(1, "drop", action(0, "delivery", "drop"), action(1, "pickup", "drop")),
  ];
  const plan = buildLoadingPlan(ship, [remembered, next], visits);
  const scene = buildCargoSceneState(plan, visits);
  assert.deepEqual(scene.unpositionedAboard.map(({ lot: entry }) => entry.id), ["remembered"]);
  assert.deepEqual(scene.stages[0].unpositioned.map(({ lot: entry }) => entry.id), ["remembered"]);
  assert.deepEqual(scene.stages[1].unpositioned.map(({ lot: entry }) => entry.id), ["next"]);
});

test("returns actual remembered cargo when there are no pending cargo visits", () => {
  const remembered = lot("carbon", 0, "old-pickup", "old-drop", true);
  const plan = buildLoadingPlan(ship, [remembered], []);
  const scene = buildCargoSceneState(plan, []);
  assert.equal(scene.visit, null);
  assert.equal(scene.stages.length, 0);
  assert.equal(scene.aboard[0].lot.id, "carbon");
});

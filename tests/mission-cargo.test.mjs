import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const source = await readFile(new URL("../web/mission-cargo.js", import.meta.url), "utf8");
const { BOX_SIZES, normalizeBoxCounts, boxCargo, cargoForStop, cargoLots } = await import(
  "data:text/javascript;base64," + Buffer.from(source).toString("base64")
);

const carbon = { commodity: "Carbon", amount: 12, unit: "SCU" };
const titanium = { commodity: "Titanium", amount: 6, unit: "SCU" };

test("reads explicit cargo for one stop and infers a sole pickup from all known deliveries", () => {
  const mission = {
    id: "m1",
    pickups: [{ location: "pickup", cargo: [] }],
    deliveries: [
      { location: "drop-a", cargo: [carbon] },
      { location: "drop-b", cargo: [titanium] },
    ],
  };
  assert.deepEqual(cargoForStop(mission, "pickup", "pickup"), [carbon, titanium]);
  assert.deepEqual(cargoForStop(mission, "delivery", "drop-a"), [carbon]);
  assert.deepEqual(cargoForStop(mission, "pickup", "missing"), []);
});

test("does not broadcast an unknown load to multiple stops", () => {
  const mission = {
    pickups: [{ location: "pickup-a" }, { location: "pickup-b" }],
    deliveries: [{ location: "drop", cargo: [carbon] }],
  };
  assert.deepEqual(cargoForStop(mission, "pickup", "pickup-a"), []);
  assert.deepEqual(cargoLots([mission]).lots, []);
  assert.match(cargoLots([mission]).unresolved[0].reason, /ambiguous|unknown|matching/i);
});

test("keeps selected mission holes and separates onboard cargo from pickup cargo", () => {
  const result = cargoLots([
    null,
    { uid: "aboard", title: "Existing haul", deliveries: [{ location: "drop", cargo: [carbon] }] },
    { uid: "pickup", title: "New haul", pickups: [{ location: "pickup", cargo: [titanium] }] },
  ]);
  assert.deepEqual(result.lots, [
    { id: "aboard:carbon:12:aboard:drop", mission: 1, commodity: "Carbon", amount: 12, pickup: null, delivery: "drop", aboard: true },
    { id: "pickup:titanium:6:pickup:no-delivery", mission: 2, commodity: "Titanium", amount: 6, pickup: "pickup", delivery: null, aboard: false },
  ]);
});

test("keeps completed pickups aboard and omits completed cargo actions", () => {
  const result = cargoLots([
    {
      id: "finished-pickup",
      pickups: [{ location: "mine", completed: true, cargo: [carbon] }],
      deliveries: [{ location: "hub", cargo: [carbon] }],
    },
    {
      id: "delivered",
      deliveries: [{ location: "drop", completed: true, cargo: [titanium] }],
    },
    {
      id: "collected-only",
      pickups: [{ location: "mine", completed: true, cargo: [titanium] }],
    },
  ]);
  assert.equal(result.lots.length, 2);
  assert.equal(result.lots[0].aboard, true);
  assert.equal(result.lots[0].delivery, "hub");
  assert.equal(result.lots[1].aboard, true);
  assert.equal(result.lots[1].delivery, null);
});

test("pairs a single pickup with multiple explicit deliveries and multiple pickups with one delivery", () => {
  const oneToMany = cargoLots([{
    id: "outbound",
    pickups: [{ location: "source" }],
    deliveries: [
      { location: "north", cargo: [carbon] },
      { location: "south", cargo: [titanium] },
    ],
  }]);
  assert.deepEqual(oneToMany.lots.map(({ pickup, delivery, commodity }) => [pickup, delivery, commodity]), [
    ["source", "north", "Carbon"], ["source", "south", "Titanium"],
  ]);

  const manyToOne = cargoLots([{
    id: "inbound",
    pickups: [
      { location: "mine-a", cargo: [carbon] },
      { location: "mine-b", cargo: [titanium] },
    ],
    deliveries: [{ location: "hub" }],
  }]);
  assert.deepEqual(manyToOne.lots.map(({ pickup, delivery, commodity }) => [pickup, delivery, commodity]), [
    ["mine-a", "hub", "Carbon"], ["mine-b", "hub", "Titanium"],
  ]);
});

test("matches unique commodity pairs and reports ambiguity and unavailable SCU", () => {
  const result = cargoLots([
    {
      id: "paired",
      pickups: [{ location: "mine", cargo: [carbon] }],
      deliveries: [{ location: "hub", cargo: [{ ...carbon, amount: 12 }] }],
    },
    {
      id: "ambiguous",
      pickups: [{ location: "a", cargo: [carbon] }, { location: "b", cargo: [carbon] }],
      deliveries: [{ location: "c", cargo: [carbon] }, { location: "d", cargo: [carbon] }],
    },
    { id: "unknown", pickups: [{ location: "site", cargo: [{ commodity: "Gold", amount: 4, unit: "kg" }] }] },
  ]);
  assert.equal(result.lots.length, 1);
  assert.equal(result.lots[0].id, "paired:carbon:12:mine:hub");
  assert.equal(result.unresolved.length, 2);
});

test("deduplicates cargo from multi-stop counterpart only when each item is explicit", () => {
  const mission = {
    pickups: [{ location: "source" }],
    deliveries: [
      { location: "north", cargo: [carbon] },
      { location: "south", cargo: [carbon] },
    ],
  };
  assert.deepEqual(cargoForStop(mission, "pickup", "source"), [{ ...carbon, amount: 24 }]);
});

test("preserves explicit partial facts for display while warning when they cannot make a lot", () => {
  const mission = {
    pickups: [{ location: "mine", cargo: [{ commodity: null, amount: 4, unit: "boxes" }] }],
    deliveries: [{ location: "hub", cargo: [{ commodity: "Carbon", amount: null, unit: "SCU" }] }],
  };
  assert.deepEqual(cargoForStop(mission, "pickup", "mine"), [
    { commodity: null, amount: 4, unit: "BOXES" },
  ]);
  assert.deepEqual(cargoForStop(mission, "delivery", "hub"), [
    { commodity: "Carbon", amount: null, unit: "SCU" },
  ]);
  assert.equal(cargoLots([null, mission]).lots.length, 0);
  assert.deepEqual(cargoLots([null, mission]).unresolved.map(({ mission: index }) => index), [1, 1]);
});

test("warns on conflicting totals and keeps repeated equal lots at separate stops", () => {
  const conflict = cargoLots([{
    pickups: [{ location: "mine", cargo: [carbon] }],
    deliveries: [{ location: "north", cargo: [{ ...carbon, amount: 10 }] }],
  }]);
  assert.equal(conflict.lots.length, 0);
  assert.match(conflict.unresolved[0].reason, /amounts conflict/);

  const unitConflict = cargoLots([{
    pickups: [{ location: "mine", cargo: [{ commodity: "Carbon", amount: 12, unit: "SCU" }] }],
    deliveries: [{ location: "hub", cargo: [{ commodity: "Carbon", amount: 12, unit: "boxes" }] }],
  }]);
  assert.equal(unitConflict.lots.length, 0);
  assert.ok(unitConflict.unresolved.length);

  const repeated = cargoLots([{
    pickups: [{ location: "mine" }],
    deliveries: [{ location: "drop-a", cargo: [carbon] }, { location: "drop-b", cargo: [carbon] }],
  }]);
  assert.equal(repeated.lots.length, 2);
  assert.deepEqual(repeated.lots.map(({ delivery }) => delivery), ["drop-a", "drop-b"]);
});

test("normalizes supported box sizes and computes a bounded SCU total", () => {
  assert.deepEqual(BOX_SIZES, [1, 2, 4, 8, 16, 24, 32]);
  assert.deepEqual(normalizeBoxCounts({ "1": 2, "4": 0, "8": 1.5, "16": 3, "64": 9, "2": -1 }), {
    "1": 2, "16": 3,
  });
  assert.equal(boxCargo({ "16": 2, "4": 2 }), 40);
  assert.equal(boxCargo([{ counts: { "32": 40_000 } }]), 32_768);
});

test("uses entered box SCU as pickup cargo and attaches box sizes to a lot", () => {
  const mission = {
    id: "boxes",
    pickups: [{ location: "Megumi", cargo: [carbon], boxes: [{ commodity: "Carbon", counts: { "16": 2, "4": 2 } }] }],
    deliveries: [{ location: "Ruin Station", cargo: [{ commodity: "Carbon", amount: 40, unit: "SCU" }] }],
  };
  assert.deepEqual(cargoForStop(mission, "pickup", "Megumi"), [
    { commodity: "Carbon", amount: 40, unit: "SCU" },
  ]);
  const result = cargoLots([mission]);
  assert.deepEqual(result.lots, [{
    id: "boxes:carbon:40:Megumi:Ruin Station", mission: 0, commodity: "Carbon", amount: 40,
    pickup: "Megumi", delivery: "Ruin Station", aboard: false,
    boxes: [{ size: 4, count: 2 }, { size: 16, count: 2 }],
  }]);
  assert.deepEqual(result.unresolved, []);
});

test("plans known box counts to one delivery despite incomplete other pickups", () => {
  const result = cargoLots([{
    id: "partial-manifest",
    pickups: [
      { location: "Megumi", boxes: [{ commodity: "Titanium", counts: { "8": 5 } }] },
      { location: "Jackson's Swap" },
    ],
    deliveries: [{ location: "Ruin Station", cargo: [{ commodity: "Titanium", amount: 449, unit: "SCU" }] }],
  }]);
  assert.equal(result.lots.length, 1);
  assert.deepEqual([result.lots[0].amount, result.lots[0].delivery, result.lots[0].boxes], [40, "Ruin Station", [{ size: 8, count: 5 }]]);
  assert.ok(result.unresolved.some(({ reason }) => /Entered 40 SCU.*known delivery amount is 449 SCU/.test(reason)));
  assert.ok(result.unresolved.some(({ reason }) => /unknown/.test(reason)));
});

test("requires an explicit destination for boxes when a mission has multiple drops", () => {
  const ambiguous = cargoLots([{
    id: "multi-drop-boxes",
    pickups: [{ location: "mine", boxes: [{ commodity: "Carbon", counts: { "4": 3 } }] }],
    deliveries: [{ location: "north" }, { location: "south" }],
  }]);
  assert.equal(ambiguous.lots.length, 0);
  assert.match(ambiguous.unresolved[0].reason, /Choose which delivery stop/);

  const targeted = cargoLots([{
    id: "targeted-boxes",
    pickups: [{ location: "mine", boxes: [{ commodity: "Carbon", counts: { "4": 3 }, delivery: "south" }] }],
    deliveries: [{ location: "north" }, { location: "south" }],
  }]);
  assert.equal(targeted.lots.length, 1);
  assert.equal(targeted.lots[0].delivery, "south");
});

test("keeps other exact same-resource pickups alongside entered box volume", () => {
  const result = cargoLots([{
    id: "mixed-cargo",
    pickups: [
      { location: "Megumi", boxes: [{ commodity: "Carbon", counts: { "16": 2, "4": 2 } }] },
      { location: "Jackson's Swap", cargo: [carbon] },
    ],
    deliveries: [{ location: "Ruin Station", cargo: [{ commodity: "Carbon", amount: 52, unit: "SCU" }] }],
  }]);
  assert.deepEqual(result.lots.map(({ amount, pickup, delivery, boxes }) => ({ amount, pickup, delivery, boxes })), [
    { amount: 40, pickup: "Megumi", delivery: "Ruin Station", boxes: [{ size: 4, count: 2 }, { size: 16, count: 2 }] },
    { amount: 12, pickup: "Jackson's Swap", delivery: "Ruin Station", boxes: undefined },
  ]);
  assert.deepEqual(result.unresolved, []);
});

test("merges explicit and automatic box destinations into one pickup lot", () => {
  const result = cargoLots([{
    id: "same-destination",
    pickups: [{ location: "Megumi", boxes: [
      { commodity: "Carbon", counts: { "16": 2 }, delivery: "Ruin Station" },
      { commodity: "Carbon", counts: { "4": 2 } },
    ] }],
    deliveries: [{ location: "Ruin Station", cargo: [{ commodity: "Carbon", amount: 40, unit: "SCU" }] }],
  }]);
  assert.equal(result.lots.length, 1);
  assert.equal(result.lots[0].amount, 40);
  assert.equal(result.lots[0].delivery, "Ruin Station");
  assert.deepEqual(result.lots[0].boxes, [{ size: 4, count: 2 }, { size: 16, count: 2 }]);
});

test("boxes entered at the pickup describe the delivery that receives them", () => {
  const mission = {
    id: "boxed",
    pickups: [{ location: "a", completed: false, boxes: [{ commodity: "Titanium", delivery: "b", counts: { 8: 2 } }] }],
    deliveries: [{ location: "b", completed: false }],
  };
  const { lots, unresolved } = cargoLots([mission]);
  assert.deepEqual(lots.map(({ amount, delivery }) => [amount, delivery]), [[16, "b"]]);
  assert.deepEqual(unresolved, []);
  mission.deliveries.push({ location: "c", completed: false });
  assert.deepEqual(cargoLots([mission]).unresolved.map(({ location }) => location), ["c"]);
});

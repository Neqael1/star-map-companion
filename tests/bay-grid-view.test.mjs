import test from "node:test";
import assert from "node:assert/strict";
import { normalizeGridOffsets, placementsForLayer } from "../web/bay-grid-view.js";
import { containerLimit, orientationNote, shipGroups } from "../web/cargo-diagram.js";

const bay = { id: "front", name: "Front bay" };
const lotBox = (crateId, { x, y, z }, dimensions, lot = {}) => ({
  lot: { mission: "Mission A", commodity: "Titanium", delivery: "Ashland", ...lot },
  bay: "front",
  placement: { crateId, bayId: "front", gridIndex: 0, position: { x, y, z }, dimensions, rotated: false },
});

test("returns whole crate rectangles at global x/z coordinates on every occupied level", () => {
  const box = lotBox("crate-16", { x: 1, y: 1, z: 2 }, { width: 2, height: 2, length: 4 });
  const grid = { width: 5, height: 4, length: 6, offset: { x: 3, y: 2, z: 1 } };
  const first = placementsForLayer({ bay, grid, gridIndex: 0, target: [box], layer: 3 });
  const second = placementsForLayer({ bay, grid, gridIndex: 0, target: [box], layer: 4 });
  const outside = placementsForLayer({ bay, grid, gridIndex: 0, target: [box], layer: 5 });

  assert.equal(first.length, 1);
  assert.deepEqual(first[0], {
    record: box, kind: "target", x: 4, z: 3, width: 2, length: 4,
    columnStart: 6, columnEnd: 8, rowStart: 5, rowEnd: 9,
    start: { x: 5, z: 4 }, end: { x: 6, z: 7 },
  });
  assert.equal(second.length, 1);
  assert.equal(outside.length, 0);
});

test("keeps aboard cargo as context and omits placements from other physical grids", () => {
  const wanted = lotBox("wanted", { x: 0, y: 0, z: 0 }, { width: 1, height: 1, length: 2 });
  const aboard = lotBox("aboard", { x: 2, y: 0, z: 0 }, { width: 1, height: 1, length: 1 });
  const otherGrid = { ...lotBox("other", { x: 0, y: 0, z: 0 }, { width: 1, height: 1, length: 1 }),
    placement: { ...lotBox("other", { x: 0, y: 0, z: 0 }, { width: 1, height: 1, length: 1 }).placement, gridIndex: 1 } };
  const result = placementsForLayer({
    bay,
    grid: { width: 3, height: 2, length: 2 },
    gridIndex: 0,
    target: [wanted, otherGrid],
    context: [aboard],
    layer: 0,
  });

  assert.deepEqual(result.map(({ record, kind }) => [record.placement.crateId, kind]), [
    ["aboard", "context"], ["wanted", "target"],
  ]);
});

test("rejects invalid and out-of-bounds placements", () => {
  const invalid = lotBox("oversized", { x: 2, y: 0, z: 0 }, { width: 2, height: 1, length: 1 });
  assert.deepEqual(placementsForLayer({
    bay, grid: { width: 3, height: 1, length: 1 }, gridIndex: 0, target: [invalid], layer: 0,
  }), []);
});

test("normalizes absolute physical offsets to each selected bay's local axes", () => {
  const bayFour = normalizeGridOffsets([
    { grid: { width: 1, height: 2, length: 4 }, gridIndex: 0, offset: { x: 0, y: 0, z: 36 } },
    { grid: { width: 6, height: 4, length: 4 }, gridIndex: 1, offset: { x: 1, y: 0, z: 36 } },
    { grid: { width: 5, height: 4, length: 1 }, gridIndex: 2, offset: { x: 2, y: 0, z: 40 } },
  ]);
  assert.deepEqual(bayFour.map(({ offset }) => offset), [
    { x: 0, y: 0, z: 0 }, { x: 1, y: 0, z: 0 }, { x: 2, y: 0, z: 4 },
  ]);
  assert.equal(Math.max(...bayFour.map(({ grid, offset }) => offset.z + grid.length)), 5);
});

test("groups ships by manufacturer with prefix-free labels in sorted order", () => {
  const ship = (id, manufacturer, name, capacity) => ({ id, manufacturer, name, capacity });
  assert.deepEqual(shipGroups([
    ship("c2", "Crusader", "Crusader C2 Hercules", 696),
    ship("cutlass", "Drake", "Drake Cutlass Black", 46),
    ship("cat", "Drake", "Drake Caterpillar", 576),
  ]), [
    { manufacturer: "Crusader", options: [{ id: "c2", model: "C2 Hercules", label: "C2 Hercules · 696 SCU" }] },
    { manufacturer: "Drake", options: [
      { id: "cat", model: "Caterpillar", label: "Caterpillar · 576 SCU" },
      { id: "cutlass", model: "Cutlass Black", label: "Cutlass Black · 46 SCU" },
    ] },
  ]);
});

test("describes a bay's container size limits", () => {
  const limit = (max, ...mins) => containerLimit({ max_container_scu: max, grids: mins.map((min) => ({ min_container_scu: min })) });
  assert.equal(limit(32, undefined), "Boxes up to 32 SCU");
  assert.equal(limit(32, 1, 2), "Boxes up to 32 SCU");
  assert.equal(limit(8, 8, 8), "8 SCU boxes only");
  assert.equal(limit(32, 4, 8), "Boxes of 4–32 SCU");
  assert.equal(limit(32, 4, undefined), "Boxes up to 32 SCU");
  assert.equal(limit(undefined, undefined), "");
});

test("only describes directions for ships with a hull model", () => {
  const scene = { model: "/models/ship.glb" };
  assert.equal(orientationNote({ id: "caterpillar", scene }), "Top view. Columns run from port to starboard, rows from nose to aft.");
  assert.equal(orientationNote({ id: "railen", scene: { ...scene, diagram_note: "Seen from the open side." } }), "Seen from the open side.");
  assert.equal(orientationNote({ id: "cutlass-black", scene: {} }), "Top view.");
});

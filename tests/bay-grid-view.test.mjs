import test from "node:test";
import assert from "node:assert/strict";
import { normalizeGridOffsets, placementsForLayer } from "../web/bay-grid-view.js";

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

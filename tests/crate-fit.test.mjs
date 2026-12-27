import assert from "node:assert/strict";
import test from "node:test";
import { readFile } from "node:fs/promises";

const source = await readFile(new URL("../web/crate-fit.js", import.meta.url), "utf8");
const { CRATE_SIZES, packCrates, validatePlacements } = await import(
  "data:text/javascript;base64," + Buffer.from(source).toString("base64")
);

const bay = (id, grids, max_container_scu = 32) => ({ id, max_container_scu, grids });
const grid = (width, height, length) => ({ width, height, length });
const crate = (id, scu) => ({ id, scu });

test("uses the standardized container dimensions in whole 1-SCU cells", () => {
  assert.deepEqual(CRATE_SIZES.map(({ scu, width, height, length }) => [scu, width, height, length]), [
    [1, 1, 1, 1], [2, 1, 1, 2], [4, 2, 1, 2], [8, 2, 2, 2],
    [16, 2, 2, 4], [24, 2, 2, 6], [32, 2, 2, 8],
  ]);
});

test("fits a 32 SCU box in a Railen grid but respects the Caterpillar bay limit", () => {
  const cargo = [crate("box", 32)];
  const railen = packCrates([bay("upper-left", [grid(4, 4, 8)], 32)], cargo);
  assert.equal(railen.unplaced.length, 0);
  assert.deepEqual(railen.placements[0].position, { x: 0, y: 0, z: 0 });

  const caterpillar = packCrates([bay("bay-1", [grid(6, 4, 4)], 24)], cargo);
  assert.deepEqual(caterpillar.placements, []);
  assert.deepEqual(caterpillar.unplaced, [{ crateId: "box", reason: "no-fitting-grid" }]);
});

test("rejects a crate when grid volume is enough but no permitted orientation fits", () => {
  const result = packCrates([bay("shallow", [grid(1, 2, 1)], 2)], [crate("box", 2)]);
  assert.equal(result.placements.length, 0);
  assert.deepEqual(result.unplaced[0], { crateId: "box", reason: "no-fitting-grid" });
});

test("sorts larger crates first and uses yaw rotation when the unrotated footprint fails", () => {
  const result = packCrates([bay("small", [grid(4, 1, 1)], 2)], [crate("small-first", 1), crate("long", 2)]);
  const long = result.placements.find(({ crateId }) => crateId === "long");
  assert.ok(long);
  assert.equal(long.rotated, true);
  assert.deepEqual(long.dimensions, { width: 2, height: 1, length: 1 });
  assert.equal(result.unplaced.length, 0);
});

test("keeps valid saved positions exactly and rejects overlap in validation", () => {
  const ship = [bay("main", [grid(4, 2, 8)], 32)];
  const crates = [crate("a", 16), crate("b", 16)];
  const previous = [{
    crateId: "a", bayId: "main", gridIndex: 0, position: { x: 2, y: 0, z: 1 },
    dimensions: { width: 2, height: 2, length: 4 }, rotated: false,
  }];
  const packed = packCrates(ship, crates, previous);
  assert.deepEqual(packed.placements[0], previous[0]);
  assert.equal(validatePlacements(ship, crates, packed.placements).valid, true);

  const overlap = [previous[0], { ...previous[0], crateId: "b" }];
  assert.equal(validatePlacements(ship, crates, overlap).valid, false);
  assert.ok(validatePlacements(ship, crates, overlap).errors.some(({ reason }) => reason === "overlap"));
  assert.equal(validatePlacements(ship, crates, [null, ...packed.placements]).valid, false);
});

test("does not split a crate across grids and honors ordered bay preference", () => {
  const bays = [
    bay("preferred", [grid(2, 2, 2)], 8),
    bay("secondary", [grid(2, 2, 2)], 8),
  ];
  const result = packCrates(bays, [crate("box", 16)]);
  assert.equal(result.placements.length, 0);
  assert.equal(result.unplaced.length, 1);

  const split = packCrates(bays, [crate("smaller", 8)]);
  assert.equal(split.placements[0].bayId, "preferred");
});

test("packs 640 small crates into a full Railen without rejecting long synthesized IDs", () => {
  const railen = [
    bay("upper-left", [grid(4, 4, 8)], 32),
    bay("upper-right", [grid(4, 4, 8)], 32),
    bay("lower-left", [grid(4, 4, 8)], 32),
    bay("lower-right", [grid(4, 4, 8)], 32),
    bay("left-side", [grid(2, 4, 8)], 32),
    bay("right-side", [grid(2, 4, 8)], 32),
  ];
  const crates = Array.from({ length: 640 }, (_, index) => crate(`crate:${"mission".repeat(40)}:${index}`, 1));
  const started = performance.now();
  const packed = packCrates(railen, crates);
  const elapsedMs = performance.now() - started;
  assert.equal(packed.placements.length, 640);
  assert.deepEqual(packed.unplaced, []);
  assert.equal(validatePlacements(railen, crates, packed.placements).valid, true);
  assert.ok(elapsedMs < 2_000, `packing and validation took ${elapsedMs.toFixed(0)}ms`);
});

test("applies the smallest and largest container a single grid accepts", () => {
  const bays = [bay("bay-1", [
    { ...grid(4, 4, 6), min_container_scu: 8, max_container_scu: 8 },
    { ...grid(4, 2, 4), max_container_scu: 2 },
  ])];
  const packed = packCrates(bays, [crate("large", 16), crate("exact", 8), crate("small", 2)]);
  assert.deepEqual(packed.placements.map(({ crateId, gridIndex }) => [crateId, gridIndex]), [["exact", 0], ["small", 1]]);
  assert.deepEqual(packed.unplaced, [{ crateId: "large", reason: "no-fitting-grid" }]);

  const misplaced = packed.placements.map((placement) => ({ ...placement, gridIndex: 0 }));
  assert.equal(validatePlacements(bays, [crate("exact", 8), crate("small", 2)], misplaced).valid, false);
});

import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { parseShipModel } from "../web/ship-model.js";
import { CRATE_SIZES, packCrates, validatePlacements } from "../web/crate-fit.js";

const { ships } = JSON.parse(readFileSync(new URL("../data/cargo-ships.json", import.meta.url), "utf8"));
const volume = ({ width, height, length }) => width * height * length;
const sum = (values) => values.reduce((total, value) => total + value, 0);
const unique = (values) => new Set(values).size === values.length;

test("lists each ship once, including the ids used by saved plans", () => {
  assert.ok(unique(ships.map(({ id }) => id)));
  assert.ok(unique(ships.map(({ name }) => name)));
  for (const id of ["caterpillar", "railen"]) assert.ok(ships.find((ship) => ship.id === id)?.scene.model);
  for (const { name, manufacturer } of ships) assert.ok(name.startsWith(manufacturer + " "), name);
});

test("keeps every ship's capacity, bays and grids consistent", () => {
  for (const { name, capacity, bays } of ships) {
    assert.equal(sum(bays.map((bay) => bay.capacity)), capacity, name);
    assert.ok(unique(bays.map(({ id }) => id)), name);
    assert.ok(unique(bays.map((bay) => bay.name)), name);
    assert.ok(unique(bays.map(({ overview }) => overview.column + "/" + overview.row)), name);
    for (const bay of bays) {
      assert.equal(sum(bay.grids.map(volume)), bay.capacity, name + " " + bay.name);
      const cells = bay.grids.flatMap(({ offset, width, height, length }) =>
        Array.from({ length: width * height * length }, (_, index) => [
          offset.x + index % width,
          offset.y + Math.floor(index / width) % height,
          offset.z + Math.floor(index / width / height),
        ]));
      assert.ok(cells.flat().every((value) => Number.isSafeInteger(value) && value >= 0), name);
      assert.ok(unique(cells.map(String)), name + " " + bay.name + " has overlapping grids");
    }
  }
});

test("each bay takes its largest container and nothing bigger", () => {
  for (const { name, bays } of ships) {
    for (const bay of bays) {
      for (const { scu } of CRATE_SIZES.filter((size) => size.scu >= bay.max_container_scu)) {
        const crates = [{ id: "box", scu }];
        const { placements } = packCrates([bay], crates);
        assert.equal(placements.length, scu === bay.max_container_scu ? 1 : 0, `${name} ${bay.name} ${scu} SCU`);
        if (placements.length) assert.ok(validatePlacements([bay], crates, placements).valid);
      }
    }
  }
});

test("ship models have a matching node for every cargo grid", () => {
  for (const { name, scene, bays } of ships.filter((ship) => ship.scene.model)) {
    const { hull, grids } = parseShipModel(new Uint8Array(readFileSync(new URL("../web" + scene.model, import.meta.url))).buffer);
    assert.ok(hull.faces.length > 500 && hull.faces.length <= 5000, name);
    const nodes = new Map(grids.map((grid) => [grid.name, grid.dimensions]));
    const expected = bays.flatMap((bay) => bay.grids);
    assert.equal(nodes.size, expected.length, name);
    for (const { node, width, height, length } of expected) assert.deepEqual(nodes.get(node), { width, height, length }, node);
  }
});

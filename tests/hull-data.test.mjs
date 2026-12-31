import assert from "node:assert/strict";
import test from "node:test";
import { readdirSync, readFileSync } from "node:fs";
import { parseShipModel } from "../web/ship-model.js";

const read = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url), "utf8"));
const { hulls } = read("../data/hulls.json");
const { ships } = read("../data/cargo-ships.json");
const unique = (values) => new Set(values).size === values.length;

test("lists each hull once and each game class at most once", () => {
  assert.ok(unique(hulls.map(({ id }) => id)));
  assert.ok(unique(hulls.map(({ name }) => name)));
  assert.ok(unique(hulls.flatMap(({ classes }) => classes.map((name) => name.toLowerCase()))));
  const order = (a, b) => a.manufacturer.localeCompare(b.manufacturer, "en") || a.name.localeCompare(b.name, "en");
  assert.deepEqual(hulls.map(({ id }) => id), [...hulls].sort(order).map(({ id }) => id));
});

test("describes every hull in the agreed form", () => {
  for (const hull of hulls) {
    assert.deepEqual(Object.keys(hull), ["id", "name", "manufacturer", "kind", "classes", "model", "shield", "size"], hull.id);
    assert.match(hull.id, /^[a-z0-9-]{1,64}$/);
    assert.ok(hull.name.startsWith(hull.manufacturer + " ") && hull.name.length <= 80, hull.name);
    assert.ok(["ship", "ground", "hover"].includes(hull.kind), hull.id);
    assert.ok(hull.classes.every((name) => /^[A-Za-z0-9_]+$/.test(name)), hull.id);
    assert.match(hull.model, /^\/models\/[a-z0-9-]+\.glb$/);
    assert.ok(["quadrant", "front-back", "bubble", null].includes(hull.shield), hull.id);
    assert.deepEqual(Object.keys(hull.size), ["length", "width", "height"], hull.id);
    assert.ok(Object.values(hull.size).every((metres) => metres > 0 && metres < 600), hull.id);
  }
});

test("has every cargo ship under its own id, name and model", () => {
  const byId = new Map(hulls.map((hull) => [hull.id, hull]));
  const byClass = new Map(hulls.flatMap((hull) => hull.classes.map((name) => [name, hull])));
  for (const { id, name, manufacturer, game_class, scene } of ships) {
    const hull = byId.get(id);
    assert.deepEqual([hull?.name, hull?.manufacturer, hull?.model], [name, manufacturer, scene.model], id);
    // One ship with different modules is one class, which only the first of its hulls carries.
    assert.ok(byClass.has(game_class), id);
  }
});

test("has a sound model for every hull and no model without one", () => {
  const files = readdirSync(new URL("../web/models/", import.meta.url));
  assert.deepEqual([...new Set(hulls.map(({ model }) => model.slice("/models/".length)))].sort(), files.sort());
  for (const file of files) {
    const bytes = readFileSync(new URL("../web/models/" + file, import.meta.url));
    const { hull } = parseShipModel(new Uint8Array(bytes).buffer);
    assert.ok(bytes.length < 70_000, file);
    assert.ok(hull.faces.length > 500 && hull.faces.length <= 5000, file);
  }
});

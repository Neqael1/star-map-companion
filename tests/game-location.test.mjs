import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const source = await readFile(new URL("../web/game-location.js", import.meta.url), "utf8");
const moduleUrl = `data:text/javascript;base64,${Buffer.from(source).toString("base64")}`;
const { resolveGameLocation } = await import(moduleUrl);

const catalog = JSON.parse(await readFile(new URL("../data/map.json", import.meta.url), "utf8")).locations;
const location = (display_name, id = "") => ({ display_name, id });

test("resolves a visible named location after its system and body", () => {
  assert.deepEqual(
    resolveGameLocation([
      location("Stanton", "stanton"),
      location("Hurston", "hurston"),
      location("Lorville"),
    ], catalog),
    "lorville",
  );
});

test("matches aliases and punctuation variants", () => {
  assert.deepEqual(
    resolveGameLocation([
      location("Pyro", "pyro"),
      location("Rod’s Fuel 'N Supplies"),
    ], catalog),
    "rods-fuel",
  );
});

test("qualifies gateway names by the outer system", () => {
  assert.deepEqual(
    resolveGameLocation([
      location("Nyx", "nyx"),
      location("Gateway"),
      location("Pyro Gateway"),
    ], catalog),
    "nyx-pyro-gateway",
  );
  assert.deepEqual(
    resolveGameLocation([
      location("Pyro", "pyro"),
      location("Gateway"),
      location("Stanton Gateway"),
    ], catalog),
    "pyro-stanton-gateway",
  );
});

test("uses the known body as an anchor for unknown local areas", () => {
  assert.deepEqual(
    resolveGameLocation([
      location("Stanton", "stanton"),
      location("Hurston", "hurston"),
      location("Unmapped Mining Site"),
    ], catalog),
    "hurston",
  );
});

test("does not guess a station from a system or body alone", () => {
  assert.equal(resolveGameLocation([location("Stanton", "stanton")], catalog), null);
  assert.deepEqual(
    resolveGameLocation([location("Stanton"), location("Hurston")], catalog),
    "hurston",
  );
});

test("returns null for ambiguous and unknown location names", () => {
  const ambiguous = [
    { id: "one", name: "Gateway", system: "Stanton", kind: "station" },
    { id: "two", name: "Gateway", system: "Stanton", kind: "station" },
  ];
  assert.equal(resolveGameLocation([location("Stanton"), location("Gateway")], ambiguous), null);
  assert.equal(resolveGameLocation([location("Unknown"), location("Unknown Site")], catalog), null);
});

test("uses a known station when the innermost name is a hangar", () => {
  assert.equal(resolveGameLocation(["Pyro", "Rod's Fuel 'N Supplies", "Hangar 01"], catalog), "rods-fuel");
});

test("does not place the player in another system when a location name conflicts", () => {
  assert.equal(resolveGameLocation(["Nyx", "Rod’s Fuel ’N Supplies"], catalog), null);
});

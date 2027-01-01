import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { findHull, hullChoices } from "../web/hulls.js";
import { createLocationPicker } from "../web/location-picker.js";
import { pageWith } from "./small-dom.mjs";

const hull = (id, ...classes) => ({ id, name: id, manufacturer: "Drake", classes });
const hulls = [hull("cutlass", "DRAK_Cutlass"), hull("cutlass-black", "DRAK_Cutlass_Black"), hull("cutlass-red", "DRAK_Cutlass_Red", "DRAK_Cutlass_Red_GS"), hull("cutter", "DRAK_Cutter")];
const found = (className) => findHull(hulls, className)?.id ?? null;

test("a vehicle has the hull of its own class, however the game writes it", () => {
  assert.equal(found("DRAK_Cutlass"), "cutlass");
  assert.equal(found("drak_cutlass_black"), "cutlass-black");
  assert.equal(found("DRAK_GS_Cutlass_Black"), "cutlass-black");
  assert.equal(findHull([...hulls].reverse(), "DRAK_Cutlass").id, "cutlass", "the same class, not one that goes on from it");
});

test("an edition that isn't known has the hull of the longest class it goes on from", () => {
  assert.equal(found("DRAK_Cutlass_Black_Pirate"), "cutlass-black");
  assert.equal(findHull([...hulls].reverse(), "DRAK_Cutlass_Black_Pirate").id, "cutlass-black");
  assert.equal(found("DRAK_Cutlass_Steel"), "cutlass");
  assert.equal(found("DRAK_Cutlassette"), null, "another word isn't an edition");
  assert.equal(found("DRAK_Corsair"), null);
  for (const none of [null, undefined, ""]) assert.equal(found(none), null);
});

test("a ship is found without its maker, who is named only if the ship's name doesn't", () => {
  const [gladius, ptv] = hullChoices([{ id: "g", name: "Aegis Gladius", manufacturer: "Aegis" }, { id: "p", name: "PTV", manufacturer: "Greycat" }]);
  assert.deepEqual(gladius, { id: "g", name: "Aegis Gladius", system: "", aliases: ["Gladius", "g"] });
  assert.deepEqual(ptv, { id: "p", name: "PTV", system: "Greycat", aliases: ["p"] });
});

test("the picker finds the real ships by what players type", () => {
  const { hulls } = JSON.parse(readFileSync(new URL("../data/hulls.json", import.meta.url), "utf8"));
  globalThis.window = globalThis;
  const { root } = createLocationPicker(pageWith("status-board").querySelector("#board-picker"), hullChoices(hulls), { label: "Ship", placeholder: "", browse: true });
  const [input, list] = root.children;
  const names = new Map(hulls.map(({ id, name }) => [name, id]));
  const search = (text) => {
    input.value = text;
    input.dispatchEvent(new Event("input"));
    return list.children.map((option) => names.get(option.textContent) ?? null);
  };
  assert.deepEqual(search(""), hulls.map(({ id }) => id));
  assert.deepEqual(search("anvil").length, hulls.filter(({ manufacturer }) => manufacturer === "Anvil").length, "all of them, however many");
  assert.deepEqual(search("galaxy cargo"), ["galaxy-cargo"]);
  assert.deepEqual(search("hercules c2"), ["c2-herc"], "in any order");
  assert.deepEqual(search("aurora cl"), ["aurora-cl"], "with a word between them");
  assert.equal(search("tac")[0], "starlancer-tac", "before the Gatac ships, which only have it inside a word");
  assert.equal(search("tac").length, 5);
  assert.deepEqual(search("msr"), ["msr"]);
  assert.deepEqual([search("san'tok"), search("santok yai"), search("hyun")], [["santokyai"], ["santokyai"], ["hyun"]]);
  const second = hulls.filter(({ name }) => / Mk II\b/.test(name)).map(({ id }) => id).sort();
  for (const text of ["mk ii", "mkii", "Mk 2", "mk2"]) assert.deepEqual(search(text).sort(), second, text);
  assert.deepEqual(search("f7 mk 2").sort(), second.filter((id) => id.startsWith("f7")));
  assert.deepEqual(search("cutter"), ["cutter", "cutter-rambler", "cutter-scout"]);
  assert.deepEqual(search("nothing like it"), [null]);
  for (const { id, name } of hulls) assert.equal(search(name)[0], id);
});

test("a click opens the list again in a field that has the focus already", () => {
  globalThis.window = globalThis;
  for (const browse of [true, false]) {
    const { root } = createLocationPicker(pageWith("status-board").querySelector("#board-picker"), [{ id: "a", name: "Alpha" }], { label: "", placeholder: "", browse });
    const [input, list] = root.children;
    input.dispatchEvent(new Event("click"));
    assert.equal(list.hidden, !browse);
  }
});

test("a field for places still finds them by the letters in a row, and lists 16 at most", () => {
  globalThis.window = globalThis;
  const places = [...Array.from({ length: 20 }, (_, i) => ({ id: "outpost-" + i, name: "Outpost " + i, system: "Pyro" })), { id: "everus", name: "Everus Harbor", system: "Stanton" }];
  const { root } = createLocationPicker(pageWith("status-board").querySelector("#board-picker"), places, { label: "Place", placeholder: "" });
  const [input, list] = root.children;
  const search = (text) => {
    input.value = text;
    input.dispatchEvent(new Event("input"));
    return list.children.map((option) => option.textContent);
  };
  assert.deepEqual(search("harbor"), ["Everus HarborStanton"]);
  assert.deepEqual(search("harbor everus"), ["No matching location"]);
  assert.equal(search("outpost").length, 16);
});

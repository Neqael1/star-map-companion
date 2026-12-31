import assert from "node:assert/strict";
import test from "node:test";
import { findHull, hullChoices } from "../web/hulls.js";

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
  assert.deepEqual(gladius, { id: "g", name: "Aegis Gladius", system: "", aliases: ["Gladius"] });
  assert.deepEqual(ptv, { id: "p", name: "PTV", system: "Greycat", aliases: [] });
});

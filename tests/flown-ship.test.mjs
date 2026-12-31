import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { flownShip, followShip } from "../web/flown-ship.js";

const { ships } = JSON.parse(readFileSync(new URL("../data/cargo-ships.json", import.meta.url), "utf8"));
const vehicle = (class_name, name = "") => ({ class_name, name });

test("every ship is recognised by its game class", () => {
  const script = readFileSync(new URL("../scripts/import-ship-model.py", import.meta.url), "utf8");
  for (const ship of ships) {
    assert.ok(script.includes(`"${ship.id}": ("${ship.game_class}"`), ship.id + " matches the model script");
    assert.equal(flownShip(ships, vehicle(ship.game_class), ship.id).id, ship.id);
  }
});

test("a class with or without the GS part means the same ship", () => {
  assert.equal(flownShip(ships, vehicle("RSI_Aurora_MR"), "").id, "aurora-mr");
  assert.equal(flownShip(ships, vehicle("RSI_Constellation_Andromeda"), "").id, "andromeda");
  assert.equal(flownShip(ships, vehicle("MISC_Hull_B"), "hull-c").id, "hull-b");
});

test("only ships that share a hull have the same class", () => {
  const byClass = Map.groupBy(ships, ({ game_class }) => game_class.toLowerCase().replace("_gs", ""));
  const shared = [...byClass.values()].filter((group) => group.length > 1).map((group) => group.map(({ id }) => id).sort());
  assert.deepEqual(shared, [["aurora-2", "aurora-2-cargo"]]);
  assert.equal(flownShip(ships, vehicle("RSI_Aurora_Mk2"), "aurora-2-cargo").id, "aurora-2-cargo");
});

test("a chosen module stays when the game only tells the ship, but not another ship with a longer name", () => {
  assert.equal(flownShip(ships, vehicle("RSI_Galaxy"), "galaxy-cargo").id, "galaxy-cargo");
  assert.equal(flownShip(ships, vehicle("", "RSI Galaxy"), "galaxy-cargo").id, "galaxy-cargo");
  assert.equal(flownShip(ships, vehicle("RSI_Galaxy"), "polaris").id, "galaxy-base");
  assert.equal(flownShip(ships, vehicle("RSI_Galaxy_TEMP_Cargo"), "galaxy-base").id, "galaxy-cargo", "told by the game");
  assert.equal(flownShip(ships, vehicle("DRAK_Cutter"), "cutter-rambler").id, "cutter");
  assert.equal(flownShip(ships, vehicle("DRAK_Cutter_Rambler"), "cutter").id, "cutter-rambler");
});

test("a chosen module gives way when the game tells of one that isn't known here", () => {
  assert.equal(flownShip(ships, vehicle("RSI_Galaxy_TEMP_Medical", "RSI Galaxy"), "galaxy-cargo").id, "galaxy-base");
  assert.equal(flownShip(ships, vehicle("RSI_Aurora_Mk2_MissileModule_TEMP", "RSI Aurora Mk II"), "aurora-2-cargo").id, "aurora-2");
  assert.equal(flownShip(ships, vehicle("RSI_Aurora_Mk2", "RSI Aurora Mk II"), "aurora-2-cargo").id, "aurora-2-cargo");
});

test("a ship with a module says which ship it is, also after the ships are imported again", () => {
  const modules = ships.filter(({ module_of }) => module_of).map(({ id, module_of }) => [id, module_of]);
  assert.deepEqual(modules, [["aurora-2-cargo", "aurora-2"], ["galaxy-cargo", "galaxy-base"]]);
  assert.ok(modules.every(([, base]) => ships.some(({ id, module_of }) => id === base && !module_of)));
  const script = readFileSync(new URL("../scripts/import-cargo-ships.mjs", import.meta.url), "utf8");
  for (const [id, base] of modules) assert.ok(script.includes(id.replaceAll("-", "_") + `: "${base}"`), id);
});

test("a ship without a cargo grid, or an unknown one, is not matched", () => {
  assert.equal(flownShip(ships, vehicle("AEGS_Sabre_Raven", "Aegis Sabre Raven"), "polaris"), null);
  assert.equal(flownShip(ships, vehicle("", ""), "polaris"), null);
  assert.equal(flownShip(ships, null, "polaris"), null);
});

test("the display name is used when the class is new", () => {
  assert.equal(flownShip(ships, vehicle("DRAK_Caterpillar_Refit", "Drake Caterpillar"), "").id, "caterpillar");
});

/** Follow a series of moments the way the page does, keeping what was last boarded. */
function flight(state) {
  let boarded;
  return (now = {}) => {
    const result = followShip({ ships, enabled: true, cargoAboard: false, boarded, ...state, ...now });
    boarded = result?.boarded ?? boarded;
    return result?.action ? result.action + " " + result.ship.id : null;
  };
}

test("boarding switches once and leaves a later manual choice alone", () => {
  const follow = flight({ vehicle: vehicle("DRAK_Caterpillar"), chosen: "polaris" });
  assert.equal(follow(), "switch caterpillar");
  assert.equal(follow({ chosen: "raft" }), null, "chosen by hand while seated");
  assert.equal(follow({ vehicle: null }), null);
  assert.equal(follow({ chosen: "raft" }), null, "back in the same seat");
  assert.equal(follow({ chosen: "raft", vehicle: vehicle("ARGO_MOLE") }), "switch mole");
});

test("a module chosen by hand stays through a reload, another device and other seats", () => {
  const follow = flight({ vehicle: vehicle("RSI_Galaxy"), chosen: "" });
  assert.equal(follow(), "switch galaxy-base");
  assert.equal(follow({ chosen: "galaxy-cargo" }), null);
  assert.equal(follow({ chosen: "galaxy-cargo", vehicle: vehicle("AEGS_Sabre") }), null);
  assert.equal(follow({ chosen: "galaxy-cargo" }), null, "boarded again after the fighter");
  assert.equal(flight({ vehicle: vehicle("RSI_Galaxy"), chosen: "galaxy-cargo", cargoAboard: true })(), null, "nor does it ask");
  assert.equal(flight({ vehicle: vehicle("RSI_Galaxy_TEMP_Cargo"), chosen: "galaxy-base" })(), "switch galaxy-cargo");
});

test("cargo aboard another ship asks first, and a fighter changes nothing", () => {
  const follow = flight({ chosen: "polaris", cargoAboard: true });
  assert.equal(follow({ vehicle: vehicle("AEGS_Sabre") }), null);
  assert.equal(follow({ vehicle: vehicle("DRAK_Cutter") }), "ask cutter");
  assert.equal(follow({ vehicle: vehicle("DRAK_Cutter") }), null, "asks once");
});

test("turning it on while seated applies the ship being flown", () => {
  const follow = flight({ vehicle: vehicle("DRAK_Cutter"), chosen: "" });
  assert.equal(follow({ enabled: false }), null);
  assert.equal(follow(), "switch cutter");
});

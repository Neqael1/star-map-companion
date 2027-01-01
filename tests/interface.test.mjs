import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const read = (file) => readFileSync(new URL("../web/" + file, import.meta.url), "utf8");
const html = read("index.html");
const app = read("app.js");
const ids = [...html.matchAll(/\sid="([^"]+)"/g)].map(([, id]) => id);

test("every element id is unique", () => {
  assert.deepEqual(ids.filter((id, index) => ids.indexOf(id) !== index), []);
});

test("the scripts only look up elements the page has", () => {
  for (const file of ["app.js", "cargo-scene-panel.js", "cargo-diagram.js", "crate-editor.js", "mobile-share.js", "community.js", "community-live.js", "community-panel.js", "feedback.js", "board.js"]) {
    const wanted = [...read(file).matchAll(/(?:\$|byId|getElementById)\("([^"]+)"\)/g)].map(([, id]) => id);
    assert.deepEqual([...new Set(wanted)].filter((id) => !ids.includes(id)), [], file);
  }
});

test("a view's address doesn't match an element, which would make the browser scroll to it", () => {
  const views = [...html.matchAll(/data-nav="([^"]+)"/g)].map(([, view]) => view);
  assert.equal(views.length, 6);
  assert.deepEqual(views.filter((view) => ids.includes(view)), []);
});

test("the map's system buttons don't share an attribute with the page's current view", () => {
  assert.match(app, /document\.body\.dataset\.view = /);
  assert.equal([...html.matchAll(/data-system="/g)].length, 4);
  assert.doesNotMatch(html + app, /querySelectorAll\("\[data-view\]"\)|<button[^>]*data-view=/);
});

test("reporting a problem needs nothing else of the page, and is there before the planner", () => {
  assert.doesNotMatch(read("feedback.js"), /^import |\bimport\(/m);
  const scripts = [...html.matchAll(/<script[^>]* src="([^"]+)"/g)].map(([, src]) => src);
  assert.deepEqual(scripts, ["/feedback.js", "/app.js"]);
});

test("every script the page loads is served by the app", async () => {
  const { readdirSync } = await import("node:fs");
  const web = new URL("../web/", import.meta.url);
  const server = readFileSync(new URL("../src/main.rs", import.meta.url), "utf8");
  for (const file of readdirSync(web).filter((name) => name.endsWith(".js"))) {
    for (const [, path] of readFileSync(new URL(file, web), "utf8").matchAll(/(?:from |import\()"\.?\/([\w-]+\.js)"/g)) {
      assert.ok(server.includes(`include_str!("../web/${path}")`), path + ", loaded by " + file + ", has a route");
    }
  }
});

/** Some functions of app.js by themselves, with stand-ins for what they use. */
function fromApp(names, using) {
  const sources = names.map((name) => app.match(new RegExp("^(?:function " + name + "\\([^]*?^}|const " + name + " = [^\\n]*;)$", "m"))?.[0] ?? assert.fail(name));
  return new Function(...Object.keys(using), sources.join("\n") + "\nreturn { " + names.join(", ") + " };")(...Object.values(using));
}

test("the plan remembers which start and ship the player chose by hand, since a report may only have those", () => {
  const state = { start: "a", ship: "", followGame: true, view: "all", missions: [], boarded: null, chosenStart: null, chosenShip: null };
  const fields = {};
  const nothing = () => {};
  const undos = [];
  const ships = new Map([["x", { id: "x", name: "X" }], ["y", { id: "y", name: "Y" }]]);
  const using = {
    state, ships, $: (id) => fields[id] ??= {}, locations: new Map(["a", "b", "c"].map((id) => [id, { system: "S" }])), gameLocationId: "b", replayView: false,
    replan: nothing, renderSelection: nothing, renderLocationFollow: nothing, persist: nothing, cargoLots: () => ({ lots: [] }),
    followShip: ({ vehicle }) => ({ boarded: vehicle, ship: ships.get(vehicle), action: "switch" }), toast: (text, undo) => undos.push(undo),
  };
  const { setManualStart, setStart, followGameLocation, setShip, useFlownShip } =
    fromApp(["setStart", "setManualStart", "followGameLocation", "setShip", "useFlownShip"], using);
  const chosen = () => [state.start, state.chosenStart, state.ship, state.chosenShip];
  setManualStart("c");
  setShip("x", true);
  assert.deepEqual(chosen(), ["c", "c", "x", "x"]);
  state.followGame = true;
  assert.equal(followGameLocation(), true);
  useFlownShip("y");
  assert.deepEqual(chosen(), ["b", null, "y", null]);
  undos.pop()();
  assert.deepEqual(chosen(), ["b", null, "x", "x"], "taking it back is the player's choice again");
  useFlownShip("y");
  useFlownShip("x");
  undos.pop()();
  assert.deepEqual(chosen().slice(2), ["y", null], "but not back to another one from the game");
  setManualStart("b");
  setStart("a");
  assert.equal(state.chosenStart, null);
  // Only the two lists on the page say so, and it is kept with the plan.
  assert.equal(app.match(/setShip\([^\n]*, true\)/g).length, 1);
  assert.match(app, /\$\("cargo-ship"\)\.addEventListener\("change", \(\) => setShip\(\$\("cargo-ship"\)\.value, true\)\)/);
  assert.equal(app.match(/setStart\([^\n]*, true\)/g).length, 1);
  assert.equal(app.match(/chosenStart, chosenShip, earnings/g).length, 2);
  for (const name of ["chosenStart", "chosenShip"]) assert.ok(app.includes(`state.${name} = saved.${name} ?? null;`));
});

test("what is posted, and what a report is begun with, isn't from telemetry", () => {
  const { definitionOf } = fromApp(["definitionOf"], { loggedHauls: ["logged"], loggedDefinition: (mission, [logged]) => mission.log ? logged : null });
  const telemetry = { definition: "tracked" };
  assert.deepEqual([definitionOf({ log: {}, telemetry }), definitionOf({ telemetry })], ["logged", null]);
  assert.match(app, /const place = mission\.telemetry \? "" : /);
  assert.match(app, /reportButton\(mission, "cargo", "The cargo isn't listed\." \+ place\)/);
});

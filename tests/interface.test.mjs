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

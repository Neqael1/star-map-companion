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
  for (const file of ["app.js", "cargo-scene-panel.js", "cargo-diagram.js", "crate-editor.js", "mobile-share.js"]) {
    const wanted = [...read(file).matchAll(/(?:\$|byId|getElementById)\("([^"]+)"\)/g)].map(([, id]) => id);
    assert.deepEqual([...new Set(wanted)].filter((id) => !ids.includes(id)), [], file);
  }
});

test("a view's address doesn't match an element, which would make the browser scroll to it", () => {
  const views = [...html.matchAll(/data-nav="([^"]+)"/g)].map(([, view]) => view);
  assert.equal(views.length, 4);
  assert.deepEqual(views.filter((view) => ids.includes(view)), []);
});

test("the map's system buttons don't share an attribute with the page's current view", () => {
  assert.match(app, /document\.body\.dataset\.view = /);
  assert.equal([...html.matchAll(/data-system="/g)].length, 4);
  assert.doesNotMatch(html + app, /querySelectorAll\("\[data-view\]"\)|<button[^>]*data-view=/);
});

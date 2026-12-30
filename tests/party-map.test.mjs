import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { createMap, tagTexts } from "../web/map.js";

const { locations } = JSON.parse(readFileSync(new URL("../data/map.json", import.meta.url), "utf8"));
const STOPS = ["everus", "lorville", "seraphim", "area18", "baijini", "tressler"];
const SIZES = [{ width: 320, height: 420 }, { width: 390, height: 640 }, { width: 1056, height: 844 }];
/** Twenty people: some together, some at stops, some in other systems. */
const everybody = Array.from({ length: 20 }, (_, index) => ({
  name: "Player " + index,
  location: index % 4 === 0 ? "everus" : index % 4 === 1 ? STOPS[index % STOPS.length] : locations[index * 11].id,
}));

/** Draws the map onto something that writes down the texts and the party's tags. */
function drawn(size, options) {
  globalThis.window = { devicePixelRatio: 1 };
  globalThis.document = {};
  globalThis.ResizeObserver = class { observe() {} };
  let texts = [], tags = [];
  const listeners = {}, chosen = [];
  const context = new Proxy({}, {
    get: (_, name) => (...args) => {
      if (name === "measureText") return { width: [...args[0]].length * 7 };
      if (name === "fillText") texts.push({ text: args[0], x: args[1], y: args[2] });
      if (name === "roundRect" && args[4] === 5) tags.push({ x: args[0], y: args[1], width: args[2], height: args[3] });
    },
    set: () => true,
  });
  const canvas = {
    style: {}, getContext: () => context, addEventListener: (type, listener) => { listeners[type] = listener; }, setAttribute() {},
    hasPointerCapture: () => false, getBoundingClientRect: () => ({ left: 0, top: 0, ...size }),
  };
  const draw = createMap(canvas, (id) => chosen.push(id));
  texts = [];
  tags = [];
  draw({ locations, edges: [], stops: [], start: "everus", selected: null, view: "all", ...options });
  return { texts, tags, click: (x, y) => { listeners.click({ clientX: x, clientY: y, offsetX: x, offsetY: y }); return chosen.at(-1); } };
}

const route = { stops: STOPS.map((location, index) => ({ location, number: index + 1, path: [] })) };
const apart = (a, b) => a.x + a.width <= b.x || b.x + b.width <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y;

test("a tag names as many as there is room for", () => {
  assert.deepEqual(tagTexts(["Bo"]), ["Bo", ""]);
  assert.deepEqual(tagTexts(["Bo", "Ada"]), ["Bo, Ada", "Bo +1", "2"]);
  assert.deepEqual(tagTexts(["Bo", "Ada", "Zed", "Ines"]), ["Bo, Ada, Zed +1", "Bo, Ada +2", "Bo +3", "4"]);
});

test("without members the map is drawn as before", () => {
  for (const members of [undefined, []]) assert.equal(drawn(SIZES[2], { ...route, members }).tags.length, 0);
});

test("those at one place share a tag, and choosing it chooses the place", () => {
  const map = drawn(SIZES[2], { view: "Stanton", members: [{ name: "Bo", location: "tressler" }, { name: "Ada", location: "tressler" }] });
  assert.equal(map.tags.length, 1);
  assert.ok(map.texts.some(({ text }) => text === "Bo, Ada"));
  const [{ x, y, width, height }] = map.tags;
  assert.equal(map.click(x + width / 2, y + height / 2), "tressler");
});

test("only the members in the system on show are drawn", () => {
  const members = [{ name: "Bo", location: "checkmate" }];
  assert.equal(drawn(SIZES[2], { view: "Stanton", members }).tags.length, 0);
  assert.equal(drawn(SIZES[2], { view: "Pyro", members }).tags.length, 1);
});

test("tags cover neither the stops nor each other, however many there are", () => {
  for (const size of SIZES) for (const view of ["all", "Stanton"]) {
    const { tags, texts } = drawn(size, { ...route, view, members: everybody });
    const where = view + " at " + size.width;
    assert.ok(tags.length > 4, where);
    tags.forEach((tag, index) => {
      for (const other of tags.slice(index + 1)) assert.ok(apart(tag, other), "two tags, " + where);
    });
    const stops = texts.filter(({ text }) => /^\d$/.test(text) && Number(text) <= STOPS.length);
    assert.ok(stops.length >= 3, where);
    for (const { x, y } of stops) {
      // A count in a tag is a number too, but it is inside of it.
      if (tags.some((tag) => x > tag.x && x < tag.x + 30 && Math.abs(y - tag.y - 11) < 0.01)) continue;
      const marker = { x: x - 10, y: y - 10, width: 20, height: 20 };
      for (const tag of tags) assert.ok(apart(tag, marker), "a tag on a stop, " + where);
    }
  }
});

test("a very long name is cut", () => {
  const { tags } = drawn(SIZES[2], { view: "Stanton", members: [{ name: "W".repeat(80), location: "tressler" }] });
  assert.ok(tags[0].width < 150);
});

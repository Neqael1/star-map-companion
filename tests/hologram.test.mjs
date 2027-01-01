import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import test from "node:test";
import {
  cellLight, createFlares, createHologramStage, DEPTH, faceLook, FLASH_GAP_MS, frameRate, frameShip, layoutOf, nextDraw,
  packTiles, PERSPECTIVE, pixelRatio, prepareHull, shellGeometry, SHIELD_FACES, toneOfHealth,
} from "../web/hologram.js";
import { parseShipModel } from "../web/ship-model.js";

const web = new URL("../web/", import.meta.url);
const model = (name) => {
  const bytes = readFileSync(new URL("models/" + name + ".glb", web));
  return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.length);
};
const middleOf = (cells) => [0, 1, 2].map((axis) => cells.reduce((sum, { centre }) => sum + centre[axis], 0) / cells.length);

test("the shells are front, back, left and right of the ship, as its model lies", () => {
  const { ships } = JSON.parse(readFileSync(new URL("../data/cargo-ships.json", import.meta.url), "utf8"));
  const { scene: { labels } } = ships.find(({ id }) => id === "hammerhead");
  const where = Object.fromEntries(labels.map(({ name, position }) => [name, position]));
  const middle = (where.NOSE.z + where.AFT.z) / 2;
  const sides = { front: [0, where.NOSE.z - middle], back: [0, where.AFT.z - middle], left: [where.PORT.x, 0], right: [where.STARBOARD.x, 0] };

  for (const layout of ["quadrant", "front-back"]) {
    const { cells } = shellGeometry(layout), names = SHIELD_FACES[layout].map(({ name }) => name);
    assert.deepEqual(names, ["front", "back", "left", "right"].slice(0, names.length), "in the order the game sends them");
    for (const [face, name] of names.entries()) {
      const own = cells.filter((cell) => cell.face === face), [x, , z] = middleOf(own), [sideways, along] = sides[name];
      assert.ok(own.length > 20);
      assert.ok(sideways ? x * sideways > 0 && Math.abs(z) < 0.01 : z * along > 0 && Math.abs(x) < 0.01, name + " is at its side");
    }
  }
});

test("four shells are alike and apart from each other, and a bubble is closed", () => {
  const { cells, outlines } = shellGeometry("quadrant");
  const counts = [0, 1, 2, 3].map((face) => cells.filter((cell) => cell.face === face).length);
  assert.equal(new Set(counts).size, 1);
  // The angle round the ship at which each face begins and ends, outline and all.
  const angles = (face) => [...outlines[face], ...cells.filter((cell) => cell.face === face).flatMap(({ corners }) => corners)]
    .map(([x, , z]) => Math.atan2(x, -z) * 180 / Math.PI);
  assert.ok(Math.max(...angles(0)) < 44 && Math.min(...angles(0)) > -44);
  assert.ok(Math.min(...angles(3)) > 46 && Math.max(...angles(3)) < 134);

  const bubble = shellGeometry("bubble", false).cells;
  assert.equal(bubble.length, 10 * 5 ** 2 + 2);
  assert.equal(bubble.filter(({ corners }) => corners.length === 5).length, 12);
  assert.ok(bubble.every(({ corners }) => corners.length === 5 || corners.length === 6));
  assert.ok(middleOf(bubble).every((value) => Math.abs(value) < 1e-6));
});

test("the shell holds the whole ship, also a flat and a tall one", () => {
  for (const name of ["hammerhead", "reliant-tana", "tyilui", "cyclone"]) {
    const { positions, radii } = prepareHull(parseShipModel(model(name)).hull);
    // How far out the bubble's nearest cells are, in the ship's own directions.
    const cells = shellGeometry("bubble").cells.map(({ centre }) => ({ centre, size: Math.hypot(...centre) }));
    let furthest = 0;
    for (let i = 0; i < positions.length; i += 30) {
      const point = radii.map((radius, axis) => positions[i + axis] / radius), length = Math.hypot(...point);
      const along = ({ centre, size }) => centre.reduce((sum, value, axis) => sum + value * point[axis], 0) / size;
      furthest = Math.max(furthest, length / cells.reduce((best, cell) => along(cell) > along(best) ? cell : best).size);
    }
    assert.ok(furthest < 1 && furthest > 0.85, name + " " + furthest);
    assert.ok(radii[1] >= 0.36, name + "'s sides can be seen");
  }
});

test("no ship is cut off, whichever way it is turned, with any shells and in tiles of any usual shape", () => {
  const names = readdirSync(new URL("models/", web)).map((file) => file.replace(".glb", ""));
  assert.ok(names.length >= 214);
  const layouts = [null, "quadrant", "front-back", "bubble"], sizes = [[400, 300], [264, 132], [130, 130], [340, 280]];
  const shells = new Map(layouts.map((layout) => [layout, layout ? shellGeometry(layout).cells.flatMap(({ corners }) => corners) : []]));
  const yaws = Array.from({ length: 24 }, (_, i) => i / 24 * Math.PI * 2);
  /** The furthest that these points get to each side, up and down, and to and from the viewer. */
  function reached(points, pitch) {
    const cp = Math.cos(pitch), sp = Math.sin(pitch), most = { side: 0, low: Infinity, high: -Infinity, near: 0 };
    for (const yaw of yaws) {
      const cy = Math.cos(yaw), sy = Math.sin(yaw);
      for (const [x, y, z] of points) {
        const back = x * sy + z * cy, depth = y * sp + back * cp, away = 1 - depth * PERSPECTIVE, up = (y * cp - back * sp) / away;
        most.side = Math.max(most.side, Math.abs((x * cy - z * sy) / away));
        most.low = Math.min(most.low, up);
        most.high = Math.max(most.high, up);
        most.near = Math.max(most.near, Math.abs(depth * DEPTH / away));
      }
    }
    return most;
  }
  for (const name of names) {
    const parsed = parseShipModel(model(name)).hull, hull = prepareHull(parsed);
    const points = [...new Map(parsed.faces.flat().map((vertex, i) => [vertex, hull.positions.subarray(i * 3, i * 3 + 3)])).values()];
    for (const pitch of [0.44, -0.1, 1.2]) {
      const ship = reached(points, pitch);
      for (const layout of layouts) {
        const shell = pitch === 0.44 && layout ? reached(shells.get(layout).map((point) => point.map((value, i) => value * hull.radii[i])), pitch) : ship;
        const [side, low, high] = [Math.max(ship.side, shell.side), Math.min(ship.low, shell.low), Math.max(ship.high, shell.high)];
        for (const [width, height] of sizes) {
          const { scale, middle } = frameShip(hull, layout, width, height, pitch), where = [name, layout, width, height, pitch].join(" ");
          assert.ok(side * scale < width / 2, where + " at the sides");
          assert.ok((high - middle) * scale < height / 2 && (middle - low) * scale < height / 2, where + " above or below");
          assert.ok(Math.max(ship.near, shell.near) < 1, where + " in depth");
        }
      }
    }
  }
});

test("a tall ship is as high as its tile allows", () => {
  for (const name of ["khartu-al", "syulen", "santokyai", "railen"]) {
    const hull = prepareHull(parseShipModel(model(name)).hull), { scale } = frameShip(hull, null, 232, 132);
    assert.ok((hull.top - hull.bottom) * Math.cos(0.44) * scale > 0.55 * 132, name);
  }
});

test("as many shells as the game sends faces, and none without any", () => {
  assert.equal(layoutOf([100]), "bubble");
  assert.equal(layoutOf([100, 0]), "front-back");
  assert.equal(layoutOf([1, 2, 3, 4]), "quadrant");
  for (const none of [null, undefined, [], [1, 2, 3]]) assert.equal(layoutOf(none), null);
});

test("a weaker face has fewer cells, less light and another colour", () => {
  const ranks = shellGeometry("quadrant").cells.filter(({ face }) => face === 2).map(({ rank }) => rank);
  const there = (strength) => ranks.filter((rank) => cellLight(strength, rank) > 0.5).length / ranks.length;
  assert.equal(there(0), 0);
  assert.equal(there(1), 1);
  assert.ok(ranks.every((rank) => cellLight(1, rank) === 1));
  for (const strength of [0.2, 0.5, 0.8]) assert.ok(Math.abs(there(strength) - strength) < 0.05, `${there(strength)} of ${strength}`);

  const lights = [5, 25, 50, 75, 100].map((percent) => faceLook(percent).light);
  assert.deepEqual(lights, lights.toSorted((a, b) => a - b));
  assert.equal(new Set(lights).size, 5);
  const [red, , blue] = faceLook(5).color, [strongRed, , strongBlue] = faceLook(100).color;
  assert.ok(red > blue && strongRed < strongBlue);
  assert.ok([0, 5, 30, 50, 70, 100].every((percent) => faceLook(percent).color.every((value) => value >= 0 && value <= 1)));
});

test("only a face at zero is down", () => {
  assert.deepEqual([0, 1, 100].map((percent) => faceLook(percent).down), [true, false, false]);
});

test("the hull's tone goes from normal over warning to danger, and is not guessed", () => {
  assert.deepEqual([100, 65, 64, 30, 29, 0, null, undefined].map(toneOfHealth),
    ["ok", "ok", "warning", "warning", "danger", "danger", "unknown", "unknown"]);
});

test("a tile under constant fire flashes at most three times a second, and every face that is hit does", () => {
  const flares = createFlares(), faces = [0, 1, 2, 3, "hull"], starts = new Set(), lit = new Set();
  const before = new Map(faces.map((face) => [face, 0]));
  for (let now = 0; now < 5000; now += 5) {
    if (now < 4000) flares.hit(faces[now / 5 % 5], now);
    for (const face of faces) {
      const light = flares.light(face, now);
      if (light > before.get(face)) { starts.add(Math.floor((now - 5) / FLASH_GAP_MS)); lit.add(face); }
      before.set(face, light);
    }
  }
  assert.ok(FLASH_GAP_MS >= 1000 / 3);
  assert.equal(lit.size, 5);
  assert.ok(starts.size <= 11, starts.size + " flashes in four seconds");
  assert.equal(flares.light(0, flares.until()), 0);
});

test("a single hit flares at once and fades, steadily lit if nothing may move", () => {
  const flares = createFlares();
  flares.hit(1, 1000);
  assert.ok(flares.light(1, 1070) > 0.8);
  assert.ok(flares.light(1, 1070) > flares.light(1, 1400) && flares.light(1, 1400) > flares.light(1, 1900));
  assert.equal(flares.light(0, 1070), 0);
  assert.equal(flares.light(1, 1070, true), flares.light(1, 1900, true));
  flares.hit(2, 1100);
  assert.equal(flares.light(2, 1100, true), 0, "after the first one");
  assert.equal(flares.change(1100), 1400, "it goes on");
  assert.ok(flares.light(2, 1400, true) > 0);
  assert.deepEqual([flares.change(1400), flares.change(2000), flares.change(2400)], [2000, 2400, Infinity]);
});

test("a tile is drawn when it changes or moves, and never when it can't be seen", () => {
  const tile = { visible: true, dirty: false, animating: false, drawn: 1000 };
  assert.equal(nextDraw(tile, 100), Infinity, "nothing about it changes");
  assert.equal(nextDraw({ ...tile, visible: false, dirty: true, animating: true }, 100), Infinity);
  assert.equal(nextDraw({ ...tile, dirty: true, drawn: -Infinity }, 100), -Infinity, "a new one at once");
  assert.ok(nextDraw({ ...tile, dirty: true }, 100) >= 1033, "however often it changes");
  assert.equal(nextDraw({ ...tile, animating: true }, 100), 1100);
  assert.equal(nextDraw({ ...tile, animating: true, drawn: 1040 }, 100), 1100, "together with others of its rate");
  assert.equal(nextDraw({ ...tile, wake: 1500 }, 100), 1500);
});

test("small tiles and many tiles cost less", () => {
  assert.equal(frameRate("large", 2), 30);
  assert.ok(frameRate("small", 8) < 30 && frameRate("large", 12) < 30 && frameRate("small", 50) < frameRate("small", 8));
  assert.equal(pixelRatio("large", 300, 200, 3), 2);
  assert.equal(pixelRatio("small", 300, 200, 3), 1.5);
  assert.equal(pixelRatio("small", 300, 200, 1), 1);
  const huge = pixelRatio("large", 2000, 1200, 2);
  assert.ok(2000 * 1200 * huge ** 2 <= 1.2e6 + 1);
});

test("fifty pictures have places on one sheet that don't overlap", () => {
  const sizes = Array.from({ length: 50 }, (_, i) => ({ width: 180 + i % 3 * 40, height: 120 + i % 7 * 10 }));
  const [sheet, ...more] = packTiles(sizes, 4096);
  assert.equal(more.length, 0);
  assert.deepEqual(sheet.places.map(({ index }) => index).sort((a, b) => a - b), sizes.map((_, i) => i));
  for (const a of sheet.places) {
    assert.ok(a.x + a.width <= sheet.width && a.y + a.height <= sheet.height);
    assert.deepEqual([a.width, a.height], [sizes[a.index].width, sizes[a.index].height]);
    for (const b of sheet.places) {
      assert.ok(a === b || a.x + a.width <= b.x || b.x + b.width <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y);
    }
  }
  const sheets = packTiles(sizes, 500);
  assert.ok(sheets.length > 1 && sheets.every(({ width, height }) => width <= 500 && height <= 500));
  assert.equal(sheets.flatMap(({ places }) => places).length, 50);
});

/** A page without WebGL whose clock and frames the test moves on. */
function fakePage(t, { still = false } = {}) {
  const page = { now: 1000, effort: 0, filled: 0, traced: [], frame: null, timers: new Map(), fetched: [], drawn: new Map(), observers: [], watched: new Set(), document: new EventTarget() };
  let id = 0;
  class Observer {
    constructor(tell) { this.tell = tell; page.observers.push(this); }
    observe(target) { page.watched.add([this, target]); }
    unobserve(target) { for (const pair of page.watched) if (pair[0] === this && pair[1] === target) page.watched.delete(pair); }
    disconnect() { for (const pair of page.watched) if (pair[0] === this) page.watched.delete(pair); }
  }
  const fakes = {
    window: { devicePixelRatio: 1, matchMedia: () => Object.assign(new EventTarget(), { matches: still }) },
    document: Object.assign(page.document, { hidden: false }),
    IntersectionObserver: Observer, ResizeObserver: Observer,
    performance: { now: () => page.now },
    requestAnimationFrame: (draw) => { page.frame = draw; return ++id; },
    cancelAnimationFrame: () => { page.frame = null; },
    setTimeout: (run, wait) => { page.timers.set(++id, { run, at: page.now + wait }); return id; },
    clearTimeout: (timer) => page.timers.delete(timer),
    fetch: async (url) => {
      page.fetched.push(url);
      return url.includes("missing") ? { ok: false, status: 404 } : { ok: true, arrayBuffer: async () => model("cutter") };
    },
  };
  const before = Object.fromEntries(Object.keys(fakes).map((name) => [name, Object.getOwnPropertyDescriptor(globalThis, name)]));
  for (const [name, value] of Object.entries(fakes)) Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
  t.after(() => {
    for (const [name, was] of Object.entries(before)) was ? Object.defineProperty(globalThis, name, was) : delete globalThis[name];
  });

  page.canvas = () => {
    const canvas = Object.assign(new EventTarget(), { width: 300, height: 150, style: {}, setPointerCapture() {} });
    page.drawn.set(canvas, 0);
    const context = new Proxy({}, {
      get: (_, name) => /To$/.test(name) ? (x, y) => page.traced.push([x, y]) : name === "clearRect" ? () => {
        page.drawn.set(canvas, page.drawn.get(canvas) + 1);
        page.now += page.effort;
      } : () => { if (name === "fill") page.filled++; },
      set: () => true,
    });
    canvas.getContext = () => context;
    return canvas;
  };
  page.show = (canvas, isIntersecting = true) => {
    const [seen, sized] = page.observers;
    sized.tell([{ target: canvas, contentRect: { width: 200, height: 150 } }]);
    seen.tell([{ target: canvas, isIntersecting }]);
  };
  page.pass = (ms) => {
    for (const end = page.now + ms; page.now < end;) {
      page.now += 5;
      for (const [timer, { run, at }] of [...page.timers]) if (at <= page.now && page.timers.delete(timer)) run();
      const draw = page.frame;
      page.frame = null;
      draw?.();
    }
  };
  page.idle = () => !page.frame && !page.timers.size;
  return page;
}

test("tiles of one ship load it once, and a tile at rest isn't drawn again", async (t) => {
  const page = fakePage(t), stage = createHologramStage({ renderer: "2d" });
  const [a, b, hidden] = [page.canvas(), page.canvas(), page.canvas()];
  const [first, second, third] = [a, b, hidden].map((canvas) => stage.add(canvas, { model: "/models/cutter.glb", layout: "bubble" }));
  page.show(a);
  page.show(b);
  page.show(hidden, false);
  await Promise.all([first.ready, second.ready, third.ready]);
  assert.deepEqual(page.fetched, ["/models/cutter.glb"]);

  const state = { health: 90, faces: [80], warnings: [], tone: "ok" };
  first.update(state);
  page.pass(3000);
  assert.ok(page.idle());
  const drawn = page.drawn.get(a);
  first.update({ ...state, faces: [80] });
  page.pass(500);
  assert.equal(page.drawn.get(a), drawn, "the same state again");
  first.update({ ...state, faces: [78] });
  page.pass(3000);
  assert.ok(page.drawn.get(a) > drawn);
  assert.ok(page.idle());
  assert.equal(page.drawn.get(hidden), 0);
  stage.destroy();
});

test("nothing is drawn while the page is hidden or the stage is paused, and the state is shown afterwards", async (t) => {
  const page = fakePage(t), stage = createHologramStage({ renderer: "2d" }), canvas = page.canvas();
  const tile = stage.add(canvas, { model: "/models/cutter.glb" });
  page.show(canvas);
  await tile.ready;
  page.pass(3000);
  const hide = (hidden) => {
    page.document.hidden = hidden;
    page.document.dispatchEvent(new Event("visibilitychange"));
  };
  for (const [stop, go] of [[() => stage.pause(), () => stage.resume()], [() => hide(true), () => hide(false)]]) {
    const drawn = page.drawn.get(canvas);
    stop();
    tile.hit();
    tile.update({ warnings: ["missile"] });
    page.pass(1000);
    assert.equal(page.drawn.get(canvas), drawn);
    assert.ok(page.idle());
    go();
    page.pass(50);
    assert.ok(page.drawn.get(canvas) > drawn);
    tile.update({ warnings: [] });
    page.pass(3000);
  }
  stage.destroy();
});

test("with reduced motion a change is drawn once, and a hit goes on and out", async (t) => {
  const page = fakePage(t, { still: true }), stage = createHologramStage({ renderer: "2d" }), canvas = page.canvas();
  const tile = stage.add(canvas, { model: "/models/cutter.glb" });
  page.show(canvas);
  await tile.ready;
  page.pass(3000);
  const count = (change) => {
    const before = page.drawn.get(canvas);
    change();
    page.pass(3000);
    return page.drawn.get(canvas) - before;
  };
  assert.equal(count(() => tile.update({ health: 40, faces: [90, 90], warnings: ["missile", "hit"] })), 1);
  assert.equal(count(() => tile.hit(1)), 2);
  assert.equal(count(() => tile.update({ faces: [90, 20] })), 2, "a sudden loss is a hit");
  assert.equal(count(() => tile.update({ faces: [89, 20] })), 1);
  stage.destroy();
});

test("a computer that draws slowly has time left for the rest", async (t) => {
  const page = fakePage(t), stage = createHologramStage({ renderer: "2d" }), canvas = page.canvas();
  const tile = stage.add(canvas, { model: "/models/cutter.glb" });
  page.show(canvas);
  await tile.ready;
  tile.update({ warnings: ["missile"] });
  page.pass(2000);
  page.effort = 100;
  const drawn = page.drawn.get(canvas);
  page.pass(4000);
  const busy = (page.drawn.get(canvas) - drawn) * 100;
  assert.ok(busy > 500 && busy <= 1100, busy + " ms of 4000");
  stage.destroy();
});

test("a model that can't be had rejects, still shows something, and is tried again by the next tile", async (t) => {
  const page = fakePage(t), stage = createHologramStage({ renderer: "2d" }), canvas = page.canvas();
  const tile = stage.add(canvas, { model: "/models/missing.glb" });
  page.show(canvas);
  await assert.rejects(tile.ready, /404/);
  page.pass(100);
  assert.ok(page.filled > 0, "more than the plate that is there while it loads");
  await assert.rejects(stage.add(page.canvas(), { model: "/models/missing.glb" }).ready);
  assert.equal(page.fetched.length, 2);
  stage.destroy();
});

test("models that no tile shows any more are dropped, but not those that were there a moment ago", async (t) => {
  const page = fakePage(t), stage = createHologramStage({ renderer: "2d" });
  const model = (number) => "/models/" + number + ".glb";
  const shown = stage.add(page.canvas(), { model: model(0) });
  await shown.ready;
  for (let number = 1; number <= 9; number++) {
    const tile = stage.add(page.canvas(), { model: model(number) });
    await tile.ready;
    tile.remove();
  }
  const isLoadedAgain = async (number) => {
    const before = page.fetched.length, tile = stage.add(page.canvas(), { model: model(number) });
    await tile.ready;
    return page.fetched.length > before;
  };
  assert.equal(await isLoadedAgain(0), false, "it is shown");
  for (const number of [9, 4]) assert.equal(await isLoadedAgain(number), false);
  for (const number of [1, 3]) assert.equal(await isLoadedAgain(number), true);
  stage.destroy();

  // The one that was used last goes last.
  const other = createHologramStage({ renderer: "2d" });
  const use = async (number) => {
    const before = page.fetched.length, tile = other.add(page.canvas(), { model: model(number) });
    await tile.ready;
    tile.remove();
    return page.fetched.length > before;
  };
  for (const number of [1, 2, 3, 4, 5, 6, 1, 7]) await use(number);
  assert.deepEqual([await use(1), await use(2)], [false, true]);
  other.destroy();
});

test("a ship without a model has the plain shape, and nothing is asked for", async (t) => {
  const page = fakePage(t), stage = createHologramStage({ renderer: "2d" }), canvas = page.canvas();
  const tile = stage.add(canvas, { model: null, layout: "quadrant" });
  page.show(canvas);
  await tile.ready;
  page.pass(100);
  assert.ok(page.filled > 0);
  assert.deepEqual(page.fetched, []);
  stage.destroy();
});

test("a ship that is tipped by dragging stays inside its tile", async (t) => {
  const page = fakePage(t), stage = createHologramStage({ renderer: "2d" }), canvas = page.canvas();
  const tile = stage.add(canvas, { model: "/models/cutter.glb", interactive: true });
  tile.update({ faces: [100, 100, 100, 100] });
  page.show(canvas);
  await tile.ready;
  page.pass(3000);
  const move = (type, clientY) => canvas.dispatchEvent(Object.assign(new Event(type), { pointerId: 1, isPrimary: true, button: 0, pointerType: "mouse", clientX: 0, clientY }));
  move("pointerdown", 0);
  for (const y of [300, -300]) {
    page.traced = [];
    move("pointermove", y);
    page.pass(100);
    assert.ok(page.traced.length > 1000);
    assert.ok(page.traced.every(([x, y]) => x >= 0 && x <= 200 && y >= 0 && y <= 150), "tipped by " + y);
  }
  stage.destroy();
});

test("a removed tile and a destroyed stage leave nothing behind", async (t) => {
  const page = fakePage(t), stage = createHologramStage({ renderer: "2d" }), [a, b] = [page.canvas(), page.canvas()];
  const tiles = [a, b].map((canvas) => stage.add(canvas, { model: "/models/cutter.glb", interactive: true }));
  page.show(a);
  page.show(b);
  await Promise.all(tiles.map(({ ready }) => ready));
  page.pass(3000);
  const press = (canvas, type, clientX) => canvas.dispatchEvent(Object.assign(new Event(type), { pointerId: 1, isPrimary: true, button: 0, clientX, clientY: 0 }));
  const drag = (canvas) => {
    const before = page.drawn.get(canvas);
    press(canvas, "pointerdown", 0);
    press(canvas, "pointermove", 40);
    press(canvas, "pointerup", 40);
    page.pass(100);
    return page.drawn.get(canvas) - before;
  };
  assert.equal(a.style.touchAction, "pan-y", "a finger can scroll the page");
  assert.ok(drag(a) > 0 && drag(b) > 0);
  tiles[0].remove();
  tiles[0].remove();
  assert.deepEqual([a.width, a.style.touchAction, page.watched.size], [0, "", 2]);
  assert.equal(drag(a), 0);
  assert.equal(a.style.cursor, "", "it no longer listens");
  assert.ok(drag(b) > 0);
  stage.destroy();
  tiles[1].hit();
  assert.equal(page.watched.size, 0);
  assert.equal(drag(b), 0);
  assert.deepEqual([b.width, b.style.cursor], [0, ""]);
  assert.ok(page.idle());
});

test("the renderer needs nothing that a strict content policy forbids, and leaves the wheel alone", () => {
  const source = readFileSync(new URL("hologram.js", web), "utf8");
  assert.doesNotMatch(source, /\beval\b|new Function|https?:|innerHTML|"wheel"|\.style\.cssText|setAttribute\("style"/);
});

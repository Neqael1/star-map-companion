import { parseShipModel } from "./ship-model.js";

/**
 * Live holograms of ships with their shields. One stage draws every tile of the page: the ships are
 * drawn together on one hidden WebGL canvas, from where each tile's part is copied to its own canvas.
 * Without WebGL, and while its context is lost, a plainer picture that doesn't turn is drawn instead.
 */

/** A face's colour from down to full. */
const SHIELD = [[0.05, [1, 0.34, 0.3]], [0.25, [1, 0.5, 0.28]], [0.45, [1, 0.76, 0.36]], [0.62, [0.38, 0.88, 0.82]], [0.85, [0.31, 0.72, 1]]];
const TONES = {
  ok: [0.5, 0.85, 1], warning: [1, 0.69, 0.35], danger: [1, 0.43, 0.38],
  offline: [0.36, 0.42, 0.47], unknown: [0.58, 0.66, 0.71],
};
const HOT = [1, 0.36, 0.3];
const RING = [0.44, 0.6, 0.69];

const PITCH = 0.44;
export const PERSPECTIVE = 0.24;
/** What of the depth that WebGL draws a ship takes up for each unit it is deep. Beyond 1 it would be cut off. */
export const DEPTH = 0.3;
/** Seen from behind at first, so that the ship's left is on the left. */
const REST_YAW = -0.5;
const TURN_MS = 44000;
/** The plate's size next to what turns above it. */
const PLATE = 0.88;
const REVEAL_MS = 900;
const PULSE_MS = 1400;
const EASE_MS = 160;
const FLARE_MS = 1000;
/** The least time between two flashes of a tile: 2.5 a second at most. */
export const FLASH_GAP_MS = 400;
/** Points a face loses from one state to the next to flare by itself. */
const SUDDEN_LOSS = 4;
/** Pixels of a tile beyond which its picture gets coarser. */
const MAX_PIXELS = 1.2e6;
/** Ships that are kept although no tile shows them any more, since players often change back. */
const SPARE_MODELS = 6;

const clamp = (value, low = 0, high = 1) => Math.min(high, Math.max(low, value));
const mix = (a, b, t) => a + (b - a) * t;
const mixAll = (a, b, t) => a.map((value, i) => mix(value, b[i], t));
const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const unit = (v) => {
  const size = Math.hypot(...v) || 1;
  return v.map((value) => value / size);
};

// ---- Shields

/** Where each face is, in the order the game sends them. A model's nose is at -z and its port side at -x. */
export const SHIELD_FACES = {
  quadrant: [
    { name: "front", direction: [0, 0, -1] }, { name: "back", direction: [0, 0, 1] },
    { name: "left", direction: [-1, 0, 0] }, { name: "right", direction: [1, 0, 0] },
  ],
  "front-back": [{ name: "front", direction: [0, 0, -1] }, { name: "back", direction: [0, 0, 1] }],
  bubble: [{ name: "all", direction: [0, 1, 0] }],
};
// How far a shell goes from its middle to the sides and up, in radians on the unit sphere.
/** Shells are a little fuller than an ellipsoid, for which this would be 2, so that they lie closer to the ship. */
const FULLNESS = 2.3;
const fullness = (v) => v.reduce((sum, value) => sum + Math.abs(value) ** FULLNESS, 0) ** (1 / FULLNESS);
const PATCHES = { quadrant: { across: 0.7, up: 0.6 }, "front-back": { across: 1.36, up: 0.86 } };

/** The shells to show: as many as the game has faces. */
export const layoutOf = (faces) => ({ 1: "bubble", 2: "front-back", 4: "quadrant" })[faces?.length] ?? null;

/** The point of the unit sphere that is `across` and `up` radians from a face's middle. */
function onSphere(direction, across, up) {
  const angle = Math.hypot(across, up);
  if (!angle) return [...direction];
  const side = cross([0, 1, 0], direction), reach = Math.sin(angle) / angle;
  return [
    direction[0] * Math.cos(angle) + side[0] * across * reach,
    direction[1] * Math.cos(angle) + up * reach,
    direction[2] * Math.cos(angle) + side[2] * across * reach,
  ];
}

function patchCells(direction, { across, up }, spacing) {
  const cells = [], radius = spacing / Math.sqrt(3), row = spacing * Math.sqrt(3) / 2;
  for (let j = -Math.ceil(up / row); j <= up / row; j++) {
    for (let i = -Math.ceil(across / spacing) - 1; i <= across / spacing + 1; i++) {
      const x = spacing * (i + (j & 1) / 2), y = row * j;
      const reach = Math.hypot((x / (across - radius * 0.8)) ** 2, (y / (up - radius * 0.8)) ** 2) ** 0.5;
      if (reach > 1) continue;
      const corners = Array.from({ length: 6 }, (_, k) => {
        const angle = Math.PI / 6 + k * Math.PI / 3;
        return onSphere(direction, x + Math.cos(angle) * radius, y + Math.sin(angle) * radius);
      });
      cells.push({ centre: onSphere(direction, x, y), corners, reach });
    }
  }
  return cells;
}

/** Six-sided cells all over a sphere (and the twelve five-sided ones it takes): an icosahedron's faces, divided. */
function sphereCells(parts) {
  const golden = (1 + Math.sqrt(5)) / 2;
  const tips = [[-1, golden, 0], [1, golden, 0], [-1, -golden, 0], [1, -golden, 0], [0, -1, golden], [0, 1, golden],
    [0, -1, -golden], [0, 1, -golden], [golden, 0, -1], [golden, 0, 1], [-golden, 0, -1], [-golden, 0, 1]].map(unit);
  const sides = [[0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11], [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
    [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9], [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1]];
  const points = new Map();
  for (const [a, b, c] of sides) {
    const at = (i, j) => unit([0, 1, 2].map((k) => tips[a][k] * (parts - i - j) + tips[b][k] * i + tips[c][k] * j));
    const add = (...corners) => {
      const middle = unit([0, 1, 2].map((k) => corners[0][k] + corners[1][k] + corners[2][k]));
      for (const corner of corners) {
        const key = corner.map((value) => Math.round(value * 1e4) + 0).join();
        if (!points.has(key)) points.set(key, { centre: corner, corners: [] });
        points.get(key).corners.push(middle);
      }
    };
    for (let i = 0; i < parts; i++) for (let j = 0; i + j < parts; j++) {
      add(at(i, j), at(i + 1, j), at(i, j + 1));
      if (i + j < parts - 1) add(at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
    }
  }
  return [...points.values()].map(({ centre, corners }) => {
    const side = unit(cross(centre, Math.abs(centre[1]) < 0.9 ? [0, 1, 0] : [1, 0, 0])), up = cross(side, centre);
    const angle = (corner) => Math.atan2(dot(corner, up), dot(corner, side));
    return { centre, corners: corners.sort((a, b) => angle(a) - angle(b)), reach: 0.5 };
  });
}

/** A line's points again, `parts` + 1 of them at even distances, so that its breaks are even too. */
function evenly(line, parts) {
  const lengths = [0];
  for (let i = 1; i < line.length; i++) lengths.push(lengths[i - 1] + Math.hypot(...line[i].map((v, k) => v - line[i - 1][k])));
  return Array.from({ length: parts + 1 }, (_, i) => line[Math.max(0, lengths.findIndex((length) => length >= lengths.at(-1) * i / parts - 1e-9))]);
}

/**
 * The cells and outlines of a layout's shells on the unit sphere. A cell's `rank`, from 0 to below 1
 * among those of its face, says how strong the face must be for the cell to be there.
 */
export function shellGeometry(layout, fine = true) {
  const faces = SHIELD_FACES[layout], cells = [], outlines = [], full = (point) => point.map((value) => value / fullness(point));
  for (const [face, { direction }] of faces.entries()) {
    const patch = PATCHES[layout];
    const own = patch ? patchCells(direction, patch, fine ? 0.135 : 0.2) : sphereCells(fine ? 8 : 5);
    // Gaps come at the rim first, but not only there.
    const order = own.map((cell, index) => ({ cell, at: (index * 0.61803 % 1) * 0.65 + cell.reach * 0.35 })).sort((a, b) => a.at - b.at);
    for (const [index, { cell }] of order.entries()) {
      cells.push({ ...cell, centre: full(cell.centre), corners: cell.corners.map(full), face, rank: index / order.length });
    }
    outlines.push(evenly(Array.from({ length: 385 }, (_, i) => {
      const angle = i / 384 * Math.PI * 2;
      if (!patch) return [Math.cos(angle), 0, Math.sin(angle)];
      const corner = (value) => Math.sign(value) * Math.sqrt(Math.abs(value));
      return onSphere(direction, corner(Math.cos(angle)) * (patch.across + 0.015), corner(Math.sin(angle)) * (patch.up + 0.015));
    }).map(full), 96));
  }
  return { cells, outlines };
}

/** How much of a cell is there at this strength of its face. */
export const cellLight = (strength, rank) => clamp((strength * 1.04 - rank) / 0.04);

/** What a face of 0 to 100 percent looks like. `light` grows with strength, and one that is down is only a broken outline. */
export function faceLook(percent) {
  const strength = clamp((percent ?? 0) / 100);
  const above = SHIELD.findIndex(([at]) => at >= strength), [to, high] = SHIELD.at(above), [from, low] = SHIELD[above - 1] ?? [0, high];
  const color = above ? mixAll(low, high, clamp((strength - from) / (to - from))) : high;
  return { strength, down: strength === 0, color, light: strength === 0 ? 0.3 : mix(0.65, 1, strength) };
}

/** The hull's tone when the page doesn't name one. */
export const toneOfHealth = (health) => health == null ? "unknown" : health < 30 ? "danger" : health < 65 ? "warning" : "ok";

/**
 * The flashes of a tile. What is hit within a flash's first moments flashes with the next one, so that
 * nothing flashes more often than every FLASH_GAP_MS, however much is hit.
 */
export function createFlares() {
  const started = new Map();
  let waiting = new Set(), next = -Infinity, last = -Infinity;
  function settle(now) {
    if (!waiting.size || now < next) return;
    for (const what of waiting) started.set(what, next);
    last = next;
    waiting = new Set();
  }
  return {
    hit(what, now) {
      settle(now);
      if (!waiting.size) next = Math.max(now, last + FLASH_GAP_MS);
      waiting.add(what);
      settle(now);
    },
    /** From 0 to 1. A steady light for the same time if nothing may move. */
    light(what, now, steady = false) {
      settle(now);
      const age = now - (started.get(what) ?? -Infinity);
      if (!(age >= 0 && age < FLARE_MS)) return 0;
      return steady ? 0.7 : Math.min(1, age / 70) * (1 - age / FLARE_MS) ** 2;
    },
    /** When the last one is over. */
    until: () => (waiting.size ? next : last) + FLARE_MS,
    /** When the first one after `time` goes on or out. */
    change: (time) => Math.min(...[...waiting.size ? [next] : [], ...[...started.values()].map((start) => start + FLARE_MS)].filter((at) => at > time)),
  };
}

// ---- When to draw

/** Pictures a second: fewer for small tiles, and for all of them when there are many. */
export function frameRate(detail, visible) {
  if (detail === "large") return visible > 6 ? 15 : 30;
  return visible > 16 ? 10 : 15;
}

/** When a tile is drawn next, Infinity if nothing about it changes. Tiles of one rate are drawn together. */
export function nextDraw({ visible, dirty, animating, drawn, wake = Infinity }, interval) {
  if (!visible) return Infinity;
  if (dirty) return drawn + 1000 / 30;
  return Math.min(animating ? (Math.floor(drawn / interval + 1e-6) + 1) * interval : Infinity, wake);
}

/** Pixels per CSS pixel: at most 2 for a large tile and 1.5 for a small one, less if the tile is huge. */
export const pixelRatio = (detail, width, height, screen) =>
  Math.min(screen, detail === "large" ? 2 : 1.5, Math.sqrt(MAX_PIXELS / Math.max(1, width * height)));

/** Places for pictures of these sizes on sheets of at most `limit` by `limit` pixels, without overlap. */
export function packTiles(sizes, limit) {
  const wide = Math.min(limit, Math.max(1024, ...sizes.map(({ width }) => width)));
  const order = sizes.map((size, index) => ({ ...size, index })).sort((a, b) => b.height - a.height);
  const sheets = [];
  let sheet, x, y, row;
  for (const { width, height, index } of order) {
    if (sheet && x + width > wide) [x, y, row] = [0, y + row, 0];
    if (!sheet || y + height > limit) {
      sheets.push(sheet = { width: 0, height: 0, places: [] });
      [x, y, row] = [0, 0, 0];
    }
    sheet.places.push({ index, x, y, width, height });
    x += width;
    row = Math.max(row, height);
    sheet.width = Math.max(sheet.width, x);
    sheet.height = Math.max(sheet.height, y + row);
  }
  return sheets;
}

// ---- Ships

/** A hull ready to draw: in units of its longest half, about its middle, with the shell that holds it. */
export function prepareHull({ vertices, faces, edges }) {
  const axes = ["x", "y", "z"];
  const low = axes.map((axis) => vertices.reduce((least, v) => Math.min(least, v[axis]), Infinity));
  const high = axes.map((axis) => vertices.reduce((most, v) => Math.max(most, v[axis]), -Infinity));
  const half = low.map((value, i) => (high[i] - value) / 2), size = Math.max(...half) || 1;
  const points = vertices.map((v) => axes.map((axis, i) => (v[axis] - (low[i] + high[i]) / 2) / size));

  // A flat or narrow ship gets a fuller shell, so that each of its sides can be seen.
  const shape = half.map((value, i) => Math.max(value / size, i === 1 ? 0.36 : 0.5));
  const fit = 1.07 * points.reduce((most, p) => Math.max(most, fullness(p.map((value, i) => value / shape[i]))), 0);
  const around = points.reduce((most, p) => Math.max(most, Math.hypot(p[0], p[2])), 0);

  const normals = faces.map(([a, b, c]) => cross(points[b].map((v, i) => v - points[a][i]), points[c].map((v, i) => v - points[a][i])));
  const directions = normals.map(unit), at = points.map(() => []);
  for (const [index, face] of faces.entries()) for (const vertex of face) at[vertex].push(index);
  const positions = new Float32Array(faces.length * 9), shading = new Int8Array(faces.length * 12);
  let corner = 0;
  for (const [index, face] of faces.entries()) for (const vertex of face) {
    // Rounded over gentle bends and sharp at creases, so that light runs along the hull and stops at its edges.
    const sum = [0, 0, 0];
    for (const other of at[vertex]) {
      if (dot(directions[index], directions[other]) < 0.8) continue;
      for (let i = 0; i < 3; i++) sum[i] += normals[other][i];
    }
    positions.set(points[vertex], corner * 3);
    shading.set(unit(sum).map((value) => Math.round(value * 127)), corner++ * 4);
  }

  // Long and sharp edges draw the ship; the many short ones only hint at its detail.
  const lines = new Float32Array(edges.length * 8);
  for (const [index, [from, to]] of edges.entries()) {
    const length = Math.hypot(...points[from].map((v, i) => v - points[to][i]));
    const [one, other] = at[from].filter((face) => at[to].includes(face));
    const bend = other === undefined ? 1 : clamp((1 - dot(directions[one], directions[other])) / 0.8, 0.3);
    lines.set([...points[from], 0, ...points[to], clamp(length / 0.2, 0.12) * bend], index * 8);
  }
  return { positions, shading, lines, radii: shape.map((value) => value * fit), bottom: -half[1] / size, top: half[1] / size, around, outline: outline(points) };
}

/** Stands for a ship whose model can't be had: a plain dart. */
function neutralHull() {
  const vertices = [[0, 0, -10], [-6, 0, 7], [6, 0, 7], [0, 2.4, 5], [0, -1.4, 5], [0, 0.4, 4]].map(([x, y, z]) => ({ x, y, z }));
  const faces = [[0, 1, 3], [0, 3, 2], [0, 4, 1], [0, 2, 4], [1, 5, 3], [3, 5, 2], [1, 4, 5], [5, 4, 2]];
  return { vertices, faces, edges: [[0, 1], [0, 2], [0, 3], [0, 4], [1, 3], [2, 3], [1, 4], [2, 4], [1, 5], [2, 5], [3, 5], [4, 5]] };
}

/** From ship space to the screen's: x right, y up, z towards the viewer. */
function turned([x, y, z], yaw, pitch) {
  const cy = Math.cos(yaw), sy = Math.sin(yaw), cp = Math.cos(pitch), sp = Math.sin(pitch), depth = x * sy + z * cy;
  return [x * cy - z * sy, y * cp - depth * sp, y * sp + depth * cp];
}

/** The outermost of these points if they are turned all the way round: distance from the middle, and height. */
function outline(points) {
  const sorted = points.map(([x, y, z]) => [Math.hypot(x, z), y]).sort((a, b) => a[1] - b[1] || a[0] - b[0]), around = [];
  for (const point of [[0, sorted[0][1]], ...sorted, [0, sorted.at(-1)[1]]]) {
    for (;;) {
      const [from, last] = around.slice(-2);
      if (!last || (last[0] - from[0]) * (point[1] - from[1]) - (last[1] - from[1]) * (point[0] - from[0]) > 0) break;
      around.pop();
    }
    around.push(point);
  }
  return around;
}

/** What a ship and its shells take up while they turn. It is worked out once for each kind of shell. */
function outlineOf(hull, layout) {
  hull.outlines ??= new Map();
  if (!hull.outlines.has(layout)) {
    const { cells, outlines } = layout ? shellGeometry(layout, false) : { cells: [], outlines: [] };
    const shell = [...cells.flatMap(({ corners }) => corners), ...outlines.flat()].map((point) => point.map((value, i) => value * hull.radii[i]));
    hull.outlines.set(layout, outline([...hull.outline.map(([reach, y]) => [reach, y, 0]), ...shell]));
  }
  return hull.outlines.get(layout);
}

/** The scale and middle that keep a ship and its shells in a tile of this shape, whichever way it is turned. */
export function frameShip(hull, layout, width, height, pitch = PITCH) {
  const { radii } = hull, cp = Math.cos(pitch), sp = Math.sin(pitch);
  const reach = layout ? Math.max(radii[0], radii[2]) : hull.around;
  const plate = reach * PLATE, floor = Math.min(hull.bottom * 1.12, layout ? -radii[1] * 0.62 : 0);
  let side = 0, low = Infinity, high = -Infinity;
  // A point that goes round is widest where the way to it from the eye only touches its circle, and highest
  // and lowest at the far and near end.
  for (const [r, y] of [...outlineOf(hull, layout), [plate * 1.12, floor]]) {
    const away = 1 - y * sp * PERSPECTIVE, nearer = r * cp * PERSPECTIVE;
    side = Math.max(side, r / Math.sqrt(away ** 2 - nearer ** 2));
    for (const end of [-1, 1]) {
      const up = (y * cp - end * r * sp) / (away - end * nearer);
      low = Math.min(low, up);
      high = Math.max(high, up);
    }
  }
  const scale = 0.95 * Math.min(width / 2 / side, height / (high - low));
  return { scale, middle: (low + high) / 2, floor, plate };
}

// ---- WebGL

const VIEW = `
uniform vec4 u_turn; uniform vec4 u_frame; uniform vec3 u_scale;
vec3 turn(vec3 p) {
  float depth = p.x * u_turn.y + p.z * u_turn.x;
  return vec3(p.x * u_turn.x - p.z * u_turn.y, p.y * u_turn.z - depth * u_turn.w, p.y * u_turn.w + depth * u_turn.z);
}
vec4 place(vec3 v) {
  float away = 1. - v.z * ${PERSPECTIVE};
  return vec4(v.x * u_frame.x, (v.y - u_frame.z * away) * u_frame.y, -v.z * ${DEPTH}, away);
}`;
const HEAD = "#version 300 es\nprecision highp float;\n";
/** Light is added to what is there. Its own cover is never less than its brightest part, as canvases expect. */
const LIGHT = `out vec4 o_color;
void shine(vec3 light) { o_color = vec4(light, max(light.r, max(light.g, light.b))); }`;

const SHADERS = {
  hull: [`${HEAD}${VIEW}
layout(location = 0) in vec3 a_position; layout(location = 1) in vec4 a_normal;
out vec3 v_normal; out vec3 v_point; out float v_depth;
void main() {
  vec3 p = turn(a_position * u_scale);
  v_normal = turn(a_normal.xyz); v_point = a_position; v_depth = p.z;
  gl_Position = place(p);
}`, `${HEAD}${LIGHT}
in vec3 v_normal; in vec3 v_point; in float v_depth;
uniform vec3 u_color; uniform vec3 u_hot; uniform float u_damage; uniform float u_flare; uniform float u_light; uniform float u_time; uniform vec2 u_reveal;
float hash(vec3 p) { p = fract(p * .3183099 + .1); p *= 17.; return fract(p.x * p.y * p.z * (p.x + p.y + p.z)); }
float noise(vec3 p) {
  vec3 i = floor(p), f = fract(p); f = f * f * (3. - 2. * f);
  return mix(mix(mix(hash(i), hash(i + vec3(1, 0, 0)), f.x), mix(hash(i + vec3(0, 1, 0)), hash(i + vec3(1, 1, 0)), f.x), f.y),
    mix(mix(hash(i + vec3(0, 0, 1)), hash(i + vec3(1, 0, 1)), f.x), mix(hash(i + vec3(0, 1, 1)), hash(i + vec3(1, 1, 1)), f.x), f.y), f.z);
}
void main() {
  if (v_point.y > u_reveal.x) discard;
  vec3 n = normalize(v_normal);
  float rim = 1. - abs(n.z);
  float lit = max(0., n.y * .7 + abs(n.z) * .45);
  float body = .07 + .22 * lit * lit + .8 * pow(rim, 2.3);
  body *= .72 + .28 * smoothstep(-1., .9, v_depth);
  body *= .9 + .1 * sin(gl_FragCoord.y * 1.5708);
  float sweep = 1. - min(1., abs(v_point.z - u_reveal.y) * 9.);
  body += sweep * .1;
  float worn = smoothstep(1. - u_damage * .8, 1.06 - u_damage * .8, noise(v_point * 7.) * .7 + noise(v_point * 19.) * .3 + .12);
  vec3 color = mix(u_color, u_hot, worn * .85);
  shine((color * body * (1. + worn * 1.5) + u_hot * u_flare * (.12 + .5 * rim)) * u_light);
}`],
  line: [`${HEAD}${VIEW}
layout(location = 0) in vec4 a_from; layout(location = 1) in vec4 a_to;
uniform vec3 u_offset; uniform vec2 u_size; uniform float u_width;
out float v_side; out float v_along; out float v_weight; out float v_depth; out float v_height;
void main() {
  vec3 a = turn(a_from.xyz * u_scale + u_offset), b = turn(a_to.xyz * u_scale + u_offset);
  vec4 from = place(a), to = place(b);
  vec2 way = (to.xy / to.w - from.xy / from.w) * u_size;
  float size = length(way);
  way = size > .001 ? way / size : vec2(1, 0);
  float end = float(gl_VertexID & 1), side = float(gl_VertexID >> 1) * 2. - 1., reach = u_width * .5 + 1.;
  vec4 at = end > .5 ? to : from;
  at.xy += (vec2(-way.y, way.x) * side) * reach / u_size * at.w;
  v_side = side * reach; v_along = mix(a_from.w, a_to.w, end); v_weight = a_to.w;
  v_depth = mix(a.z, b.z, end); v_height = mix(a_from.y, a_to.y, end);
  gl_Position = at;
}`, `${HEAD}${LIGHT}
in float v_side; in float v_along; in float v_weight; in float v_depth; in float v_height;
uniform vec3 u_color; uniform float u_width; uniform float u_core; uniform float u_dashes; uniform float u_weighted; uniform float u_near; uniform float u_reveal;
void main() {
  if (v_height > u_reveal) discard;
  float d = abs(v_side);
  float core = 1. - smoothstep(u_core * .5 - .5, u_core * .5 + .5, d);
  float halo = 1. - smoothstep(0., u_width * .5 + 1., d);
  float light = core + (u_width > u_core ? halo * halo * .22 : 0.);
  light *= mix(1., v_weight, u_weighted) * mix(1., .34 + .66 * smoothstep(-.9, .7, v_depth), u_near);
  if (u_dashes > 0.) light *= smoothstep(.36, .44, abs(fract(v_along * u_dashes) - .5) * 2.);
  shine(u_color * light);
}`],
  shell: [`${HEAD}${VIEW}
layout(location = 0) in vec4 a_position; layout(location = 1) in vec3 a_cell;
uniform vec4 u_strength; uniform vec4 u_glow; uniform vec4 u_flare; uniform vec3 u_colors[4];
out vec3 v_color; out float v_rim; out vec2 v_lit;  out vec3 v_normal; out float v_flare;
void main() {
  int face = int(a_cell.x);
  vec3 p = turn(a_position.xyz * u_scale);
  v_color = u_colors[face]; v_rim = a_position.w; v_normal = turn(sign(a_position.xyz) * pow(abs(a_position.xyz), vec3(${FULLNESS - 1})) / u_scale);
  float strength = u_strength[face];
  v_lit = vec2(clamp((strength * 1.04 - a_cell.y) / .04, 0., 1.) * u_glow[face], step(.001, strength));
  v_flare = u_flare[face] * (1.1 - .6 * a_cell.z);
  gl_Position = place(p);
}`, `${HEAD}${LIGHT}
in vec3 v_color; in float v_rim; in vec2 v_lit; in vec3 v_normal; in float v_flare;
uniform float u_light; uniform float u_clear;
void main() {
  vec3 n = normalize(v_normal);
  float graze = pow(1. - abs(n.z), 2.);
  float edge = smoothstep(.8, .97, v_rim);
  float cell = v_lit.x * (.055 + .1 * v_rim * v_rim + .2 * graze + edge * (.2 + .35 * graze)) + v_lit.y * edge * .05;
  cell *= n.z > 0. ? 1. : .62;
  // All round the ship a bubble is as bright as ever, but in front of it and behind it hardly there.
  cell *= mix(1., .16 + graze, u_clear);
  // A hit lights up what is left of the shell, and its gaps a little.
  float flare = v_flare * v_lit.y * mix(.3, 1., min(1., v_lit.x)) * mix(1., .4 + graze, u_clear);
  shine((v_color * cell + mix(v_color, vec3(1), .2) * flare * (.42 + .6 * edge)) * u_light);
}`],
};

function circle(radius, points = 96) {
  return Array.from({ length: points + 1 }, (_, i) => [Math.sin(i / points * Math.PI * 2) * radius, 0, -Math.cos(i / points * Math.PI * 2) * radius]);
}

/** The plate under the ship: a ring with marks all round. An arrow on it shows where the nose is. */
function plateLines() {
  const lines = [], ring = circle(1);
  for (let i = 1; i < ring.length; i++) lines.push([...ring[i - 1], 0, ...ring[i], 0.55]);
  for (let i = 0; i < 24; i++) {
    const angle = i / 24 * Math.PI * 2, inner = i % 6 ? 0.965 : 0.92;
    lines.push([Math.sin(angle) * inner, 0, -Math.cos(angle) * inner, 0, Math.sin(angle), 0, -Math.cos(angle), i % 6 ? 0.4 : 0.8]);
  }
  return lines;
}
const ARROW = [[0, -1.12], [-0.08, -1.015], [0, -1.045], [0.08, -1.015], [0, -1.12]].map(([x, z]) => [x, 0, z]);
const strip = (points) => points.slice(1).flatMap((point, i) => [...points[i], 0, ...point, 1]);

/** Without a graphics card, some browsers draw WebGL on the processor, which costs far more than the plain picture. */
function drawnBySoftware(gl) {
  const named = gl.getExtension("WEBGL_debug_renderer_info");
  return /swiftshader|llvmpipe|softpipe|software|basic render/i.test(gl.getParameter(named ? named.UNMASKED_RENDERER_WEBGL : gl.RENDERER));
}

function createGpu(canvas, software) {
  const gl = canvas.getContext("webgl2", {
    alpha: true, antialias: true, depth: true, powerPreference: "low-power", failIfMajorPerformanceCaveat: !software,
  });
  if (!gl || !software && drawnBySoftware(gl)) return null;
  const programs = {}, shells = new Map(), hulls = new Map();

  for (const [name, sources] of Object.entries(SHADERS)) {
    const program = gl.createProgram();
    for (const [i, source] of sources.entries()) {
      const shader = gl.createShader(i ? gl.FRAGMENT_SHADER : gl.VERTEX_SHADER);
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      gl.attachShader(program, shader);
      gl.deleteShader(shader);
    }
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      if (!gl.isContextLost()) console.warn("Holograms are drawn without WebGL.", gl.getProgramInfoLog(program));
      return null;
    }
    const uniforms = {};
    for (let i = 0; i < gl.getProgramParameter(program, gl.ACTIVE_UNIFORMS); i++) {
      const { name: uniform } = gl.getActiveUniform(program, i);
      uniforms[uniform.replace("[0]", "")] = gl.getUniformLocation(program, uniform);
    }
    programs[name] = { program, uniforms };
  }

  /** Attributes are `[data, numbers for each, type]`; a divisor of 1 is for lines, which are drawn as many small strips. */
  function mesh(buffers, divisor = 0) {
    const array = gl.createVertexArray(), made = [];
    gl.bindVertexArray(array);
    let location = 0;
    for (const { data, layout } of buffers) {
      const buffer = gl.createBuffer();
      made.push(buffer);
      gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
      gl.bufferData(gl.ARRAY_BUFFER, data, gl.STATIC_DRAW);
      const float = data instanceof Float32Array, stride = layout.reduce((sum, width) => sum + width, 0) * data.BYTES_PER_ELEMENT;
      let offset = 0;
      for (const width of layout) {
        gl.enableVertexAttribArray(location);
        gl.vertexAttribPointer(location, width, float ? gl.FLOAT : gl.BYTE, !float, stride, offset);
        gl.vertexAttribDivisor(location++, divisor);
        offset += width * data.BYTES_PER_ELEMENT;
      }
    }
    gl.bindVertexArray(null);
    const [{ data, layout }] = buffers;
    return {
      array, count: data.length / layout.reduce((sum, width) => sum + width, 0),
      free() {
        gl.deleteVertexArray(array);
        for (const buffer of made) gl.deleteBuffer(buffer);
      },
    };
  }
  const lineMesh = (data) => mesh([{ data, layout: [4, 4] }], 1);

  function hullMesh(hull) {
    if (!hulls.has(hull)) {
      hulls.set(hull, {
        surface: mesh([{ data: hull.positions, layout: [3] }, { data: hull.shading, layout: [4] }]),
        edges: lineMesh(hull.lines),
      });
    }
    return hulls.get(hull);
  }

  function shellMesh(layout, fine) {
    const key = layout + fine;
    if (!shells.has(key)) {
      const { cells, outlines } = shellGeometry(layout, fine), data = [];
      for (const { centre, corners, face, rank, reach } of cells) {
        // A little smaller than its place, so that cells are apart.
        const inset = corners.map((corner) => corner.map((value, i) => mix(centre[i], value, 0.94)));
        for (let i = 0; i < inset.length; i++) {
          const next = inset[(i + 1) % inset.length];
          data.push(...centre, 0, face, rank, reach, ...inset[i], 1, face, rank, reach, ...next, 1, face, rank, reach);
        }
      }
      shells.set(key, {
        cells: mesh([{ data: new Float32Array(data), layout: [4, 3] }]),
        outlines: outlines.map((points) => lineMesh(new Float32Array(points.slice(1).flatMap((point, i) =>
          [...points[i], i / (points.length - 1), ...point, (i + 1) / (points.length - 1)])))),
      });
    }
    return shells.get(key);
  }
  const plate = lineMesh(new Float32Array(plateLines().flat()));
  const wave = lineMesh(new Float32Array(strip(circle(1)))), arrow = lineMesh(new Float32Array(strip(ARROW)));

  gl.enable(gl.DEPTH_TEST);
  gl.enable(gl.SCISSOR_TEST);
  gl.enable(gl.BLEND);
  gl.blendFunc(gl.ONE, gl.ONE);
  gl.polygonOffset(1.5, 3);
  gl.clearColor(0, 0, 0, 0);

  let uniforms;
  function use(name, view) {
    ({ uniforms } = programs[name]);
    gl.useProgram(programs[name].program);
    gl.uniform4f(uniforms.u_turn, Math.cos(view.yaw), Math.sin(view.yaw), Math.cos(view.pitch), Math.sin(view.pitch));
    gl.uniform4f(uniforms.u_frame, view.scale / (view.width / 2), view.scale / (view.height / 2), view.middle, 0);
    if (uniforms.u_size) gl.uniform2f(uniforms.u_size, view.width / 2, view.height / 2);
  }
  const scaled = (color, light) => color.map((value) => value * light);

  function drawLines(lines, { color, light = 1, core, width = core, scale = [1, 1, 1], offset = [0, 0, 0], dashes = 0, weighted = 0, near = 0, reveal = 9 }) {
    gl.uniform3fv(uniforms.u_color, scaled(color, light));
    gl.uniform3fv(uniforms.u_scale, scale);
    gl.uniform3fv(uniforms.u_offset, offset);
    gl.uniform1f(uniforms.u_core, core);
    gl.uniform1f(uniforms.u_width, width);
    gl.uniform1f(uniforms.u_dashes, dashes);
    gl.uniform1f(uniforms.u_weighted, weighted);
    gl.uniform1f(uniforms.u_near, near);
    gl.uniform1f(uniforms.u_reveal, reveal);
    gl.bindVertexArray(lines.array);
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, lines.count);
  }

  function drawScene(view) {
    const { hull, look, large, ratio } = view;
    gl.depthMask(true);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

    if (hull) {
      const { surface, edges } = hullMesh(hull);
      use("hull", view);
      gl.uniform3f(uniforms.u_scale, 1, 1, 1);
      gl.uniform3fv(uniforms.u_color, look.color);
      gl.uniform3fv(uniforms.u_hot, look.hot);
      gl.uniform1f(uniforms.u_damage, look.damage);
      gl.uniform1f(uniforms.u_flare, look.hullFlare);
      gl.uniform1f(uniforms.u_light, look.light);
      gl.uniform2f(uniforms.u_reveal, look.reveal, look.sweep);
      gl.bindVertexArray(surface.array);
      // First only how far away the hull is, so that just its nearest side is lit.
      gl.colorMask(false, false, false, false);
      gl.enable(gl.POLYGON_OFFSET_FILL);
      gl.drawArrays(gl.TRIANGLES, 0, surface.count);
      gl.colorMask(true, true, true, true);
      gl.depthMask(false);
      gl.depthFunc(gl.LEQUAL);
      gl.drawArrays(gl.TRIANGLES, 0, surface.count);
      gl.disable(gl.POLYGON_OFFSET_FILL);

      use("line", view);
      const lines = { color: look.edgeColor, weighted: 1, near: 1, reveal: look.reveal, core: large ? 1.15 * ratio : ratio };
      if (large) {
        gl.depthFunc(gl.GREATER);
        drawLines(edges, { ...lines, light: 0.09 * look.light });
      }
      gl.depthFunc(gl.LEQUAL);
      drawLines(edges, { ...lines, light: (large ? 0.8 : 0.55) * look.light, width: large ? 7 * ratio : lines.core });
    }
    gl.depthMask(false);
    gl.depthFunc(gl.LEQUAL);

    use("line", view);
    const flat = { offset: [0, view.floor, 0], near: 1, core: ratio };
    drawLines(plate, { ...flat, color: look.plateColor, light: look.plate, weighted: 1, scale: [view.plate, 1, view.plate], near: 0.6, width: large ? 5 * ratio : ratio });
    if (look.wave) {
      drawLines(wave, { ...flat, color: HOT, light: look.wave.light, core: 1.6 * ratio, width: 9 * ratio, scale: [view.plate * look.wave.size, 1, view.plate * look.wave.size] });
    }

    // Seen through everything, or a ship that flies away from the viewer would hide it.
    gl.depthFunc(gl.ALWAYS);
    drawLines(arrow, { ...flat, color: look.plateColor, light: 1.5 * look.plate, near: 0.4, core: 1.3 * ratio, scale: [view.plate, 1, view.plate] });
    gl.depthFunc(gl.LEQUAL);

    if (look.faces.length && look.shells) {
      const shell = shellMesh(look.layout, large);
      const four = (pick) => [0, 1, 2, 3].map((i) => look.faces[i] ? pick(look.faces[i]) : 0);
      for (const [i, face] of look.faces.entries()) {
        // A bubble has no rim: only when it is down, a broken line shows where it was.
        if (look.layout === "bubble" && !face.down) continue;
        drawLines(shell.outlines[i], {
          color: face.color, light: (face.down ? 0.65 : 0.36 * face.light + 0.5 * face.flare) * look.shells, scale: hull?.radii ?? [1, 0.5, 1],
          core: (face.down ? 1 : 1.2) * ratio, width: large && !face.down ? 8 * ratio : ratio, dashes: face.down ? 24 : 0, near: 1,
        });
      }
      use("shell", view);
      gl.uniform3fv(uniforms.u_scale, hull?.radii ?? [1, 0.5, 1]);
      gl.uniform4fv(uniforms.u_strength, four((face) => face.strength));
      gl.uniform4fv(uniforms.u_glow, four((face) => face.light));
      gl.uniform4fv(uniforms.u_flare, four((face) => face.flare));
      gl.uniform3fv(uniforms.u_colors, [0, 1, 2, 3].flatMap((i) => look.faces[i]?.color ?? [0, 0, 0]));
      // Small cells have thin rims.
      gl.uniform1f(uniforms.u_light, look.shells * (large ? 1 : 1.35));
      gl.uniform1f(uniforms.u_clear, look.layout === "bubble" ? large ? 0.5 : 1 : 0);
      gl.bindVertexArray(shell.cells.array);
      gl.drawArrays(gl.TRIANGLES, 0, shell.cells.count);
    }
  }

  return {
    limit: Math.min(4096, gl.getParameter(gl.MAX_RENDERBUFFER_SIZE)),
    /** Draw all of these views, each into its own context. */
    draw(views) {
      for (const sheet of packTiles(views, this.limit)) {
        // Only ever larger: a new size means new memory.
        const width = Math.max(canvas.width, sheet.width), height = Math.max(canvas.height, sheet.height);
        if (canvas.width !== width) canvas.width = width;
        if (canvas.height !== height) canvas.height = height;
        for (const { index, x, y } of sheet.places) {
          const view = views[index], bottom = canvas.height - y - view.height;
          gl.viewport(x, bottom, view.width, view.height);
          gl.scissor(x, bottom, view.width, view.height);
          drawScene(view);
        }
        gl.bindVertexArray(null);
        for (const { index, x, y, width: w, height: h } of sheet.places) {
          const { context } = views[index];
          context.globalCompositeOperation = "copy";
          context.drawImage(canvas, x, y, w, h, 0, 0, w, h);
        }
      }
    },
    /** Give back what a ship that no tile shows takes. */
    keep(used) {
      for (const [hull, { surface, edges }] of hulls) {
        if (used.has(hull)) continue;
        surface.free();
        edges.free();
        hulls.delete(hull);
      }
    },
    shrink() { canvas.width = canvas.height = 1; },
    free() { gl.getExtension("WEBGL_lose_context")?.loseContext(); },
  };
}

// ---- Without WebGL

const css = (color, alpha) => `rgb(${color.map((value) => Math.round(clamp(value) * 255)).join(" ")} / ${clamp(alpha).toFixed(3)})`;
const flatShells = new Map();

function drawFlat(view) {
  const { context, width, height, hull, look, ratio, scale } = view;
  const project = (x, y, z) => {
    const [across, up, depth] = turned([x, y, z], view.yaw, view.pitch), away = 1 - depth * PERSPECTIVE;
    return [width / 2 + across / away * scale, height / 2 - (up / away - view.middle) * scale, depth];
  };
  const trace = (points) => {
    for (const [i, [x, y]] of points.entries()) i ? context.lineTo(x, y) : context.moveTo(x, y);
  };
  context.globalCompositeOperation = "source-over";
  context.clearRect(0, 0, width, height);
  context.lineCap = context.lineJoin = "round";
  context.lineWidth = ratio;

  const ring = (size, color, light) => {
    context.beginPath();
    trace(circle(view.plate * size, 48).map(([x, , z]) => project(x, view.floor, z)));
    context.strokeStyle = css(color, light);
    context.stroke();
  };
  ring(1, look.plateColor, look.plate * 0.5);
  if (look.wave) ring(look.wave.size, HOT, look.wave.light);

  const radii = hull?.radii ?? [1, 0.5, 1];
  function shells(front) {
    if (!look.faces.length || !look.shells) return;
    if (!flatShells.has(look.layout)) flatShells.set(look.layout, shellGeometry(look.layout, false));
    const { cells, outlines } = flatShells.get(look.layout);
    const place = (point) => project(...point.map((value, i) => value * radii[i]));
    for (const [index, face] of look.faces.entries()) {
      const light = (front ? 1 : 0.6) * look.shells, bubble = look.layout === "bubble";
      // What of a bubble is in front of the ship or behind it is faint, so that the ship can be seen.
      for (const clear of bubble ? [true, false] : [false]) {
        context.beginPath();
        for (const { centre, corners, face: owner, rank } of cells) {
          if (owner !== index || !cellLight(face.strength, rank)) continue;
          const facing = turned(unit(centre.map((value, i) => value / radii[i])), view.yaw, view.pitch)[2];
          if (facing > 0 !== front || bubble && Math.abs(facing) > 0.5 !== clear) continue;
          trace(corners.map((corner) => place(corner.map((value, i) => mix(centre[i], value, 0.92)))));
          context.closePath();
        }
        const steady = face.light * (clear ? 0.35 : 1);
        context.fillStyle = css(face.color, (0.13 * steady + 0.35 * face.flare) * light);
        context.fill();
        context.strokeStyle = css(face.color, (0.4 * steady + 0.4 * face.flare) * light);
        context.stroke();
      }
      if (bubble ? !face.down || !front : turned(SHIELD_FACES[look.layout][index].direction, view.yaw, view.pitch)[2] > 0 !== front) continue;
      context.setLineDash(face.down ? [3 * ratio, 5 * ratio] : []);
      context.beginPath();
      trace(outlines[index].map(place));
      context.strokeStyle = css(face.color, (face.down ? 0.65 : 0.7 * face.light) * light);
      context.stroke();
      context.setLineDash([]);
    }
  }

  shells(false);
  if (hull) {
    const { positions, lines } = hull;
    // The side that faces the viewer, in three shades, over whatever is behind it.
    const shades = [[], [], []];
    for (let i = 0; i < positions.length; i += 9) {
      const [a, b, c] = [0, 3, 6].map((at) => project(positions[i + at], positions[i + at + 1], positions[i + at + 2]));
      const area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
      const up = Math.abs(hull.shading[i / 3 * 4 + 1]) / 127;
      if (area < 0) shades[Math.min(2, Math.floor(up * 3))].push([a, b, c]);
    }
    for (const [shade, triangles] of shades.entries()) {
      context.beginPath();
      triangles.forEach(trace);
      context.fillStyle = css(mixAll(look.color, [0.05, 0.07, 0.09], [0.86, 0.77, 0.68][shade]), look.light * 0.85);
      context.fill();
    }
    // Far edges first and faint, near ones last and bright. The shortest ones would only be clutter here.
    const bands = [[], [], []];
    for (let i = 0; i < lines.length; i += 8) {
      if (lines[i + 7] < 0.2) continue;
      const from = project(lines[i], lines[i + 1], lines[i + 2]), to = project(lines[i + 4], lines[i + 5], lines[i + 6]);
      bands[clamp(Math.floor((from[2] + to[2] + 0.9) / 0.6), 0, 2)].push(from, to);
    }
    for (const [band, points] of bands.entries()) {
      context.beginPath();
      for (let i = 0; i < points.length; i += 2) trace([points[i], points[i + 1]]);
      context.strokeStyle = css(mixAll(look.color, HOT, look.hullFlare), [0.1, 0.24, 0.5][band] * look.light);
      context.stroke();
    }
  }
  shells(true);
  context.beginPath();
  trace(ARROW.map(([x, , z]) => project(x * view.plate, view.floor, z * view.plate)));
  context.strokeStyle = css(look.plateColor, look.plate);
  context.stroke();
}

// ---- The stage

/**
 * The one stage of a page. `reducedMotion` overrides what the system asks for; `renderer` can be "webgl",
 * which also takes WebGL without a graphics card, or "2d". By itself it is WebGL if a card draws it.
 *
 * `add` returns a tile with `ready` (rejected if the model can't be had; a plain dart is shown then,
 * as it is for a ship that has none, with `model: null`),
 * `update(state)`, which changes what it names, `hit(face)`, with the number of a face or nothing for the
 * hull, and `remove()`. The canvas needs its size from the page's styles.
 */
export function createHologramStage({ reducedMotion, renderer = "auto" } = {}) {
  const tiles = new Set(), models = new Map(), stopped = new AbortController(), { signal } = stopped;
  const surface = renderer === "2d" ? null : document.createElement("canvas");
  let gpu = surface && createGpu(surface, renderer === "webgl");
  let paused = false, frame = 0, timer = 0, rested = -Infinity;

  const motion = window.matchMedia?.("(prefers-reduced-motion: reduce)");
  const still = () => reducedMotion ?? motion?.matches ?? false;
  const redraw = () => {
    for (const tile of tiles) tile.dirty = true;
    schedule();
  };
  motion?.addEventListener("change", redraw, { signal });
  document.addEventListener("visibilitychange", schedule, { signal });
  surface?.addEventListener("webglcontextlost", (event) => {
    event.preventDefault();
    gpu = null;
    redraw();
  }, { signal });
  surface?.addEventListener("webglcontextrestored", () => {
    gpu = createGpu(surface, true);
    redraw();
  }, { signal });

  const seen = new IntersectionObserver((entries) => {
    for (const { target, isIntersecting } of entries) for (const tile of tiles) {
      if (tile.canvas === target) tile.visible = isIntersecting;
    }
    schedule();
  });
  const sized = new ResizeObserver((entries) => {
    for (const { target, contentRect: { width, height } } of entries) for (const tile of tiles) {
      if (tile.canvas === target) Object.assign(tile, { width, height, dirty: true });
    }
    gpu?.shrink();
    schedule();
  });

  function loadModel(url) {
    if (!url) return Promise.resolve(plain);
    const kept = models.get(url);
    // The one that was wanted last is at the end.
    if (models.delete(url)) models.set(url, kept);
    if (!models.has(url)) {
      const loading = fetch(url, { signal }).then(async (response) => {
        if (!response.ok) throw new Error("The ship's model can't be loaded (" + response.status + ")");
        return prepareHull(parseShipModel(await response.arrayBuffer()).hull);
      });
      // The next tile that wants it tries again.
      loading.catch(() => models.delete(url));
      models.set(url, loading);
    }
    return models.get(url);
  }

  function dropModels() {
    const shown = new Set([...tiles].map(({ model }) => model));
    const spare = [...models.keys()].filter((url) => !shown.has(url));
    for (const url of spare.slice(0, -SPARE_MODELS)) models.delete(url);
  }

  const turnAt = (now) => still() || !gpu ? REST_YAW : REST_YAW + now / TURN_MS * Math.PI * 2;
  const pulsing = ({ state }) => state.warnings.includes("missile") || state.warnings.includes("hit");
  const toneOf = ({ tone, health }) => TONES[tone] ? tone : toneOfHealth(health);
  const settled = ({ shown, state }) => shown.strengths.every((value, i) => value === state.faces[i]) &&
    shown.color.every((value, i) => value === TONES[toneOf(state)][i]) && shown.health === (state.health ?? 100);

  function animating(tile, now) {
    if (still()) return false;
    const turning = gpu && !tile.drag && tile.hull && toneOf(tile.state) !== "offline";
    return turning || pulsing(tile) || !settled(tile) || now < tile.flares.until() || (tile.hull && now < tile.appeared + REVEAL_MS);
  }

  function dueAt(tile, now, visible) {
    // If nothing may move, a light only goes on and out.
    const wake = still() ? tile.flares.change(tile.drawn) : Infinity;
    return nextDraw({ visible: tile.visible, dirty: tile.dirty, animating: animating(tile, now), drawn: tile.drawn, wake }, 1000 / frameRate(tile.detail, visible));
  }

  function schedule() {
    clearTimeout(timer);
    if (paused || document.hidden || signal.aborted) {
      cancelAnimationFrame(frame);
      frame = 0;
      return;
    }
    if (frame) return;
    const now = performance.now(), visible = [...tiles].filter((tile) => tile.visible).length;
    const wait = Math.max(rested, Math.min(...[...tiles].map((tile) => dueAt(tile, now, visible)))) - now;
    if (wait === Infinity) return;
    if (wait > 20) timer = setTimeout(schedule, wait - 10);
    else frame = requestAnimationFrame(render);
  }

  function render() {
    frame = 0;
    // Not the frame's own time: it can be before an event that this frame shows.
    const now = performance.now(), visible = [...tiles].filter((tile) => tile.visible).length;
    const views = [];
    for (const tile of tiles) {
      if (dueAt(tile, now, visible) > now) continue;
      const view = viewOf(tile, now);
      tile.dirty = false;
      tile.drawn = now;
      if (view) views.push(view);
    }
    if (views.length) {
      if (gpu) gpu.draw(views);
      else views.forEach(drawFlat);
      // On a slow computer most of the time stays for everything else, however long a picture takes.
      const end = performance.now();
      rested = end + Math.min(500, (end - now) * 3);
    }
    schedule();
  }

  /** Bring what is shown a step closer to the state, or all the way. */
  function ease(tile, now) {
    const { shown, state } = tile;
    const step = still() ? 1 : 1 - Math.exp(-(now - tile.drawn) / EASE_MS);
    const towards = (from, to, near) => Math.abs(to - from) <= near ? to : mix(from, to, step);
    shown.strengths = state.faces.map((value, i) => towards(shown.strengths[i] ?? value, value, 0.3));
    shown.color = shown.color.map((value, i) => towards(value, TONES[toneOf(state)][i], 0.004));
    shown.health = towards(shown.health, state.health ?? 100, 0.3);
  }

  function viewOf(tile, now) {
    const { canvas, state, shown, flares, hull } = tile, calm = still();
    if (!tile.width || !tile.height) return null;
    const ratio = pixelRatio(tile.detail, tile.width, tile.height, window.devicePixelRatio || 1);
    const width = Math.max(1, Math.round(tile.width * ratio)), height = Math.max(1, Math.round(tile.height * ratio));
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    ease(tile, now);

    const age = calm ? 1 : clamp((now - tile.appeared) / REVEAL_MS);
    const pulse = calm ? 0.8 : 0.5 - 0.5 * Math.cos(now / PULSE_MS * Math.PI * 2);
    const missile = state.warnings.includes("missile"), offline = toneOf(state) === "offline";
    const light = (offline ? 0.75 : 1) * (hull ? 1 : 0);
    const hullFlare = Math.max(flares.light("hull", now, calm), state.warnings.includes("hit") ? 0.25 + 0.3 * pulse : 0);
    const layout = layoutOf(state.faces), framed = layout ?? tile.layout;
    const body = hull ?? tile.outline;
    const inbound = now / PULSE_MS % 1;
    return {
      context: tile.context, width, height, ratio, large: tile.detail === "large", hull,
      ...frameShip(body, framed, width, height, tile.pitch),
      yaw: tile.drag?.yaw ?? turnAt(now) + tile.yaw, pitch: tile.pitch,
      look: {
        color: shown.color, edgeColor: mixAll(mixAll(shown.color, [1, 1, 1], 0.12), HOT, hullFlare * 0.7), light,
        hot: offline ? mixAll(HOT, TONES.offline, 0.7) : HOT, damage: 1 - shown.health / 100, hullFlare,
        reveal: age < 1 ? mix(body.bottom, body.top, 1 - (1 - age) ** 3) : 9,
        // A slow band of light, along the hull every nine seconds.
        sweep: calm || offline || tile.detail !== "large" ? 9 : (now / 9000 % 1) * 3 - 1.5,
        layout, shells: offline ? 0.35 : clamp(age * 1.6 - 0.6) * (hull ? 1 : 0),
        faces: shown.strengths.map((value, i) => ({ ...faceLook(value), flare: flares.light(i, now, calm) })),
        plateColor: missile ? HOT : RING, plate: missile ? 0.7 + 0.35 * pulse : offline ? 0.4 : 0.75,
        wave: missile ? calm ? { size: 0.8, light: 0.6 } : { size: 1 - 0.45 * inbound, light: 0.8 * Math.sin(inbound * Math.PI) } : null,
      },
    };
  }

  /** Drag to turn. A finger that goes up or down scrolls the page, and the wheel always does. */
  function listenToDrag(tile, listen) {
    const { canvas } = tile;
    canvas.style.touchAction = "pan-y";
    canvas.style.cursor = "grab";
    canvas.addEventListener("pointerdown", (event) => {
      if (!event.isPrimary || event.button) return;
      canvas.setPointerCapture(event.pointerId);
      canvas.style.cursor = "grabbing";
      tile.drag = { id: event.pointerId, x: event.clientX, y: event.clientY, yaw: turnAt(performance.now()) + tile.yaw };
    }, listen);
    canvas.addEventListener("pointermove", (event) => {
      const { drag } = tile;
      if (drag?.id !== event.pointerId) return;
      drag.yaw -= (event.clientX - drag.x) * 0.01;
      if (event.pointerType !== "touch") tile.pitch = clamp(tile.pitch + (event.clientY - drag.y) * 0.006, -0.1, 1.2);
      [drag.x, drag.y] = [event.clientX, event.clientY];
      tile.dirty = true;
      schedule();
    }, listen);
    for (const type of ["pointerup", "pointercancel"]) {
      canvas.addEventListener(type, (event) => {
        if (tile.drag?.id !== event.pointerId) return;
        // It turns on from where it was left.
        tile.yaw = tile.drag.yaw - turnAt(performance.now());
        tile.drag = null;
        canvas.style.cursor = "grab";
        schedule();
      }, listen);
    }
  }

  function add(canvas, { model, layout = null, detail = "small", interactive = false } = {}) {
    const listeners = new AbortController();
    const tile = {
      model, canvas, context: canvas.getContext("2d"), layout: SHIELD_FACES[layout] ? layout : null, detail,
      width: 0, height: 0, visible: false, dirty: true, drawn: -Infinity, appeared: Infinity, hull: null, outline: plain,
      yaw: 0, pitch: PITCH, drag: null, flares: createFlares(),
      state: { health: null, faces: [], warnings: [], tone: null },
      shown: { strengths: [], color: TONES.unknown, health: 100 },
    };
    const show = (hull) => {
      if (!tiles.has(tile)) return;
      tile.hull = hull;
      tile.appeared = performance.now();
      tile.dirty = true;
      schedule();
    };
    const ready = loadModel(model).then(show, (error) => {
      show(plain);
      throw error;
    });
    // A page that doesn't wait for it doesn't get an error for that.
    ready.catch(() => {});
    tile.remove = () => {
      if (!tiles.delete(tile)) return;
      listeners.abort();
      seen.unobserve(canvas);
      sized.unobserve(canvas);
      canvas.style.touchAction = canvas.style.cursor = "";
      canvas.width = canvas.height = 0;
    };
    tiles.add(tile);
    seen.observe(canvas);
    sized.observe(canvas);
    if (interactive) listenToDrag(tile, { signal: listeners.signal });

    return {
      ready,
      update(change) {
        const { state, shown } = tile, now = performance.now();
        const next = { ...state, ...change };
        next.faces = layoutOf(next.faces) ? next.faces.map((value) => clamp(Number(value) || 0, 0, 100)) : [];
        next.warnings = next.warnings ?? [];
        if (JSON.stringify(next) === JSON.stringify(state)) return;
        if (next.faces.length !== state.faces.length) shown.strengths = [...next.faces];
        else next.faces.forEach((value, i) => { if (state.faces[i] - value >= SUDDEN_LOSS) tile.flares.hit(i, now); });
        tile.state = next;
        tile.dirty = true;
        schedule();
      },
      hit(face) {
        tile.flares.hit(tile.state.faces[face] === undefined ? "hull" : face, performance.now());
        tile.dirty = true;
        schedule();
      },
      remove() {
        tile.remove();
        dropModels();
        gpu?.keep(new Set([...tiles].map(({ hull }) => hull)));
        gpu?.shrink();
        schedule();
      },
    };
  }

  return {
    add,
    pause() {
      paused = true;
      schedule();
    },
    resume() {
      paused = false;
      schedule();
    },
    destroy() {
      stopped.abort();
      schedule();
      for (const tile of tiles) tile.remove();
      models.clear();
      seen.disconnect();
      sized.disconnect();
      gpu?.free();
      gpu = null;
    },
  };
}

const plain = prepareHull(neutralHull());

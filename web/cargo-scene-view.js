const CARGO_SCENE_COLORS = Object.freeze({
  ground: "#11161b",
  ink: "#edf1f3",
  muted: "#9aa9b4",
  grid: "#6d8594",
  hull: "#7fa6bd",
});
const CARGO_STATUS_COLORS = Object.freeze({
  load: "#58dcb9",
  unload: "#ffb45c",
  aboard: "#b9c7d1",
  planned: "#c9a6ff",
});
// Which cargo gets its label first when there is not room for all of them.
const STATUS_RANK = Object.freeze({ load: 3, unload: 3, aboard: 2, planned: 1 });
const DIRECTIONS = Object.freeze({ NOSE: "Nose", AFT: "Aft", PORT: "Port", STARBOARD: "Starboard" });
const FAMILY = 'Barlow, "Segoe UI", system-ui, sans-serif';
const LABEL_FONT = "600 13px " + FAMILY;
const BOX_FONT = "600 12px " + FAMILY;
const QUIET_FONT = "400 12px " + FAMILY;
const WHOLE_ANGLES = { yaws: [-0.66, -0.42, -0.95, -1.2], pitch: 0.58 };
const BAY_ANGLES = { yaws: [-0.78], pitch: 0.82 };
const ANIMATION_MS = 250;
const number = (value, fallback = 0) => Number.isFinite(Number(value)) ? Number(value) : fallback;
const point = (value) => Array.isArray(value)
  ? { x: number(value[0]), y: number(value[1]), z: number(value[2]) }
  : { x: number(value?.x), y: number(value?.y), z: number(value?.z) };

const IDENTITY_AXES = { x: [1, 0, 0], y: [0, 1, 0], z: [0, 0, 1] };
// Hull depth bands, far to near: nearer creases are brighter.
const HULL_FILLS = [0.02, 0.03, 0.045];
const HULL_STROKES = [0.13, 0.23, 0.36];

/** The scene position `x, y, z` cells along a grid's own axes from its cell-(0,0,0) corner. */
export function cellPoint(position, axes = IDENTITY_AXES, x = 0, y = 0, z = 0) {
  const p = point(position);
  return {
    x: p.x + axes.x[0] * x + axes.y[0] * y + axes.z[0] * z,
    y: p.y + axes.x[1] * x + axes.y[1] * y + axes.z[1] * z,
    z: p.z + axes.x[2] * x + axes.y[2] * y + axes.z[2] * z,
  };
}

/** The 8 corners of a grid or box: the width-height face at length 0, then the one at full length. */
export function corners(position, dimensions, axes = IDENTITY_AXES) {
  const d = dimensions || {};
  const w = Math.max(0.01, number(d.width, 1));
  const h = Math.max(0.01, number(d.height, 1));
  const l = Math.max(0.01, number(d.length, 1));
  return [0, l].flatMap((z) => [[0, 0], [w, 0], [w, h], [0, h]]
    .map(([x, y]) => cellPoint(position, axes, x, y, z)));
}

/** Rotate a scene point into view space: x right, y up, depth towards the viewer. */
export function toCamera(p, yaw, pitch) {
  const cy = Math.cos(yaw), sy = Math.sin(yaw);
  const cp = Math.cos(pitch), sp = Math.sin(pitch);
  const depth = p.x * sy + p.z * cy;
  return { x: p.x * cy - p.z * sy, y: p.y * cp - depth * sp, depth: p.y * sp + depth * cp };
}

/**
 * Create an interactive, dependency-free 3D cargo bay view.
 * Coordinates use ship-local cargo-grid units: x across, y up, z along the ship.
 * `setScene` takes `{ ship: { name, labels? }, grids, boxes, hull? }`; each grid and box has
 * `{ id, name?, position, dimensions, axes? }`, and boxes also have `kind` (load,
 * unload, or aboard), `label`, and optional `detail`. `position` is the cell-(0,0,0)
 * corner and `axes` the unit directions of width, height and length, identity by default.
 * `hull` is `{ vertices, faces, edges }` as returned by `parseShipModel`.
 */
export function createCargoSceneView(canvas, { onSelect } = {}) {
  if (!(canvas instanceof HTMLCanvasElement)) throw new TypeError("A canvas element is required");
  const context = canvas.getContext("2d", { alpha: true });
  if (!context) throw new Error("Canvas 2D is unavailable");

  let scene = { ship: { name: "Cargo bay" }, grids: [], boxes: [] };
  let hull = null;
  // A null yaw is chosen for the canvas shape when the view is next drawn.
  let yaw = null;
  let pitch = WHOLE_ANGLES.pitch;
  let zoom = 1;
  let panX = 0;
  let panY = 0;
  let width = 1;
  let height = 1;
  let pixelRatio = 1;
  let frame = 0;
  let destroyed = false;
  let hits = [];
  let labelHits = [];
  let selectedBoxId = null;
  let showLabels = true;
  let focusedGridIds = null;
  let insets = { top: 0, right: 0, bottom: 0, left: 0 };
  let frames = null;
  let sceneKey = "";
  let shown = null;
  let animation = null;
  const reducedMotion = window.matchMedia?.("(prefers-reduced-motion: reduce)");
  let pointers = new Map();
  let pinchDistance = 0;
  let pinchCenter = null;
  let panMode = false;
  let dragPoint = null;
  let movedPointer = false;
  const listeners = [];

  const listen = (target, type, handler, options) => {
    target.addEventListener(type, handler, options);
    listeners.push(() => target.removeEventListener(type, handler, options));
  };

  function requestRender() {
    if (!frame && !destroyed) frame = requestAnimationFrame(render);
  }

  const camera = (p) => toCamera(p, yaw, pitch);

  function visibleGrids() {
    const grids = scene.grids || [];
    return focusedGridIds === null ? grids : grids.filter((grid) => focusedGridIds.has(String(grid.id)));
  }

  /** Copy the hull into flat arrays once, so that dragging allocates nothing per triangle. */
  function prepareHull(source) {
    if (!source?.vertices.length) return null;
    return {
      source,
      vertices: Float32Array.from(source.vertices.flatMap(({ x, y, z }) => [x, y, z])),
      projected: new Float32Array(source.vertices.length * 3),
      faces: Uint32Array.from(source.faces.flat()),
      faceBands: new Uint8Array(source.faces.length),
      edges: Uint32Array.from(source.edges.flat()),
      edgeBands: new Uint8Array(source.edges.length),
    };
  }

  function freeArea() {
    const w = Math.max(40, width - insets.left - insets.right);
    const h = Math.max(40, height - insets.top - insets.bottom);
    return { width: w, height: h, x: insets.left, y: insets.top, cx: insets.left + w / 2, cy: insets.top + h / 2 };
  }

  /** The turning centre, scale and offset that hold these points in the uncovered area. */
  function frameFor(points, atYaw, atPitch) {
    const area = freeArea();
    const pad = Math.max(14, Math.min(44, Math.min(area.width, area.height) * 0.07));
    const low = { x: Infinity, y: Infinity, z: Infinity };
    const high = { x: -Infinity, y: -Infinity, z: -Infinity };
    for (const p of points) {
      for (const axis of ["x", "y", "z"]) {
        low[axis] = Math.min(low[axis], p[axis]);
        high[axis] = Math.max(high[axis], p[axis]);
      }
    }
    const pivot = { x: (low.x + high.x) / 2, y: (low.y + high.y) / 2, z: (low.z + high.z) / 2 };
    let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
    for (const p of points) {
      const at = toCamera(p, atYaw, atPitch);
      minX = Math.min(minX, at.x);
      maxX = Math.max(maxX, at.x);
      minY = Math.min(minY, at.y);
      maxY = Math.max(maxY, at.y);
    }
    const scale = Math.max(0.01, Math.min(
      (area.width - pad * 2) / Math.max(1, maxX - minX),
      (area.height - pad * 2) / Math.max(1, maxY - minY),
    ));
    const at = toCamera(pivot, atYaw, atPitch);
    return { pivot, scale, dx: (minX + maxX) / 2 - at.x, dy: (minY + maxY) / 2 - at.y };
  }

  function framePoints(focused) {
    const points = [];
    for (const grid of focused ? visibleGrids() : scene.grids || []) points.push(...corners(grid.position, grid.dimensions, grid.axes));
    if (!focused || !points.length) {
      for (const box of scene.boxes || []) points.push(...corners(box.position, box.dimensions, box.axes));
    }
    if (!focused && hull) {
      points.push(...hull.source.vertices);
      for (const label of scene.ship?.labels || []) if (DIRECTIONS[label.name]) points.push(point(label.position));
    }
    if (!points.length) points.push({ x: -5, y: -1, z: -10 }, { x: 5, y: 3, z: 10 });
    return points;
  }

  /** Frames are costly on a large hull, so they are kept until the scene, size or focus changes. */
  function currentFrames() {
    const focused = focusedGridIds !== null;
    const angles = focused ? BAY_ANGLES : WHOLE_ANGLES;
    if (yaw === null) {
      const points = framePoints(focused);
      let best = -Infinity;
      for (const [index, candidate] of angles.yaws.entries()) {
        // Keep the usual three-quarter view unless another is clearly larger.
        const score = frameFor(points, candidate, angles.pitch).scale * (index ? 1 : 1.12);
        if (score > best) {
          best = score;
          yaw = candidate;
          frames = null;
        }
      }
    }
    if (!frames) {
      // Framed at the default angles, so that rotating never changes the scale.
      const framingYaw = angles.yaws.reduce((a, b) => Math.abs(b - yaw) < Math.abs(a - yaw) ? b : a);
      const frame = frameFor(framePoints(focused), framingYaw, angles.pitch);
      const whole = focused ? frameFor(framePoints(false), framingYaw, angles.pitch) : frame;
      frames = { frame, whole };
    }
    return frames;
  }

  function targetCamera() {
    const { frame } = currentFrames();
    return { ...frame, yaw, pitch, zoom, panX, panY };
  }

  /** What to draw now: the target, or a step of the way there while a new frame is animating. */
  function displayedCamera() {
    const target = targetCamera();
    if (!animation) return target;
    const t = Math.min(1, (performance.now() - animation.start) / ANIMATION_MS);
    if (t >= 1) {
      animation = null;
      return target;
    }
    const e = t * t * (3 - 2 * t);
    const from = animation.from;
    const mix = (a, b) => a + (b - a) * e;
    const logMix = (a, b) => Math.exp(mix(Math.log(a), Math.log(b)));
    requestRender();
    return {
      pivot: { x: mix(from.pivot.x, target.pivot.x), y: mix(from.pivot.y, target.pivot.y), z: mix(from.pivot.z, target.pivot.z) },
      scale: logMix(from.scale, target.scale), zoom: logMix(from.zoom, target.zoom),
      dx: mix(from.dx, target.dx), dy: mix(from.dy, target.dy),
      yaw: target.yaw + (1 - e) * Math.atan2(Math.sin(from.yaw - target.yaw), Math.cos(from.yaw - target.yaw)), pitch: mix(from.pitch, target.pitch),
      panX: mix(from.panX, target.panX), panY: mix(from.panY, target.panY),
    };
  }

  /** Move to whatever the state says next, from what is on screen now. */
  function animate() {
    animation = shown && !reducedMotion?.matches ? { from: shown, start: performance.now() } : null;
    requestRender();
  }

  /** Stop animating where it is, so that dragging takes over without a jump. */
  function settle() {
    if (!animation) return;
    const now = displayedCamera();
    animation = null;
    ({ yaw, pitch, zoom, panX, panY } = now);
  }

  function viewTransform() {
    const view = displayedCamera();
    const area = freeArea();
    const scale = view.scale * view.zoom;
    const pivot = toCamera(view.pivot, view.yaw, view.pitch);
    const originX = area.cx + view.panX - (pivot.x + view.dx) * scale;
    const originY = area.cy + view.panY + (pivot.y + view.dy) * scale;
    const project = (value) => {
      const p = toCamera(value, view.yaw, view.pitch);
      return { x: originX + p.x * scale, y: originY - p.y * scale, depth: p.depth };
    };
    return { project, scale, originX, originY, view };
  }

  function zoomLimits() {
    const { frame, whole } = currentFrames();
    return { min: Math.min(1, whole.scale / frame.scale) * 0.5, max: Math.max(4, 90 / frame.scale) };
  }

  function line(a, b, color, lineWidth = 1, alpha = 1, dash = []) {
    context.save();
    context.globalAlpha = alpha;
    context.strokeStyle = color;
    context.lineWidth = lineWidth;
    context.setLineDash(dash);
    context.beginPath();
    context.moveTo(a.x, a.y);
    context.lineTo(b.x, b.y);
    context.stroke();
    context.restore();
  }

  /** A faint ghost behind the cargo: three depth bands, each one fill and one stroke. */
  function renderHull({ scale, originX, originY, view: { yaw, pitch } }) {
    const { vertices, projected, faces, faceBands, edges, edgeBands } = hull;
    const cy = Math.cos(yaw), sy = Math.sin(yaw), cp = Math.cos(pitch), sp = Math.sin(pitch);
    let far = Infinity, near = -Infinity;
    for (let i = 0; i < vertices.length; i += 3) {
      const x = vertices[i], y = vertices[i + 1], z = vertices[i + 2];
      const along = x * sy + z * cy;
      const depth = y * sp + along * cp;
      projected[i] = originX + (x * cy - z * sy) * scale;
      projected[i + 1] = originY - (y * cp - along * sp) * scale;
      projected[i + 2] = depth;
      far = Math.min(far, depth);
      near = Math.max(near, depth);
    }
    const bandsPerDepth = HULL_FILLS.length / Math.max(0.001, near - far);
    const bandOf = (depth) => Math.min(HULL_FILLS.length - 1, Math.floor((depth - far) * bandsPerDepth));
    for (let i = 0; i < faceBands.length; i++) {
      faceBands[i] = bandOf((projected[faces[i * 3] * 3 + 2] + projected[faces[i * 3 + 1] * 3 + 2] + projected[faces[i * 3 + 2] * 3 + 2]) / 3);
    }
    for (let i = 0; i < edgeBands.length; i++) {
      edgeBands[i] = bandOf((projected[edges[i * 2] * 3 + 2] + projected[edges[i * 2 + 1] * 3 + 2]) / 2);
    }
    const strength = focusedGridIds === null ? 1 : 0.55;
    context.fillStyle = CARGO_SCENE_COLORS.hull;
    context.strokeStyle = CARGO_SCENE_COLORS.hull;
    context.lineWidth = 0.7;
    context.setLineDash([]);
    for (let band = 0; band < HULL_FILLS.length; band++) {
      context.beginPath();
      for (let i = 0; i < faceBands.length; i++) {
        if (faceBands[i] !== band) continue;
        const a = faces[i * 3] * 3;
        let b = faces[i * 3 + 1] * 3, c = faces[i * 3 + 2] * 3;
        // Wind every triangle the same way, so overlaps within one fill cannot cancel into holes.
        if ((projected[b] - projected[a]) * (projected[c + 1] - projected[a + 1]) <
            (projected[b + 1] - projected[a + 1]) * (projected[c] - projected[a])) [b, c] = [c, b];
        context.moveTo(projected[a], projected[a + 1]);
        context.lineTo(projected[b], projected[b + 1]);
        context.lineTo(projected[c], projected[c + 1]);
        context.closePath();
      }
      context.globalAlpha = HULL_FILLS[band] * strength;
      context.fill();
      context.beginPath();
      for (let i = 0; i < edgeBands.length; i++) {
        if (edgeBands[i] !== band) continue;
        const a = edges[i * 2] * 3, b = edges[i * 2 + 1] * 3;
        context.moveTo(projected[a], projected[a + 1]);
        context.lineTo(projected[b], projected[b + 1]);
      }
      context.globalAlpha = HULL_STROKES[band] * strength;
      context.stroke();
    }
    context.globalAlpha = 1;
  }

  function renderBox(box, project, faceQueue, drawn) {
    const pts = corners(box.position, box.dimensions, box.axes).map(project);
    const faces = [
      [0, 1, 2, 3], [4, 5, 6, 7], [0, 1, 5, 4],
      [3, 2, 6, 7], [0, 3, 7, 4], [1, 2, 6, 5],
    ].map((indices) => ({ points: indices.map((index) => pts[index]), depth: indices.reduce((sum, index) => sum + pts[index].depth, 0) / 4 }));
    const statusColor = CARGO_STATUS_COLORS[box.kind] || CARGO_STATUS_COLORS.aboard;
    const color = box.color || statusColor;
    const selected = String(box.id) === selectedBoxId;
    const front = faces.reduce((a, b) => b.depth > a.depth ? b : a);
    for (const face of faces) faceQueue.push({
      ...face, box, color, statusColor, selected, alpha: face === front ? 0.68 : 0.32,
    });
    hits.push({ box, polygons: faces.map((face) => face.points) });

    let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity, x = 0, y = 0;
    for (const p of pts) {
      minX = Math.min(minX, p.x);
      maxX = Math.max(maxX, p.x);
      minY = Math.min(minY, p.y);
      maxY = Math.max(maxY, p.y);
      x += p.x / 8;
      y += p.y / 8;
    }
    drawn.push({ box, selected, color, statusColor, front, depth: front.depth, center: { x, y }, minX, maxX, minY, maxY });
  }

  function renderFaces(faces) {
    faces.sort((a, b) => a.depth - b.depth);
    for (const face of faces) {
      context.beginPath();
      context.moveTo(face.points[0].x, face.points[0].y);
      for (const p of face.points.slice(1)) context.lineTo(p.x, p.y);
      context.closePath();
      context.fillStyle = face.color;
      context.globalAlpha = face.alpha;
      context.fill();
      context.globalAlpha = 0.96;
      context.strokeStyle = face.statusColor;
      context.setLineDash(face.box.kind === "unload" ? [4, 2] : face.box.kind === "planned" ? [2, 3] : []);
      context.lineWidth = face.selected ? 1.8 : 1.1;
      context.stroke();
    }
    context.setLineDash([]);
    context.globalAlpha = 1;
  }

  const collides = (a, b) => a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top;
  const rectAt = (x, y, w, h) => ({ x, y, left: x - w / 2, right: x + w / 2, top: y - h / 2, bottom: y + h / 2 });
  const measure = (text, font) => {
    context.font = font;
    return context.measureText(text).width;
  };

  function write(text, x, y, font, color) {
    context.font = font;
    context.textAlign = "center";
    context.textBaseline = "middle";
    context.strokeStyle = CARGO_SCENE_COLORS.ground;
    context.lineWidth = 3;
    context.lineJoin = "round";
    context.strokeText(text, x, y + 0.5);
    context.fillStyle = color;
    context.fillText(text, x, y + 0.5);
  }

  function plate(rect, color, selected) {
    context.beginPath();
    context.roundRect(rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, 4);
    context.fillStyle = "rgba(17, 22, 27, 0.92)";
    context.fill();
    context.lineWidth = selected ? 2 : 1;
    context.strokeStyle = selected ? CARGO_SCENE_COLORS.ink : color;
    context.stroke();
  }

  /** Nose, aft, port and starboard, nudged apart where a turned or tiny ship stacks them up. */
  function renderDirections(project, taken) {
    for (const label of scene.ship?.labels || []) {
      const text = DIRECTIONS[label.name];
      if (!text) continue;
      const at = project(point(label.position));
      const w = measure(text, QUIET_FONT) + 8;
      const rect = [0, 1, -1, 2, -2].map((step) => rectAt(at.x, at.y + step * 17, w, 16))
        .find((candidate) => !taken.some((other) => collides(candidate, other)));
      // Close up, an end of the ship may be out of the picture; half a word is worse than none.
      if (!rect || rect.left < 0 || rect.right > width || rect.top < 0 || rect.bottom > height) continue;
      taken.push(rect);
      write(text, rect.x, rect.y, QUIET_FONT, CARGO_SCENE_COLORS.muted);
    }
  }

  /** Close up: a label on each box that is in sight and large enough to hold one. */
  function boxLabels(drawn, taken) {
    const labelled = new Set();
    for (const entry of [...drawn].sort((a, b) => Number(b.selected) - Number(a.selected) || b.depth - a.depth)) {
      const { box, selected, front } = entry;
      const face = front.points.reduce((sum, p) => ({ x: sum.x + p.x / 4, y: sum.y + p.y / 4 }), { x: 0, y: 0 });
      // Hidden behind a nearer box: its label would seem to belong to that one.
      if (!selected && boxAt(face.x, face.y) !== box) continue;
      const xs = front.points.map((p) => p.x), ys = front.points.map((p) => p.y);
      const room = { width: Math.max(...xs) - Math.min(...xs), height: Math.max(...ys) - Math.min(...ys) };
      const size = String(box.label || box.id || "Cargo");
      const fits = (lines, w) => w <= room.width * 0.98 && lines * 15 <= room.height;
      const options = [];
      if (box.commodity) {
        options.push({ lines: [size + " " + box.commodity] });
        options.push({ lines: [size, box.commodity] });
      }
      options.push({ lines: [size] });
      for (const option of options) option.width = Math.max(...option.lines.map((text) => measure(text, BOX_FONT))) + 8;
      let chosen = options.find((option) => fits(option.lines.length, option.width));
      if (selected && !chosen) chosen = options[0];
      if (!chosen) continue;
      const rect = rectAt(face.x, face.y, chosen.width, chosen.lines.length * 14 + 4);
      if (taken.some((other) => collides(rect, other))) continue;
      taken.push(rect);
      labelHits.push({ ...rect, box });
      plate(rect, "rgba(17, 22, 27, 0)", selected);
      chosen.lines.forEach((text, line) => write(text, rect.x, rect.top + 9 + line * 14, BOX_FONT, CARGO_SCENE_COLORS.ink));
      labelled.add(box);
    }
    return labelled;
  }

  /** One label for each bay, commodity and size, placed near its boxes with a leader if need be. */
  function groupLabels(drawn, taken) {
    const groups = new Map();
    for (const entry of drawn) {
      const { box } = entry;
      const key = JSON.stringify([box.bay, box.commodity, box.label]);
      if (!groups.has(key)) groups.set(key, []);
      groups.get(key).push(entry);
    }
    const area = freeArea();
    const ranked = [...groups.values()].map((entries) => {
      entries.sort((a, b) => Number(b.selected) - Number(a.selected) || b.depth - a.depth);
      const [{ box, selected }] = entries;
      const scu = entries.reduce((sum, { box: { dimensions: d } }) => sum + d.width * d.height * d.length, 0);
      const rank = Math.max(...entries.map((entry) => STATUS_RANK[entry.box.kind] || 2));
      const text = [entries.length > 1 && entries.length + " ×", box.label || "Cargo", box.commodity].filter(Boolean).join(" ");
      const center = entries.reduce((sum, entry) => ({
        x: sum.x + entry.center.x / entries.length, y: sum.y + entry.center.y / entries.length,
      }), { x: 0, y: 0 });
      return {
        entries, box, selected, text, center, weight: (selected ? 1e9 : 0) + rank * 1e6 + scu,
        minX: Math.min(...entries.map((e) => e.minX)), maxX: Math.max(...entries.map((e) => e.maxX)),
        minY: Math.min(...entries.map((e) => e.minY)), maxY: Math.max(...entries.map((e) => e.maxY)),
      };
    }).sort((a, b) => b.weight - a.weight);

    const placed = [];
    for (const group of ranked) {
      const { center } = group;
      if (group.maxX < 0 || group.minX > width || group.maxY < 0 || group.minY > height) continue;
      const w = measure(group.text, LABEL_FONT) + 16;
      const h = 22;
      const candidates = [
        [center.x, group.minY - h / 2 - 4], [center.x, group.maxY + h / 2 + 4],
        [group.maxX + w / 2 + 6, center.y], [group.minX - w / 2 - 6, center.y],
      ];
      for (let radius = 36; radius <= 200; radius += 24) {
        for (let step = 0; step < 16; step++) {
          const angle = step / 16 * Math.PI * 2;
          candidates.push([center.x + Math.cos(angle) * (radius + w / 3), center.y + Math.sin(angle) * radius]);
        }
      }
      let best = null;
      let bestCost = Infinity;
      for (const [x, y] of candidates) {
        const rect = rectAt(
          Math.max(area.x + w / 2 + 3, Math.min(area.x + area.width - w / 2 - 3, x)),
          Math.max(area.y + h / 2 + 3, Math.min(area.y + area.height - h / 2 - 3, y)), w, h);
        // Distance from the group to the nearest edge of the label.
        const gap = Math.hypot(Math.max(rect.left - center.x, 0, center.x - rect.right),
          Math.max(rect.top - center.y, 0, center.y - rect.bottom));
        if (gap >= bestCost || taken.some((other) => collides(rect, other))) continue;
        const covered = drawn.reduce((sum, e) => sum + Number(rect.left < e.maxX && rect.right > e.minX && rect.top < e.maxY && rect.bottom > e.minY), 0);
        const cost = gap + (covered ? 40 + Math.min(40, covered * 4) : 0);
        if (cost < bestCost) {
          bestCost = cost;
          best = rect;
        }
      }
      if (!best) continue;
      taken.push(best);
      labelHits.push({ ...best, box: group.box });
      placed.push({ ...group, rect: best });
    }
    // Leaders first, so that no line runs across a label.
    for (const { rect, center, color, entries } of placed) {
      if (center.x >= rect.left && center.x <= rect.right && center.y >= rect.top && center.y <= rect.bottom) continue;
      const end = { x: Math.max(rect.left, Math.min(rect.right, center.x)), y: Math.max(rect.top, Math.min(rect.bottom, center.y)) };
      if (Math.hypot(end.x - center.x, end.y - center.y) < 6) continue;
      line(center, end, CARGO_SCENE_COLORS.muted, 1, 0.8);
      context.fillStyle = entries[0].color;
      context.beginPath();
      context.arc(center.x, center.y, 2.5, 0, Math.PI * 2);
      context.fill();
    }
    for (const { rect, text, selected, entries } of placed) {
      plate(rect, entries[0].color, selected);
      write(text, rect.x, rect.y, LABEL_FONT, CARGO_SCENE_COLORS.ink);
    }
    return new Set(placed.flatMap(({ entries }) => entries.map(({ box }) => box)));
  }

  /** Quiet names for the bays that carry no cargo label. */
  function renderBayNames(project, taken, labelled) {
    const covered = new Set();
    for (const grid of scene.grids || []) {
      if ([...labelled].some((box) => box.bay === grid.bay)) covered.add(grid.name);
    }
    for (const label of scene.ship?.labels || []) {
      if (DIRECTIONS[label.name] || covered.has(label.name)) continue;
      const text = String(label.name || "");
      const at = project(point(label.position));
      const w = measure(text, QUIET_FONT) + 8;
      const rect = [-8, -24, 12].map((shift) => rectAt(at.x, at.y + shift, w, 16))
        .find((candidate) => !taken.some((other) => collides(candidate, other)));
      if (!rect) continue;
      taken.push(rect);
      write(text, rect.x, rect.y, QUIET_FONT, CARGO_SCENE_COLORS.muted);
    }
  }

  function renderLabels(drawn, project) {
    const taken = [];
    renderDirections(project, taken);
    let labelled = new Set();
    if (showLabels) {
      // Single boxes once a bay is focused or zoomed into; groups for whatever that leaves unnamed.
      if (focusedGridIds !== null || zoom >= 2.5) labelled = boxLabels(drawn, taken);
      const named = new Set([...labelled].map((box) => JSON.stringify([box.bay, box.commodity, box.label])));
      const rest = drawn.filter(({ box }) => !named.has(JSON.stringify([box.bay, box.commodity, box.label])));
      labelled = new Set([...labelled, ...groupLabels(rest, taken)]);
    }
    renderBayNames(project, taken, labelled);
  }

  function pointInPolygon(x, y, polygon) {
    let inside = false;
    for (let i = 0, j = polygon.length - 1; i < polygon.length; j = i++) {
      const a = polygon[i], b = polygon[j];
      const crosses = ((a.y > y) !== (b.y > y)) &&
        (x < (b.x - a.x) * (y - a.y) / ((b.y - a.y) || 0.000001) + a.x);
      if (crosses) inside = !inside;
    }
    return inside;
  }

  function depthAt(x, y, polygon) {
    const [origin, u, v] = polygon;
    const ux = u.x - origin.x, uy = u.y - origin.y;
    const vx = v.x - origin.x, vy = v.y - origin.y;
    const determinant = ux * vy - uy * vx;
    if (Math.abs(determinant) < 1e-8 || !pointInPolygon(x, y, polygon)) return -Infinity;
    const dx = x - origin.x, dy = y - origin.y;
    const a = (dx * vy - dy * vx) / determinant;
    const b = (ux * dy - uy * dx) / determinant;
    return origin.depth + a * (u.depth - origin.depth) + b * (v.depth - origin.depth);
  }

  /** The box drawn nearest the viewer at a screen point. */
  function boxAt(x, y) {
    let nearest = -Infinity;
    let found = null;
    for (const { box, polygons } of hits) {
      const depth = Math.max(...polygons.map((polygon) => depthAt(x, y, polygon)));
      if (depth > nearest) {
        nearest = depth;
        found = box;
      }
    }
    return found;
  }

  function render() {
    frame = 0;
    if (destroyed) return;
    context.setTransform(pixelRatio, 0, 0, pixelRatio, 0, 0);
    context.clearRect(0, 0, width, height);
    hits = [];
    labelHits = [];
    const view = viewTransform();
    const { project } = view;
    shown = view.view;
    if (hull) renderHull(view);

    for (const grid of visibleGrids()) {
      const pts = corners(grid.position, grid.dimensions, grid.axes).map(project);
      const edges = [[0,1],[1,2],[2,3],[3,0],[4,5],[5,6],[6,7],[7,4],[0,4],[1,5],[2,6],[3,7]];
      for (const [a, b] of edges) line(pts[a], pts[b], CARGO_SCENE_COLORS.grid, 1, 0.55, [3, 4]);
      const w = Math.max(0, Math.floor(number(grid.dimensions?.width)));
      const l = Math.max(0, Math.floor(number(grid.dimensions?.length)));
      if (w * l <= 900) {
        const floor = (x, z) => project(cellPoint(grid.position, grid.axes, x, 0, z));
        for (let x = 0; x <= w; x++) line(floor(x, 0), floor(x, l), CARGO_SCENE_COLORS.grid, 0.65, 0.25);
        for (let z = 0; z <= l; z++) line(floor(0, z), floor(w, z), CARGO_SCENE_COLORS.grid, 0.65, 0.25);
      }
    }

    const faces = [];
    const drawn = [];
    for (const box of scene.boxes || []) renderBox(box, project, faces, drawn);
    renderFaces(faces);
    if (selectedBoxId !== null) {
      const selected = hits.find((hit) => String(hit.box.id) === selectedBoxId);
      if (selected) {
        context.save();
        context.strokeStyle = CARGO_SCENE_COLORS.ink;
        context.lineWidth = 2.5;
        context.lineJoin = "round";
        context.setLineDash([]);
        for (const polygon of selected.polygons) {
          context.beginPath();
          context.moveTo(polygon[0].x, polygon[0].y);
          for (const vertex of polygon.slice(1)) context.lineTo(vertex.x, vertex.y);
          context.closePath();
          context.stroke();
        }
        context.restore();
      }
    }
    renderLabels(drawn, project);
  }

  function resize() {
    const rect = canvas.getBoundingClientRect();
    width = Math.max(1, rect.width || canvas.clientWidth || 320);
    height = Math.max(1, rect.height || canvas.clientHeight || 220);
    pixelRatio = Math.min(2, window.devicePixelRatio || 1);
    canvas.width = Math.round(width * pixelRatio);
    canvas.height = Math.round(height * pixelRatio);
    frames = null;
    animation = null;
    requestRender();
  }

  function setInsets(next = {}) {
    const value = (side) => Math.max(0, Number(next?.[side]) || 0);
    const changed = { top: value("top"), right: value("right"), bottom: value("bottom"), left: value("left") };
    if (Object.keys(changed).every((side) => changed[side] === insets[side])) return;
    insets = changed;
    frames = null;
    requestRender();
  }

  function setScene(next) {
    scene = next && typeof next === "object" ? next : { ship: { name: "Cargo bay" }, grids: [], boxes: [] };
    // A new ship or hull is shown at once; a change of cargo alone keeps the view where it is.
    const key = JSON.stringify([scene.ship?.name, (scene.grids || []).map(({ id, position }) => [id, position])]);
    if (scene.hull !== hull?.source || key !== sceneKey) {
      if (scene.hull !== hull?.source) hull = prepareHull(scene.hull);
      sceneKey = key;
      shown = null;
      animation = null;
      yaw = zoom === 1 && !panX && !panY ? null : yaw;
      frames = null;
    } else if (!(scene.grids || []).length) frames = null;
    if (selectedBoxId !== null && !(scene.boxes || []).some((box) => String(box.id) === selectedBoxId)) selectedBoxId = null;
    requestRender();
  }

  function setSelectedBox(id) {
    const next = id == null ? null : String(id);
    if (selectedBoxId === next) return;
    selectedBoxId = next;
    requestRender();
  }

  function setShowLabels(enabled) {
    const next = Boolean(enabled);
    if (showLabels === next) return;
    showLabels = next;
    requestRender();
  }

  function setFocusedGrids(grids) {
    const ids = grids?.length ? new Set(grids.map(({ id }) => String(id))) : null;
    if (focusedGridIds !== null && ids !== null && focusedGridIds.size === ids.size &&
        [...ids].every((id) => focusedGridIds.has(id))) return;
    if (focusedGridIds === null && ids === null) return;
    focusedGridIds = ids;
    reset();
  }

  function rotate(dx, dy) {
    settle();
    currentFrames();
    yaw += number(dx) * 0.009;
    pitch = Math.max(-1.35, Math.min(1.35, pitch + number(dy) * 0.009));
    requestRender();
  }

  function setZoom(next, x, y) {
    settle();
    const area = freeArea();
    x ??= area.cx;
    y ??= area.cy;
    const { min, max } = zoomLimits();
    const clamped = Math.max(Math.min(zoom, min), Math.min(Math.max(zoom, max), next));
    const ratio = clamped / zoom;
    panX = x - area.cx + (area.cx + panX - x) * ratio;
    panY = y - area.cy + (area.cy + panY - y) * ratio;
    zoom = clamped;
    requestRender();
  }

  function pan(dx, dy) {
    settle();
    panX += number(dx);
    panY += number(dy);
    requestRender();
  }

  function reset() {
    yaw = null;
    pitch = focusedGridIds === null ? WHOLE_ANGLES.pitch : BAY_ANGLES.pitch;
    zoom = 1;
    panX = 0;
    panY = 0;
    frames = null;
    animate();
  }

  listen(canvas, "pointerdown", (event) => {
    if (!pointers.size) movedPointer = false;
    canvas.focus?.({ preventScroll: true });
    pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    canvas.setPointerCapture?.(event.pointerId);
    if (pointers.size === 1) dragPoint = { x: event.clientX, y: event.clientY, pan: panMode || event.button === 2 || event.shiftKey };
    if (pointers.size === 2) {
      movedPointer = true;
      const [a, b] = [...pointers.values()];
      pinchDistance = Math.hypot(a.x - b.x, a.y - b.y);
      pinchCenter = { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
      dragPoint = null;
    }
  });
  listen(canvas, "pointermove", (event) => {
    if (!pointers.has(event.pointerId)) return;
    const previous = pointers.get(event.pointerId);
    pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    if (pointers.size > 1) {
      const [a, b] = [...pointers.values()];
      const distance = Math.hypot(a.x - b.x, a.y - b.y);
      const center = { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
      if (pinchCenter) pan(center.x - pinchCenter.x, center.y - pinchCenter.y);
      pinchCenter = center;
      if (pinchDistance > 0) {
        const rect = canvas.getBoundingClientRect();
        setZoom(zoom * (distance / pinchDistance), center.x - rect.left, center.y - rect.top);
      }
      pinchDistance = distance;
    } else if (dragPoint) {
      if (Math.hypot(event.clientX - dragPoint.x, event.clientY - dragPoint.y) > 3) movedPointer = true;
      if (dragPoint.pan) pan(event.clientX - previous.x, event.clientY - previous.y);
      else rotate(event.clientX - previous.x, event.clientY - previous.y);
    }
  });
  const endPointer = (event) => {
    pointers.delete(event.pointerId);
    pinchDistance = 0;
    pinchCenter = null;
    dragPoint = pointers.size ? { ...pointers.values().next().value, pan: panMode } : null;
  };
  listen(canvas, "pointerup", endPointer);
  listen(canvas, "pointercancel", endPointer);
  listen(canvas, "wheel", (event) => {
    event.preventDefault();
    const rect = canvas.getBoundingClientRect();
    const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? 400 : 1;
    // A trackpad pinch arrives as ctrl+wheel with much smaller deltas.
    const delta = Math.max(-240, Math.min(240, event.deltaY * unit)) * (event.ctrlKey ? 0.01 : 0.0012);
    setZoom(zoom * Math.exp(-delta), event.clientX - rect.left, event.clientY - rect.top);
  }, { passive: false });
  listen(canvas, "contextmenu", (event) => event.preventDefault());
  listen(canvas, "click", (event) => {
    if (movedPointer) {
      movedPointer = false;
      return;
    }
    if (typeof onSelect !== "function") return;
    const rect = canvas.getBoundingClientRect();
    const x = event.clientX - rect.left;
    const y = event.clientY - rect.top;
    const label = showLabels && labelHits.find(({ left, right, top, bottom }) => x >= left && x <= right && y >= top && y <= bottom);
    if (label) {
      onSelect(label.box);
      return;
    }
    onSelect(boxAt(x, y));
  });
  listen(canvas, "keydown", (event) => {
    if (event.shiftKey && event.key === "ArrowLeft") pan(24, 0);
    else if (event.shiftKey && event.key === "ArrowRight") pan(-24, 0);
    else if (event.shiftKey && event.key === "ArrowUp") pan(0, 24);
    else if (event.shiftKey && event.key === "ArrowDown") pan(0, -24);
    else if (event.key === "ArrowLeft") rotate(-12, 0);
    else if (event.key === "ArrowRight") rotate(12, 0);
    else if (event.key === "ArrowUp") rotate(0, -12);
    else if (event.key === "ArrowDown") rotate(0, 12);
    else if (event.key === "+" || event.key === "=") setZoom(zoom * 1.12);
    else if (event.key === "-") setZoom(zoom / 1.12);
    else if (event.key === "0") reset();
    else if (event.key === "Escape" && selectedBoxId !== null && hits.some((hit) => String(hit.box.id) === selectedBoxId)) {
      selectedBoxId = null;
      if (typeof onSelect === "function") onSelect(null);
      requestRender();
    } else return;
    event.preventDefault();
  });

  const observer = typeof ResizeObserver === "function" ? new ResizeObserver(resize) : null;
  observer?.observe(canvas);
  if (!observer) listen(window, "resize", resize);
  canvas.tabIndex = canvas.tabIndex >= 0 ? canvas.tabIndex : 0;
  canvas.setAttribute("role", "img");
  canvas.setAttribute("aria-label", "Interactive 3D cargo layout. Drag to rotate, use the pan control or right mouse button to pan, scroll or pinch to zoom, move two fingers to pan, use arrow keys to rotate, Shift plus arrow keys to pan, plus and minus to zoom, and zero to reset.");
  canvas.style.touchAction = "none";
  resize();
  if (document.fonts) {
    // Canvas text does not make the page fetch a webfont by itself.
    Promise.allSettled([LABEL_FONT, BOX_FONT, QUIET_FONT].map((font) => document.fonts.load(font))).then(requestRender);
    document.fonts.ready.then(requestRender);
  }

  return {
    setScene,
    setSelectedBox,
    setShowLabels,
    setFocusedGrids,
    setInsets,
    rotate,
    zoom: (factor) => setZoom(zoom * number(factor, 1)),
    setZoom,
    pan,
    setPanMode(enabled) { panMode = Boolean(enabled); },
    reset,
    destroy() {
      destroyed = true;
      if (frame) cancelAnimationFrame(frame);
      observer?.disconnect();
      listeners.forEach((remove) => remove());
    },
  };
}

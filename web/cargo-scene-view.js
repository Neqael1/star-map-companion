const CARGO_SCENE_COLORS = Object.freeze({
  grid: "#466274",
});
const CARGO_STATUS_COLORS = Object.freeze({
  load: "#43f5d6",
  unload: "#ffc05c",
  aboard: "#b3cee1",
  planned: "#c0aaff",
});
const LABEL_OFFSETS = [
  [0, 0], [1, 0], [-1, 0], [0, -1], [0, 1], [1, -1], [-1, -1], [1, 1], [-1, 1],
  [2, 0], [-2, 0], [0, -2], [0, 2],
];

const number = (value, fallback = 0) => Number.isFinite(Number(value)) ? Number(value) : fallback;
const point = (value) => Array.isArray(value)
  ? { x: number(value[0]), y: number(value[1]), z: number(value[2]) }
  : { x: number(value?.x), y: number(value?.y), z: number(value?.z) };

const IDENTITY_AXES = { x: [1, 0, 0], y: [0, 1, 0], z: [0, 0, 1] };
// Hull depth bands, far to near: nearer creases are brighter.
const HULL_FILLS = [0.035, 0.05, 0.07];
const HULL_STROKES = [0.2, 0.38, 0.62];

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
  let yaw = -0.66;
  let pitch = 0.58;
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

  function viewTransform() {
    const points = [];
    for (const grid of visibleGrids()) points.push(...corners(grid.position, grid.dimensions, grid.axes));
    for (const box of scene.boxes || []) points.push(...corners(box.position, box.dimensions, box.axes));
    if (!points.length) points.push({ x: -5, y: -1, z: -10 }, { x: 5, y: 3, z: 10 });
    let centerX, centerY, scale;
    let minZoom = 0.35;
    const bounds = (values) => [Math.min(...values), Math.max(...values)];
    const middle = (values) => bounds(values).reduce((a, b) => a + b) / 2;
    const center = { x: middle(points.map((p) => p.x)), y: middle(points.map((p) => p.y)), z: middle(points.map((p) => p.z)) };
    const projected = points.map(camera);
    if (hull && focusedGridIds === null) {
      // Frame the cargo, not the far larger hull, at a scale that holds steady while rotating.
      const radius = Math.max(1, ...points.map((p) => Math.hypot(p.x - center.x, p.y - center.y, p.z - center.z)));
      ({ x: centerX, y: centerY } = camera(center));
      scale = Math.min(width, height) / (2 * radius) * 0.9;
    } else {
      const [minX, maxX] = bounds(projected.map((p) => p.x));
      const [minY, maxY] = bounds(projected.map((p) => p.y));
      scale = Math.min(width / Math.max(1, maxX - minX), height / Math.max(1, maxY - minY)) * 0.76;
      centerX = (minX + maxX) / 2;
      centerY = (minY + maxY) / 2;
    }
    if (hull) {
      // Zooming all the way out must fit the whole hull, whichever way it is turned.
      const at = camera(center);
      let reach = 1;
      for (let i = 0; i < hull.vertices.length; i += 3) {
        reach = Math.max(reach, Math.hypot(hull.vertices[i] - center.x, hull.vertices[i + 1] - center.y, hull.vertices[i + 2] - center.z));
      }
      const offset = Math.hypot(at.x - centerX, at.y - centerY);
      minZoom = Math.min(minZoom, Math.min(width, height) / (2 * (reach + offset)) * 0.95 / Math.max(0.01, scale));
    }
    scale = Math.max(0.01, scale * zoom);
    const originX = width / 2 + panX - centerX * scale;
    const originY = height / 2 + panY + centerY * scale;
    const project = (value) => {
      const p = camera(value);
      return { x: originX + p.x * scale, y: originY - p.y * scale, depth: p.depth };
    };
    return { project, scale, originX, originY, minZoom };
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
  function renderHull({ scale, originX, originY }) {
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
    const strength = focusedGridIds === null ? 1 : 0.45;
    context.fillStyle = "#59b4dc";
    context.strokeStyle = "#78c3e6";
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

  function renderBox(box, project, faceQueue, labels) {
    const pts = corners(box.position, box.dimensions, box.axes).map(project);
    const faces = [
      [0, 1, 2, 3], [4, 5, 6, 7], [0, 1, 5, 4],
      [3, 2, 6, 7], [0, 3, 7, 4], [1, 2, 6, 5],
    ].map((indices) => ({ points: indices.map((index) => pts[index]), depth: indices.reduce((sum, index) => sum + pts[index].depth, 0) / 4 }));
    const statusColor = CARGO_STATUS_COLORS[box.kind] || CARGO_STATUS_COLORS.aboard;
    const color = box.color || statusColor;
    const selected = String(box.id) === selectedBoxId;
    const nearDepth = Math.max(...faces.map((face) => face.depth));
    for (const face of faces) faceQueue.push({
      ...face, box, color, statusColor, selected, alpha: face.depth === nearDepth ? 0.55 : 0.24,
    });
    hits.push({ box, polygons: faces.map((face) => face.points) });
    if (!showLabels) return;

    const center = {
      x: pts.reduce((sum, value) => sum + value.x, 0) / pts.length,
      y: pts.reduce((sum, value) => sum + value.y, 0) / pts.length,
    };
    const minX = Math.min(...pts.map((p) => p.x));
    const maxX = Math.max(...pts.map((p) => p.x));
    const minY = Math.min(...pts.map((p) => p.y));
    const maxY = Math.max(...pts.map((p) => p.y));
    const projectedWidth = maxX - minX;
    const projectedHeight = maxY - minY;
    if (maxX < 0 || minX > width || maxY < 0 || minY > height) return;
    if (!selected && (projectedWidth < 32 || projectedHeight < 18)) return;
    context.font = "600 11px system-ui, sans-serif";
    context.textAlign = "center";
    context.textBaseline = "middle";
    const availableWidth = Math.min(Math.max(projectedWidth - 8, box.commodity ? 78 : 38), width * 0.42);
    const label = [box.commodity && box.label && box.commodity + " · " + box.label, box.commodity]
      .find((text) => text && context.measureText(text).width + 10 <= availableWidth)
      || String(box.label || box.id || "Cargo");
    const labelWidth = Math.min(availableWidth, context.measureText(label).width + 10);
    labels.push({ box, text: label, width: labelWidth, center, depth: nearDepth, selected });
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
      context.setLineDash(face.box.kind === "unload" ? [4, 2] : face.box.kind === "planned" ? [2, 2] : []);
      context.lineWidth = face.selected ? 1.8 : 1.1;
      context.stroke();
    }
    context.globalAlpha = 1;
  }

  function renderLabels(labels) {
    for (const entry of labels.sort((a, b) => Number(b.selected) - Number(a.selected) || b.depth - a.depth)) {
      const { center, width: labelWidth } = entry;
      let rect;
      for (const [column, row] of LABEL_OFFSETS) {
        const x = Math.max(labelWidth / 2 + 3, Math.min(width - labelWidth / 2 - 3, center.x + column * (labelWidth + 5)));
        const y = Math.max(13, Math.min(height - 13, center.y + row * 23));
        const candidate = { left: x - labelWidth / 2, right: x + labelWidth / 2, top: y - 9, bottom: y + 9, x, y };
        if (!labelHits.some((other) => candidate.left < other.right && candidate.right > other.left && candidate.top < other.bottom && candidate.bottom > other.top)) {
          rect = candidate;
          break;
        }
      }
      if (!rect) continue;
      labelHits.push({ ...rect, box: entry.box });
      if (Math.hypot(rect.x - center.x, rect.y - center.y) > 2) {
        line(center, rect, entry.selected ? "#efffff" : "#a9c4d2", 0.8, 0.75);
      }
      context.fillStyle = "rgba(5, 14, 23, .91)";
      context.fillRect(rect.left, rect.top, rect.right - rect.left, 18);
      context.fillStyle = "#eff9ff";
      context.font = "600 11px system-ui, sans-serif";
      context.textAlign = "center";
      context.textBaseline = "middle";
      context.fillText(entry.text, rect.x, rect.y, rect.right - rect.left - 6);
    }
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

  function render() {
    frame = 0;
    if (destroyed) return;
    context.setTransform(pixelRatio, 0, 0, pixelRatio, 0, 0);
    context.clearRect(0, 0, width, height);
    hits = [];
    labelHits = [];
    const view = viewTransform();
    const { project } = view;
    if (hull) renderHull(view);

    for (const grid of visibleGrids()) {
      const pts = corners(grid.position, grid.dimensions, grid.axes).map(project);
      const edges = [[0,1],[1,2],[2,3],[3,0],[4,5],[5,6],[6,7],[7,4],[0,4],[1,5],[2,6],[3,7]];
      for (const [a, b] of edges) line(pts[a], pts[b], CARGO_SCENE_COLORS.grid, 1, 0.65, [3, 4]);
      const w = Math.max(0, Math.floor(number(grid.dimensions?.width)));
      const l = Math.max(0, Math.floor(number(grid.dimensions?.length)));
      if (w * l <= 900) {
        const floor = (x, z) => project(cellPoint(grid.position, grid.axes, x, 0, z));
        for (let x = 0; x <= w; x++) line(floor(x, 0), floor(x, l), CARGO_SCENE_COLORS.grid, 0.65, 0.22);
        for (let z = 0; z <= l; z++) line(floor(0, z), floor(w, z), CARGO_SCENE_COLORS.grid, 0.65, 0.22);
      }
    }

    for (const label of scene.ship?.labels || []) {
      const at = project(point(label.position));
      context.beginPath();
      context.arc(at.x, at.y, 2.5, 0, Math.PI * 2);
      context.fillStyle = "#92aabd";
      context.fill();
      context.font = "10px system-ui, sans-serif";
      context.textAlign = "center";
      context.textBaseline = "bottom";
      context.fillStyle = "rgba(219, 235, 247, .76)";
      context.fillText(String(label.name || ""), at.x, at.y - 4, 105);
    }

    const faces = [];
    const labels = [];
    const boxes = scene.boxes || [];
    for (const box of boxes) renderBox(box, project, faces, labels);
    renderFaces(faces);
    renderLabels(labels);
    if (selectedBoxId !== null) {
      const selected = hits.find((hit) => String(hit.box.id) === selectedBoxId);
      if (selected) {
        context.save();
        context.strokeStyle = "#f5ffff";
        context.lineWidth = 3;
        context.shadowColor = "#62f5ff";
        context.shadowBlur = 10;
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

    context.fillStyle = "rgba(211, 230, 243, .68)";
    context.font = "11px system-ui, sans-serif";
    context.textAlign = "left";
    context.textBaseline = "top";
    context.fillText(String(scene.ship?.name || "Cargo bay"), 10, 9);
  }

  function resize() {
    const rect = canvas.getBoundingClientRect();
    width = Math.max(1, rect.width || canvas.clientWidth || 320);
    height = Math.max(1, rect.height || canvas.clientHeight || 220);
    pixelRatio = Math.min(2, window.devicePixelRatio || 1);
    canvas.width = Math.round(width * pixelRatio);
    canvas.height = Math.round(height * pixelRatio);
    requestRender();
  }

  function setScene(next) {
    scene = next && typeof next === "object" ? next : { ship: { name: "Cargo bay" }, grids: [], boxes: [] };
    if (scene.hull !== hull?.source) hull = prepareHull(scene.hull);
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
    yaw += number(dx) * 0.009;
    pitch = Math.max(-1.35, Math.min(1.35, pitch + number(dy) * 0.009));
    requestRender();
  }

  function setZoom(next, x = width / 2, y = height / 2) {
    const clamped = Math.max(Math.min(zoom, viewTransform().minZoom), Math.min(4, next));
    const ratio = clamped / zoom;
    panX = x - width / 2 + (width / 2 + panX - x) * ratio;
    panY = y - height / 2 + (height / 2 + panY - y) * ratio;
    zoom = clamped;
    requestRender();
  }

  function pan(dx, dy) {
    panX += number(dx);
    panY += number(dy);
    requestRender();
  }

  function reset() {
    yaw = focusedGridIds === null ? -0.66 : -0.78;
    pitch = focusedGridIds === null ? 0.58 : 0.82;
    zoom = 1;
    panX = 0;
    panY = 0;
    requestRender();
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
    setZoom(zoom * Math.exp(-event.deltaY * 0.001), event.clientX - rect.left, event.clientY - rect.top);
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
    let nearest = -Infinity;
    let selected = null;
    for (const { box, polygons } of hits) {
      const depth = Math.max(...polygons.map((polygon) => depthAt(x, y, polygon)));
      if (depth > nearest) {
        nearest = depth;
        selected = box;
      }
    }
    onSelect(selected);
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

  return {
    setScene,
    setSelectedBox,
    setShowLabels,
    setFocusedGrids,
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

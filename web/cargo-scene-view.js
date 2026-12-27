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

function corners(position, dimensions) {
  const p = point(position);
  const d = dimensions || {};
  const x0 = p.x, y0 = p.y, z0 = p.z;
  const x1 = x0 + Math.max(0.01, number(d.width, 1));
  const y1 = y0 + Math.max(0.01, number(d.height, 1));
  const z1 = z0 + Math.max(0.01, number(d.length, 1));
  return [
    { x: x0, y: y0, z: z0 }, { x: x1, y: y0, z: z0 },
    { x: x1, y: y1, z: z0 }, { x: x0, y: y1, z: z0 },
    { x: x0, y: y0, z: z1 }, { x: x1, y: y0, z: z1 },
    { x: x1, y: y1, z: z1 }, { x: x0, y: y1, z: z1 },
  ];
}

function buildHologram(pieces = []) {
  const vertices = [];
  const faces = [];
  for (const { rings, accent } of pieces) {
    const sides = rings[0].length;
    const start = vertices.length;
    vertices.push(...rings.flatMap((ring) => ring.map(point)));
    const first = rings[0].map((_, i) => start + i);
    const last = (rings.length - 1) * sides;
    faces.push({ indices: first, accent }, { indices: first.map((i) => i + last), accent });
    for (let ring = 0; ring < rings.length - 1; ring++) {
      for (let side = 0; side < sides; side++) {
        const a = start + ring * sides + side;
        const b = start + ring * sides + (side + 1) % sides;
        faces.push({ indices: [a, b, b + sides, a + sides], accent });
      }
    }
  }
  return { vertices, faces };
}

/**
 * Create an interactive, dependency-free 3D cargo bay view.
 * Coordinates use ship-local cargo-grid units: x across, y up, z along the ship.
 * `setScene` takes `{ ship: { name, hologram? }, grids, boxes }`; each grid and box has
 * `{ id, name?, position, dimensions }`, and boxes also have `kind` (load,
 * unload, or aboard), `label`, and optional `detail`.
 */
export function createCargoSceneView(canvas, { onSelect } = {}) {
  if (!(canvas instanceof HTMLCanvasElement)) throw new TypeError("A canvas element is required");
  const context = canvas.getContext("2d", { alpha: true });
  if (!context) throw new Error("Canvas 2D is unavailable");

  let scene = { ship: { name: "Cargo bay" }, grids: [], boxes: [] };
  let hull = buildHologram();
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

  function camera(p) {
    const cy = Math.cos(yaw), sy = Math.sin(yaw);
    const cp = Math.cos(pitch), sp = Math.sin(pitch);
    const horizontal = p.x * cy - p.z * sy;
    const depth = p.x * sy + p.z * cy;
    return { x: horizontal, y: p.y * cp - depth * sp, depth: p.y * sp + depth * cp };
  }

  function allPoints() {
    const result = [];
    for (const grid of visibleGrids()) result.push(...corners(grid.position, grid.dimensions));
    for (const box of scene.boxes || []) result.push(...corners(box.position, box.dimensions));
    if (focusedGridIds === null) result.push(...hull.vertices);
    if (!result.length) result.push({ x: -5, y: -1, z: -10 }, { x: 5, y: 3, z: 10 });
    return result.map(camera);
  }

  function visibleGrids() {
    const grids = scene.grids || [];
    return focusedGridIds === null ? grids : grids.filter((grid) => focusedGridIds.has(String(grid.id)));
  }

  function viewTransform() {
    const projected = allPoints();
    const minX = Math.min(...projected.map((p) => p.x));
    const maxX = Math.max(...projected.map((p) => p.x));
    const minY = Math.min(...projected.map((p) => p.y));
    const maxY = Math.max(...projected.map((p) => p.y));
    const spanX = Math.max(1, maxX - minX);
    const spanY = Math.max(1, maxY - minY);
    const scale = Math.max(0.01, Math.min(width / spanX, height / spanY) * 0.76 * zoom);
    const centerX = (minX + maxX) / 2;
    const centerY = (minY + maxY) / 2;
    return (value) => {
      const p = camera(value);
      return { x: width / 2 + panX + (p.x - centerX) * scale, y: height / 2 + panY - (p.y - centerY) * scale, depth: p.depth };
    };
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

  function renderHologram(project) {
    const vertices = hull.vertices.map(project);
    const faces = hull.faces.map(({ indices, accent }) => {
      const points = indices.map((index) => vertices[index]);
      const depth = points.reduce((sum, p) => sum + p.depth, 0) / points.length;
      return { points, depth, accent };
    }).sort((a, b) => b.depth - a.depth);
    context.save();
    context.lineWidth = 0.85;
    context.lineJoin = "round";
    for (const { points, accent } of faces) {
      context.beginPath();
      context.moveTo(points[0].x, points[0].y);
      for (const p of points.slice(1)) context.lineTo(p.x, p.y);
      context.closePath();
      context.fillStyle = accent ? "rgba(60, 182, 221, .15)" : "rgba(69, 143, 179, .10)";
      context.strokeStyle = accent ? "rgba(120, 207, 237, .44)" : "rgba(109, 169, 201, .31)";
      context.fill();
      context.stroke();
    }
    context.restore();
  }

  function renderBox(box, project, faceQueue, labels) {
    const pts = corners(box.position, box.dimensions).map(project);
    const faces = [
      [0, 1, 2, 3], [4, 5, 6, 7], [0, 1, 5, 4],
      [3, 2, 6, 7], [0, 3, 7, 4], [1, 2, 6, 5],
    ].map((indices) => ({ points: indices.map((index) => pts[index]), depth: indices.reduce((sum, index) => sum + pts[index].depth, 0) / 4 }));
    const statusColor = CARGO_STATUS_COLORS[box.kind] || CARGO_STATUS_COLORS.aboard;
    const color = box.color || statusColor;
    const selected = String(box.id) === selectedBoxId;
    const nearDepth = Math.min(...faces.map((face) => face.depth));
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
    faces.sort((a, b) => b.depth - a.depth);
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
    for (const entry of labels.sort((a, b) => Number(b.selected) - Number(a.selected) || a.depth - b.depth)) {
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
    if (Math.abs(determinant) < 1e-8 || !pointInPolygon(x, y, polygon)) return Infinity;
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
    const project = viewTransform();
    renderHologram(project);

    for (const grid of visibleGrids()) {
      const pts = corners(grid.position, grid.dimensions).map(project);
      const edges = [[0,1],[1,2],[2,3],[3,0],[4,5],[5,6],[6,7],[7,4],[0,4],[1,5],[2,6],[3,7]];
      for (const [a, b] of edges) line(pts[a], pts[b], CARGO_SCENE_COLORS.grid, 1, 0.65, [3, 4]);
      const origin = point(grid.position);
      const w = Math.max(0, Math.floor(number(grid.dimensions?.width)));
      const l = Math.max(0, Math.floor(number(grid.dimensions?.length)));
      if (w * l <= 900) {
        const floorY = origin.y;
        for (let x = 0; x <= w; x++) line(project({ x: origin.x + x, y: floorY, z: origin.z }), project({ x: origin.x + x, y: floorY, z: origin.z + l }), CARGO_SCENE_COLORS.grid, 0.65, 0.22);
        for (let z = 0; z <= l; z++) line(project({ x: origin.x, y: floorY, z: origin.z + z }), project({ x: origin.x + w, y: floorY, z: origin.z + z }), CARGO_SCENE_COLORS.grid, 0.65, 0.22);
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
    const previousHologram = scene.ship?.hologram;
    scene = next && typeof next === "object" ? next : { ship: { name: "Cargo bay" }, grids: [], boxes: [] };
    if (scene.ship?.hologram !== previousHologram) hull = buildHologram(scene.ship?.hologram);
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
    const clamped = Math.max(0.35, Math.min(4, next));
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
    let nearest = Infinity;
    let selected = null;
    for (const { box, polygons } of hits) {
      const depth = Math.min(...polygons.map((polygon) => depthAt(x, y, polygon)));
      if (depth < nearest) {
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

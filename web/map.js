const WIDTH = 1000;
const HEIGHT = 620;
const COLORS = {
  background: "#06121c",
  grid: "rgba(104, 181, 196, 0.10)",
  orbit: "rgba(83, 163, 181, 0.22)",
  route: "#60f0d5",
  node: "#abc9d0",
  selected: "#ffd58a",
  text: "#e0f3f2",
  muted: "#8baab4",
};

// Schematic body positions in the same chart space as the ports.
const BODIES = {
  Stanton: [
    { id: "hurston", radius: 25, light: "#baa16b", dark: "#3e3523" },
    { id: "crusader", radius: 34, light: "#c7bbd5", dark: "#433954", bands: true },
    { id: "arccorp", radius: 24, light: "#da806f", dark: "#4a2425" },
    { id: "microtech", radius: 28, light: "#a6d1e5", dark: "#284253" },
    { id: "daymar", radius: 13, light: "#d6b896", dark: "#614532" },
  ],
  Pyro: [
    { id: "pyro-i", radius: 16, light: "#bfa395", dark: "#513a2e" },
    { id: "monox", radius: 23, light: "#c8a17b", dark: "#5e3028" },
    { id: "bloom", radius: 27, light: "#92b890", dark: "#263b32" },
    { id: "pyro-iv", radius: 15, light: "#bc9f82", dark: "#513e33" },
    { id: "ignis", radius: 11, light: "#d59579", dark: "#5f342c" },
    { id: "pyro-v", radius: 33, light: "#d4aaa0", dark: "#58353a", bands: true },
    { id: "terminus", radius: 22, light: "#b2b5c3", dark: "#353747" },
  ],
  Nyx: [
    { id: "delamar", radius: 20, light: "#ada59a", dark: "#3d3837" },
    { id: "nyx-i", radius: 26, light: "#8fada4", dark: "#294039" },
  ],
};

function seededNoise(index) {
  const value = Math.sin(index * 127.1 + 311.7) * 43758.5453;
  return value - Math.floor(value);
}

export function createMap(canvas, onSelect) {
  const context = canvas.getContext("2d");
  let current = {};
  let pixelRatio = 1;
  let hit;
  let camera = { x: 0, y: 0, zoom: 1 };
  let drag;

  function resize() {
    const bounds = canvas.getBoundingClientRect();
    pixelRatio = Math.min(window.devicePixelRatio || 1, 2);
    canvas.width = Math.max(1, Math.round(bounds.width * pixelRatio));
    canvas.height = Math.max(1, Math.round(bounds.height * pixelRatio));
    render(current);
  }

  function position(location) {
    const isOverview = current.view === "all";
    return {
      x: isOverview ? location.overview_x : location.x,
      y: isOverview ? location.overview_y : location.y,
    };
  }

  function render(data = {}) {
    if (data.view !== current.view) camera = { x: 0, y: 0, zoom: 1 };
    current = data;
    const bounds = canvas.getBoundingClientRect();
    const width = bounds.width;
    const height = bounds.height;
    if (!width || !height) return;

    context.setTransform(pixelRatio, 0, 0, pixelRatio, 0, 0);
    context.clearRect(0, 0, width, height);
    context.fillStyle = COLORS.background;
    context.fillRect(0, 0, width, height);
    const wash = context.createRadialGradient(width * 0.5, height * 0.48, 20, width * 0.5, height * 0.48, width * 0.75);
    wash.addColorStop(0, "rgba(21, 64, 79, 0.32)");
    wash.addColorStop(1, "rgba(4, 13, 22, 0)");
    context.fillStyle = wash;
    context.fillRect(0, 0, width, height);

    const scale = Math.min(width / WIDTH, height / HEIGHT) * camera.zoom;
    const offsetX = (width - WIDTH * scale) / 2 + camera.x;
    const offsetY = (height - HEIGHT * scale) / 2 + camera.y;
    context.save();
    context.translate(offsetX, offsetY);
    context.scale(scale, scale);

    drawGrid();
    drawStars();

    const visible = (data.locations || []).filter(location =>
      data.view === "all" || location.system === data.view
    );
    const locations = new Map(visible.map(location => [location.id, location]));
    drawSystemFields(visible);
    const paintedBodies = new Map();
    for (const body of BODIES[data.view] ?? []) {
      const location = locations.get(body.id);
      if (!location) continue;
      paintedBodies.set(body.id, body.radius);
      drawBody({ ...body, ...position(location), name: location.name });
    }
    drawJumpLanes(data.edges || [], locations);
    drawRoute(data.stops || [], locations);
    drawNodes(visible, data.selected, data.stops || [], paintedBodies, scale);
    drawFrame();

    context.restore();
    hit = { visible, scale, offsetX, offsetY };
  }

  function drawSystemFields(visible) {
    if (!visible.length) return;
    const systems = current.view === "all" ? [
      { name: "STANTON", x: 250, y: 320, rx: 145, ry: 105 },
      { name: "PYRO", x: 700, y: 225, rx: 145, ry: 105 },
      { name: "NYX", x: 660, y: 490, rx: 125, ry: 95 },
    ] : (() => {
      const points = visible.map(position);
      const left = Math.min(...points.map(point => point.x));
      const right = Math.max(...points.map(point => point.x));
      const top = Math.min(...points.map(point => point.y));
      const bottom = Math.max(...points.map(point => point.y));
      return [{ name: current.view?.toUpperCase() || "SYSTEM", x: (left + right) / 2, y: (top + bottom) / 2,
        rx: Math.max(180, (right - left) / 2 + 90), ry: Math.max(130, (bottom - top) / 2 + 65) }];
    })();

    for (const system of systems) {
      context.save();
      context.translate(system.x, system.y);
      context.strokeStyle = COLORS.orbit;
      context.lineWidth = 1.3;
      for (const [x, y, start, end] of [
        [system.rx, system.ry, Math.PI * 0.08, Math.PI * 1.82],
        [system.rx * 0.68, system.ry * 0.68, Math.PI * 0.14, Math.PI * 1.75],
        [system.rx * 0.38, system.ry * 0.38, Math.PI * 0.2, Math.PI * 1.68],
      ]) {
        context.beginPath();
        context.ellipse(0, 0, x, y, -0.18, start, end);
        context.stroke();
      }
      context.setLineDash([2, 9]);
      context.strokeStyle = "rgba(116, 192, 201, 0.12)";
      context.beginPath();
      context.moveTo(-system.rx * 1.15, 0);
      context.lineTo(system.rx * 1.15, 0);
      context.moveTo(0, -system.ry * 1.2);
      context.lineTo(0, system.ry * 1.2);
      context.stroke();
      context.setLineDash([]);
      drawStarGlyph(0, 0, current.view === "all" ? 10 : 15);
      context.restore();

      context.font = "600 14px ui-monospace, monospace";
      context.textAlign = "center";
      context.fillStyle = COLORS.muted;
      context.fillText(system.name, system.x, system.y - system.ry - 18);
    }
    context.textAlign = "left";
  }

  function drawStarGlyph(x, y, radius) {
    const glow = context.createRadialGradient(x, y, 1, x, y, radius * 3.4);
    glow.addColorStop(0, "rgba(128, 245, 226, 0.38)");
    glow.addColorStop(1, "rgba(128, 245, 226, 0)");
    context.fillStyle = glow;
    context.beginPath();
    context.arc(x, y, radius * 3.4, 0, Math.PI * 2);
    context.fill();
    context.strokeStyle = "rgba(164, 251, 233, 0.9)";
    context.lineWidth = 1.6;
    context.beginPath();
    context.moveTo(x - radius, y);
    context.lineTo(x + radius, y);
    context.moveTo(x, y - radius);
    context.lineTo(x, y + radius);
    context.stroke();
    context.fillStyle = "#d9fff2";
    context.beginPath();
    context.arc(x, y, 2.4, 0, Math.PI * 2);
    context.fill();
  }

  function drawBody({ name, x, y, radius, light, dark, bands }) {
    context.save();
    context.translate(x, y);
    context.lineWidth = 1;
    context.strokeStyle = "rgba(126, 204, 221, 0.27)";
    context.beginPath();
    context.ellipse(0, 0, radius * 1.55, radius * 0.69, -0.24, 0, Math.PI * 2);
    context.stroke();

    const shade = context.createRadialGradient(-radius * 0.44, -radius * 0.44, 1, 0, 0, radius);
    shade.addColorStop(0, light);
    shade.addColorStop(0.68, dark);
    shade.addColorStop(1, "#0a1721");
    context.beginPath();
    context.arc(0, 0, radius, 0, Math.PI * 2);
    context.fillStyle = shade;
    context.fill();
    context.strokeStyle = light + "76";
    context.stroke();
    if (bands) {
      context.save();
      context.clip();
      context.rotate(-0.24);
      context.fillStyle = light + "2f";
      for (let y = -radius; y < radius; y += radius / 4) {
        context.fillRect(-radius, y, 2 * radius, radius / 10);
      }
      context.restore();
    }
    context.font = "600 13px ui-monospace, monospace";
    context.textAlign = "center";
    context.textBaseline = "top";
    context.fillStyle = light;
    context.fillText(name, 0, radius + 9);
    context.restore();
  }

  function drawGrid() {
    context.strokeStyle = COLORS.grid;
    context.lineWidth = 1;
    for (let x = 40; x < WIDTH; x += 80) {
      context.beginPath();
      context.moveTo(x, 26);
      context.lineTo(x, HEIGHT - 26);
      context.stroke();
    }
    for (let y = 30; y < HEIGHT; y += 80) {
      context.beginPath();
      context.moveTo(26, y);
      context.lineTo(WIDTH - 26, y);
      context.stroke();
    }
  }

  function drawFrame() {
    context.save();
    context.strokeStyle = "rgba(96, 184, 199, 0.2)";
    context.lineWidth = 1;
    for (let x = 26; x < WIDTH - 26; x += 20) {
      const major = (x - 26) % 100 === 0;
      context.beginPath();
      context.moveTo(x, 0);
      context.lineTo(x, major ? 12 : 6);
      context.moveTo(x, HEIGHT);
      context.lineTo(x, HEIGHT - (major ? 12 : 6));
      context.stroke();
    }
    for (let y = 26; y < HEIGHT - 26; y += 20) {
      const major = (y - 26) % 100 === 0;
      context.beginPath();
      context.moveTo(0, y);
      context.lineTo(major ? 12 : 6, y);
      context.moveTo(WIDTH, y);
      context.lineTo(WIDTH - (major ? 12 : 6), y);
      context.stroke();
    }
    context.restore();
  }

  function drawStars() {
    for (let index = 0; index < 100; index += 1) {
      const x = seededNoise(index) * WIDTH;
      const y = seededNoise(index + 151) * HEIGHT;
      const radius = 0.7 + seededNoise(index + 303) * 1.2;
      context.fillStyle = `rgba(169, 207, 214, ${0.16 + seededNoise(index + 407) * 0.28})`;
      context.beginPath();
      context.arc(x, y, radius, 0, Math.PI * 2);
      context.fill();
    }
  }

  function drawJumpLanes(edges, locations) {
    context.lineWidth = 1.5;
    context.setLineDash([7, 6]);
    context.strokeStyle = "rgba(255, 213, 138, 0.47)";
    for (const edge of edges) {
      const from = locations.get(edge.from);
      const to = locations.get(edge.to);
      if (!from || !to || from.system === to.system) continue;
      const a = position(from);
      const b = position(to);
      context.beginPath();
      context.moveTo(a.x, a.y);
      context.lineTo(b.x, b.y);
      context.stroke();
    }
    context.setLineDash([]);
  }

  function drawRoute(stops, locations) {
    const segments = [];
    const sharedPaths = new Map();
    for (const { number, path } of stops) {
      for (let index = 1; index < path.length; index += 1) {
        const from = locations.get(path[index - 1]);
        const to = locations.get(path[index]);
        if (!from || !to || from.id === to.id) continue;
        const forward = from.id < to.id;
        const key = forward ? from.id + "/" + to.id : to.id + "/" + from.id;
        const shared = sharedPaths.get(key) ?? [];
        const segment = { from, to, number, forward, shared, offsetIndex: shared.length };
        shared.push(segment);
        sharedPaths.set(key, shared);
        segments.push(segment);
      }
    }

    context.save();
    context.lineCap = "round";
    context.lineJoin = "round";
    for (const segment of segments.reverse()) drawRouteSegment(segment);
    context.restore();
  }

  function drawRouteSegment({ from, to, number, forward, shared, offsetIndex }) {
    const a = position(from);
    const b = position(to);
    const length = Math.hypot(b.x - a.x, b.y - a.y);
    if (!length) return;
    const dx = (b.x - a.x) / length;
    const dy = (b.y - a.y) / length;
    const middleX = (a.x + b.x) / 2;
    const middleY = (a.y + b.y) / 2;
    const bend = shared.length === 1 ? 0 :
      (offsetIndex / (shared.length - 1) - 0.5) * Math.min(length / 2, shared.length * 14, 72) *
      (forward ? 1 : -1);
    const controlX = middleX - dy * bend;
    const controlY = middleY + dx * bend;
    const isJump = from.system !== to.system;
    const isNext = number === (current.nextVisit ?? 1);
    const color = isJump ? COLORS.selected : isNext ? "#b7ffef" : COLORS.route;

    context.strokeStyle = color;
    context.lineWidth = isNext ? 3.6 : 2.6;
    context.globalAlpha = isNext ? 1 : 0.83;
    context.setLineDash(isJump ? [8, 5] : []);
    context.beginPath();
    context.moveTo(a.x, a.y);
    context.quadraticCurveTo(controlX, controlY, b.x, b.y);
    context.stroke();
    context.setLineDash([]);

    if (length >= 18) {
      const x = (middleX + controlX) / 2;
      const y = (middleY + controlY) / 2;
      const depth = Math.min(9, length * 0.25);
      const halfWidth = depth * 0.55;
      context.beginPath();
      context.moveTo(x - dx * depth - dy * halfWidth, y - dy * depth + dx * halfWidth);
      context.lineTo(x, y);
      context.lineTo(x - dx * depth + dy * halfWidth, y - dy * depth - dx * halfWidth);
      context.lineWidth = 2.8;
      context.stroke();
    }
  }

  function drawNodes(locations, selected, stops, paintedBodies, scale) {
    const stopNumbers = new Map();
    for (const stop of stops) {
      const numbers = stopNumbers.get(stop.location) || [];
      numbers.push(stop.number);
      stopNumbers.set(stop.location, numbers);
    }

    const labels = [];
    const occupied = [];
    for (const location of locations) {
      const point = position(location);
      const isSelected = location.id === selected;
      const isStart = location.id === current.start;
      const paintedRadius = paintedBodies.get(location.id);
      if (paintedRadius) {
        if (isSelected || isStart) {
          context.strokeStyle = isSelected ? COLORS.selected : COLORS.route;
          context.lineWidth = 2;
          context.beginPath();
          context.arc(point.x, point.y, paintedRadius + 4, 0, Math.PI * 2);
          context.stroke();
        }
        occupied.push({
          x: point.x - paintedRadius, y: point.y - paintedRadius, width: paintedRadius * 2, height: paintedRadius * 2 + 22,
        });
        continue;
      }
      const hasStop = stopNumbers.has(location.id);
      const isGate = location.kind === "gate";
      const isOutpost = location.kind === "outpost";
      const isActive = isSelected || isStart || hasStop;
      const radius = isSelected || isStart ? 7.5 : isOutpost && !hasStop ? 3.5 : 5.5;
      context.fillStyle = isSelected || isGate ? COLORS.selected : (hasStop || isStart ? COLORS.route : COLORS.node);
      context.beginPath();
      if (isGate) {
        context.setLineDash([2, 2]);
        context.moveTo(point.x, point.y - radius);
        context.lineTo(point.x + radius, point.y);
        context.lineTo(point.x, point.y + radius);
        context.lineTo(point.x - radius, point.y);
        context.closePath();
      } else {
        context.arc(point.x, point.y, radius, 0, Math.PI * 2);
      }
      context.fill();
      context.strokeStyle = "rgba(5, 17, 25, 0.9)";
      context.lineWidth = 2;
      context.stroke();
      context.setLineDash([]);

      occupied.push({ x: point.x - radius - 2, y: point.y - radius - 2, width: 2 * radius + 4, height: 2 * radius + 4 });
      const overview = current.view === "all";
      const labelScale = isOutpost ? 0.82 : 0.48;
      if (isActive || (!overview && scale >= labelScale)) {
        const priority = isSelected ? 3 : isActive ? 2 : Number(!isOutpost);
        labels.push({ point, text: location.name, priority });
      }

      const numbers = stopNumbers.get(location.id);
      if (numbers?.length) occupied.push(drawStopBadge(point.x - 11, point.y + 12, numbers));
    }
    const fontSize = Math.max(13, 10 / scale);
    context.font = `${fontSize}px ui-monospace, SFMono-Regular, monospace`;
    context.strokeStyle = COLORS.background;
    context.lineWidth = 4;
    context.textBaseline = "middle";
    for (const { point, text, priority } of labels.sort((a, b) => b.priority - a.priority)) {
      const width = context.measureText(text).width + 6;
      const height = fontSize + 3;
      const candidates = [
        [point.x + 12, point.y - height - 3],
        [point.x - width - 12, point.y - height - 3],
        [point.x + 12, point.y + 4],
        [point.x - width - 12, point.y + 4],
        [point.x - width / 2, point.y - height - 12],
      ];
      const box = candidates.map(([x, y]) => ({ x, y, width, height })).find((box) =>
        box.x >= 4 && box.x + box.width <= WIDTH - 4 && box.y >= 4 &&
        !occupied.some((other) => overlaps(box, other)));
      if (!box) continue;
      occupied.push(box);
      const x = box.x + 3;
      const y = box.y + height / 2;
      context.fillStyle = priority === 3 ? "#fff0cf" : COLORS.text;
      context.strokeText(text, x, y);
      context.fillText(text, x, y);
    }
  }

  function overlaps(a, b) {
    return a.x < b.x + b.width && a.x + a.width > b.x &&
      a.y < b.y + b.height && a.y + a.height > b.y;
  }

  function drawStopBadge(x, y, numbers) {
    const label = numbers.join(" · ");
    context.font = "700 10px system-ui, sans-serif";
    const width = Math.max(18, context.measureText(label).width + 10);
    context.fillStyle = "#09242b";
    context.strokeStyle = COLORS.route;
    context.lineWidth = 1.5;
    context.beginPath();
    context.roundRect(x, y, width, 17, 8);
    context.fill();
    context.stroke();
    context.fillStyle = COLORS.route;
    context.textAlign = "center";
    context.textBaseline = "middle";
    context.fillText(label, x + width / 2, y + 8.5);
    context.textAlign = "left";
    return { x, y, width, height: 17 };
  }

  function handleClick(event) {
    if (!hit) return;
    const bounds = canvas.getBoundingClientRect();
    const x = (event.clientX - bounds.left - hit.offsetX) / hit.scale;
    const y = (event.clientY - bounds.top - hit.offsetY) / hit.scale;
    let closest;
    let distance = Math.max(22, 11 / hit.scale);
    for (const location of hit.visible) {
      const point = position(location);
      const candidate = Math.hypot(point.x - x, point.y - y);
      if (candidate < distance) {
        distance = candidate;
        closest = location;
      }
    }
    if (closest && !drag?.moved) onSelect?.(closest.id);
  }

  function handlePointerDown(event) {
    if (!event.isPrimary || event.button !== 0) return;
    drag = { id: event.pointerId, x: event.clientX, y: event.clientY, moved: false };
    canvas.setPointerCapture(event.pointerId);
  }

  function handlePointerMove(event) {
    if (!drag || drag.id !== event.pointerId) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    if (!drag.moved && Math.hypot(dx, dy) > 4) drag.moved = true;
    if (!drag.moved) return;
    camera.x += dx;
    camera.y += dy;
    drag.x = event.clientX;
    drag.y = event.clientY;
    render(current);
  }

  function handlePointerUp(event) {
    if (drag?.id === event.pointerId) {
      if (canvas.hasPointerCapture(event.pointerId)) canvas.releasePointerCapture(event.pointerId);
      const moved = drag.moved;
      drag = { id: -1, moved };
      setTimeout(() => { if (drag?.id === -1) drag = null; }, 0);
    }
  }

  function zoom(multiplier) {
    camera.zoom = Math.max(0.75, Math.min(3, camera.zoom * multiplier));
    render(current);
  }

  function resetView() {
    camera = { x: 0, y: 0, zoom: 1 };
    render(current);
  }

  function focus(locationId) {
    const location = hit?.visible.find(({ id }) => id === locationId);
    if (!location) return;
    const point = position(location);
    camera.x = (WIDTH / 2 - point.x) * hit.scale;
    camera.y = (HEIGHT / 2 - point.y) * hit.scale;
    render(current);
  }

  canvas.addEventListener("click", handleClick);
  canvas.addEventListener("pointerdown", handlePointerDown);
  canvas.addEventListener("pointermove", handlePointerMove);
  canvas.addEventListener("pointerup", handlePointerUp);
  canvas.addEventListener("pointercancel", handlePointerUp);
  canvas.addEventListener("wheel", event => {
    if (!event.ctrlKey) return;
    event.preventDefault();
    zoom(event.deltaY < 0 ? 1.12 : 1 / 1.12);
  }, { passive: false });
  const observer = new ResizeObserver(resize);
  observer.observe(canvas);
  resize();

  render.zoom = zoom;
  render.resetView = resetView;
  render.focus = focus;
  return render;
}

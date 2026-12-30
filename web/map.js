const COLORS = {
  background: "#11161b",
  line: "#2d3842",
  ink: "#edf1f3",
  muted: "#9aa9b4",
  jump: "#a7b4ff",
  outpost: "#465561",
  station: "#63747f",
  body: "#2a3640",
  bodyEdge: "#45545f",
  tag: "#222b34",
};
const FAMILY = 'Barlow, "Segoe UI", system-ui, sans-serif';
const CONDENSED = '"Barlow Condensed", Barlow, "Segoe UI", system-ui, sans-serif';
const FONTS = {
  strong: "600 14px " + FAMILY,
  label: "500 13px " + FAMILY,
  quiet: "400 12px " + FAMILY,
  system: "600 18px " + CONDENSED,
  number: "600 15px " + CONDENSED,
  member: "600 13px " + FAMILY,
};
// Schematic radius of the larger bodies, in chart units.
const BODY_RADII = {
  hurston: 25, crusader: 34, arccorp: 24, microtech: 28, daymar: 13,
  "pyro-i": 16, monox: 23, bloom: 27, "pyro-iv": 15, ignis: 11, "pyro-v": 33, terminus: 22,
  delamar: 20, "nyx-i": 26,
};
const MARKER = 22;
const TAG = { height: 20, icon: 10, pad: 7, longestName: 110 };

function seededNoise(index) {
  const value = Math.sin(index * 127.1 + 311.7) * 43758.5453;
  return value - Math.floor(value);
}

const clamp = (value, low, high) => Math.max(low, Math.min(high, value));

/** What a tag for party members at one place can say, from all their names to just how many they are. */
export function tagTexts(names) {
  const some = (count) => names.slice(0, count).join(", ") + (names.length > count ? " +" + (names.length - count) : "");
  const counts = [3, 2, 1].filter((count) => count <= names.length || count === 1);
  return [...counts.map(some), names.length > 1 ? String(names.length) : ""];
}

export function createMap(canvas, onSelect) {
  const context = canvas.getContext("2d");
  let current = {};
  let pixelRatio = 1;
  let width = 0;
  let height = 0;
  let insets = { top: 0, right: 0, bottom: 0, left: 0 };
  // The chart point at the centre of the uncovered area, and CSS pixels per chart unit.
  let camera = null;
  let auto = true;
  // A place to center once the canvas is on screen.
  let pendingFocus = null;
  let hit = { places: [], areas: [] };
  // Small boxes along the drawn route, which labels stay off when they can.
  let routeBoxes = [];
  const pointers = new Map();
  let moved = false;

  function resize() {
    const bounds = canvas.getBoundingClientRect();
    pixelRatio = Math.min(window.devicePixelRatio || 1, 2);
    canvas.width = Math.max(1, Math.round(bounds.width * pixelRatio));
    canvas.height = Math.max(1, Math.round(bounds.height * pixelRatio));
    draw();
  }

  function position(location) {
    const isOverview = current.view === "all";
    return {
      x: isOverview ? location.overview_x : location.x,
      y: isOverview ? location.overview_y : location.y,
    };
  }

  const visibleLocations = () => (current.locations || []).filter(location =>
    current.view === "all" || location.system === current.view
  );

  function freeArea() {
    const w = Math.max(40, width - insets.left - insets.right);
    const h = Math.max(40, height - insets.top - insets.bottom);
    return { x: insets.left, y: insets.top, width: w, height: h, cx: insets.left + w / 2, cy: insets.top + h / 2 };
  }

  const toScreen = ({ x, y }) => {
    const area = freeArea();
    return { x: area.cx + (x - camera.x) * camera.scale, y: area.cy + (y - camera.y) * camera.scale };
  };

  function textWidth(text, font) {
    context.font = font;
    return context.measureText(text).width;
  }

  function systemsOf(visible) {
    const groups = new Map();
    for (const location of visible) {
      if (!groups.has(location.system)) groups.set(location.system, []);
      groups.get(location.system).push(position(location));
    }
    return [...groups].map(([name, points]) => {
      const xs = points.map(p => p.x), ys = points.map(p => p.y);
      const left = Math.min(...xs), right = Math.max(...xs), top = Math.min(...ys), bottom = Math.max(...ys);
      return { name, x: (left + right) / 2, y: (top + bottom) / 2,
        rx: (right - left) / 2 * 1.12 + 8, ry: (bottom - top) / 2 * 1.12 + 8 };
    });
  }

  /** The camera that holds every item, each with its screen-pixel extents, inside the uncovered area. */
  function fitItems(items) {
    const area = freeArea();
    const pad = clamp(Math.min(area.width, area.height) * 0.05, 10, 40);
    const room = { width: Math.max(20, area.width - pad * 2), height: Math.max(20, area.height - pad * 2) };
    const span = scale => {
      let left = Infinity, right = -Infinity, top = Infinity, bottom = -Infinity;
      for (const item of items) {
        left = Math.min(left, item.x * scale - item.l);
        right = Math.max(right, item.x * scale + item.r);
        top = Math.min(top, item.y * scale - item.t);
        bottom = Math.max(bottom, item.y * scale + item.b);
      }
      return { left, right, top, bottom };
    };
    // Never closer than a neighbourhood of this many chart units across.
    const neighbourhood = current.view === "all" ? 120 : 230;
    let low = 0.01;
    let high = Math.max(low, Math.min(4, Math.min(area.width, area.height) / neighbourhood));
    const fits = scale => {
      const box = span(scale);
      return box.right - box.left <= room.width && box.bottom - box.top <= room.height;
    };
    if (fits(high)) low = high;
    else {
      for (let step = 0; step < 24; step += 1) {
        const middle = (low + high) / 2;
        if (fits(middle)) low = middle;
        else high = middle;
      }
    }
    const box = span(low);
    return { x: (box.left + box.right) / 2 / low, y: (box.top + box.bottom) / 2 / low, scale: low };
  }

  function wholeItems() {
    const visible = visibleLocations();
    const items = visible.map(location => ({ ...position(location), l: 8, r: 8, t: 8, b: 8 }));
    if (current.view === "all") {
      for (const system of systemsOf(visible)) items.push({ x: system.x, y: system.y - system.ry, l: 30, r: 30, t: 30, b: 0 });
    } else {
      for (const location of visible) {
        if (!(location.id in BODY_RADII)) continue;
        const half = textWidth(location.name, FONTS.label) / 2 + 2;
        items.push({ ...position(location), l: half, r: half, t: 14, b: 34 });
      }
    }
    return items;
  }

  function routeItems() {
    const locations = new Map(visibleLocations().map(location => [location.id, location]));
    const items = [];
    const add = (id, named) => {
      const location = locations.get(id);
      if (!location) return;
      const label = named ? Math.min(150, textWidth(location.name, FONTS.strong)) : 0;
      // Room for a label on either side, more on the right where it is tried first.
      items.push({ ...position(location), l: named ? 20 + label * 0.35 : 4, r: named ? 20 + label : 4, t: named ? 22 : 4, b: named ? 22 : 4 });
    };
    if (!current.stops?.length) return items;
    for (const { location, path } of current.stops) {
      add(location, true);
      for (const id of path ?? []) add(id, false);
    }
    // The start alone says nothing about a route that lies in another system.
    if (items.length) add(current.start, true);
    return items;
  }

  function fitCamera() {
    const route = routeItems();
    const items = route.length ? route : wholeItems();
    return items.length ? fitItems(items) : { x: 500, y: 310, scale: 1 };
  }

  function scaleLimits() {
    const items = wholeItems();
    const whole = items.length ? fitItems(items).scale : 1;
    return { min: whole * 0.6, max: Math.max(14, whole * 8) };
  }

  function render(data = {}) {
    if (data.view !== current.view) auto = true;
    current = data;
    draw();
  }

  function draw() {
    const bounds = canvas.getBoundingClientRect();
    width = bounds.width;
    height = bounds.height;
    if (!width || !height) return;
    if (auto || !camera) camera = fitCamera();
    if (pendingFocus) {
      const location = visibleLocations().find(({ id }) => id === pendingFocus);
      pendingFocus = null;
      if (location) {
        camera = { ...position(location), scale: camera.scale };
        auto = false;
      }
    }

    context.setTransform(pixelRatio, 0, 0, pixelRatio, 0, 0);
    context.fillStyle = COLORS.background;
    context.fillRect(0, 0, width, height);
    drawStars();

    const visible = visibleLocations();
    const locations = new Map(visible.map(location => [location.id, location]));
    const systems = systemsOf(visible);
    drawOrbits(systems);
    const scene = layoutScene(visible, locations);
    drawPlaces(scene, false);
    drawJumpLanes(current.edges || [], locations);
    drawRoute(current.stops || [], locations);
    drawPlaces(scene, true);
    drawMarkers(scene);
    drawLabels(scene, systems);
  }

  function drawStars() {
    context.fillStyle = "rgba(237, 241, 243, 0.14)";
    const count = Math.min(60, Math.round(width * height / 30000));
    for (let index = 0; index < count; index += 1) {
      context.fillRect(seededNoise(index) * width, seededNoise(index + 151) * height, 1, 1);
    }
  }

  function drawOrbits(systems) {
    context.strokeStyle = "rgba(154, 169, 180, 0.11)";
    context.lineWidth = 1;
    for (const system of systems) {
      const centre = toScreen(system);
      for (const size of [1, 0.66, 0.34]) {
        context.beginPath();
        context.ellipse(centre.x, centre.y, system.rx * size * camera.scale, system.ry * size * camera.scale, 0, 0, Math.PI * 2);
        context.stroke();
      }
      context.fillStyle = "rgba(237, 241, 243, 0.45)";
      context.beginPath();
      context.arc(centre.x, centre.y, 3, 0, Math.PI * 2);
      context.fill();
    }
  }

  /** How spread out the places are on screen; the overview draws them much closer together. */
  const detail = () => camera.scale * (current.view === "all" ? 0.45 : 1);

  function layoutScene(visible, locations) {
    const stops = new Map();
    for (const stop of current.stops || []) {
      if (!locations.has(stop.location)) continue;
      if (!stops.has(stop.location)) stops.set(stop.location, []);
      stops.get(stop.location).push(stop.number);
    }
    const members = new Map();
    for (const { name, location } of current.members || []) {
      if (!members.has(location)) members.set(location, []);
      members.get(location).push(name);
    }
    const places = visible.map(location => {
      const { x, y } = toScreen(position(location));
      const body = location.kind === "body";
      let radius;
      if (location.id in BODY_RADII) {
        radius = clamp(BODY_RADII[location.id] * camera.scale * (current.view === "all" ? 0.4 : 0.75), 4, 28);
      }
      else if (body) radius = clamp(5 * camera.scale, 2.5, 7);
      else if (location.kind === "gate") radius = 6.5;
      else radius = location.kind === "station" ? clamp(2 + detail(), 2.5, 4) : clamp(1.2 + detail() * 0.8, 1.6, 3.5);
      return { location, x, y, radius, stops: stops.get(location.id), start: location.id === current.start,
        selected: location.id === current.selected, members: members.get(location.id) };
    });

    const markers = places.filter(place => place.stops).map(place => {
      const text = [...place.stops].sort((a, b) => a - b).join(" · ");
      return { place, text, x: place.x, y: place.y, width: Math.max(MARKER, textWidth(text, FONTS.number) + 12), height: MARKER };
    });
    const startPlace = places.find(place => place.start && !place.stops);
    separate(markers, startPlace);
    return { places, markers };
  }

  /** Push overlapping stop markers apart until every number can be read. */
  function separate(markers, fixed) {
    const obstacle = fixed && { x: fixed.x, y: fixed.y, width: 20, height: 20 };
    for (let pass = 0; pass < 80; pass += 1) {
      let changed = false;
      const push = (a, b, share) => {
        const overlapX = (a.width + b.width) / 2 + 2 - Math.abs(a.x - b.x);
        const overlapY = (a.height + b.height) / 2 + 2 - Math.abs(a.y - b.y);
        if (overlapX <= 0.01 || overlapY <= 0.01) return;
        changed = true;
        if (overlapX < overlapY) {
          const sign = a.x === b.x ? 1 : Math.sign(b.x - a.x);
          a.x -= sign * overlapX * share;
          b.x += sign * overlapX * (1 - share);
        } else {
          const sign = a.y === b.y ? 1 : Math.sign(b.y - a.y);
          a.y -= sign * overlapY * share;
          b.y += sign * overlapY * (1 - share);
        }
      };
      for (let i = 0; i < markers.length; i += 1) {
        for (let j = i + 1; j < markers.length; j += 1) push(markers[i], markers[j], 0.5);
        if (obstacle) push(obstacle, markers[i], 0);
      }
      if (!changed) break;
    }
  }

  function drawPlaces({ places }, prominent) {
    for (const place of places) {
      const { location, x, y, radius } = place;
      const gate = location.kind === "gate";
      if (prominent !== gate) continue;
      if (x < -40 || y < -40 || x > width + 40 || y > height + 40) continue;
      context.beginPath();
      if (gate) {
        context.moveTo(x, y - radius);
        context.lineTo(x + radius, y);
        context.lineTo(x, y + radius);
        context.lineTo(x - radius, y);
        context.closePath();
        context.fillStyle = COLORS.background;
        context.fill();
        context.strokeStyle = COLORS.jump;
        context.lineWidth = 2;
        context.stroke();
        continue;
      }
      context.arc(x, y, radius, 0, Math.PI * 2);
      const body = location.kind === "body";
      context.fillStyle = body ? COLORS.body : location.kind === "station" ? COLORS.station : COLORS.outpost;
      context.fill();
      if (body) {
        context.strokeStyle = COLORS.bodyEdge;
        context.lineWidth = 1;
        context.stroke();
      }
    }
  }

  function drawJumpLanes(edges, locations) {
    context.lineWidth = 1.5;
    context.setLineDash([6, 6]);
    context.strokeStyle = "rgba(167, 180, 255, 0.35)";
    for (const edge of edges) {
      const from = locations.get(edge.from);
      const to = locations.get(edge.to);
      if (!from || !to || from.system === to.system) continue;
      const a = toScreen(position(from));
      const b = toScreen(position(to));
      context.beginPath();
      context.moveTo(a.x, a.y);
      context.lineTo(b.x, b.y);
      context.stroke();
    }
    context.setLineDash([]);
  }

  function drawRoute(stops, locations) {
    routeBoxes = [];
    const segments = [];
    const sharedPaths = new Map();
    const next = current.nextVisit ?? 1;
    for (const { number, path } of stops) {
      for (let index = 1; index < path.length; index += 1) {
        const from = locations.get(path[index - 1]);
        const to = locations.get(path[index]);
        if (!from || !to || from.id === to.id) continue;
        const forward = from.id < to.id;
        const key = forward ? from.id + "/" + to.id : to.id + "/" + from.id;
        const shared = sharedPaths.get(key) ?? [];
        const segment = { from, to, number, forward, shared, offsetIndex: shared.length, isNext: number === next };
        shared.push(segment);
        sharedPaths.set(key, shared);
        segments.push(segment);
      }
    }

    context.save();
    context.lineCap = "round";
    context.lineJoin = "round";
    // Later legs first, so that the next one ends up on top.
    for (const segment of segments.reverse().sort((a, b) => Number(a.isNext) - Number(b.isNext))) drawRouteSegment(segment);
    context.restore();
  }

  function drawRouteSegment({ from, to, forward, shared, offsetIndex, isNext }) {
    const a = toScreen(position(from));
    const b = toScreen(position(to));
    const length = Math.hypot(b.x - a.x, b.y - a.y);
    if (!length) return;
    const dx = (b.x - a.x) / length;
    const dy = (b.y - a.y) / length;
    const middleX = (a.x + b.x) / 2;
    const middleY = (a.y + b.y) / 2;
    const bend = shared.length === 1 ? 0 :
      (offsetIndex / (shared.length - 1) - 0.5) * Math.min(length / 2, shared.length * 18, 90) *
      (forward ? 1 : -1);
    const controlX = middleX - dy * bend;
    const controlY = middleY + dx * bend;
    const isJump = from.system !== to.system;
    const steps = Math.min(200, Math.ceil(length / 8));
    for (let step = 0; step <= steps; step += 1) {
      const t = step / steps, u = 1 - t;
      routeBoxes.push(around(u * u * a.x + 2 * u * t * controlX + t * t * b.x, u * u * a.y + 2 * u * t * controlY + t * t * b.y, 3));
    }
    const lineWidth = isNext ? 4.5 : 2;
    const path = () => {
      context.beginPath();
      context.moveTo(a.x, a.y);
      context.quadraticCurveTo(controlX, controlY, b.x, b.y);
      context.stroke();
    };

    context.strokeStyle = COLORS.background;
    context.lineWidth = lineWidth + 4;
    path();
    context.strokeStyle = isJump ? COLORS.jump : isNext ? COLORS.ink : "#a9b2b8";
    context.lineWidth = lineWidth;
    context.setLineDash(isJump ? [8, 6] : []);
    path();
    context.setLineDash([]);

    if (length >= 56) {
      const x = (middleX + controlX) / 2;
      const y = (middleY + controlY) / 2;
      const depth = isNext ? 9 : 7;
      const half = depth * 0.7;
      const tipX = x + dx * depth / 2, tipY = y + dy * depth / 2;
      context.beginPath();
      context.moveTo(tipX - dx * depth - dy * half, tipY - dy * depth + dx * half);
      context.lineTo(tipX, tipY);
      context.lineTo(tipX - dx * depth + dy * half, tipY - dy * depth - dx * half);
      context.stroke();
    }
  }

  function circle(x, y, radius, color, lineWidth) {
    context.beginPath();
    context.arc(x, y, radius, 0, Math.PI * 2);
    context.strokeStyle = color;
    context.lineWidth = lineWidth;
    context.stroke();
  }

  function drawMarkers({ places, markers }) {
    for (const place of places) {
      if (!place.start || place.stops) continue;
      circle(place.x, place.y, 9, COLORS.background, 7);
      context.fillStyle = COLORS.background;
      context.fill();
      circle(place.x, place.y, 9, COLORS.ink, 3);
      context.fillStyle = COLORS.ink;
      context.beginPath();
      context.arc(place.x, place.y, 3, 0, Math.PI * 2);
      context.fill();
    }
    for (const marker of markers) {
      const { place } = marker;
      if (Math.hypot(marker.x - place.x, marker.y - place.y) <= 3) continue;
      context.strokeStyle = COLORS.muted;
      context.lineWidth = 1;
      context.beginPath();
      context.moveTo(place.x, place.y);
      context.lineTo(marker.x, marker.y);
      context.stroke();
      context.fillStyle = COLORS.ink;
      context.beginPath();
      context.arc(place.x, place.y, 3, 0, Math.PI * 2);
      context.fill();
    }
    context.textAlign = "center";
    context.textBaseline = "middle";
    // Lower numbers on top.
    for (const marker of [...markers].sort((a, b) => Math.min(...b.place.stops) - Math.min(...a.place.stops))) {
      const { x, y, width: w, height: h, text, place } = marker;
      const pill = grow => {
        context.beginPath();
        context.roundRect(x - w / 2 - grow, y - h / 2 - grow, w + grow * 2, h + grow * 2, h / 2 + grow);
      };
      pill(2);
      context.fillStyle = COLORS.background;
      context.fill();
      if (place.start) {
        pill(3.5);
        context.strokeStyle = COLORS.ink;
        context.lineWidth = 2;
        context.stroke();
      }
      pill(0);
      context.fillStyle = COLORS.ink;
      context.fill();
      context.fillStyle = COLORS.background;
      context.font = FONTS.number;
      context.fillText(text, x, y + 1);
    }
    for (const place of places) {
      if (!place.selected) continue;
      const marker = markers.find(item => item.place === place);
      const radius = marker ? Math.max(marker.width, marker.height) / 2 + (place.start ? 8 : 5) : Math.max(place.radius + 5, place.start ? 15 : 11);
      circle(marker?.x ?? place.x, marker?.y ?? place.y, radius, COLORS.ink, 2);
    }
  }

  const overlaps = (a, b) => a.x < b.x + b.width && a.x + a.width > b.x && a.y < b.y + b.height && a.y + a.height > b.y;
  const around = (x, y, halfWidth, halfHeight = halfWidth) =>
    ({ x: x - halfWidth, y: y - halfHeight, width: halfWidth * 2, height: halfHeight * 2 });

  function drawLabels({ places, markers }, systems) {
    // Hard obstacles stop every label; soft ones (minor dots) only the unimportant ones.
    const hard = [];
    const soft = [];
    const areas = [];
    const next = current.nextVisit ?? 1;
    const spread = detail();
    for (const marker of markers) {
      const box = around(marker.x, marker.y, marker.width / 2 + 2, marker.height / 2 + 2);
      hard.push(box);
      areas.push({ box, id: marker.place.location.id });
    }
    const labels = [];
    const overview = current.view === "all";
    for (const place of places) {
      const { location, x, y } = place;
      const marker = markers.find(item => item.place === place);
      const gate = location.kind === "gate";
      const body = location.id in BODY_RADII;
      const important = place.selected || place.stops || place.start;
      if (place.start && !place.stops) hard.push({ ...around(x, y, 12), strong: true });
      if (gate) hard.push(around(x, y, place.radius + 1));
      else if (!place.stops) (location.kind === "outpost" ? soft : hard).push(around(x, y, Math.min(place.radius, 8)));

      let priority;
      if (place.selected) priority = 100;
      else if (place.stops) priority = place.stops.includes(next) ? 95 : 90 - Math.min(...place.stops) / 100;
      else if (place.start) priority = 80;
      else if (gate) priority = !overview || spread > 0.8 ? 60 : 0;
      else if (body) priority = !overview || spread > 0.7 ? 50 : 0;
      else if (location.kind === "station") priority = spread >= 0.8 ? 40 : 0;
      else if (location.kind === "body") priority = spread >= 1.3 ? 30 : 0;
      else priority = spread >= 2.4 ? 20 : 0;
      // Where the others are is worth knowing by name, if there is room.
      if (place.members) priority = Math.max(priority, 65);
      if (!priority) continue;
      labels.push({
        id: location.id, text: location.name, priority, important,
        x: marker?.x ?? x, y: marker?.y ?? y,
        rx: marker ? marker.width / 2 + (place.start ? 5 : 2) : place.start ? 12 : body ? place.radius : Math.min(place.radius, 8),
        ry: marker ? marker.height / 2 + (place.start ? 5 : 2) : place.start ? 12 : body ? place.radius : Math.min(place.radius, 8),
        body, notable: body || gate,
        font: important ? FONTS.strong : gate || body ? FONTS.label : FONTS.quiet,
        color: important ? COLORS.ink : gate ? COLORS.jump : body ? "#c3ced6" : COLORS.muted,
      });
    }
    // System names rank below the route but above everything else.
    if (overview) {
      for (const system of systems) {
        const top = toScreen({ x: system.x, y: system.y - system.ry });
        const bottom = toScreen({ x: system.x, y: system.y + system.ry });
        labels.push({ text: system.name, priority: 70, x: top.x, y: top.y, rx: 0, ry: 4, other: bottom,
          font: FONTS.system, color: COLORS.muted });
      }
    }

    const area = freeArea();
    context.textAlign = "left";
    context.textBaseline = "middle";
    context.lineJoin = "round";
    labels.sort((a, b) => b.priority - a.priority);
    let tagged = false;
    for (const label of labels) {
      // The party's tags come after the route and before everything else.
      if (!tagged && !label.important) {
        drawTags(places, markers, hard, areas, area);
        tagged = true;
      }
      const { x, y, rx, ry } = label;
      const w = textWidth(label.text, label.font) + 4;
      const h = label.font === FONTS.system ? 22 : 17;
      const sides = gap => [
        [x + rx + gap, y - h / 2], [x - rx - gap - w, y - h / 2],
        [x - w / 2, y + ry + gap], [x - w / 2, y - ry - gap - h],
        [x + rx * 0.7 + gap, y - ry * 0.7 - h], [x + rx * 0.7 + gap, y + ry * 0.7],
        [x - rx * 0.7 - gap - w, y - ry * 0.7 - h], [x - rx * 0.7 - gap - w, y + ry * 0.7],
      ];
      let candidates;
      if (label.other) {
        candidates = [[x - w / 2, y - h - 6], [label.other.x - w / 2, label.other.y + 6], [x - w / 2, y + 6],
          [x - w / 2, y - h - 28], [label.other.x - w / 2, label.other.y + 28], [x + 30, y - h - 6], [x - 30 - w, y - h - 6]];
      } else if (label.body) {
        const list = sides(3);
        candidates = [list[2], list[3], list[0], list[1], ...list.slice(4)];
      } else {
        candidates = label.important ? [...sides(4), ...sides(20), ...sides(38)] : sides(4);
      }
      const boxes = candidates.map(([left, top]) => ({ x: left, y: top, width: w, height: h }));
      const inside = (box, frame) => box.x >= frame.x + 2 && box.x + box.width <= frame.x + frame.width - 2 &&
        box.y >= frame.y + 2 && box.y + box.height <= frame.y + frame.height - 2;
      const clear = box => !hard.some(other => overlaps(box, other)) &&
        (label.important || label.notable || !soft.some(other => overlaps(box, other)));
      const offRoute = box => !routeBoxes.some(other => overlaps(box, other));
      let box = boxes.find(candidate => inside(candidate, area) && clear(candidate) && offRoute(candidate));
      // The route's own places keep their names even where that means crossing a line.
      if (!box && (label.important || label.other)) {
        box = boxes.find(candidate => inside(candidate, area) && clear(candidate)) ??
          boxes.find(candidate => inside(candidate, { x: 0, y: 0, width, height }) && clear(candidate));
      }
      if (!box) continue;
      hard.push(box);
      if (label.id) areas.push({ box, id: label.id });
      context.font = label.font;
      context.strokeStyle = COLORS.background;
      context.lineWidth = 4;
      context.strokeText(label.text, box.x + 2, box.y + h / 2 + 1);
      context.fillStyle = label.color;
      context.fillText(label.text, box.x + 2, box.y + h / 2 + 1);
    }
    if (!tagged) drawTags(places, markers, hard, areas, area);
    hit = { places, areas };
  }

  function shorten(text, font, longest) {
    if (textWidth(text, font) <= longest) return text;
    const letters = [...text];
    while (letters.length > 1 && textWidth(letters.join("") + "…", font) > longest) letters.pop();
    return letters.join("") + "…";
  }

  /**
   * Name the party's members beside the places they are at. Tags never cover the route's stops, their names or
   * each other. Where there is no room for the names, a tag says how many they are, and the names show when the
   * place is chosen.
   */
  function drawTags(places, markers, hard, areas, area) {
    const tagged = places.filter(place => place.members && place.x > -MARKER && place.y > -MARKER && place.x < width + MARKER && place.y < height + MARKER);
    // Small dots may be covered if need be, but not these.
    const strong = [...areas.map(({ box }) => box), ...hard.filter(box => box.strong)];
    for (const place of tagged) if (!place.stops) strong.push(around(place.x, place.y, 6));
    const free = (box, others) => !others.some(other => overlaps(box, other));
    const inside = (box, frame) => box.x >= frame.x + 2 && box.y >= frame.y + 2 &&
      box.x + box.width <= frame.x + frame.width - 2 && box.y + box.height <= frame.y + frame.height - 2;
    const offRoute = box => free(box, routeBoxes);
    const tags = [];
    // Where most of them are comes first.
    for (const place of tagged.sort((a, b) => b.members.length - a.members.length)) {
      const marker = markers.find(item => item.place === place);
      const x = marker?.x ?? place.x, y = marker?.y ?? place.y;
      const rx = marker ? marker.width / 2 + (place.start ? 5 : 2) : place.start ? 12 : 6;
      const ry = marker ? marker.height / 2 + (place.start ? 5 : 2) : place.start ? 12 : 6;
      const texts = tagTexts(place.members.map(name => shorten(name, FONTS.member, TAG.longestName)));
      const around8 = (text, gap) => {
        const w = TAG.pad * 2 + TAG.icon + (text ? 5 + textWidth(text, FONTS.member) : 0), h = TAG.height;
        return [
          [x + rx + gap, y - h / 2], [x - rx - gap - w, y - h / 2], [x - w / 2, y - ry - gap - h], [x - w / 2, y + ry + gap],
          [x + rx + gap * 0.7, y - ry - gap * 0.7 - h], [x + rx + gap * 0.7, y + ry + gap * 0.7],
          [x - rx - gap * 0.7 - w, y - ry - gap * 0.7 - h], [x - rx - gap * 0.7 - w, y + ry + gap * 0.7],
        ].map(([left, top]) => ({ x: left, y: top, width: w, height: h, text }));
      };
      // The line to a tag further away mustn't run across a stop, a name or another tag either.
      const own = marker ? around(x, y, marker.width / 2 + 3, marker.height / 2 + 3) : around(x, y, 7);
      const others = strong.filter(box => !overlaps(box, own));
      const reaches = box => {
        const toX = clamp(x, box.x, box.x + box.width) - x, toY = clamp(y, box.y, box.y + box.height) - y;
        const steps = Math.ceil(Math.hypot(toX, toY) / 4);
        for (let step = 1; step < steps; step += 1) {
          if (!free(around(x + toX * step / steps, y + toY * step / steps, 1), others)) return false;
        }
        return true;
      };
      const find = (choices, gaps, fits) => {
        for (const text of choices) {
          for (const gap of gaps) {
            const box = around8(text, gap).find(box => inside(box, area) && free(box, strong) && reaches(box) && fits(box));
            if (box) return box;
          }
        }
      };
      const named = texts.slice(0, -1);
      const box = find(named, [5, 20], box => free(box, hard) && offRoute(box)) ?? find(named, [5, 20, 38], offRoute) ??
        find(texts.slice(-1), [5, 20, 38], offRoute) ?? find(texts, [5, 20, 38, 60, 90], () => true) ??
        around8(texts.at(-1), 5).find(box => free(box, strong));
      if (box) {
        tags.push({ box, place, x, y });
        strong.push(box);
      }
    }
    for (const { box, place, x, y } of tags) {
      const nearX = clamp(x, box.x, box.x + box.width), nearY = clamp(y, box.y, box.y + box.height);
      const length = Math.hypot(nearX - x, nearY - y);
      // From the edge of the stop, not across its number.
      const edge = place.stops ? Math.min(place.start ? 15 : 12, length) : 6;
      if (length > edge + 2) {
        context.strokeStyle = COLORS.muted;
        context.lineWidth = 1;
        context.beginPath();
        context.moveTo(x + (nearX - x) * edge / length, y + (nearY - y) * edge / length);
        context.lineTo(nearX, nearY);
        context.stroke();
      }
      if (!place.stops && !place.start) circle(place.x, place.y, 5, COLORS.ink, 1.5);
      hard.push(box);
      areas.push({ box, id: place.location.id });
    }
    // Lines never cross a tag.
    for (const { box } of tags) drawTag(box);
  }

  /** Dark, with the sign for people, so that it isn't taken for a stop. */
  function drawTag({ x, y, width: w, height: h, text }) {
    context.save();
    context.beginPath();
    context.roundRect(x, y, w, h, 5);
    context.fillStyle = COLORS.tag;
    context.fill();
    context.strokeStyle = COLORS.muted;
    context.lineWidth = 1.5;
    context.stroke();
    // A name may have letters that reach far above or below the line.
    context.clip();
    const middle = x + TAG.pad + TAG.icon / 2;
    context.fillStyle = COLORS.ink;
    context.beginPath();
    context.arc(middle, y + h / 2 - 3, 2.6, 0, Math.PI * 2);
    context.fill();
    context.beginPath();
    context.arc(middle, y + h / 2 + 5.5, 4.8, Math.PI, 0);
    context.fill();
    context.font = FONTS.member;
    context.textAlign = "left";
    context.fillText(text, x + TAG.pad + TAG.icon + 5, y + h / 2 + 1);
    context.restore();
  }

  function locate(event) {
    const bounds = canvas.getBoundingClientRect();
    return { x: event.clientX - bounds.left, y: event.clientY - bounds.top };
  }

  /** The place under the pointer: its marker or label first, then the nearest dot. */
  function placeAt({ x, y }, reach) {
    const area = hit.areas.find(({ box }) => x >= box.x && x <= box.x + box.width && y >= box.y && y <= box.y + box.height);
    if (area) return area.id;
    let closest;
    let best = Infinity;
    for (const place of hit.places) {
      const distance = Math.hypot(place.x - x, place.y - y);
      if (distance > Math.max(reach, place.radius + 3)) continue;
      // Ties on a crowded spot go to the more notable place.
      const rank = distance - (place.stops || place.start || place.selected ? 6 : place.location.kind === "outpost" ? 0 : 3);
      if (rank < best) {
        best = rank;
        closest = place.location.id;
      }
    }
    return closest;
  }

  /** Scale about a screen point, within the limits. */
  function zoomAt(multiplier, x, y) {
    if (!camera || !width) return;
    const area = freeArea();
    const limits = scaleLimits();
    const scale = clamp(camera.scale * multiplier, Math.min(limits.min, camera.scale), Math.max(limits.max, camera.scale));
    const dx = x - area.cx, dy = y - area.cy;
    camera = { x: camera.x + dx / camera.scale - dx / scale, y: camera.y + dy / camera.scale - dy / scale, scale };
    auto = false;
    draw();
  }

  function panBy(dx, dy) {
    if (!camera) return;
    camera.x -= dx / camera.scale;
    camera.y -= dy / camera.scale;
    auto = false;
  }

  function handleClick(event) {
    if (moved) return;
    const id = placeAt(locate(event), event.pointerType === "touch" ? 22 : 14);
    if (id) onSelect?.(id);
  }

  function handlePointerDown(event) {
    if (event.pointerType === "mouse" && event.button !== 0) return;
    if (!pointers.size) moved = false;
    pointers.set(event.pointerId, locate(event));
    if (pointers.size > 1) moved = true;
  }

  function handlePointerMove(event) {
    const point = locate(event);
    const previous = pointers.get(event.pointerId);
    if (!previous) {
      canvas.style.cursor = placeAt(point, 14) ? "pointer" : "grab";
      return;
    }
    if (pointers.size > 1) {
      const others = () => [...pointers.values()].slice(0, 2);
      const [a, b] = others();
      pointers.set(event.pointerId, point);
      const [c, d] = others();
      const before = Math.hypot(a.x - b.x, a.y - b.y);
      const after = Math.hypot(c.x - d.x, c.y - d.y);
      panBy((c.x + d.x - a.x - b.x) / 2, (c.y + d.y - a.y - b.y) / 2);
      if (before > 0 && after > 0) zoomAt(after / before, (c.x + d.x) / 2, (c.y + d.y) / 2);
      else draw();
      return;
    }
    if (!moved) {
      if (Math.hypot(point.x - previous.x, point.y - previous.y) <= 4) return;
      moved = true;
      // Capturing only once dragging keeps a plain click a click.
      canvas.setPointerCapture(event.pointerId);
      canvas.style.cursor = "grabbing";
    }
    pointers.set(event.pointerId, point);
    panBy(point.x - previous.x, point.y - previous.y);
    draw();
  }

  function handlePointerUp(event) {
    if (!pointers.delete(event.pointerId)) return;
    if (canvas.hasPointerCapture(event.pointerId)) canvas.releasePointerCapture(event.pointerId);
    if (!pointers.size) canvas.style.cursor = "grab";
  }

  function handleWheel(event) {
    event.preventDefault();
    const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? 400 : 1;
    // A trackpad pinch arrives as ctrl+wheel with much smaller deltas.
    const delta = clamp(event.deltaY * unit, -240, 240) * (event.ctrlKey ? 0.01 : 0.0016);
    const { x, y } = locate(event);
    zoomAt(Math.exp(-delta), x, y);
  }

  function zoom(multiplier) {
    const area = freeArea();
    zoomAt(multiplier, area.cx, area.cy);
  }

  function resetView() {
    pendingFocus = null;
    auto = true;
    draw();
  }

  function focus(locationId) {
    pendingFocus = locationId;
    draw();
  }

  function setInsets(next = {}) {
    const value = side => Math.max(0, Number(next[side]) || 0);
    const changed = { top: value("top"), right: value("right"), bottom: value("bottom"), left: value("left") };
    if (Object.keys(changed).every(side => changed[side] === insets[side])) return;
    insets = changed;
    draw();
  }

  canvas.addEventListener("click", handleClick);
  canvas.addEventListener("pointerdown", handlePointerDown);
  canvas.addEventListener("pointermove", handlePointerMove);
  canvas.addEventListener("pointerup", handlePointerUp);
  canvas.addEventListener("pointercancel", handlePointerUp);
  canvas.addEventListener("pointerleave", event => {
    if (!canvas.hasPointerCapture(event.pointerId)) pointers.delete(event.pointerId);
  });
  canvas.addEventListener("wheel", handleWheel, { passive: false });
  canvas.style.touchAction = "none";
  canvas.style.cursor = "grab";
  const observer = new ResizeObserver(resize);
  observer.observe(canvas);
  resize();
  if (document.fonts) {
    // Canvas text does not make the page fetch a webfont by itself.
    Promise.allSettled(Object.values(FONTS).map(font => document.fonts.load(font))).then(draw);
    document.fonts.ready.then(draw);
  }

  render.zoom = zoom;
  render.resetView = resetView;
  render.focus = focus;
  render.setInsets = setInsets;
  return render;
}

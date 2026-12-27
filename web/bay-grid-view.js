const validDimension = (value) => Number.isSafeInteger(value) && value > 0;

function gridDimensions(grid) {
  if (!grid || !validDimension(grid.width) || !validDimension(grid.height) ||
      !validDimension(grid.length)) return null;
  return { width: grid.width, height: grid.height, length: grid.length };
}

function inGrid(record, bay, gridIndex, grid) {
  const placement = record?.placement;
  if (!placement || !placement.position || !placement.dimensions) return false;
  if (String(placement.bayId) !== String(bay.id) || placement.gridIndex !== gridIndex) return false;
  const { x, y, z } = placement.position;
  const { width, height, length } = placement.dimensions;
  return [x, y, z].every((value) => Number.isSafeInteger(value) && value >= 0) &&
    [width, height, length].every(validDimension) &&
    x + width <= grid.width && y + height <= grid.height && z + length <= grid.length;
}

/** Rebase one bay's physical subgrids to its local 1-based view axes. */
export function normalizeGridOffsets(grids) {
  if (!Array.isArray(grids) || !grids.length) return [];
  const minX = Math.min(...grids.map(({ offset }) => offset.x));
  const minZ = Math.min(...grids.map(({ offset }) => offset.z));
  return grids.map((entry) => ({ ...entry,
    offset: { ...entry.offset, x: entry.offset.x - minX, z: entry.offset.z - minZ },
  }));
}

/** Return whole crate placements present on one zero-based vertical layer. */
export function placementsForLayer({ bay, grid, gridIndex, target = [], context = [], layer = 0 }) {
  const dimensions = gridDimensions(grid);
  const offset = grid?.offset ?? { x: 0, y: 0, z: 0 };
  if (!dimensions || !bay || !Number.isSafeInteger(layer) || layer < (offset.y ?? 0) ||
      layer >= (offset.y ?? 0) + dimensions.height) return [];
  const records = [
    ...(Array.isArray(context) ? context.map((record) => ({ record, kind: "context" })) : []),
    ...(Array.isArray(target) ? target.map((record) => ({ record, kind: "target" })) : []),
  ];
  return records.flatMap(({ record, kind }) => {
    if (!inGrid(record, bay, gridIndex, dimensions)) return [];
    const { position, dimensions: size } = record.placement;
    const globalY = (offset.y ?? 0) + position.y;
    if (layer < globalY || layer >= globalY + size.height) return [];
    const x = (offset.x ?? 0) + position.x;
    const z = (offset.z ?? 0) + position.z;
    return [{
      record,
      kind,
      x,
      z,
      width: size.width,
      length: size.length,
      columnStart: x + 2,
      columnEnd: x + size.width + 2,
      rowStart: z + 2,
      rowEnd: z + size.length + 2,
      start: { x: x + 1, z: z + 1 },
      end: { x: x + size.width, z: z + size.length },
    }];
  });
}

function text(value) {
  return typeof value === "string" && value.trim() ? value.trim() : "";
}

function crateButton(item, layer, purpose, onSelect) {
  const { record, kind } = item;
  const commodity = text(record?.lot?.commodity) || "Cargo";
  const mission = text(record?.lot?.mission) || "Unassigned mission";
  const delivery = text(record?.lot?.delivery);
  const action = kind === "context" ? "Assigned aboard" :
    purpose === "pickup" ? "Load here" : purpose === "delivery" ? "Unload here" : "Assigned aboard";
  const range = `columns ${item.start.x}–${item.end.x}, rows ${item.start.z}–${item.end.z}`;
  const button = document.createElement("button");
  button.type = "button";
  button.className = `bay-grid-crate is-${kind}`;
  button.style.gridColumn = `${item.columnStart} / ${item.columnEnd}`;
  button.style.gridRow = `${item.rowStart} / ${item.rowEnd}`;
  const scu = item.width * item.length * (record.placement.dimensions.height ?? 1);
  button.title = `${scu} SCU ${commodity} · ${mission}${delivery ? " · Delivery: " + delivery : ""} · ${action} · ${range}`;
  button.setAttribute("aria-label", `${scu} SCU ${commodity}, mission ${mission}${delivery ? ", delivery at " + delivery : ""}. ${action}. Bay grid layer ${layer + 1}, ${range}.`);
  button.dataset.crateId = String(record.placement.crateId ?? "");

  const label = document.createElement("span");
  label.className = "bay-grid-crate-label";
  label.textContent = scu + " SCU";
  button.append(label);
  if (item.width * item.length > 1) {
    const detail = document.createElement("span");
    detail.className = "bay-grid-crate-detail";
    detail.textContent = commodity;
    button.append(detail);
  }
  if (typeof onSelect === "function") button.addEventListener("click", () => onSelect({
    record, start: item.start, end: item.end, layer, purpose: kind === "context" ? "aboard" : purpose,
  }));
  return button;
}

function createGrid({ bay, grids, width, length, target, context, layer, purpose, onSelect }) {
  const section = document.createElement("section");
  section.className = "bay-grid-layer";
  const totalHeight = Math.max(...grids.map(({ grid, offset }) => offset.y + grid.height));
  section.setAttribute("aria-label", `${bay.name || "Cargo bay"}, layer ${layer + 1} of ${totalHeight}`);

  const heading = document.createElement("h5");
  heading.className = "bay-grid-layer-title";
  heading.textContent = `${bay.name || "Cargo bay"} · layer ${layer + 1} of ${totalHeight}`;

  const board = document.createElement("div");
  board.className = "bay-grid-board";
  // Shrink wide boards to fit their container; below 16px the layer scrolls instead.
  board.style.setProperty("--cell", `clamp(16px, calc((100cqw - 20px) / ${width}), var(--bay-cell))`);
  board.style.gridTemplateColumns = `auto repeat(${width}, var(--cell))`;
  board.style.gridTemplateRows = `auto repeat(${length}, var(--cell))`;
  board.setAttribute("role", "group");
  board.setAttribute("aria-label", `${width} columns by ${length} rows, top view`);

  const corner = document.createElement("span");
  corner.className = "bay-grid-axis bay-grid-axis-corner";
  corner.setAttribute("aria-hidden", "true");
  board.append(corner);
  for (let x = 1; x <= width; x++) {
    const axis = document.createElement("span");
    axis.className = "bay-grid-axis bay-grid-axis-x";
    axis.textContent = String(x);
    axis.style.gridColumn = String(x + 1);
    axis.style.gridRow = "1";
    axis.setAttribute("aria-hidden", "true");
    board.append(axis);
  }
  for (let z = 1; z <= length; z++) {
    const axis = document.createElement("span");
    axis.className = "bay-grid-axis bay-grid-axis-z";
    axis.textContent = String(z);
    axis.style.gridColumn = "1";
    axis.style.gridRow = String(z + 1);
    axis.setAttribute("aria-hidden", "true");
    board.append(axis);
    for (let x = 1; x <= width; x++) {
      const present = grids.some(({ grid, offset }) => layer >= offset.y && layer < offset.y + grid.height &&
        x - 1 >= offset.x && x - 1 < offset.x + grid.width &&
        z - 1 >= offset.z && z - 1 < offset.z + grid.length);
      if (!present) continue;
      const cell = document.createElement("span");
      cell.className = "bay-grid-cell";
      cell.style.gridColumn = String(x + 1);
      cell.style.gridRow = String(z + 1);
      cell.setAttribute("aria-hidden", "true");
      board.append(cell);
    }
  }

  const placements = grids.flatMap(({ grid, gridIndex, offset }) =>
    placementsForLayer({ bay, grid: { ...grid, offset }, gridIndex, target, context, layer }));
  for (const item of placements) {
    board.append(crateButton(item, layer, purpose, onSelect));
  }
  section.append(heading, board);
  return section;
}

/** Render occupied cargo grids as top-down, numbered CSS Grid boards. */
export function renderBayGrids({ bay, target = [], context = [], layer, purpose, onSelect } = {}) {
  const fragment = document.createDocumentFragment();
  if (!bay || !Array.isArray(bay.grids)) return fragment;
  const wrapper = document.createElement("div");
  wrapper.className = "bay-grid-section";
  const requestedLayer = Number.isSafeInteger(layer) && layer >= 0 ? layer : null;
  const unnormalizedGrids = bay.grids.flatMap((grid, gridIndex) => {
    const dimensions = gridDimensions(grid);
    if (!dimensions) return [];
    const offset = grid.offset ?? { x: 0, y: 0, z: 0 };
    if (![offset.x ?? 0, offset.y ?? 0, offset.z ?? 0].every((value) => Number.isSafeInteger(value) && value >= 0)) return [];
    return [{ grid: dimensions, gridIndex, offset: { x: offset.x ?? 0, y: offset.y ?? 0, z: offset.z ?? 0 } }];
  });
  const grids = normalizeGridOffsets(unnormalizedGrids);
  if (!grids.length) return fragment;
  const width = Math.max(...grids.map(({ grid, offset }) => offset.x + grid.width));
  const length = Math.max(...grids.map(({ grid, offset }) => offset.z + grid.length));
  const totalHeight = Math.max(...grids.map(({ grid, offset }) => offset.y + grid.height));
  const layers = requestedLayer === null
    ? Array.from({ length: totalHeight }, (_, index) => index)
    : requestedLayer < totalHeight ? [requestedLayer] : [];
  for (const level of layers) {
    if (!grids.some(({ grid, offset }) => level >= offset.y && level < offset.y + grid.height)) continue;
    wrapper.append(createGrid({ bay, grids, width, length, target, context, layer: level, purpose, onSelect }));
  }
  if (wrapper.childElementCount) fragment.append(wrapper);
  return fragment;
}

/** Standard Star Citizen cargo-container dimensions, in 1-SCU grid cells.
 * Width and length are the two horizontal axes; only yaw (width/length swap)
 * is allowed by this planner. Source references are recorded in README/docs.
 */
export const CRATE_SIZES = Object.freeze([
  { scu: 1, width: 1, height: 1, length: 1 },
  { scu: 2, width: 1, height: 1, length: 2 },
  { scu: 4, width: 2, height: 1, length: 2 },
  { scu: 8, width: 2, height: 2, length: 2 },
  { scu: 16, width: 2, height: 2, length: 4 },
  { scu: 24, width: 2, height: 2, length: 6 },
  { scu: 32, width: 2, height: 2, length: 8 },
].map((size) => Object.freeze(size)));

const SIZE_BY_SCU = new Map(CRATE_SIZES.map((size) => [size.scu, size]));
const MAX_CRATES = 1024;
const MAX_GRIDS = 128;
const MAX_GRID_CELLS = 32_768;
const MAX_SCAN_STEPS = 1_000_000;
const MAX_ID_LENGTH = 1024;

function dimensions(grid) {
  if (!grid || ![grid.width, grid.height, grid.length].every(
    (n) => Number.isSafeInteger(n) && n > 0,
  )) return null;
  const cells = grid.width * grid.height * grid.length;
  if (!Number.isSafeInteger(cells) || cells > MAX_GRID_CELLS) return null;
  return { width: grid.width, height: grid.height, length: grid.length, cells };
}

const limit = (value, fallback) => Number.isSafeInteger(value) ? value : fallback;
const sizeAllowed = (crate, slot) => crate.scu >= slot.minContainerScu && crate.scu <= slot.maxContainerScu;

function normalizedBays(shipOrBays) {
  const bays = Array.isArray(shipOrBays) ? shipOrBays : shipOrBays?.bays;
  if (!Array.isArray(bays)) return [];
  return bays.slice(0, MAX_GRIDS).flatMap((bay, bayOrder) => {
    if (!bay || !Array.isArray(bay.grids)) return [];
    return bay.grids.slice(0, MAX_GRIDS).flatMap((grid, gridIndex) => {
      const dims = dimensions(grid);
      if (!dims) return [];
      return [{ bayId: String(bay.id ?? bayOrder), bayOrder, gridIndex, grid, dims,
        maxContainerScu: Math.min(limit(bay.max_container_scu, Infinity), limit(grid.max_container_scu, Infinity)),
        minContainerScu: limit(grid.min_container_scu, 0) }];
    });
  }).slice(0, MAX_GRIDS);
}

function crateSize(crate) {
  if (!crate || typeof crate.id !== "string" || !crate.id || crate.id.length > MAX_ID_LENGTH) return null;
  return SIZE_BY_SCU.get(crate.scu) ?? null;
}

function crateKey(crateId) {
  return typeof crateId === "string" ? crateId : "";
}

function fitsAt(grid, size, position, rotated = false) {
  const width = rotated ? size.length : size.width;
  const length = rotated ? size.width : size.length;
  return Number.isSafeInteger(position?.x) && Number.isSafeInteger(position?.y) &&
    Number.isSafeInteger(position?.z) && position.x >= 0 && position.y >= 0 && position.z >= 0 &&
    position.x + width <= grid.width && position.y + size.height <= grid.height &&
    position.z + length <= grid.length;
}

function placementFor(crate, slot, position, rotated) {
  const size = crateSize(crate);
  return {
    crateId: crate.id,
    bayId: slot.bayId,
    gridIndex: slot.gridIndex,
    position: { x: position.x, y: position.y, z: position.z },
    dimensions: {
      width: rotated ? size.length : size.width,
      height: size.height,
      length: rotated ? size.width : size.length,
    },
    rotated,
  };
}

function placementSlot(slots, placement) {
  if (!placement || typeof placement !== "object") return null;
  return slots.find((slot) => slot.bayId === placement.bayId && slot.gridIndex === placement.gridIndex);
}

function occupancyFor(slots) {
  return new Map(slots.map((slot) => [slot, new Uint8Array(slot.dims.cells)]));
}

function forPlacementCells(slot, placement, callback) {
  const width = placement.dimensions.width;
  const height = placement.dimensions.height;
  const length = placement.dimensions.length;
  for (let y = placement.position.y; y < placement.position.y + height; y++) {
    for (let z = placement.position.z; z < placement.position.z + length; z++) {
      const row = (y * slot.dims.length + z) * slot.dims.width;
      for (let x = placement.position.x; x < placement.position.x + width; x++) {
        if (callback(row + x) === false) return false;
      }
    }
  }
  return true;
}

function isFree(occupancy, slot, placement) {
  let free = true;
  forPlacementCells(slot, placement, (index) => {
    if (occupancy.get(slot)[index]) {
      free = false;
      return false;
    }
    return true;
  });
  return free;
}

function occupy(occupancy, slot, placement) {
  forPlacementCells(slot, placement, (index) => {
    occupancy.get(slot)[index] = 1;
    return true;
  });
}

function placementValid(crate, placement, slot) {
  const size = crateSize(crate);
  if (!size || !slot || !sizeAllowed(crate, slot) || typeof placement.rotated !== "boolean") return false;
  if (!fitsAt(slot.dims, size, placement.position, placement.rotated)) return false;
  const expected = placementFor(crate, slot, placement.position, placement.rotated).dimensions;
  return placement.dimensions?.width === expected.width &&
    placement.dimensions?.height === expected.height &&
    placement.dimensions?.length === expected.length;
}

/**
 * Packs whole crates into cargo grids. Bay order is preference order; callers
 * can pass a single bay for a single-bay route simulation. Existing legal
 * placements are kept in place before any new crate is fitted.
 */
export function packCrates(shipOrOrderedBays, crates, previousPlacements = []) {
  const slots = normalizedBays(shipOrOrderedBays);
  const safeCrates = Array.isArray(crates) ? crates.slice(0, MAX_CRATES) : [];
  const byId = new Map();
  const unplaced = [];
  for (const crate of safeCrates) {
    if (!crateSize(crate) || byId.has(crate.id)) {
      if (crate && typeof crate.id === "string") unplaced.push({ crateId: crate.id, reason: "invalid-crate" });
      continue;
    }
    byId.set(crate.id, crate);
  }

  const placements = [];
  const placedIds = new Set();
  const occupancy = occupancyFor(slots);
  const previousById = new Map();
  if (Array.isArray(previousPlacements)) {
    for (const placement of previousPlacements.slice(0, MAX_CRATES)) {
      const id = crateKey(placement?.crateId);
      if (id && !previousById.has(id)) previousById.set(id, placement);
    }
  }

  // Restore exact previous positions first, preserving their incoming order.
  for (const [id, placement] of previousById) {
    const crate = byId.get(id);
    const slot = placementSlot(slots, placement);
    if (!crate || !placementValid(crate, placement, slot) || placedIds.has(id)) continue;
    if (!isFree(occupancy, slot, placement)) continue;
    placements.push({ ...placement, position: { ...placement.position }, dimensions: { ...placement.dimensions } });
    occupy(occupancy, slot, placement);
    placedIds.add(id);
  }

  const crateOrder = safeCrates.filter((crate) => byId.get(crate?.id) === crate && !placedIds.has(crate.id))
    .sort((a, b) => b.scu - a.scu || safeCrates.indexOf(a) - safeCrates.indexOf(b));
  let scanSteps = 0;
  for (const crate of crateOrder) {
    const size = crateSize(crate);
    let result = null;
    for (const slot of slots) {
      if (!sizeAllowed(crate, slot)) continue;
      const rotations = size.width === size.length ? [false] : [false, true];
      for (const rotated of rotations) {
        const width = rotated ? size.length : size.width;
        const length = rotated ? size.width : size.length;
        if (width > slot.dims.width || size.height > slot.dims.height || length > slot.dims.length) continue;
        for (let y = 0; y <= slot.dims.height - size.height && !result; y++) {
          for (let z = 0; z <= slot.dims.length - length && !result; z++) {
            for (let x = 0; x <= slot.dims.width - width; x++) {
              if (++scanSteps > MAX_SCAN_STEPS) break;
              const candidate = placementFor(crate, slot, { x, y, z }, rotated);
              if (isFree(occupancy, slot, candidate)) {
                result = candidate;
                break;
              }
            }
            if (scanSteps > MAX_SCAN_STEPS) break;
          }
          if (scanSteps > MAX_SCAN_STEPS) break;
        }
        if (result || scanSteps > MAX_SCAN_STEPS) break;
      }
      if (result || scanSteps > MAX_SCAN_STEPS) break;
    }
    if (result) {
      placements.push(result);
      occupy(occupancy, placementSlot(slots, result), result);
      placedIds.add(crate.id);
    } else {
      unplaced.push({ crateId: crate.id, reason: scanSteps > MAX_SCAN_STEPS ? "search-limit" : "no-fitting-grid" });
    }
  }

  return { placements, unplaced };
}

/** Validate a persisted or externally produced set of whole-crate placements. */
export function validatePlacements(shipOrBays, crates, placements) {
  const slots = normalizedBays(shipOrBays);
  const crateList = Array.isArray(crates) ? crates : [];
  const placementList = Array.isArray(placements) ? placements : [];
  const cratesById = new Map(crateList.map((crate) => [crate?.id, crate]));
  const errors = [];
  const seen = new Set();
  const occupancy = occupancyFor(slots);
  for (const placement of placementList) {
    const id = crateKey(placement?.crateId);
    const crate = cratesById.get(id);
    const slot = placementSlot(slots, placement);
    if (!crate || !crateSize(crate)) errors.push({ crateId: id, reason: "unknown-crate" });
    else if (seen.has(id)) errors.push({ crateId: id, reason: "duplicate-placement" });
    else if (!placementValid(crate, placement, slot)) errors.push({ crateId: id, reason: "invalid-placement" });
    else if (!isFree(occupancy, slot, placement)) {
      errors.push({ crateId: id, reason: "overlap" });
    } else {
      occupy(occupancy, slot, placement);
      seen.add(id);
    }
  }
  for (const crate of crateList) {
    if (crateSize(crate) && !seen.has(crate.id)) errors.push({ crateId: crate.id, reason: "missing-placement" });
  }
  return { valid: errors.length === 0, errors };
}

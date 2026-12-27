import { buildCargoSceneState } from "./cargo-scene-state.js";
import { cellPoint, corners, createCargoSceneView } from "./cargo-scene-view.js";
import { parseShipModel } from "./ship-model.js";

const $ = (id) => document.getElementById(id);
const sizeOf = ({ placement: { dimensions: { width, height, length } } }) => width * height * length;
const actionLabel = (action) => action === "pickup" ? "Load" : "Unload";
const range = (start, size) => size === 1 ? String(start + 1) : (start + 1) + "–" + (start + size);
const commodityKey = (name) => name.trim().replace(/\s+/g, " ").toLowerCase();
const commodityPalette = [
  "#6fc6ff", "#f3bd63", "#ce9cff", "#76d696", "#fc8591", "#63e3df",
  "#e49c57", "#b9c96c", "#e993cc", "#8fa7ed", "#fae790", "#b38a75",
];
const cargoStatus = { load: "Load", unload: "Unload", aboard: "Aboard", planned: "Loaded earlier" };

function setText(node, text) {
  if (node.textContent !== text) node.textContent = text;
}

const shipModels = new Map();

/** Fetch and parse each hull model once; a failure is forgotten so that it can be retried. */
function loadShipModel(url) {
  if (!shipModels.has(url)) {
    const request = fetch(url).then(async (response) => {
      if (!response.ok) throw new Error("HTTP " + response.status);
      return parseShipModel(await response.arrayBuffer());
    });
    request.catch(() => shipModels.delete(url));
    shipModels.set(url, request);
  }
  return shipModels.get(url);
}

/**
 * Place a ship's grids: on their nodes in its model or, without a model, axis-aligned at their
 * scene origins. A ship still waiting for its model leaves out grids it has no scene origin for.
 */
export function buildShipFrame(ship, model) {
  const nodes = new Map(model?.grids.map((node) => [node.name, node]));
  const byBay = new Map();
  const bayLabels = new Map();
  const grids = ship.bays.flatMap((bay) => {
    byBay.set(bay.id, bay);
    const parts = bay.grids.flatMap(({ node, scene_origin, offset, width, height, length }, index) => {
      const placed = nodes.get(node);
      if (model && !placed) throw new Error("The hull model has no grid " + node);
      const position = placed?.position ?? scene_origin ?? (ship.scene?.model ? undefined : offset ?? { x: 0, y: 0, z: 0 });
      return position ? [{
        id: bay.id + "/" + index,
        bay: bay.id,
        name: bay.name,
        position,
        axes: placed?.axes,
        dimensions: { width, height, length },
      }] : [];
    });
    if (parts.length) {
      const points = parts.flatMap(({ position, dimensions, axes }) => corners(position, dimensions, axes));
      const middle = (axis) => (Math.min(...points.map((p) => p[axis])) + Math.max(...points.map((p) => p[axis]))) / 2;
      bayLabels.set(bay.id, {
        name: bay.name,
        position: { x: middle("x"), y: Math.max(...points.map((p) => p.y)) + 0.8, z: middle("z") },
      });
    }
    return parts;
  });
  const byGrid = new Map(grids.map((grid) => [grid.id, grid]));
  return { byBay, byGrid, bayLabels, grids, hull: model?.hull, ship: { name: ship.name, ...ship.scene } };
}

export function plottedBox(record, kind, color, frame, missionName, locationName) {
  const { lot, bay, placement } = record;
  const placed = frame.byGrid.get(bay + "/" + placement.gridIndex);
  if (!placed) return null;
  const { x, y, z } = placement.position;
  const { width, height, length } = placement.dimensions;
  const compartment = frame.byBay.get(bay);
  const grid = compartment.grids[placement.gridIndex];
  const column = (grid.offset?.x ?? 0) + x - Math.min(...compartment.grids.map((part) => part.offset?.x ?? 0));
  const row = (grid.offset?.z ?? 0) + z - Math.min(...compartment.grids.map((part) => part.offset?.z ?? 0));
  const level = (grid.offset?.y ?? 0) + y;
  const size = sizeOf(record);
  return {
    id: placement.crateId,
    bay,
    kind,
    commodity: lot.commodity,
    color,
    level,
    position: cellPoint(placed.position, placed.axes, x, y, z),
    axes: placed.axes,
    dimensions: placement.dimensions,
    label: size + " SCU",
    detail: [
      cargoStatus[kind] + ": " + size + " SCU " + lot.commodity,
      compartment.name,
      "Columns " + range(column, width) + ", rows " + range(row, length) + ", levels " + range(level, height),
      missionName(lot.mission),
      lot.delivery && "Deliver to " + locationName(lot.delivery),
    ].filter(Boolean).join(". "),
  };
}

/** "Front bay", "Front bay and Bay 1", or "Front bay, Bay 1 and Bay 2". */
export function nameList(names) {
  return names.length < 2 ? names.join("") : names.slice(0, -1).join(", ") + " and " + names.at(-1);
}

export function createCargoScenePanel({ missionName, locationName, onFocus }) {
  const panel = $("cargo-scene-panel");
  const stagesNode = $("cargo-scene-stages");
  const detail = $("cargo-scene-detail");
  const resources = $("cargo-scene-resources");
  const levelSelect = $("cargo-scene-level");
  const canvas = $("cargo-scene");
  const panButton = $("cargo-scene-pan");
  const labelsToggle = $("cargo-scene-show-labels");
  const labelsKey = "star-map-companion-show-cargo-box-labels";
  const colors = new Map();
  let selectedBox;
  let focusedBay = "";
  let showLabels = true;
  try {
    showLabels = localStorage.getItem(labelsKey) !== "false";
  } catch {
    // Labels start on when storage is unavailable.
  }
  const controls = createCargoSceneView(canvas, {
    onSelect: selectBox,
  });

  function selectBox(box) {
    selectedBox = box?.id ?? null;
    controls.setSelectedBox(selectedBox);
    setText(detail, box?.detail ?? "");
    for (const button of resources.querySelectorAll("button")) {
      button.setAttribute("aria-pressed", String(button.dataset.commodity === (box && commodityKey(box.commodity))));
    }
  }

  function setShowLabels(show) {
    showLabels = show;
    labelsToggle.setAttribute("aria-pressed", String(show));
    controls.setShowLabels(show);
  }

  setShowLabels(showLabels);
  labelsToggle.addEventListener("click", () => {
    setShowLabels(!showLabels);
    try {
      localStorage.setItem(labelsKey, String(showLabels));
    } catch {
      // The setting remains active for this page if storage is unavailable.
    }
  });

  // Keep the ship clear of the text and controls floating over the view.
  const overlays = { top: panel.querySelector(".scene-status"), bottom: panel.querySelector(".scene-key") };
  const observer = new ResizeObserver(() => {
    const view = canvas.getBoundingClientRect();
    if (!view.height) return;
    const cover = (edge) => Math.min(view.height * 0.3, edge);
    controls.setInsets?.({
      top: cover(overlays.top.getBoundingClientRect().bottom - view.top),
      bottom: cover(view.bottom - overlays.bottom.getBoundingClientRect().top),
      left: 16, right: 16,
    });
  });
  for (const node of [canvas, overlays.top, overlays.bottom]) observer.observe(node);

  function colorFor(commodity) {
    const key = commodityKey(commodity);
    if (!colors.has(key)) {
      const index = colors.size;
      const hue = (index * 137.508) % 360;
      const lightness = [67, 79, 57][Math.floor(index / commodityPalette.length) % 3];
      colors.set(key, commodityPalette[index] ?? `hsl(${hue.toFixed(2)}, 76%, ${lightness}%)`);
    }
    return colors.get(key);
  }
  const controlActions = {
    left: () => controls.rotate(-28, 0),
    right: () => controls.rotate(28, 0),
    "zoom-in": () => controls.zoom(1.18),
    "zoom-out": () => controls.zoom(1 / 1.18),
    reset: () => controls.reset(),
  };
  for (const [id, action] of Object.entries(controlActions)) {
    $("cargo-scene-" + id).addEventListener("click", action);
  }
  panButton.addEventListener("click", () => {
    const enabled = panButton.getAttribute("aria-pressed") !== "true";
    panButton.setAttribute("aria-pressed", String(enabled));
    canvas.classList.toggle("is-panning", enabled);
    controls.setPanMode(enabled);
  });
  levelSelect.addEventListener("change", renderScene);

  let currentShip;
  let frame;
  let current;
  let stageKey = "";
  let stageIndex = 0;
  let signature = "";
  // Shown in place of the instructions while there is no plan to describe.
  let planNote = "";

  function updateBayFocus() {
    const selected = frame.byBay.get(focusedBay);
    // A single bay needs no selection to offer its stack levels.
    const bay = selected ?? (frame.byBay.size === 1 ? [...frame.byBay.values()][0] : undefined);
    const levels = new Set(bay?.grids.flatMap(({ offset, height }) =>
      Array.from({ length: height }, (_, index) => (offset?.y ?? 0) + index)));
    $("cargo-scene-level-field").hidden = levels.size < 2;
    levelSelect.replaceChildren(new Option("All", ""), ...[...levels].sort((a, b) => a - b)
      .map((level) => new Option(level + 1, level)));
    controls.setFocusedGrids(selected ? frame.grids.filter((grid) => grid.bay === selected.id) : []);
  }

  function renderResources(boxes) {
    const groups = new Map();
    for (const box of boxes) {
      const key = commodityKey(box.commodity);
      if (!groups.has(key)) groups.set(key, []);
      groups.get(key).push(box);
    }
    resources.hidden = !groups.size;
    resources.replaceChildren(...[...groups].sort(([a], [b]) => a.localeCompare(b)).map(([key, group]) => {
      const [{ commodity, color }] = group;
      const item = document.createElement("li");
      const button = document.createElement("button");
      button.type = "button";
      button.dataset.commodity = key;
      button.textContent = commodity + (group.length > 1 ? " ×" + group.length : "");
      button.style.setProperty("--commodity-color", color);
      button.title = group.length > 1 ? "Cycle through " + commodity + " crates" : "Select the " + commodity + " crate";
      button.addEventListener("click", () => {
        const index = group.findIndex(({ id }) => id === selectedBox);
        selectBox(group[(index + 1) % group.length]);
      });
      item.append(button);
      return item;
    }));
  }

  function renderScene() {
    const stage = stageIndex < 0 ? current.overview : current.stages[stageIndex];
    const categories = {
      load: stage?.load ?? [],
      unload: stage?.unload ?? [],
      aboard: stage?.aboard ?? current.aboard,
      planned: stage?.planned ?? [],
    };
    const bayId = focusedBay;
    const level = levelSelect.value === "" ? null : Number(levelSelect.value);
    const boxes = Object.entries(categories).flatMap(([kind, records]) => records
      .filter(({ bay }) => !bayId || bay === bayId)
      .map((record) => plottedBox(record, kind, colorFor(record.lot.commodity), frame, missionName, locationName))
      .filter((box) => box && (level === null || (box.level <= level && level < box.level + box.dimensions.height))));
    const nextSignature = JSON.stringify([bayId, level, boxes]);
    if (signature !== nextSignature) {
      signature = nextSignature;
      const activeBays = bayId ? [bayId] : [...new Set(boxes.map(({ bay }) => bay))];
      const labels = [...(frame.ship.labels ?? []), ...activeBays.map((bay) => frame.bayLabels.get(bay)).filter(Boolean)];
      controls.setScene({ ship: { ...frame.ship, labels }, grids: frame.grids, boxes, hull: frame.hull });
      renderResources(boxes);
    }
    $("cargo-scene-planned-legend").hidden = !boxes.some(({ kind }) => kind === "planned");
    selectBox(boxes.find((box) => box.id === selectedBox));

    const action = $("cargo-scene-action");
    if (stage) {
      const target = stage.action === "pickup" ? stage.load : stage.unload;
      const count = target.length;
      const amount = target.reduce((sum, record) => sum + sizeOf(record), 0);
      const bays = [...new Set(target.map(({ bay }) => frame.byBay.get(bay)?.name).filter(Boolean))];
      const pickup = stage.action === "pickup";
      const where = bays.length > 4 ? bays.length + " bays" : nameList(bays);
      setText(action, count ?
        actionLabel(stage.action) + " " + count + (count === 1 ? " box" : " boxes") + ", " + amount + " SCU, " +
          (pickup ? "into " : "from ") + where + "." + (stageIndex > 0 ? " Shown after the earlier steps here." : "") :
        "No boxes to " + actionLabel(stage.action).toLowerCase() + " here have a place on the grid yet.");
      panel.dataset.action = stage.action;
    } else {
      setText(action, planNote || (categories.aboard.length ?
        categories.aboard.length + (categories.aboard.length === 1 ? " box" : " boxes") + " on the grid." :
        "Nothing to load yet. Put a mission on the route to plan its boxes."));
      delete panel.dataset.action;
    }

    const notes = [];
    if ((bayId || level !== null) && !boxes.length && frame.grids.length) notes.push(level === null ? "No boxes in this bay at this step." : "No boxes on this level.");
    if (stage && !stage.load.length && !stage.unload.length && !stage.unpositioned.length) {
      notes.push("Enter the boxes for this cargo in the flight plan to see where they go.");
    }
    for (const [label, rows] of [
      [stage ? actionLabel(stage.action) : "", stage?.unpositioned ?? []],
      ["Aboard", stage?.unpositionedAboard ?? current.unpositionedAboard],
      ["Loaded earlier", stage?.unpositionedPlanned ?? []],
    ]) {
      for (const { lot, spaces } of rows) {
        const assignment = spaces.map(({ bay, amount }) => amount + " SCU in " + frame.byBay.get(bay)?.name).join(", ");
        // Cargo without a bay is already listed with the reason.
        if (assignment) notes.push([label, lot.commodity].filter(Boolean).join(" ") + ": " + assignment + ". Enter its boxes to see exact positions.");
      }
    }
    $("cargo-scene-notes").replaceChildren(...notes.map((note) => {
      const item = document.createElement("li");
      item.textContent = note;
      return item;
    }));
  }

  function renderStages() {
    const { visit, reached, stages, overview } = current;
    setText($("cargo-scene-stop"), visit ?
      (reached ? "At " : "Next: ") + locationName(visit.location) : "Cargo aboard");
    panel.dataset.reached = String(reached);
    if (visit) panel.dataset.location = visit.location;
    else delete panel.dataset.location;
    stagesNode.hidden = stages.length < 2;
    const entries = stages.map(({ action, mission }, index) => ({ index, label: actionLabel(action) + " " + missionName(mission) }));
    if (overview) entries.unshift({ index: -1, label: overview.action === "pickup" ? "Load everything" : "Unload everything" });
    stagesNode.replaceChildren(...(stagesNode.hidden ? [] : entries.map(({ index, label }) => {
      const control = document.createElement("button");
      control.type = "button";
      control.textContent = control.title = label;
      control.setAttribute("aria-pressed", String(stageIndex === index));
      control.addEventListener("click", () => {
        stageIndex = index;
        for (const button of stagesNode.children) {
          button.setAttribute("aria-pressed", String(button === control));
        }
        renderScene();
      });
      return control;
    })));
  }

  function setHullNote(text) {
    const note = $("cargo-scene-hull");
    note.hidden = !text;
    setText(note, text);
  }

  function showModel(ship) {
    const waiting = frame;
    setHullNote("Loading hull model…");
    loadShipModel(ship.scene.model).then((model) => buildShipFrame(ship, model)).then((loaded) => {
      // Ignore a model that arrives after another ship was selected.
      if (frame !== waiting || currentShip !== ship.id) return;
      frame = loaded;
      setHullNote("");
      const level = levelSelect.value;
      updateBayFocus();
      levelSelect.value = level;
      signature = "";
      renderScene();
      controls.reset();
    }).catch((error) => {
      console.warn("Hull model " + ship.scene.model + " could not be loaded:", error);
      if (frame !== waiting || currentShip !== ship.id) return;
      setHullNote("The hull model could not be loaded" +
        (frame.grids.length ? "; the cargo grids are shown alone." : ", so the cargo grids cannot be drawn."));
    });
  }

  return {
    get focusedBay() { return focusedBay; },
    /** Close in on one bay, or show the whole ship with "". */
    focusBay(bay) {
      if (bay && !frame.byBay.has(bay)) return;
      focusedBay = bay;
      updateBayFocus();
      renderScene();
      onFocus?.();
    },
    update(ship, plan, visits, location, lots = []) {
      panel.hidden = !ship;
      if (!ship) {
        currentShip = null;
        focusedBay = "";
        return;
      }
      const newShip = ship.id !== currentShip;
      if (newShip) {
        currentShip = ship.id;
        frame = buildShipFrame(ship);
        signature = "";
        stageKey = "";
        focusedBay = "";
        updateBayFocus();
        selectBox(null);
        controls.reset();
      }
      planNote = plan ? "" : location.problem || "Updating the cargo plan…";
      if (!plan) {
        if (newShip) {
          // Nothing of the previous ship may stay on screen while its plan is missing.
          current = buildCargoSceneState(null, [], location);
          renderStages();
          renderScene();
          if (ship.scene?.model) showModel(ship);
        }
        setText($("cargo-scene-action"), planNote);
        return;
      }
      for (const { commodity } of lots) colorFor(commodity);
      current = buildCargoSceneState(plan, visits, location);
      const key = JSON.stringify([current.visit?.location, current.stages.map(({ action, mission }) => [action, mission])]);
      if (key !== stageKey) {
        stageKey = key;
        stageIndex = current.overview ? -1 : 0;
      }
      renderStages();
      renderScene();
      if (newShip) {
        if (ship.scene?.model) showModel(ship);
        else setHullNote("Hull model not available yet; the cargo grids are shown alone.");
      }
    },
  };
}

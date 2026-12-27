import { buildCargoSceneState } from "./cargo-scene-state.js";
import { createCargoSceneView } from "./cargo-scene-view.js";

const $ = (id) => document.getElementById(id);
const sizeOf = ({ placement: { dimensions: { width, height, length } } }) => width * height * length;
const actionLabel = (action) => action === "pickup" ? "Load" : "Unload";
const range = (start, size) => size === 1 ? String(start + 1) : (start + 1) + "–" + (start + size);
const commodityKey = (name) => name.trim().replace(/\s+/g, " ").toLowerCase();
const commodityPalette = [
  "#6fc6ff", "#f3bd63", "#ce9cff", "#76d696", "#fc8591", "#63e3df",
  "#e49c57", "#b9c96c", "#e993cc", "#8fa7ed", "#fae790", "#b38a75",
];
const cargoStatus = { load: "Load", unload: "Unload", aboard: "Aboard", planned: "Earlier planned load" };

function setText(node, text) {
  if (node.textContent !== text) node.textContent = text;
}

function buildShipFrame(ship) {
  const byBay = new Map();
  const bayLabels = new Map();
  const grids = ship.bays.flatMap((bay) => {
    byBay.set(bay.id, bay);
    const parts = bay.grids.map(({ scene_origin, offset, width, height, length }, index) => ({
      id: bay.id + "/" + index,
      bay: bay.id,
      name: bay.name,
      position: scene_origin ?? offset ?? { x: 0, y: 0, z: 0 },
      dimensions: { width, height, length },
    }));
    if (parts.length) bayLabels.set(bay.id, {
      name: bay.name,
      position: {
        x: (Math.min(...parts.map(({ position }) => position.x)) +
          Math.max(...parts.map(({ position, dimensions }) => position.x + dimensions.width))) / 2,
        y: Math.max(...parts.map(({ position, dimensions }) => position.y + dimensions.height)) + 0.8,
        z: (Math.min(...parts.map(({ position }) => position.z)) +
          Math.max(...parts.map(({ position, dimensions }) => position.z + dimensions.length))) / 2,
      },
    });
    return parts;
  });
  const byGrid = new Map(grids.map((grid) => [grid.id, grid]));
  return { byBay, byGrid, bayLabels, grids, ship: { name: ship.name, ...ship.scene } };
}

function plottedBox(record, kind, color, frame, missionName, locationName) {
  const { lot, bay, placement } = record;
  const origin = frame.byGrid.get(bay + "/" + placement.gridIndex)?.position;
  if (!origin) return null;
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
    position: { x: origin.x + x, y: origin.y + y, z: origin.z + z },
    dimensions: placement.dimensions,
    label: size + " SCU",
    detail: [
      cargoStatus[kind] + " · " + size + " SCU " + lot.commodity,
      compartment.name,
      "Columns " + range(column, width) + ", rows " + range(row, length) + ", levels " + range(level, height),
      missionName(lot.mission),
      lot.delivery && "Deliver to " + locationName(lot.delivery),
    ].filter(Boolean).join(" · "),
  };
}

export function createCargoScenePanel({ missionName, locationName }) {
  const panel = $("cargo-scene-panel");
  const stagesNode = $("cargo-scene-stages");
  const detail = $("cargo-scene-detail");
  const resources = $("cargo-scene-resources");
  const baySelect = $("cargo-scene-bay");
  const levelSelect = $("cargo-scene-level");
  const canvas = $("cargo-scene");
  const panButton = $("cargo-scene-pan");
  const labelsToggle = $("cargo-scene-show-labels");
  const labelsKey = "star-map-companion-show-cargo-box-labels";
  const colors = new Map();
  let selectedBox;
  try {
    labelsToggle.checked = localStorage.getItem(labelsKey) !== "false";
  } catch {
    labelsToggle.checked = true;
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

  controls.setShowLabels(labelsToggle.checked);
  labelsToggle.addEventListener("change", () => {
    controls.setShowLabels(labelsToggle.checked);
    try {
      localStorage.setItem(labelsKey, String(labelsToggle.checked));
    } catch {
      // The setting remains active for this page if storage is unavailable.
    }
  });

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
  baySelect.addEventListener("change", () => {
    updateBayFocus();
    renderScene();
  });
  levelSelect.addEventListener("change", renderScene);

  let currentShip;
  let frame;
  let current;
  let stageKey = "";
  let stageIndex = 0;
  let signature = "";

  function updateBayFocus() {
    const selected = frame.byBay.get(baySelect.value);
    // A single bay needs no selection to offer its stack levels.
    const bay = selected ?? (frame.byBay.size === 1 ? [...frame.byBay.values()][0] : undefined);
    const levels = new Set(bay?.grids.flatMap(({ offset, height }) =>
      Array.from({ length: height }, (_, index) => (offset?.y ?? 0) + index)));
    $("cargo-scene-level-field").hidden = levels.size < 2;
    levelSelect.replaceChildren(new Option("All levels", ""), ...[...levels].sort((a, b) => a - b)
      .map((level) => new Option("Level " + (level + 1), level)));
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
    const bayId = baySelect.value;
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
      controls.setScene({ ship: { ...frame.ship, labels }, grids: frame.grids, boxes });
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
      setText(action, [
        actionLabel(stage.action), stageIndex < 0 ? "All missions at this stop" : missionName(stage.mission),
        count && (count + (count === 1 ? " box" : " boxes") + " · " + amount + " SCU"),
        bays.join(", "),
        stageIndex > 0 && "Preview after earlier actions at this stop",
      ].filter(Boolean).join(" · "));
      panel.dataset.action = stage.action;
    } else {
      setText(action, categories.aboard.length ? categories.aboard.length + " boxes with assigned positions" : "Enter box counts at a pickup to see positions.");
      delete panel.dataset.action;
    }

    const notes = [];
    if ((bayId || level !== null) && !boxes.length) notes.push(level === null ? "No positioned boxes in this bay." : "No positioned boxes at this level.");
    if (stage && !stage.load.length && !stage.unload.length && !stage.unpositioned.length) {
      notes.push("Enter box counts for this shipment to show its grid positions.");
    }
    for (const [label, rows] of [
      [stage ? actionLabel(stage.action) : "", stage?.unpositioned ?? []],
      ["Aboard", stage?.unpositionedAboard ?? current.unpositionedAboard],
      ["Earlier planned load", stage?.unpositionedPlanned ?? []],
    ]) {
      for (const { lot, spaces } of rows) {
        const assignment = spaces.map(({ bay, amount }) => frame.byBay.get(bay)?.name + " " + amount + " SCU").join(" / ");
        notes.push([label, lot.commodity, assignment || "No bay assigned", "Box positions unavailable"].join(" · "));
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
      (reached ? "At " : "Next cargo stop · ") + locationName(visit.location) : "Cargo aboard");
    panel.dataset.reached = String(reached);
    if (visit) panel.dataset.location = visit.location;
    else delete panel.dataset.location;
    stagesNode.hidden = stages.length < 2;
    const entries = stages.map(({ action, mission }, index) => ({ index, label: (index + 1) + " · " + actionLabel(action), mission }));
    if (overview) entries.unshift({ index: -1, label: overview.action === "pickup" ? "All pickups" : "All deliveries" });
    stagesNode.replaceChildren(...(stagesNode.hidden ? [] : entries.map(({ index, label, mission }) => {
      const control = document.createElement("button");
      control.type = "button";
      control.className = "button";
      control.textContent = label;
      if (mission !== undefined) control.setAttribute("aria-label", label + " " + missionName(mission));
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

  return {
    update(ship, plan, visits, location, lots = []) {
      panel.hidden = !ship;
      if (!ship) {
        currentShip = null;
        return;
      }
      if (ship.id !== currentShip) {
        currentShip = ship.id;
        frame = buildShipFrame(ship);
        signature = "";
        stageKey = "";
        baySelect.replaceChildren(new Option("Whole ship", ""), ...ship.bays.map(({ id, name }) => new Option(name, id)));
        baySelect.parentElement.hidden = ship.bays.length < 2;
        $("cargo-scene-hull").hidden = Boolean(ship.scene?.hologram);
        updateBayFocus();
        selectBox(null);
        controls.reset();
      }
      if (!plan && signature) {
        setText($("cargo-scene-action"), "Updating cargo plan…");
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
    },
  };
}

import { renderBayGrids } from "./bay-grid-view.js";

const $ = (id) => document.getElementById(id);
const sizeOf = ({ placement: { dimensions: { width, height, length } } }) => width * height * length;

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text) node.textContent = text;
  if (className) node.className = className;
  return node;
}

function control(text, pressed, handler) {
  const button = element("button", text, "button");
  button.type = "button";
  button.setAttribute("aria-pressed", String(pressed));
  button.addEventListener("click", handler);
  return button;
}

function layersFor(bay) {
  const layers = new Set();
  for (const { height, offset } of bay.grids) {
    const first = offset?.y ?? 0;
    for (let layer = first; layer < first + height; layer++) layers.add(layer);
  }
  return [...layers].sort((a, b) => a - b);
}

function boxLevels(bay, { placement }) {
  const start = (bay.grids[placement.gridIndex]?.offset?.y ?? 0) + placement.position.y;
  return [start, start + placement.dimensions.height];
}

const range = (start, width) => width === 1 ? String(start + 1) : (start + 1) + "–" + (start + width);

/** Ships grouped by manufacturer, both sorted, labelled so type-ahead matches the model name. */
export function shipGroups(ships) {
  const groups = new Map();
  for (const { id, name, manufacturer, capacity } of ships) {
    const model = name.startsWith(manufacturer + " ") ? name.slice(manufacturer.length + 1) : name;
    if (!groups.has(manufacturer)) groups.set(manufacturer, []);
    groups.get(manufacturer).push({ id, model, label: model + " · " + capacity + " SCU" });
  }
  const compare = (left, right) => left.localeCompare(right, undefined, { numeric: true });
  return [...groups].sort(([a], [b]) => compare(a, b)).map(([manufacturer, options]) =>
    ({ manufacturer, options: options.sort((a, b) => compare(a.model, b.model)) }));
}

/** A short description of the container sizes a bay accepts, or "" when unrestricted. */
export function containerLimit({ grids, max_container_scu: max }) {
  const min = grids.every((grid) => grid.min_container_scu) ?
    Math.min(...grids.map((grid) => grid.min_container_scu)) : 1;
  if (min === max) return max + " SCU containers only";
  if (min > 1) return max ? "Containers " + min + "–" + max + " SCU" : "Min container " + min + " SCU";
  return max ? "Max container " + max + " SCU" : "";
}

/** Ships with a hull model have their grids placed in a verified frame. */
export function orientationNote(ship) {
  if (!ship.scene?.model) return "Top view.";
  if (["hull-a", "hull-b", "hull-c"].includes(ship.id)) {
    return "Seen from the open side of each cargo arm. Level 1 is against the arm.";
  }
  return ship.id === "railen" ?
    "Seen from the open side of each rack. Columns run from port to starboard (bottom to top on the side racks), rows from nose to aft. Level 1 is against the rack." :
    "Top view. Columns run from port to starboard, rows from nose to aft.";
}

export function createCargoDiagram({ missionName, locationName, onClose }) {
  const dialog = $("cargo-diagram");
  const selector = $("cargo-diagram-bays");
  let current = null;
  let bayId;
  let layer;
  let focusedCrate;

  $("cargo-diagram-close").addEventListener("click", () => dialog.close());
  dialog.addEventListener("close", () => {
    current = null;
    onClose();
  });

  function choose(bay) {
    bayId = bay.id;
    focusedCrate = null;
    layer = current.layout.target.reduce((min, box) => box.bay === bay.id ?
      Math.min(min, boxLevels(bay, box)[0]) : min, Infinity);
    if (!Number.isFinite(layer)) layer = layersFor(bay)[0];
  }

  function describeCrate(bay, box) {
    const { lot, placement } = box;
    const grid = bay.grids[placement.gridIndex];
    const originX = Math.min(...bay.grids.map((part) => part.offset?.x ?? 0));
    const originZ = Math.min(...bay.grids.map((part) => part.offset?.z ?? 0));
    const x = (grid?.offset?.x ?? 0) + placement.position.x - originX;
    const z = (grid?.offset?.z ?? 0) + placement.position.z - originZ;
    const [bottom] = boxLevels(bay, box);
    const { width, height, length } = placement.dimensions;
    return [
      sizeOf(box) + " SCU " + lot.commodity,
      grid?.name,
      "Columns " + range(x, width) + ", rows " + range(z, length) + ", levels " + range(bottom, height),
      missionName(lot.mission),
      lot.delivery && "Deliver to " + locationName(lot.delivery),
    ].filter(Boolean).join(" · ");
  }

  function renderBaySelector(ship, target, estimates) {
    selector.hidden = ship.bays.length < 2;
    selector.style.setProperty("--bay-columns", Math.max(...ship.bays.map((bay) => bay.overview.column)));
    selector.dataset.ship = ship.id;
    selector.replaceChildren(...ship.bays.map((bay) => {
      const boxes = target.filter((record) => record.bay === bay.id);
      const amount = estimates.reduce((sum, row) => sum +
        row.spaces.filter((space) => space.bay === bay.id).reduce((subtotal, space) => subtotal + space.amount, 0), 0);
      const button = control(bay.name, bay.id === bayId, () => {
        choose(bay);
        render();
        selector.querySelector('[aria-pressed="true"]')?.focus();
      });
      button.style.gridColumn = bay.overview.column;
      button.style.gridRow = bay.overview.row;
      button.dataset.target = String(Boolean(boxes.length || amount));
      if (boxes.length) button.append(element("span", boxes.length + (boxes.length === 1 ? " box" : " boxes")));
      else if (amount) button.append(element("span", amount + " SCU"));
      return button;
    }));
  }

  function render() {
    const { ship, layout, purpose, title, subtitle } = current;
    const { target, context, unpositioned, unpositionedContext = [] } = layout;
    const bay = ship.bays.find(({ id }) => id === bayId);
    const levels = layersFor(bay);
    const boxesHere = target.filter((box) => box.bay === bayId);
    const othersHere = context.filter((box) => box.bay === bayId);
    dialog.dataset.purpose = purpose;
    $("cargo-diagram-title").textContent = title;
    $("cargo-diagram-context").textContent = subtitle;
    $("cargo-diagram-ship").textContent = ship.name;
    $("cargo-diagram-orientation").textContent = ship.orientation;
    $("cargo-diagram-bay-name").textContent = bay.name;
    $("cargo-diagram-bay-total").textContent = boxesHere.length ?
      boxesHere.length + (boxesHere.length === 1 ? " box" : " boxes") + " · " +
      boxesHere.reduce((sum, box) => sum + sizeOf(box), 0) + " SCU" : bay.capacity + " SCU capacity";
    renderBaySelector(ship, target, unpositioned);

    const key = (name, className) => {
      const item = element("span");
      item.append(element("i", "", className), document.createTextNode(name));
      return item;
    };
    $("cargo-diagram-legend").replaceChildren(
      key(purpose === "pickup" ? "Load here" : purpose === "delivery" ? "Unload here" : "Assigned aboard", "legend-target"),
      key("Other planned cargo", "legend-other"), key("1-SCU grid cell", "legend-cell"),
    );
    $("cargo-diagram-layers").replaceChildren(...levels.map((level) => {
      const withTarget = boxesHere.some((box) => {
        const [bottom, top] = boxLevels(bay, box);
        return level >= bottom && level < top;
      });
      const button = control("Level " + (level + 1), level === layer, () => {
        layer = level;
        focusedCrate = null;
        render();
        $("cargo-diagram-layers").querySelector('[aria-pressed="true"]')?.focus();
      });
      button.dataset.target = String(withTarget);
      if (withTarget) button.setAttribute("aria-label", "Level " + (level + 1) + ", contains highlighted cargo");
      return button;
    }));

    const humanNames = (items) => items.map((box) => ({
      ...box,
      lot: { ...box.lot, mission: missionName(box.lot.mission), delivery: box.lot.delivery && locationName(box.lot.delivery) },
    }));
    $("cargo-diagram-grids").replaceChildren(renderBayGrids({
      bay, target: humanNames(boxesHere), context: humanNames(othersHere), layer, purpose,
      onSelect({ record }) {
        focusedCrate = [...boxesHere, ...othersHere].find((box) => box.placement.crateId === record.placement.crateId);
        $("cargo-diagram-crate").textContent = describeCrate(bay, focusedCrate);
      },
    }));
    $("cargo-diagram-crate").textContent = focusedCrate ? describeCrate(bay, focusedCrate) :
      boxesHere.length || othersHere.length ? "Select a box to see its resource, delivery and grid coordinates." : "";

    const notes = [];
    if (!target.length && !unpositioned.length) {
      notes.push(purpose === "aboard" ? "No cargo is assigned aboard." :
        "Enter box counts on the pickup to show grid positions.");
    }
    for (const { lot, spaces } of unpositioned) {
      const assigned = spaces.map(({ bay: id, amount }) => {
        const label = ship.bays.find(({ id: candidate }) => candidate === id)?.name ?? id;
        return label + " " + amount + " SCU";
      });
      if (assigned.length) notes.push(lot.commodity + " · " + assigned.join(" / ") + ". Enter box counts for exact cells.");
      else notes.push(lot.amount + " SCU of " + lot.commodity + " has no bay assignment.");
    }
    const otherVolume = unpositionedContext.reduce((sum, { spaces }) => sum + spaces
      .filter((space) => space.bay === bay.id).reduce((total, space) => total + space.amount, 0), 0);
    if (otherVolume) notes.push(otherVolume + " SCU of other cargo in this bay has no recorded box positions.");
    if (boxesHere.length || othersHere.length) {
      notes.push(orientationNote(ship));
      notes.push("A tall box appears on every level it occupies.");
    }
    $("cargo-diagram-notes").replaceChildren(...notes.map((note) => element("li", note)));
  }

  function display(model, preferredBay) {
    const previous = current;
    if (!preferredBay && dialog.open && previous?.ship.id === model.ship.id && previous.title === model.title &&
        previous.subtitle === model.subtitle && JSON.stringify(previous.layout) === JSON.stringify(model.layout)) return;
    current = model;
    const selected = model.ship.bays.find(({ id }) => id === (preferredBay ?? bayId));
    if (!selected || preferredBay || previous?.ship.id !== model.ship.id) {
      const suggested = model.layout.target[0]?.bay ?? model.layout.unpositioned[0]?.spaces[0]?.bay;
      choose(model.ship.bays.find(({ id }) => id === (preferredBay ?? suggested)) ?? model.ship.bays[0]);
    } else if (focusedCrate) {
      focusedCrate = [...model.layout.target, ...model.layout.context].find((box) =>
        box.bay === bayId && box.placement.crateId === focusedCrate.placement.crateId);
    }
    render();
  }

  return {
    get isOpen() { return dialog.open; },
    open(model, preferredBay) {
      display(model, preferredBay);
      if (!dialog.open) dialog.showModal();
      $("cargo-diagram-close").focus();
    },
    update: display,
    close() { if (dialog.open) dialog.close(); },
  };
}

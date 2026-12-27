import { BOX_SIZES, boxCargo, normalizeBoxCounts } from "./mission-cargo.js";

const byId = (id) => document.getElementById(id);
const resourceKey = (value) => value.trim().toLocaleLowerCase();

export function describeBoxes(boxes) {
  return boxes.map(({ size, count }) => count + " × " + size + " SCU").join(" + ");
}

export function createCrateEditor({ locationName, resources, recommend, save }) {
  const dialog = byId("crate-dialog");
  const resource = byId("crate-resource");
  const destination = byId("crate-destination");
  const feedback = byId("crate-feedback");
  const entries = byId("crate-list");
  const submit = byId("crate-save");
  const counts = new Map();
  let context;
  let editing = -1;
  let records = [];

  for (const size of BOX_SIZES) {
    const label = document.createElement("label");
    label.textContent = size + " SCU";
    const input = document.createElement("input");
    input.type = "number";
    input.min = "0";
    input.max = "1024";
    input.step = "1";
    input.inputMode = "numeric";
    input.placeholder = "0";
    input.dataset.boxSize = size;
    label.append(input);
    counts.set(size, input);
    byId("crate-sizes").append(label);
  }

  function readCounts() {
    return normalizeBoxCounts(Object.fromEntries(
      [...counts].map(([size, input]) => [size, Number(input.value)]),
    ));
  }

  function updateTotal() {
    const entered = readCounts();
    const number = Object.values(entered).reduce((sum, value) => sum + value, 0);
    byId("crate-total").textContent = boxCargo(entered) + " SCU in " + number + (number === 1 ? " box" : " boxes");
  }

  function prepare(entry, index = -1) {
    editing = index;
    resource.value = entry?.commodity ?? "";
    destination.value = entry?.delivery ?? "";
    for (const [size, input] of counts) input.value = entry?.counts[size] ?? "";
    submit.textContent = index >= 0 ? "Update boxes" : "Save boxes";
    feedback.textContent = "";
    updateTotal();
  }

  function change(next) {
    if (!save(context.mission, context.location, next)) {
      feedback.textContent = "This pickup has changed. Close the dialog and open it again.";
      return false;
    }
    records = next;
    return true;
  }

  function entryButton(label, description, handler) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "button quiet";
    button.textContent = label;
    button.setAttribute("aria-label", label + " " + description + " boxes");
    button.addEventListener("click", handler);
    return button;
  }

  function renderEntries() {
    entries.parentElement.hidden = records.length === 0;
    entries.replaceChildren(...records.map((entry, index) => {
      const row = document.createElement("li");
      const description = document.createElement("div");
      const label = document.createElement("strong");
      label.textContent = entry.commodity + (entry.delivery ? " to " + locationName(entry.delivery) : "");
      const quantity = document.createElement("p");
      quantity.textContent = describeBoxes(Object.entries(entry.counts).map(([size, count]) => ({ size, count })));
      const result = document.createElement("p");
      result.className = "crate-recommendation";
      result.textContent = recommend(context.mission, context.location, entry);
      description.append(label, quantity, result);
      const actions = document.createElement("div");
      actions.className = "crate-entry-actions";
      actions.append(entryButton("Edit", entry.commodity, () => {
        prepare(entry, index);
        resource.focus();
      }), entryButton("Remove", entry.commodity, () => {
        if (!change(records.filter((_, position) => position !== index))) return;
        prepare();
        renderEntries();
        feedback.textContent = "Boxes removed.";
        resource.focus();
      }));
      row.append(description, actions);
      return row;
    }));
  }

  byId("crate-form").addEventListener("input", updateTotal);
  byId("crate-dialog-close").addEventListener("click", () => dialog.close());
  byId("crate-clear").addEventListener("click", () => { prepare(); resource.focus(); });
  byId("crate-form").addEventListener("submit", (event) => {
    event.preventDefault();
    const commodity = resource.value.trim();
    const entered = readCounts();
    if (!commodity || !Object.keys(entered).length) {
      feedback.textContent = "Enter a resource and at least one box.";
      return;
    }
    const delivery = destination.value || null;
    const next = [...records];
    const matching = next.findIndex((entry) =>
      resourceKey(entry.commodity) === resourceKey(commodity) && (entry.delivery || null) === delivery);
    if (editing >= 0 && matching >= 0 && matching !== editing) {
      feedback.textContent = "This resource already has boxes for that delivery. Edit that entry to change its counts.";
      return;
    }
    const record = { commodity, counts: entered, delivery };
    const index = editing >= 0 ? editing : matching;
    if (index < 0) next.push(record);
    else next[index] = record;
    if (!change(next)) return;
    prepare();
    renderEntries();
    feedback.textContent = "Boxes saved for this pickup.";
    resource.focus();
  });

  return function open(mission, pickup) {
    context = { mission, location: pickup.location };
    records = (pickup.boxes ?? []).map((entry) => ({ ...entry, counts: normalizeBoxCounts(entry.counts) }));
    byId("crate-context").textContent = locationName(pickup.location) + ", " + mission.title;
    byId("crate-resource-options").replaceChildren(
      ...resources(mission).map((name) => new Option(name, name)),
    );
    const deliveries = [...new Set(mission.deliveries.map(({ location }) => location))];
    destination.replaceChildren(new Option(deliveries.length > 1 ? "Choose a delivery" : "Use mission delivery", ""),
      ...deliveries.map((location) => new Option(locationName(location), location)));
    destination.required = deliveries.length > 1;
    byId("crate-destination-field").hidden = deliveries.length <= 1;
    prepare();
    if (!records.length && byId("crate-resource-options").options.length === 1) {
      resource.value = byId("crate-resource-options").options[0].value;
    }
    renderEntries();
    dialog.showModal();
    resource.focus();
  };
}

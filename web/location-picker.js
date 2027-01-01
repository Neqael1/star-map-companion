import { normalizeLocation } from "./mission-objective.js";

let nextPickerId = 0;

/**
 * A field that suggests places while the player types. `browse` lists all of them before that, finds them by their words
 * in any order, and brings the last choice back when the field is left without a new one. `onSelect(place)` is told what
 * the player chose.
 */
const wordsOf = (text) => text.split(/[^\p{L}\p{N}\p{M}'’]+/u).map(normalizeLocation).filter(Boolean);

export function createLocationPicker(mount, places, { label, placeholder, none = "No matching location", browse = false, onSelect = () => {} }) {
  const picker = document.createElement("div");
  picker.className = "location-picker";
  const input = document.createElement("input");
  input.type = "text";
  input.autocomplete = "off";
  input.placeholder = placeholder;
  input.setAttribute("aria-label", label);
  input.setAttribute("role", "combobox");
  input.setAttribute("aria-autocomplete", "list");
  input.setAttribute("aria-expanded", "false");
  const list = document.createElement("div");
  list.className = "location-suggestions";
  list.id = `location-suggestions-${++nextPickerId}`;
  list.setAttribute("role", "listbox");
  list.hidden = true;
  input.setAttribute("aria-controls", list.id);
  picker.append(input, list);

  if (mount.id) picker.id = mount.id;
  mount.replaceWith(picker);

  const names = places.map((location) => ({
    location,
    names: [location.name, ...(location.aliases ?? [])].map(normalizeLocation),
    words: browse ? [location.name, ...(location.aliases ?? [])].flatMap(wordsOf) : [],
  }));
  let selected;
  let activeIndex = -1;
  let results = [];
  const close = () => {
    list.hidden = true;
    input.setAttribute("aria-expanded", "false");
    input.removeAttribute("aria-activedescendant");
    activeIndex = -1;
  };
  const select = (location) => {
    selected = location;
    input.value = location?.name ?? "";
    input.removeAttribute("aria-invalid");
    input.setCustomValidity("");
    close();
  };
  const choose = (location) => {
    select(location);
    onSelect(location);
  };
  const render = () => {
    const query = browse && input.value === selected?.name ? "" : normalizeLocation(input.value);
    close();
    list.replaceChildren();
    const typed = browse ? wordsOf(input.value) : [];
    results = query ? names.flatMap(({ location, names, words }) => {
      const priority = names.includes(query) ? 0 :
        names.some((name) => name.startsWith(query)) ? 1 :
        typed.length && typed.every((part) => words.some((word) => word.startsWith(part))) ? 2 :
        names.some((name) => name.includes(query)) ? 3 : -1;
      return priority < 0 ? [] : [{ location, priority }];
    }).sort((a, b) => a.priority - b.priority || a.location.name.localeCompare(b.location.name, undefined, { numeric: true }))
      .slice(0, browse ? Infinity : 16).map(({ location }) => location) : browse ? places : [];
    if (!query && !browse) return;
    if (!results.length) {
      const empty = document.createElement("div");
      empty.className = "location-option location-empty";
      empty.setAttribute("role", "option");
      empty.setAttribute("aria-disabled", "true");
      empty.textContent = none;
      list.append(empty);
    }
    results.forEach((location, index) => {
      const option = document.createElement("div");
      option.className = "location-option";
      option.id = `${list.id}-option-${index}`;
      option.setAttribute("role", "option");
      option.setAttribute("aria-selected", "false");
      option.textContent = location.name;
      const system = document.createElement("span");
      system.className = "location-system";
      system.textContent = location.system;
      option.append(system);
      option.addEventListener("mousedown", (event) => event.preventDefault());
      option.addEventListener("click", () => choose(location));
      list.append(option);
    });
    list.hidden = false;
    input.setAttribute("aria-expanded", "true");
  };
  const activate = (index) => {
    activeIndex = Math.max(0, Math.min(index, results.length - 1));
    input.setAttribute("aria-activedescendant", `${list.id}-option-${activeIndex}`);
    list.querySelectorAll('[role="option"]').forEach((option, index) => {
      option.setAttribute("aria-selected", String(index === activeIndex));
      if (index === activeIndex) option.scrollIntoView({ block: "nearest" });
    });
  };

  input.addEventListener("input", () => {
    if (!input.value.trim() && !browse) selected = null;
    input.removeAttribute("aria-invalid");
    input.setCustomValidity(input.value.trim() ? "Choose a location from the suggestions." : "");
    render();
  });
  input.addEventListener("focus", () => {
    if (browse) input.select();
    render();
  });
  input.addEventListener("click", () => {
    if (browse && list.hidden) render();
  });
  input.addEventListener("keydown", (event) => {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      if (list.hidden) render();
      if (!results.length) return;
      event.preventDefault();
      const direction = event.key === "ArrowDown" ? 1 : -1;
      activate(activeIndex < 0 && direction < 0 ? results.length - 1 : activeIndex + direction);
    } else if (event.key === "Enter" && list.hidden === false && results.length) {
      event.preventDefault();
      choose(results[activeIndex < 0 ? 0 : activeIndex]);
    } else if (event.key === "Escape") {
      event.preventDefault();
      select(selected);
    }
  });
  input.addEventListener("blur", () => {
    window.setTimeout(() => {
      if (document.activeElement === input) return;
      if (browse) select(selected);
      close();
      if (input.validity.customError) input.setAttribute("aria-invalid", "true");
    }, 100);
  });

  return {
    get value() { return input.validity.customError ? "" : selected?.id ?? ""; },
    set value(id) {
      if (!id) select(null);
      else select(places.find((location) => location.id === id) ?? null);
    },
    focus() { input.focus(); },
    root: picker,
  };
}

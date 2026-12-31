/** Just enough of a page to run a part of a real one in: elements, focus and events, but no styles. */
import { readFileSync } from "node:fs";

const VOID = new Set(["input", "br", "img", "meta", "link", "hr"]);
let focused = null;

class Element extends EventTarget {
  constructor(tagName) {
    super();
    Object.assign(this, { tagName, parentElement: null, children: [], attributes: new Map(), dataset: {}, hidden: false, checked: false, value: "", style: { setProperty(name, value) { this[name] = value; } }, id: "", className: "", type: "" });
  }
  get textContent() { return this.children.map((child) => typeof child === "string" ? child : child.textContent).join(""); }
  set textContent(text) { this.replaceChildren(...text === "" ? [] : [String(text)]); }
  get firstChild() { return this.children[0]; }
  get lastChild() { return this.children.at(-1); }
  replaceChildren(...nodes) {
    for (const child of this.children) if (child instanceof Element) child.parentElement = null;
    this.children = [];
    this.append(...nodes);
  }
  #insert(at, nodes) {
    for (const node of nodes) if (node instanceof Element) {
      // A node that is somewhere else moves.
      const before = node.parentElement?.children;
      if (before?.includes(node)) before.splice(before.indexOf(node), 1);
      node.parentElement = this;
    }
    this.children.splice(at, 0, ...nodes);
  }
  append(...nodes) { this.#insert(this.children.length, nodes); }
  prepend(...nodes) { this.#insert(0, nodes); }
  remove() {
    this.parentElement?.children.splice(this.parentElement.children.indexOf(this), 1);
    this.parentElement = null;
  }
  replaceWith(node) {
    this.before(node);
    this.parentElement.children.splice(this.parentElement.children.indexOf(this), 1);
    this.parentElement = null;
  }
  before(...nodes) { this.parentElement.#insert(this.parentElement.children.indexOf(this), nodes); }
  setAttribute(name, value) {
    this.attributes.set(name, value);
    if (name === "hidden") this.hidden = true;
    else if (name.startsWith("data-")) this.dataset[name.slice(5)] = value;
    else if (["id", "name", "type"].includes(name)) this[name] = value;
  }
  getAttribute(name) { return this.attributes.get(name) ?? null; }
  removeAttribute(name) { this.attributes.delete(name); }
  * all() {
    for (const child of this.children) if (child instanceof Element) {
      yield child;
      yield* child.all();
    }
  }
  /** One element without its surroundings: a tag, an ID, a class and an attribute with or without its value, or some of these. */
  matches(selector) {
    const [, tag, id, className, attribute, value] = /^(\w+)?(?:#([\w-]+))?(?:\.([\w-]+))?(?:\[([\w-]+)(?:="?(.*?)"?)?\])?$/.exec(selector);
    const has = attribute && (attribute.startsWith("data-") ? this.dataset[attribute.slice(5)] : this.getAttribute(attribute));
    return (!tag || this.tagName === tag) && (!id || this.id === id) && (!className || this.className.split(" ").includes(className)) &&
      (!attribute || (value === undefined ? has != null : has === value));
  }
  querySelectorAll(selector) { return [...this.all()].filter((node) => node.matches(selector)); }
  querySelector(selector) {
    for (const node of this.all()) if (node.matches(selector)) return node;
    return null;
  }
  closest(selector) {
    for (let node = this; node; node = node.parentElement) if (node.matches(selector)) return node;
    return null;
  }
  /** Of a form. */
  get elements() { return Object.fromEntries(this.querySelectorAll("input").map((input) => [input.name, input])); }
  get classList() {
    return {
      toggle: (name, on) => {
        const others = this.className.split(" ").filter((other) => other && other !== name);
        this.className = (on ? [...others, name] : others).join(" ");
      },
    };
  }
  contains(node) {
    for (; node; node = node.parentElement) if (node === this) return true;
    return false;
  }
  getClientRects() {
    let node = this;
    for (; node.parentElement; node = node.parentElement) if (node.hidden) return [];
    return node === document.body && !node.hidden ? [{}] : [];
  }
  /** Where a test puts it. */
  rect = { top: 0, bottom: 0 };
  getBoundingClientRect() { return this.rect; }
  focus() { if (this.getClientRects().length) focused = this; }
  select() {}
  scrollIntoView() {}
  setCustomValidity(text) { this.validity = { customError: text !== "" }; }
  validity = { customError: false };
  showModal() { this.open = true; }
  close() { this.open = false; }
  click() { this.dispatchEvent(new Event("click")); }
}

/** The element with this ID from the app's index.html, in a page of its own, with others after it. */
export const pageWith = (...ids) => pageFrom("web/index.html", ...ids);

/** The same from another file. */
export function pageFrom(file, id, ...others) {
  const html = readFileSync(new URL("../" + file, import.meta.url), "utf8").replaceAll(/<svg[\s\S]*?<\/svg>/g, "");
  const body = new Element("body");
  const events = new EventTarget();
  globalThis.CSS = { escape: String };
  globalThis.document = Object.assign(events, { body, hidden: false, createElement: (tag) => new Element(tag) });
  Object.defineProperty(document, "activeElement", { get: () => focused && body.contains(focused) && focused.getClientRects().length ? focused : body });
  for (const each of [id, ...others]) {
    const from = html.search(new RegExp("<\\w+ id=\"" + each + "\""));
    const open = [body];
    for (const [, end, tag, attributes, text] of html.slice(from).matchAll(/<(\/?)(\w+)([^>]*)>([^<]*)/g)) {
      if (end) open.pop();
      else {
        const node = new Element(tag);
        for (const [, name, value] of attributes.matchAll(/([\w-]+)(?:="([^"]*)")?/g)) node.setAttribute(name, value ?? "");
        node.className = node.getAttribute("class") ?? "";
        open.at(-1).append(node);
        if (!VOID.has(tag)) open.push(node);
      }
      if (open.length === 1) break;
      if (text.trim()) open.at(-1).append(text);
    }
  }
  return body.firstChild;
}

export const element = (tag) => new Element(tag);

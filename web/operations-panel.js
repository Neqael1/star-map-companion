// A community's operations: planned events that members sign up for by role. For the app's Community window and for the web portal.
// The portal has its own copy of this file: run scripts/copy-community-panel.sh after changing it.
import { plural } from "./haul-text.js";
import {
  afterAll, byDay, draftOf, draftProblem, endOf, freePlaces, inZone, isComing, isMoved, isOpen, isOver, isSameAs, lengthChoices, lengthText, looksAfter, lostRoles, mergeDraft, mineText, momentsOf, MOST_ROLES,
  newDraft, ownZone, placesText, requestOf, roleSummary, spanText, startOf, TEMPLATES, timeText, untilText, whenText, withTemplate, zoneText,
} from "./operation-text.js";

const DRAFT_KEY = "star-map-companion-operation";
const LONG_LIST = 10;
const JUST_SAID = 4000; // What is said within this time after something else is added to it.
const OWN_COUNTS = 60_000; // For this long, the answer to a change may be newer than the list. After that the list is right.
const MISSING = "That operation isn't here. It may have been deleted, or the link isn't complete.";
const CHANGED = "This operation has just been changed, so nothing was done. Look at it again and choose anew.";
const GONE = "isn't there any more. It was removed from the list.";
const OLD = "What you see may be out of date.";

/** What an address says after "#operations/", whatever that is, or null if it isn't about one operation. */
export const operationFromHash = (hash) => /^#operations\/(.*)$/s.exec(hash)?.[1] ?? null;

export const isOperationId = (text) => /^[\w-]{1,80}$/.test(text);

/** Whether there is anything to show. Until the first list has come, it isn't known whether the community has operations. */
export const hasOperations = (news) => Boolean(news?.server) && ["ready", "loading", "unreachable"].includes(news.state) && news.revision != null;

const randomKey = () => [...crypto.getRandomValues(new Uint32Array(4))].map((word) => word.toString(16).padStart(8, "0")).join("");

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text !== undefined) node.textContent = text;
  if (className) node.className = className;
  return node;
}

/** With an ID, so that something else can name it. */
function withId(node, id) {
  node.id = id;
  return node;
}

/** Changes text only if it is another one, so that a screen reader doesn't repeat it. */
const write = (node, text) => {
  if (node.textContent !== text) node.textContent = text;
};

/**
 * The section in the empty element `root`, which is told who is looking and at what with show().
 * `read()` resolves to the list as the app has it: {state, server, me, manage, now, revision, upcoming, past} and, where
 * it is known, {epoch, message}. It may be null where there are no operations, and is asked again `delay({hidden, open, shown})`
 * milliseconds later, unless that is null. `call(path, method, body)` asks the community and throws what to say, with the
 * `code` of a refusal. `level` is that of the section's heading.
 *   heard(news) follows every answer, and did(operation, news) what the player has changed.
 *   changed() is told when the section comes or goes, settled() follows a redraw that may have taken the keyboard's place away, and
 *   recheck() asks who we are again.
 * With `address(id)`, operations are links, and `goTo(id, replace)` changes the page's address, which calls show(). `linkTo(id)` is
 * what can be sent to other members, or null. `waiting` is what is shown until read() has answered for the first time. `suggest` has places() and ships(), which resolve to [{name, about}] to choose from.
 * What is being written is kept in `storage` until it is sent. `ticks()` are the milliseconds since some moment, which don't
 * follow the clock of this device.
 */
export function createOperationsPanel({
  root, read, call, delay, level = 3, heard = () => {}, did = () => {}, changed = () => {}, settled = () => {}, recheck = () => {},
  address = null, goTo = null, waiting = null, linkTo = () => null, suggest = {}, storage = null, ticks = () => performance.now(),
}) {
  let news = waiting;
  let who = null;
  let open = false;
  let shown = false;
  let chosen = null; // The operation that is looked at.
  let asking = null; // The one question that is open: {key, text, answers, no, stands}.
  let working = null; // The change that is on its way.
  let latest = 0; // Only the newest answer is shown, so a slow one can't undo a change.
  let timer;
  let clock = null; // {now, at}: the server's time, and what ticks() was then.
  let epoch = null; // Another one after the server was restored from a backup.
  let past = false; // Whether those that are over are listed.
  let whole = false; // All of them.
  let removing = false; // Whether sign-ups can be removed right now.
  let unread = null; // {id, text, gone} of an operation that couldn't be read, or that isn't there any more.
  let visit = 0; // Another one whenever the player goes somewhere else.
  let sought = ""; // Which state of an operation was asked for last.
  let last = { text: "", until: 0 }; // What was said last, and how long more is added to it.
  let answered = null; // {id, text, mine}: what was said about the own answer, and what that was then.
  let draft = null; // What is being written, see newDraft.
  let untouched = ""; // The draft as it was before anything was typed.
  let filled = null; // As the last template left it.
  let agreed = {}; // By role ID, how many lose it, as the player has agreed to.
  let editing = false; // Whether that is on the screen.
  let warned = false;
  let form = null; // Its nodes. They are kept, so nothing that is being typed is lost.
  let ship = { id: null, typed: false };
  const known = new Map(); // Whole operations by ID, with {operation, at}.
  const removed = new Set(); // IDs of operations that were removed here. The last list may be shown for a while longer.
  const drawn = new Map();
  const lists = new Map(); // Names to choose from, by their kind, once they have been asked for.

  const now = () => clock ? clock.now + ticks() - clock.at : Date.now();
  const path = (...parts) => "/operations" + parts.map((part) => "/" + encodeURIComponent(part)).join("");
  const keyed = (key) => root.querySelector('[data-key="' + CSS.escape(key) + '"]');
  const reader = () => ({ me: news?.me, manage: Boolean(news?.manage) });
  const sub = "h" + (level + 1);

  /* The parts of the section */

  const heading = (text, key, depth = level) => {
    const node = element("h" + depth, text);
    node.tabIndex = -1;
    node.dataset.key = key;
    return node;
  };
  const block = (...nodes) => {
    const node = element("div", undefined, "op-block");
    node.append(...nodes);
    return node;
  };
  const state = element("p", undefined, "warning");
  const status = element("p", undefined, "community-says");
  for (const node of [state, status]) node.setAttribute("role", "status");
  const title = heading("Operations", "title");
  const create = button("New operation", "button primary", "new", () => startDraft("drop", () => newDraft(now(), randomKey())));
  const head = element("div", undefined, "op-head");
  head.append(title, create);
  const zone = element("p", undefined, "note");
  const kept = element("div");
  const next = element("div");
  const days = block();
  const pastToggle = button("", "button", "past", () => {
    past = !past;
    whole = false;
    draw();
  });
  const pastDays = withId(block(), "op-past");
  pastToggle.setAttribute("aria-controls", "op-past");
  const all = button("", "button", "past-all", () => {
    whole = !whole;
    draw();
  });
  const listView = block(head, kept, next, zone, days, pastToggle, pastDays, all);

  const back = address ? link("Back to all operations", "button", "back", address(null)) : button("Back to all operations", "button", "back", () => go(null));
  const name = heading("", "name");
  const facts = element("div", undefined, "op-facts");
  const answer = element("div", undefined, "op-answer");
  const shipForm = element("form", undefined, "op-ship");
  const shipField = input("ship", 80);
  const shipSave = button("Save", "button", "ship-save", () => {});
  shipSave.type = "submit";
  shipForm.noValidate = true;
  shipForm.append(labelled("Your ship (optional)", shipField), shipSave);
  const roles = element("ul", undefined, "op-roles");
  roles.setAttribute("aria-label", "Roles");
  const others = element("div", undefined, "op-others");
  const actions = element("div", undefined, "op-actions");
  const oneView = block(back, name, facts, answer, shipForm, roles, others, actions);

  const editName = heading("", "edit-title");
  const editView = block(editName);
  root.replaceChildren(state, listView, oneView, editView, status);

  /* Building blocks */

  function button(label, className, key, onClick, spoken) {
    const node = element("button", label, className);
    node.type = "button";
    node.dataset.key = key;
    if (spoken) node.setAttribute("aria-label", spoken);
    node.addEventListener("click", (event) => {
      // The second click of a double-click can land on what has just taken this button's place.
      if (!(event.detail > 1) && !working) onClick();
    });
    return node;
  }

  function link(label, className, key, to) {
    const node = element("a", label, className);
    node.href = to;
    node.dataset.key = key;
    return node;
  }

  function input(key, most, kind = "text") {
    const node = element("input");
    node.type = kind;
    node.autocomplete = "off";
    node.dataset.key = key;
    if (most) node.maxLength = most;
    return node;
  }

  function labelled(text, control) {
    const label = element("label", text, "field");
    label.append(control);
    return label;
  }

  const openLink = (operation, key) => address ? link(operation.title, "op-link", key, address(operation.id)) : button(operation.title, "op-link", key, () => go(operation.id));

  /** Rebuilds a part of the page only when what it shows has changed, and keeps the keyboard's place in it. */
  function put(box, name, shows, nodes) {
    const signature = JSON.stringify(shows);
    if (drawn.get(name) === signature) return;
    drawn.set(name, signature);
    const inside = box.contains(document.activeElement);
    const key = inside && document.activeElement.dataset.key;
    box.replaceChildren(...nodes());
    if (inside) ((key && keyed(key)) ?? place()).focus({ preventScroll: true });
  }

  /** Where the keyboard goes when there is no better place. */
  const place = () => editing ? editName : chosen === null ? title : name;

  const tell = (text) => {
    last = { text, until: 0 };
    write(status, text);
  };

  /** Names to choose from in a field where anything can be typed. */
  async function offer(field, kind) {
    if (!suggest[kind]) return;
    const id = "op-" + kind;
    field.setAttribute("list", id);
    if (lists.has(kind)) return;
    const list = withId(element("datalist"), id);
    lists.set(kind, list);
    root.append(list);
    try {
      list.replaceChildren(...(await suggest[kind]()).map(({ name, about }) => {
        const option = element("option");
        option.value = name;
        if (about) option.label = about;
        return option;
      }));
    } catch {
      // The field works without them. They are asked for again the next time.
      lists.delete(kind);
      list.remove();
    }
  }

  /* Questions */

  /** Answers are [label, work], and the first one is the likely one. `stands()` tells whether there is still something to ask. */
  function ask(key, text, no, answers, stands = () => true) {
    asking = { key, text, no, answers, stands };
    tell("");
    draw();
    // The answer that changes nothing.
    keyed("no:" + key)?.focus();
  }

  function questionBox() {
    const { key, text, no, answers } = asking;
    const box = element("div", undefined, "community-confirm");
    box.setAttribute("role", "group");
    box.setAttribute("aria-label", text);
    const buttons = element("div", undefined, "community-row-actions");
    buttons.append(...answers.map(([label, work], index) => button(label, index ? "button" : "button primary", "yes" + index + ":" + key, () => {
      asking = null;
      work();
    })), button(no, "button", "no:" + key, () => {
      asking = null;
      draw();
      (keyed(key) ?? place()).focus();
    }));
    box.append(element("p", text), buttons);
    return box;
  }

  const asked = (key) => asking?.key === key;
  const askedNow = () => asking && [asking.key, asking.text];

  /* What is known */

  function meet(nextEpoch) {
    if (nextEpoch === undefined || nextEpoch === epoch) return;
    if (epoch !== null) {
      known.clear();
      removed.clear();
    }
    epoch = nextEpoch;
  }

  /**
   * Takes in a whole operation, and returns the newest that is known of it. `than` is what was known when it was asked for: if that
   * is all, the answer counts, even with fewer changes, as after the restore of a backup.
   */
  function learn(operation, than) {
    meet(operation.epoch);
    if (operation.now) clock = { now: operation.now, at: ticks() };
    const before = known.get(operation.id);
    if (!(before?.operation.changes > operation.changes) || before === than) known.set(operation.id, { operation, at: ticks() });
    return known.get(operation.id).operation;
  }

  /** Changes an operation and takes in how it is then, which not every answer says. */
  async function send(id, ...request) {
    const result = await call(...request);
    return learn(result?.id === id ? result : await call(path(id)));
  }

  function withoutRemoved(answer) {
    if (!answer || !removed.size) return answer;
    const left = (list = []) => list.filter(({ id }) => !removed.has(id));
    return { ...answer, upcoming: left(answer.upcoming), past: left(answer.past) };
  }

  const listed = () => [...news?.upcoming ?? [], ...news?.past ?? []];
  const summaryOf = (id) => listed().find((operation) => operation.id === id);

  /** As it is by now: what the player has just changed may be newer than the list. */
  function newest(summary) {
    const own = known.get(summary.id);
    return own && own.operation.changes > summary.changes && (news.state !== "ready" || ticks() - own.at < OWN_COUNTS) ? own.operation : summary;
  }

  /** As much as is known of an operation by now. Until its names are read again, the rest is already as the list says. */
  function latestOf(id) {
    const summary = summaryOf(id);
    const read = known.get(id)?.operation;
    return read && summary?.changes > read.changes ? { ...read, ...summary } : read ?? summary;
  }

  /** The operation that is looked at or written about. */
  const about = () => editing ? draft?.id ?? null : chosen;

  /** Reads it if more is to be known of it. The list tells which state is the newest, and the names are only in the whole operation. */
  function seek(id) {
    const summary = summaryOf(id);
    const read = known.get(id)?.operation;
    const wanted = JSON.stringify([id, summary ? summary.changes : news.revision, epoch]);
    if (working || wanted === sought || read && summary && summary.changes === read.changes) return;
    sought = wanted;
    void readOne(id);
  }

  async function readOne(id) {
    const whose = who;
    const than = known.get(id);
    try {
      const operation = await call(path(id));
      if (whose !== who) return;
      learn(operation, than);
      unread = null;
    } catch (error) {
      if (whose !== who || about() !== id) return;
      const gone = error.code === "not_found";
      if (gone && !editing) {
        const was = than?.operation ?? summaryOf(id);
        known.delete(id);
        go(null, true);
        tell(was ? was.title + " " + GONE : MISSING);
        return;
      }
      unread = { id, gone, text: gone ? "This operation " + GONE + " What you typed can't be saved any more." : error.message };
    }
    draw();
  }

  async function poll() {
    clearTimeout(timer);
    const wait = delay({ hidden: document.hidden, open, shown });
    if (wait === null || working) return;
    const request = ++latest;
    const whose = who;
    const answer = await read().catch(() => null);
    if (request !== latest || whose !== who) return;
    take(answer);
    timer = setTimeout(poll, wait);
  }

  function take(answer) {
    const had = hasOperations(news);
    const focused = root.contains(document.activeElement);
    if (answer?.now) clock = { now: answer.now, at: ticks() };
    if (answer) meet(answer.epoch);
    news = withoutRemoved(answer);
    if (hasOperations(answer)) heard(answer);
    else asking = null;
    // One that couldn't be read is tried again, and so is one that came older than the list has it.
    const read = known.get(about())?.operation;
    if (answer?.state === "ready" && (unread && !unread.gone || read && read.changes < summaryOf(about())?.changes)) sought = "";
    if (had !== hasOperations(answer)) changed();
    draw();
    if (focused && !root.contains(document.activeElement)) settled();
  }

  /* The list */

  const personName = (person) => person?.id === news.me ? "you" : person?.name ?? "a former member";

  function row(operation, at) {
    const item = element("li");
    const text = element("div");
    const first = element("p");
    first.append(openLink(operation, "open:" + operation.id));
    const over = isOver(operation, at);
    const near = !over && !operation.cancelled_at && Math.abs(operation.starts_at - at) < 24 * 3_600_000;
    const running = operation.starts_at <= at && !over;
    text.append(first, element("p", [timeText(operation.starts_at) + (running ? " to " + timeText(endOf(operation)) : ""), lengthText(operation.minutes), operation.place, near && untilText(operation, at)].filter(Boolean).join(" · ")));
    if (operation.cancelled_at) text.append(element("p", "Cancelled", "op-cancelled"));
    else if (over) text.append(element("p", plural(operation.roles.reduce((sum, { going }) => sum + going, 0), "member") + " signed up", "note"));
    else text.append(element("p", operation.roles.map(roleSummary).join(" · "), "note"));
    if (operation.mine && !over && !operation.cancelled_at) text.append(element("p", mineText(operation) + (isMoved(operation) ? " The time has changed since then." : ""), "op-mine"));
    item.append(text);
    return item;
  }

  function dayBlocks(operations, at) {
    return byDay(operations, at).map(({ heading, operations }, index) => {
      const box = element("div", undefined, "op-day");
      const list = element("ul", undefined, "community-list");
      const name = element(sub, heading);
      list.setAttribute("aria-label", heading);
      list.append(...operations.map((operation) => row(operation, at)));
      box.append(name, list);
      return box;
    });
  }

  /** All that the rows say, so that they are only drawn again when that changes. */
  const rowsSay = (operations, at) => operations.map((operation) => [operation, isOver(operation, at), untilText(operation, at), byDay([operation], at)[0].heading]);

  function drawList() {
    const at = now();
    const operations = (news.upcoming ?? []).map(newest);
    const coming = operations.filter((operation) => !isOver(operation, at));
    const over = [...operations.filter((operation) => isOver(operation, at)).reverse(), ...news.past ?? []];
    create.hidden = !news.manage;
    write(zone, coming.length ? "Times are in your time zone, " + ownZone().replaceAll("_", " ") + "." : "");
    const own = coming.find((operation) => isOpen(operation, at) && isComing(operation));
    put(next, "next", own && [own, rowsSay([own], at), whenText(own.starts_at, at)], () => {
      if (!own) return [];
      const box = element("div", undefined, "op-next");
      const line = element("p");
      line.append(openLink(own, "next:" + own.id));
      box.append(element(sub, "Your next operation"), line, element("p", [whenText(own.starts_at, at), untilText(own, at)].join(", ").replace(/^./, (first) => first.toUpperCase())),
        element("p", mineText(own), "op-mine"));
      if (isMoved(own)) box.append(element("p", "The time has changed since you answered. Open it to say whether you can still come.", "warning"));
      return [box];
    });
    drawKept();
    const waiting = news.state === "ready" ? "" : news.state === "loading" ? "Loading…" : "This couldn't be loaded.";
    const none = waiting || (news.manage ? "Nothing is planned. Choose New operation to plan an evening." : "Nothing is planned right now.");
    put(days, "days", [coming.length ? rowsSay(coming, at) : none, news.me, ownZone()], () => coming.length ? dayBlocks(coming, at) : [element("p", none, "note")]);
    pastToggle.hidden = !over.length;
    write(pastToggle, past ? "Hide past operations" : "Show past operations (" + over.length + ")");
    pastToggle.setAttribute("aria-expanded", String(past));
    const few = past ? whole ? over : over.slice(0, LONG_LIST) : [];
    put(pastDays, "past", [rowsSay(few, at), news.me, ownZone()], () => dayBlocks(few, at));
    pastDays.hidden = !few.length;
    all.hidden = !past || over.length <= LONG_LIST;
    write(all, whole ? "Show fewer" : "Show all " + over.length);
  }

  /** What was typed and isn't sent yet, where the player can go on with it. */
  function drawKept() {
    const there = draft && !editing && isDirty();
    put(kept, "kept", there && [draft.title, draft.id, askedNow()], () => {
      if (!there) return [];
      if (asked("drop")) return [questionBox()];
      const box = element("div", undefined, "community-confirm");
      const buttons = element("div", undefined, "community-row-actions");
      buttons.append(button("Go on with it", "button primary", "resume", () => showForm()),
        button("Throw it away", "button", "drop", () => ask("drop", "Throw away what you typed?", "Keep it", [["Throw it away", () => {
          dropDraft();
          draw();
          title.focus();
        }]])));
      box.append(element("p", (draft.id ? "You have changes that aren't saved yet" : "You have an operation that isn't created yet") + (draft.title.trim() ? ": " + draft.title.trim() : "") + "."), buttons);
      return [box];
    });
  }

  /* One operation */

  function signupLine(operation, { id, name: called, ship: flown, reserve, role }) {
    const item = element("li");
    item.append(element("span", (reserve ? reserve + ". " : "") + called + (id === news.me ? " (you)" : "") + (flown ? " · " + flown : "")));
    if (!removing || id === news.me) return item;
    const key = "remove:" + id;
    if (asked(key)) item.append(questionBox());
    else item.append(button("Remove", "button", key, () => ask(key, "Remove the sign-up of " + called + "? They can sign up again.", "Keep it", [["Remove " + called, () => change(operation, async () => {
      await send(operation.id, path(operation.id, "signups", id), "DELETE");
      return called + " isn't signed up any more.";
    }, () => roleKey(role) ?? name)]], () => known.get(operation.id)?.operation.signups.some((signup) => signup.id === id)), "Remove the sign-up of " + called));
    return item;
  }

  const roleKey = (id) => id ? keyed("role:" + id) : null;

  function names(operation, signups, label) {
    const list = element("ul", undefined, "op-names");
    list.setAttribute("aria-label", label);
    list.append(...signups.map((signup) => signupLine(operation, signup)));
    return list;
  }

  function roleCard(operation, role, signups, still) {
    const card = element("li", undefined, "op-role");
    const head = element("div", undefined, "op-role-head");
    const words = element("div");
    const called = element(sub, role.name);
    // Where the keyboard goes after signing up. On another button, Enter pressed twice would do that as well.
    called.tabIndex = -1;
    called.dataset.key = "role:" + role.id;
    words.append(called, element("p", placesText(role), "note"));
    head.append(words);
    const own = operation.mine?.answer === "going" && operation.mine.role === role.id;
    if (own) head.append(element("p", operation.mine.reserve ? "You're on reserve" : "You're going", "op-mine"));
    else if (still) {
      const free = freePlaces(role) > 0;
      head.append(button(free ? "Sign up" : "Join the reserve", "button primary", "sign:" + role.id, () => sign(operation, "going", role.id, () => roleKey(role.id)), (free ? "Sign up for " : "Join the reserve for ") + role.name));
    }
    card.append(head);
    const here = signups.filter((signup) => signup.answer === "going" && signup.role === role.id);
    const [going, reserve] = [here.filter((signup) => !signup.reserve), here.filter((signup) => signup.reserve)];
    if (going.length) card.append(names(operation, going, "Going as " + role.name));
    if (reserve.length) card.append(element("p", "On reserve", "op-label"), names(operation, reserve, "On reserve for " + role.name));
    return card;
  }

  /** What the reader has said, and what they can say besides taking a role. */
  function answerNodes(operation) {
    const { mine } = operation;
    const nodes = [];
    const moved = isMoved(operation);
    const needsRole = mine?.answer === "going" && !mine.role;
    if (moved) {
      const box = element("div", undefined, "op-moved");
      const at = now();
      box.append(element("p", "The time has changed since you answered."), element("p", "It was " + whenText(mine.signed_for, at) + "."), element("p", "It is " + whenText(operation.starts_at, at) + " now."));
      if (mine.answer !== "no" && !needsRole) {
        const buttons = element("div", undefined, "community-row-actions");
        buttons.append(button(mine.answer === "going" ? "I can still come" : "Still maybe", "button primary", "still", () => sign(operation, mine.answer, mine.role, () => keyed("answer"))),
          button("Can't make it", "button", "not", () => sign(operation, "no", null, () => keyed("answer"))));
        box.append(buttons);
      }
      nodes.push(box);
    }
    const text = element("p", mineText(operation) || "Can you come? Pick a role below, or answer here.", mine ? "op-mine" : undefined);
    text.tabIndex = -1;
    text.dataset.key = "answer";
    const buttons = element("div", undefined, "community-row-actions");
    for (const [kind, label] of [["maybe", "Maybe"], ["no", "Can't make it"]]) {
      if (moved && mine.answer !== "no" && !needsRole && kind === "no") continue; // It is right above.
      const node = button(label, "button", "say:" + kind, () => sign(operation, kind, null, () => keyed("say:" + kind) ?? keyed("answer")));
      node.setAttribute("aria-pressed", String(mine?.answer === kind));
      buttons.append(node);
    }
    if (mine) buttons.append(button("Take back my answer", "button quiet", "take-back", () => change(operation, async () => {
      await send(operation.id, path(operation.id, "signup"), "DELETE");
      return "You took back your answer.";
    }, () => keyed("answer"))));
    nodes.push(text, buttons);
    return nodes;
  }

  function drawOne() {
    const read = known.get(chosen)?.operation;
    const operation = latestOf(chosen);
    seek(chosen);
    const at = now();
    write(name, operation?.title ?? "Operation");
    const waiting = unread?.id === chosen ? unread.text : "Loading…";
    const still = Boolean(operation) && isOpen(operation, at);
    const until = operation && untilText(operation, at);
    const lines = operation ? [spanText(operation, at), zoneText(operation.starts_at), operation.cancelled_at || until === "over" ? "" : until[0].toUpperCase() + until.slice(1)] : [];
    put(facts, "facts", [lines, operation && [operation.cancelled_at, until === "over", operation.place, operation.creator, operation.description], waiting, news.me], () => {
      if (!operation) return [element("p", waiting, "note")];
      const nodes = [];
      if (operation.cancelled_at) nodes.push(element("p", "Cancelled. It doesn't take place.", "op-cancelled"));
      else if (until === "over") nodes.push(element("p", "This operation is over.", "note"));
      nodes.push(element("p", lines[0], "op-when"), element("p", lines[1], "note"));
      if (lines[2]) nodes.push(element("p", lines[2]));
      if (operation.place) nodes.push(element("p", "Place: " + operation.place));
      nodes.push(element("p", "Planned by " + personName(operation.creator), "note"));
      // Line breaks are kept by the style, and nothing in it becomes a link.
      if (operation.description) nodes.push(element("p", operation.description, "op-description"));
      return nodes;
    });
    const mine = operation?.mine ?? null;
    // What was said about the own answer goes once that is another one.
    if (answered?.id === operation?.id && answered && !working && answered.mine !== mineText(operation)) {
      if (status.textContent === answered.text) tell("");
      answered = null;
    }
    put(answer, "answer", still && [mine, mineText(operation), operation.starts_at, isMoved(operation) && whenText(mine.signed_for, at) + whenText(operation.starts_at, at)], () => still ? answerNodes(operation) : []);
    drawShip(operation, still);
    if (asking && !asking.stands()) asking = null;
    const isTheirs = Boolean(operation) && looksAfter(operation, reader());
    const may = isTheirs && still;
    if (!may) removing = false;
    const signups = read?.signups ?? [];
    put(roles, "roles", [operation?.roles, operation?.starts_at, signups, mine, still, removing, askedNow(), news.me], () => (operation?.roles ?? []).map((role) => roleCard(operation, role, signups, still)));
    put(others, "others", [signups.filter(({ answer, role }) => answer !== "going" || !role), !read && waiting, removing, askedNow(), news.me], () => {
      const groups = [["Needs a role", ({ answer, role }) => answer === "going" && !role], ["Maybe", ({ answer }) => answer === "maybe"], ["Can't make it", ({ answer }) => answer === "no"]];
      const nodes = groups.flatMap(([label, fits]) => {
        const those = signups.filter(fits);
        return those.length ? [block(element(sub, label + " (" + those.length + ")"), names(operation, those, label))] : [];
      });
      return read || !operation ? nodes : [element("p", waiting, "note")];
    });
    drawActions(operation, may, isTheirs && !still);
  }

  /** `may` is whether it can be changed by the reader, and `mayRemove` whether they can take it from the list. */
  function drawActions(operation, may, mayRemove) {
    const to = operation && linkTo(operation.id);
    const count = known.get(chosen)?.operation.signups.filter(({ id }) => id !== news.me).length ?? 0;
    put(actions, "actions", [operation?.id, may, mayRemove, Boolean(to), count > 0, removing, askedNow(), operation?.version], () => {
      if (!operation) return [];
      if (asked("cancel") || asked("edit") || asked("delete")) return [questionBox()];
      const nodes = [];
      if (may) nodes.push(button("Edit", "button", "edit", () => startDraft("edit", () => draftOf(known.get(operation.id)?.operation ?? operation), !known.has(operation.id))));
      if (to) nodes.push(button("Copy link", "button", "copy", () => void copy(to)));
      if (may && count) nodes.push(button(removing ? "Done removing" : "Remove sign-ups", "button", "removing", () => {
        removing = !removing;
        asking = null;
        draw();
      }));
      if (may) nodes.push(button("Cancel operation", "button quiet", "cancel", () => askCancel(operation)));
      if (mayRemove) nodes.push(button("Remove from the list", "button quiet", "delete", () => askDelete(operation)));
      return nodes;
    });
  }

  function askCancel(operation) {
    const coming = (known.get(operation.id)?.operation.signups ?? []).filter(({ id, answer }) => id !== news.me && answer !== "no").length;
    ask("cancel", "Cancel this operation for good? All members can see that it is cancelled." + (coming ? " " + plural(coming, "other") + (coming === 1 ? " has" : " have") + " signed up." : ""), "Keep it",
      [["Cancel the operation", () => change(operation, async () => {
        await send(operation.id, path(operation.id, "cancel"), "PUT", {});
        return "The operation is cancelled.";
      }, () => name)]], () => isOpen(known.get(operation.id)?.operation ?? operation, now()));
  }

  function askDelete({ id, title: called, roles, maybe }) {
    const signups = known.get(id)?.operation.signups.length ?? roles.reduce((sum, { going }) => sum + going, maybe);
    ask("delete", "Remove " + called + " from the list for good? It is deleted for everybody" + (signups ? ", with its " + plural(signups, "sign-up") : "") + ".", "Keep it", [["Remove it", () => void act(async () => {
      const whose = who;
      try {
        await call(path(id), "DELETE");
      } catch (error) {
        // Somebody else may have been faster, which comes to the same.
        if (error.code === "operation_open") await call(path(id)).then(learn, () => {});
        if (error.code !== "not_found") throw error;
      }
      if (whose !== who) return "";
      known.delete(id);
      removed.add(id);
      news = withoutRemoved(news);
      if (draft?.id === id) dropDraft();
      return { text: called + " is removed from the list.", next: () => go(null, true) };
    }, () => title, called)]], () => {
      const operation = latestOf(id);
      return !operation || !isOpen(operation, now());
    });
  }

  async function copy(to) {
    try {
      await navigator.clipboard.writeText(to);
      tell("Link copied. Members of this community can open it.");
    } catch {
      tell("Copying isn't available here. The link is " + to);
    }
  }

  /* Answering */

  /** The field stays as it is while the rest is drawn again, and only takes over what the server says while nothing was typed. */
  function drawShip(operation, still) {
    // Saving it would also be an answer for the new time.
    // Without a role it can't be saved.
    const there = still && isComing(operation) && !isMoved(operation) && (operation.mine.answer !== "going" || Boolean(operation.mine.role));
    if (ship.id !== chosen) ship = { id: chosen, typed: false };
    if (!there) ship.typed = false;
    const focused = shipForm.contains(document.activeElement);
    shipForm.hidden = !there;
    if (!there) {
      if (focused) (keyed("answer") ?? name).focus({ preventScroll: true });
      return;
    }
    const saved = operation.mine.ship ?? "";
    if (!ship.typed && shipField.value !== saved) shipField.value = saved;
    shipSave.hidden = !ship.typed || shipField.value.trim() === saved;
    void offer(shipField, "ships");
  }

  const SAID = { maybe: "You said maybe.", no: "You said that you can't make it." };

  function sign(operation, kind, role, focus, said) {
    const flown = kind === "no" ? null : shipForm.hidden ? operation.mine?.ship ?? null : shipField.value.trim() || null;
    change(operation, async () => {
      const now = await send(operation.id, path(operation.id, "signup"), "PUT", { answer: kind, role, ship: flown, starts_at: operation.starts_at });
      if (ship.id === operation.id) ship.typed = false;
      // What the server says counts: others may have been faster.
      const text = said ?? (kind === "going" ? mineText(now) : SAID[kind]);
      answered = { id: operation.id, text, mine: mineText(now) };
      return text;
    }, focus);
  }

  /** Something done with an operation that is shown. If it is another one by now, that is read first. */
  function change(operation, work, focus) {
    const whose = who;
    void act(async () => {
      try {
        const said = await work();
        if (whose !== who) return "";
        const now = known.get(operation.id)?.operation;
        if (now) did(now, news);
        return said;
      } catch (error) {
        if (error.code === "operation_changed" || error.code === "operation_over") {
          await call(path(operation.id)).then(learn, () => {});
          if (error.code === "operation_changed") throw Object.assign(new Error(CHANGED), { code: error.code });
        }
        throw error;
      }
    }, focus, operation.title);
  }

  /**
   * One at a time. `work` returns what to say, or {text, next, ask}: what to do next on the page, or ask() about it instead of
   * saying anything. All of that is for a player who is still where they pressed the button. Elsewhere, only what went wrong is
   * said, with `name` before it. `focus` finds the keyboard's next place.
   */
  async function act(work, focus = () => null, name = "") {
    if (working) return;
    const turn = working = {};
    const pressedAt = visit;
    const from = document.activeElement;
    const isThere = (node) => node === document.body || node === from || Boolean(from.dataset.key) && node.dataset.key === from.dataset.key;
    latest += 1; // An answer from before the change would undo it.
    clearTimeout(timer);
    root.setAttribute("aria-busy", "true");
    tell("");
    let result;
    let failed = null;
    try {
      result = await work();
      if (typeof result === "string") result = { text: result };
    } catch (error) {
      failed = error;
      result = { text: error.message };
    }
    // Somebody else may be signed in by now.
    if (working !== turn) return;
    working = null;
    root.removeAttribute("aria-busy");
    const stayed = pressedAt === visit;
    const follows = shown && stayed && isThere(document.activeElement);
    if (stayed) result.next?.();
    draw();
    if (stayed && result.ask) ask(...result.ask);
    else if (stayed) tell(result.text);
    else if (failed) tell([name, result.text].filter(Boolean).join(": "));
    if (follows && !result.ask) {
      const to = (failed ? from.dataset.key && keyed(from.dataset.key) : focus()) ?? place();
      to.focus();
      // What had the focus all along isn't scrolled to by that, and may be under what was just said.
      to.scrollIntoView?.({ block: "nearest" });
    }
    if (failed?.code === "not_allowed") void recheck(); // Our own rank may have changed.
    void poll();
  }

  /* Writing */

  const isDirty = () => Boolean(draft) && JSON.stringify(draft) !== untouched;

  function save() {
    try {
      if (isDirty()) storage?.setItem(DRAFT_KEY, JSON.stringify({ who, draft, untouched, filled }));
      else storage?.removeItem(DRAFT_KEY);
    } catch { /* It is still kept for as long as this page is open. */ }
  }

  /** What this tab has kept of the account's, after a reload or a sign-in. Nobody else gets to see it. */
  function restore() {
    try {
      const it = JSON.parse(storage?.getItem(DRAFT_KEY) ?? "null");
      if (!it) return;
      if (it.who !== who) return storage.removeItem(DRAFT_KEY);
      if (!Array.isArray(it.draft?.roles)) return;
      startOf(it.draft);
      ({ draft, untouched, filled } = it);
      agreed = {};
    } catch {
      draft = null;
    }
  }

  function dropDraft() {
    draft = form = null;
    editing = false;
    save();
  }

  /** `key` is that of the button. What was typed before isn't thrown away unasked. */
  function startDraft(key, make, unread = false) {
    if (unread) return tell("This is still being loaded. Try again in a moment.");
    const start = () => {
      draft = make();
      untouched = JSON.stringify(draft);
      filled = draft;
      agreed = {};
      form = null;
      showForm();
    };
    if (!isDirty()) return start();
    if (make().id === draft.id) return showForm();
    ask(key, "What you typed for " + (draft.title.trim() || "a new operation") + " isn't saved yet. Throw it away?", "Keep it", [["Throw it away", start]]);
  }

  function showForm() {
    editing = true;
    unread = null;
    sought = "";
    asking = null;
    warned = false;
    if (!form) buildForm();
    tell("");
    draw();
    root.scrollIntoView?.({ block: "start" });
    editName.focus();
  }

  function leaveForm() {
    const key = draft?.id ? "edit" : "new";
    dropDraft();
    asking = unread = null;
    sought = "";
    draw();
    (keyed(key) ?? place()).focus();
  }

  /** The form for the draft. It is built once, and again only if the draft was changed by something else than typing. */
  function buildForm(changes = null) {
    for (const part of ["time", "form-question"]) drawn.delete(part);
    const bind = (field, control, event = "input") => {
      control.value = draft[field];
      control.addEventListener(event, () => {
        draft = { ...draft, [field]: control.value };
        typed(control);
      });
      return control;
    };
    const titleField = bind("title", input("edit:title", 100));
    titleField.placeholder = "Such as Mining evening";
    const date = bind("date", input("edit:date", null, "date"));
    const time = bind("time", input("edit:time", null, "time"));
    for (const control of [date, time]) {
      control.addEventListener("input", () => drawTime());
      control.setAttribute("aria-describedby", "op-time");
    }
    const length = element("select");
    length.dataset.key = "edit:minutes";
    const placeField = bind("place", input("edit:place", 100));
    placeField.placeholder = "Optional";
    const description = bind("description", element("textarea"));
    description.dataset.key = "edit:description";
    description.rows = 4;
    description.maxLength = 2000;
    description.placeholder = "Optional, such as what to bring and where to talk";
    length.addEventListener("change", () => {
      draft = { ...draft, minutes: Number(length.value) };
      typed(length);
      drawTime();
    });
    const when = element("div", undefined, "op-fields");
    when.append(labelled("Date", date), labelled("Time", time), labelled("Length", length));
    const roleBox = element("fieldset", undefined, "op-edit-roles");
    const roleList = element("ol");
    const question = element("div");
    const problem = element("p", undefined, "warning");
    problem.setAttribute("role", "alert");
    const addRole = button("Add a role", "button", "edit:add-role", () => {
      draft = { ...draft, roles: [...draft.roles, { id: null, name: "", places: "" }] };
      typed();
      drawRoles();
      keyed("edit:role:" + (draft.roles.length - 1)).focus();
    });
    roleBox.append(element("legend", "Roles"), element("p", "What people sign up as. Whoever comes after the last place is on reserve and moves up by themselves. Leave places empty if there is no limit.", "note"), roleList, addRole);
    const send = button(draft.id ? "Save" : "Create operation", "button primary", "edit:save", () => {});
    send.type = "submit";
    const cancel = button("Discard", "button", "edit:cancel", () => {
      if (isDirty()) ask("edit:cancel", "Throw away what you typed?", "Keep writing", [["Throw it away", leaveForm]]);
      else leaveForm();
    });
    const buttons = element("div", undefined, "community-row-actions");
    buttons.append(send, cancel);
    const node = element("form", undefined, "op-form");
    node.noValidate = true;
    node.setAttribute("aria-label", draft.id ? "Edit operation" : "New operation");
    const timeNote = withId(element("div", undefined, "op-time"), "op-time");
    const different = element("div");
    if (changes) {
      different.className = "op-changes";
      different.tabIndex = -1;
      different.dataset.key = "edit:changes";
      const list = element("ul");
      list.append(...changes.map((text) => element("li", text)));
      different.append(element("p", "Somebody else has changed this operation meanwhile, so yours isn't saved yet." + (changes.length ? " What is different:" : " It is the same as what you have here.")), list, element("p", "Check it and save again."));
    }
    const templates = element("fieldset", undefined, "op-templates");
    templates.hidden = Boolean(draft.id);
    const choices = element("div", undefined, "community-row-actions");
    choices.append(...TEMPLATES.map((template) => button(template.name, "button", "template:" + template.name, () => useTemplate(template))));
    templates.append(element("legend", "Start from a template"), choices);
    node.append(different, templates, labelled("Title", titleField), when, timeNote, labelled("Place", placeField), roleBox, labelled("Description", description),
      element("p", "Every member sees this with your name and can sign up. The server deletes it 90 days after its end.", "note"), problem, question, buttons);
    node.addEventListener("submit", (event) => {
      event.preventDefault();
      submit();
    });
    // Enter in a field would show a half-written operation to everybody.
    node.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && event.target.tagName.toLowerCase() === "input") event.preventDefault();
    });
    form = { node, problem, question, timeNote, roleList, addRole, length, titleField, send };
    editView.replaceChildren(editName, node);
    drawRoles();
    drawTime();
    void offer(placeField, "places");
  }

  /** Something was typed, so what was wrong with it or asked about it may not be so any more. */
  function typed(control) {
    warned = false;
    control?.removeAttribute("aria-invalid");
    write(form.problem, "");
    asking = null;
    drawQuestion();
    save();
  }

  function useTemplate(template) {
    const own = JSON.stringify(draft.roles) !== JSON.stringify(filled.roles);
    const use = (replace) => {
      ({ draft, from: filled } = withTemplate(draft, filled, template, replace));
      typed();
      form.titleField.value = draft.title;
      drawRoles();
      drawTime();
      draw();
      tell(template.name + ": " + lengthText(draft.minutes) + ", " + draft.roles.map(({ name, places }) => name + (places ? " " + places : "")).join(", ") + ".");
    };
    if (!own) return use(false);
    ask("template:" + template.name, "Replace the roles you typed with those for " + template.name + "?", "Keep mine", [["Replace them", () => {
      use(true);
      keyed("template:" + template.name).focus();
    }]]);
  }

  function drawTime() {
    const at = now();
    const choices = lengthChoices(draft.minutes);
    if (form.length.children.length !== choices.length || form.length.value !== String(draft.minutes)) {
      form.length.replaceChildren(...choices.map((minutes) => {
        const option = element("option", lengthText(minutes));
        option.value = String(minutes);
        return option;
      }));
      form.length.value = String(draft.minutes);
    }
    const start = startOf(draft);
    const plan = { starts_at: start.at, minutes: draft.minutes };
    const words = start.at === undefined ? draft.date && draft.time ? start.text : "Your time zone is " + ownZone().replaceAll("_", " ") + "." :
      spanText(plan, at) + ". " + zoneText(start.at) + (isOver(plan, at) ? ". This is over." : ", " + untilText(plan, at) + ".");
    put(form.timeNote, "time", [words, start], () => {
      const nodes = [element("p", words, start.at === undefined && draft.date && draft.time ? "warning" : "note")];
      if (!start.twice) return nodes;
      const buttons = element("div", undefined, "community-row-actions");
      buttons.setAttribute("role", "group");
      buttons.setAttribute("aria-label", "Which of the two times");
      buttons.append(...start.twice.map((moment, index) => {
        const node = button((index ? "The second, " : "The first, ") + timeText(moment) + ", " + zoneText(moment), "button", "edit:twice" + (index || ""), () => {
          draft = { ...draft, which: moment };
          typed();
          drawTime();
        });
        node.setAttribute("aria-pressed", String(Math.abs(start.at - moment) < 60_000));
        return node;
      }));
      return [...nodes, buttons];
    });
  }

  function drawRoles() {
    const goingIn = (id) => latestOf(draft.id)?.roles.find((role) => role.id === id)?.going ?? 0;
    form.notes = [];
    form.roleList.replaceChildren(...draft.roles.map((role, index) => {
      const item = element("li");
      const called = input("edit:role:" + index, 40);
      const count = input("edit:places:" + index, 3);
      count.inputMode = "numeric";
      count.placeholder = "No limit";
      const note = element("p", undefined, "note");
      const number = (index + 1) + (role.name ? ", " + role.name : "");
      const describe = () => {
        const going = role.id ? goingIn(role.id) : 0;
        const places = /^\d+$/.test(draft.roles[index].places.trim()) ? Number(draft.roles[index].places) : Infinity;
        write(note, !going ? "" : plural(going, "member") + " signed up" + (going > places ? ", so " + (going - places) + " will be on reserve" : "") + ".");
      };
      for (const [field, control, label] of [["name", called, "Role"], ["places", count, "Places"]]) {
        control.value = role[field];
        control.setAttribute("aria-label", label + " " + (field === "name" ? index + 1 : number));
        control.addEventListener("input", () => {
          draft = { ...draft, roles: draft.roles.map((it, at) => at === index ? { ...it, [field]: control.value } : it) };
          describe();
          typed(control);
        });
      }
      const remove = button("Remove", "button quiet", "edit:remove:" + index, () => {
        const going = role.id ? goingIn(role.id) : 0;
        const without = () => {
          if (going) agreed[role.id] = going;
          draft = { ...draft, roles: draft.roles.filter((_, at) => at !== index) };
          typed();
          drawRoles();
          draw();
          (keyed("edit:role:" + Math.min(index, draft.roles.length - 1)) ?? form.addRole).focus();
        };
        if (going) ask("edit:remove:" + index, lostText([{ name: role.name.trim(), going }]), "Keep it", [["Remove the role", without]]);
        else without();
      }, "Remove role " + number);
      const fields = element("div", undefined, "op-role-fields");
      fields.append(labelled("Role", called), labelled("Places", count), remove);
      describe();
      form.notes.push(describe);
      item.append(fields, note);
      return item;
    }));
    form.addRole.hidden = draft.roles.length >= MOST_ROLES;
  }

  const lostText = (lost) => lost.length === 1 ? "Remove the role " + lost[0].name + "? " + plural(lost[0].going, "member") + (lost[0].going === 1 ? " has" : " have") + " signed up for it. They stay signed up, but have to pick another role." :
    "Remove these roles? " + lost.map(({ name, going }) => name + " (" + going + ")").join(", ") + ". Those who signed up for them stay signed up, but have to pick another role.";

  function drawForm() {
    write(editName, draft.id ? "Edit operation" : "New operation");
    const zone = ownZone();
    if (draft.zone !== zone) {
      const was = draft.zone;
      draft = inZone(draft, zone);
      buildForm();
      tell("Your time zone was " + was.replaceAll("_", " ") + " and is " + zone.replaceAll("_", " ") + " now. The time is shown in the new one.");
    }
    if (draft.id) seek(draft.id);
    for (const describe of form.notes) describe();
    drawQuestion();
    drawTime();
  }

  const drawQuestion = () => put(form.question, "form-question", askedNow(), () => asking ? [questionBox()] : []);

  /** What is wrong is said beside the button, and the keyboard goes to where it can be put right. */
  function refuse({ text, field }) {
    write(form.problem, text);
    const control = keyed("edit:" + field);
    if (control?.tagName.toLowerCase() === "input") control.setAttribute("aria-invalid", "true");
    (control ?? form.send).focus();
  }

  function submit() {
    if (working) return;
    asking = null;
    const wrong = draftProblem(draft, now());
    if (wrong) {
      draw();
      return refuse(wrong);
    }
    write(form.problem, "");
    const before = draft.sent;
    if (!draft.id) {
      // From now on it may have arrived, also if this page never hears of it.
      draft = { ...draft, sent: [...before, requestOf(draft)] };
      save();
    }
    const sent = draft;
    const whose = who;
    void act(async () => {
      // Signing up doesn't make it another version, so the server wouldn't notice that somebody loses their role.
      if (sent.id && sent.base.roles.some(({ id }) => !sent.roles.some((role) => role.id === id))) {
        const than = known.get(sent.id);
        const lost = lostRoles(sent, learn(await call(path(sent.id)), than));
        if (whose !== who) return "";
        if (lost.some(({ id, going }) => going > (agreed[id] ?? 0))) {
          return { ask: ["edit:save", lostText(lost), "Keep writing", [["Save anyway", () => {
            for (const { id, going } of lost) agreed[id] = going;
            submit();
          }]]] };
        }
      }
      let operation;
      try {
        operation = await sendDraft(sent, before);
      } catch (error) {
        if (error.code === "operation_changed" && sent.id) return rebase(sent.id);
        throw error;
      }
      if (whose !== who) return "";
      learn(operation);
      if (!sent.id && !isSameAs(operation, requestOf(sent))) {
        // It has the key of this draft, but is another one: a duplicated tab has the same draft, or somebody has changed it since.
        draft = { ...draft, key: randomKey(), sent: [] };
        save();
        return "An operation was already created from this form, maybe in another tab: " + operation.title + ". What you have here isn't created. Press Create operation again if you want it as well.";
      }
      did(operation, news);
      if (draft !== sent) {
        // Something was typed while it was on its way.
        draft = afterAll(draft, operation);
        untouched = "";
        save();
        buildForm();
        return "It is saved as it was when you pressed the button. Save again for what you typed since.";
      }
      dropDraft();
      return { text: sent.id ? "Saved. All members see the changes." : "Created. All members can sign up now.", next: () => go(operation.id) };
    }, () => editing ? keyed("edit:changes") ?? editName : name, draft.title.trim());
  }

  /** Sends a draft. `before` is what was sent of it without an answer, and the server may have it as it was then. */
  async function sendDraft(sent, before) {
    const { id, version, key } = sent;
    if (id) return call(path(id), "PUT", { version, ...requestOf(sent) });
    const operation = await call(path(), "POST", { key, ...requestOf(sent) });
    if (isSameAs(operation, requestOf(sent)) || !before.some((request) => isSameAs(operation, request))) return operation;
    const again = afterAll(sent, operation);
    return call(path(operation.id), "PUT", { version: again.version, ...requestOf(again) });
  }

  /** Takes over what somebody else has saved meanwhile, beside what was typed. */
  async function rebase(id) {
    const operation = learn(await call(path(id)));
    if (!draft || draft.id !== id) return CHANGED;
    const merged = mergeDraft(draft, operation, now());
    draft = merged.draft;
    save();
    buildForm(merged.changes);
    return "This operation was changed meanwhile, so yours isn't saved yet. What you typed is still here.";
  }

  /* All together */

  function draw() {
    root.hidden = !shown || !hasOperations(news);
    if (root.hidden) return;
    write(state, news.state === "unreachable" ? (news.message ?? "The community can't be reached right now.") + " " + OLD : editing && unread?.gone ? unread.text : !editing && chosen !== null && unread?.id === chosen && known.has(chosen) ? unread.text + " " + OLD : "");
    if (editing && !draft) editing = false;
    listView.hidden = editing || chosen !== null;
    oneView.hidden = editing || chosen === null;
    editView.hidden = !editing;
    if (editing) {
      if (!form) buildForm();
      drawForm();
    } else if (chosen === null) drawList();
    else drawOne();
  }

  /** To an operation, or to the list. */
  function go(id, replace = false) {
    // Once more the same one would be a step back that leads nowhere.
    if (goTo) goTo(id, replace || id === chosen);
    else look(id);
  }

  function look(id) {
    if (id !== null && !isOperationId(id)) {
      go(null, true);
      tell(MISSING);
      return;
    }
    visit += 1;
    const was = chosen;
    const follows = shown && (root.contains(document.activeElement) || document.activeElement === document.body);
    chosen = id;
    editing = removing = false;
    asking = unread = null;
    sought = "";
    tell("");
    draw();
    if (!follows || root.hidden) return;
    if (id !== null) root.scrollIntoView?.({ block: "start" });
    (id === null && was !== null && keyed("open:" + was) || place()).focus();
  }

  /** Nothing of whoever was signed in before stays, also not in the page. */
  function forget() {
    latest += 1;
    clearTimeout(timer);
    news = waiting;
    working = chosen = asking = answered = clock = epoch = unread = draft = form = filled = null;
    editing = removing = past = whole = false;
    ship = { id: null, typed: false };
    shipField.value = "";
    known.clear();
    removed.clear();
    drawn.clear();
    root.removeAttribute("aria-busy");
    for (const node of [state, status, kept, next, days, pastDays, name, facts, answer, roles, others, actions]) node.replaceChildren();
    editView.replaceChildren(editName);
  }

  /**
   * `identity` tells one sign-in from another, and is null while there is none or it isn't known. `open` is whether the window is
   * open, and `shown` whether this section is. `operation` is the one that the page's address is about, or null, where it has one.
   */
  function show(next) {
    const another = next.identity !== who && Boolean(next.identity || goTo);
    if (another) {
      // An operation can be opened from a message before the window knows who is signed in.
      if (who !== null || goTo) forget();
      who = next.identity;
      if (who) restore();
    }
    const comes = next.open !== open || next.shown !== shown;
    open = next.open;
    if (next.shown !== shown) {
      shown = next.shown;
      visit += 1;
      asking = null;
      removing = false;
      if (!shown) past = whole = false;
      // Nothing was typed, so there is nothing to come back to.
      if (!shown && editing && !isDirty()) dropDraft();
      tell("");
    }
    if (!open && !goTo) chosen = null;
    if (goTo && shown && (next.operation ?? null) !== chosen) look(next.operation ?? null);
    else draw();
    if (comes || another) void poll();
  }

  shipForm.addEventListener("submit", (event) => {
    event.preventDefault();
    const operation = known.get(chosen)?.operation ?? summaryOf(chosen);
    if (!working && operation?.mine) sign(operation, operation.mine.answer, operation.mine.role, () => shipField, shipField.value.trim() ? "Your ship is saved." : "No ship is shown for you any more.");
  });
  shipField.addEventListener("input", () => {
    ship = { id: chosen, typed: true };
    draw();
  });
  // A key that is held down presses a button once, and not whatever gets the focus after it as well.
  root.addEventListener("keydown", (event) => {
    if (event.repeat && event.key === "Enter" && event.target.tagName.toLowerCase() !== "textarea") event.preventDefault();
  });
  document.addEventListener("visibilitychange", () => void poll());
  void poll(); // Reminders come without the section ever being looked at.

  return {
    show, news: () => news, now,
    /** Ask for the news now. */
    look: poll,
    open: (id) => look(id),
    isShown: () => shown && hasOperations(news),
    /** Says what others did, beside what was only just said. */
    say(text) {
      const at = ticks();
      last = { text: (last.text && status.textContent === last.text && at < last.until ? last.text + " " : "") + text, until: at + JUST_SAID };
      write(status, last.text);
    },
    /** Whether something typed isn't sent yet and on the screen. */
    isWriting: () => shown && editing && isDirty(),
    /** Whether the window should stay open this time, since something typed isn't sent yet. Says so. */
    holdsBack() {
      if (!shown || !editing || !isDirty() || warned) return false;
      warned = true;
      tell("This isn't " + (draft.id ? "saved" : "created") + " yet. Close the window again to leave it. What you typed stays here until you come back.");
      return true;
    },
    /** When somebody signs out for good. */
    forgetDraft() {
      dropDraft();
      draw();
    },
  };
}

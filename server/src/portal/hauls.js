// The portal's Hauls: what members have posted for others to fly, and what the player can do with it from any browser.
// Posting stays with the app, which has the missions. The server decides what is allowed.
import { cargoText, countParts, day, partProgress, partState, plural, scuText } from "./haul-text.js";

const ASK_EVERY = 15_000;
const LONG_LIST = 10;
const MOST_TRIES = 3; // For a change to a haul that others keep changing at the same time.
const HOW_TO_POST = "No open hauls. To share one, open Star Map Companion on your computer and choose Post to community on a mission.";
const MISSING = "That haul isn't here. It may have been deleted, or the link isn't complete.";
const OUTDATED = "What you see may be out of date.";
const CHANGED = "Something changed meanwhile, so nothing was done.";
const RESTLESS = "Others are changing this haul right now, so nothing was done. Try again in a moment.";
const ROLES = [["pickups", "pickup"], ["deliveries", "delivery"]];
const DONE = { pickups: "picked up", deliveries: "delivered" };

/** What an address says after "#hauls/", whatever that is, or null if it isn't about one haul. */
export const haulFromHash = (hash) => /^#hauls\/(.*)$/s.exec(hash)?.[1] ?? null;

export const isHaulId = (text) => /^[\w-]{1,80}$/.test(text);

const allDone = (stops) => stops.every(({ done }) => done);

/** A listed haul as it is by now, if more is known of it than the list has. */
function caughtUp(summary, haul, me) {
  if (!(haul?.version > summary.version)) return summary;
  const count = (state) => haul.parts.filter((part) => partProgress(part) === state).length;
  return {
    ...summary, version: haul.version, poster: haul.poster, closed_at: haul.closed_at, outcome: haul.outcome,
    free: count("free"), picked_up: count("picked_up"), delivered: count("delivered"), mine: haul.parts.filter(({ holder }) => holder?.id === me).length,
  };
}

/** The list in its three groups. A haul is in one of them only. `known` has whole hauls by ID, which can be newer. */
export function groupHauls({ open, closed }, me, known = new Map()) {
  const hauls = [...open, ...closed].map((summary) => caughtUp(summary, known.get(summary.id), me));
  const isOwn = ({ mine, poster }) => mine > 0 || poster?.id === me;
  const still = hauls.filter((haul) => !haul.closed_at);
  return { yours: still.filter(isOwn), open: still.filter((haul) => !isOwn(haul)), closed: hauls.filter((haul) => haul.closed_at) };
}

/** Whether somebody may close a haul and free its parts. `manage` is the permission to do so with all of them. */
export const looksAfter = (haul, { me, manage }) => !haul.closed_at && (manage || haul.poster?.id === me);

/** What somebody can do with a part: "claim", "mark" its stops and give it "back", or "free" it. */
export function partChoices(haul, part, who) {
  if (haul.closed_at) return [];
  if (part.holder?.id === who.me) return part.claim ? ["mark", "back"] : [];
  const state = partProgress(part);
  if (state === "free") return ["claim"];
  return part.holder && state !== "delivered" && looksAfter(haul, who) ? ["free"] : [];
}

/** What to send for one stop that is done, or isn't after all: always how the whole part is. */
export function progressWith(part, kind, index, done) {
  const marks = Object.fromEntries(ROLES.map(([key]) => [key, part[key].map((stop) => stop.done)]));
  marks[kind][index] = done;
  return { claim: part.claim, ...marks };
}

/** Whether nothing of the whole haul is left to do after this stop, which closes it. */
export const isLastStop = (haul, id, kind, index) => !haul.closed_at && haul.parts.every((part) => ROLES.every(([key]) =>
  part[key].every(({ done }, at) => done !== (part.id === id && key === kind && at === index))));

/** What to say when something couldn't be done. */
export function refusalText({ code, message }, claiming = false) {
  if (code === "part_taken") return claiming ? "Somebody else has just claimed this part." : "This part isn't yours any more.";
  if (code === "haul_closed") return "This haul has just been closed.";
  if (code === "not_found") return "This haul isn't there any more.";
  return message;
}

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text !== undefined) node.textContent = text;
  if (className) node.className = className;
  return node;
}

/** Changes text only if it is another one, so that a screen reader doesn't repeat it. */
const write = (node, text) => {
  if (node.textContent !== text) node.textContent = text;
};

/**
 * The section under `root`. It is told who is looking and at what with show(). `call(path, method, body)` asks the
 * community and throws what to say, with the `code` of a refusal, also if no answer comes: nothing else is done
 * until then. `recheck` asks who we are again, and `toList` changes the page's address to that of the list, and
 * calls show().
 */
export function createHaulBoard({ root, call, recheck, toList }) {
  const $ = (id) => root.querySelector("#" + id);
  let me = null;
  let manage = false;
  let shown = false;
  let chosen = null; // The haul that is looked at.
  let epoch = null; // Another one after the server was restored from a backup. Versions only count within one.
  let board = null; // The list as it was read last.
  let asking = null; // The one question that is open: {key, about}.
  let working = null; // The change that is on its way.
  let latest = 0; // Only the newest answer is shown, so a slow one can't undo a change.
  let trouble = ""; // Why nothing newer is shown, if the last answer didn't come.
  let whole = {}; // Which long lists are shown to their end.
  let timer;
  const known = new Map(); // Whole hauls that were looked at or changed, by ID.
  const drawn = new Map();

  const path = (...parts) => "/hauls" + parts.map((part) => "/" + encodeURIComponent(part)).join("");
  const tell = (text) => write($("hauls-status"), text);
  const keyed = (key) => root.querySelector('[data-key="' + CSS.escape(key) + '"]');
  const heading = () => $(chosen === null ? "hauls-title" : "haul-title");
  /** The heading of the part that a key belongs to, also that of an answer to a question about it. */
  const partHeading = (key) => keyed("part:" + key.replace(/^(?:no|yes\d):/, "").split(":")[1]);

  /* What is known */

  function meet(next) {
    if (next === epoch) return;
    if (asking) tell(CHANGED);
    asking = board = null;
    known.clear();
    epoch = next;
  }

  /** Takes in a whole haul and returns the newest that is known of it. */
  function learn(haul) {
    meet(haul.epoch);
    if (!(known.get(haul.id)?.version > haul.version)) known.set(haul.id, haul);
    return known.get(haul.id);
  }

  function takeList(next) {
    meet(next.epoch);
    if (!(board?.revision > next.revision)) board = next;
  }

  /** Asks for what is on the screen, and again after a while for as long as somebody can see it. */
  async function read() {
    clearTimeout(timer);
    if (!shown || document.hidden || working) return;
    const request = ++latest;
    const id = chosen;
    try {
      const answer = await call(id === null ? "/hauls" : path(id));
      if (request !== latest) return;
      if (id === null) takeList(answer);
      else learn(answer);
      trouble = "";
    } catch (error) {
      if (request !== latest) return;
      if (id !== null && error.code === "not_found") {
        known.delete(id);
        toList();
        tell(MISSING);
        return;
      }
      const has = id === null ? board : known.has(id);
      // What a failed change has just said isn't said again.
      trouble = !has ? error.message : $("hauls-status").textContent === error.message ? OUTDATED : error.message + " " + OUTDATED;
    }
    draw();
    timer = setTimeout(read, ASK_EVERY);
  }

  /** Nothing of whoever was signed in before stays, also not in the page. */
  function forget() {
    latest += 1;
    clearTimeout(timer);
    working = chosen = epoch = board = asking = null;
    shown = false;
    trouble = "";
    whole = {};
    known.clear();
    drawn.clear();
    root.removeAttribute("aria-busy");
    for (const id of ["hauls-yours", "hauls-open", "hauls-closed", "haul-title", "haul-facts", "haul-parts", "haul-actions", "hauls-state", "hauls-status"]) $(id).replaceChildren();
  }

  /* Building blocks */

  function button(label, className, key, onClick, name) {
    const node = element("button", label, className);
    node.type = "button";
    node.dataset.key = key;
    if (name) node.setAttribute("aria-label", name);
    node.addEventListener("click", (event) => {
      // The second click of a double-click can land on what has just taken this button's place.
      if (!(event.detail > 1) && !working) onClick();
    });
    return node;
  }

  /** Rebuilds a part of the page only when what it shows has changed, and keeps the keyboard's place in it. */
  function put(id, shows, nodes) {
    const signature = JSON.stringify(shows);
    if (drawn.get(id) === signature) return;
    drawn.set(id, signature);
    const box = $(id);
    const inside = box.contains(document.activeElement);
    const key = inside && document.activeElement.dataset.key;
    box.replaceChildren(...nodes());
    if (inside) (key && (keyed(key) ?? partHeading(key)) || heading()).focus({ preventScroll: true });
  }

  /* Questions */

  const partName = (haul, part) => haul.parts.length > 1 ? "part " + (haul.parts.indexOf(part) + 1) : "this haul";

  /**
   * The question behind a key, as things are now: {text, about, answers}, or null if there is nothing to ask any
   * more. `about` is whom or what an answer would hit. Should that change, the question isn't the same.
   */
  function questionFor(haul, key) {
    if (!haul || haul.closed_at) return null;
    const [kind, id, stops, index] = key.split(":");
    if (kind === "close") {
      if (!looksAfter(haul, { me, manage })) return null;
      const flying = haul.parts.filter((part) => part.holder && part.holder.id !== me && partProgress(part) !== "delivered").length;
      return {
        about: "", no: "Keep it open", // "Cancel" beside "Cancel the haul" would be easy to mix up.
        text: "Close this haul? Nobody can claim or change it afterwards." + (flying ? " Others still fly " + plural(flying, "part") + "." : ""),
        answers: [["It was delivered", () => close(haul.id, "delivered")], ["Cancel the haul", () => close(haul.id, "cancelled")]],
      };
    }
    const part = haul.parts.find((it) => it.id === id);
    const choices = part ? partChoices(haul, part, { me, manage }) : [];
    const loaded = choices.length > 0 && part.pickups.some(({ done }) => done);
    if (kind === "back" && choices.includes("back")) {
      return {
        about: part.claim, no: "Cancel",
        text: "Give back " + partName(haul, part) + "? Others can claim it then." + (loaded && !allDone(part.deliveries) ? " You marked cargo of it as picked up. Whoever claims it next starts from the beginning." : ""),
        answers: [["Give it back", () => release(haul, part, key, "You gave back " + partName(haul, part) + ".")]],
      };
    }
    if (kind === "free" && choices.includes("free")) {
      const name = partName(haul, part);
      return {
        about: part.holder.id, no: "Cancel",
        text: "Free " + name + "? " + part.holder.name + " loses it, and others can claim it." + (loaded ? " They have cargo of it aboard." : ""),
        answers: [["Free it", () => release(haul, part, key, name[0].toUpperCase() + name.slice(1) + " is free again.")]],
      };
    }
    if (kind === "stop" && choices.includes("mark") && isLastStop(haul, id, stops, Number(index))) {
      return {
        about: part.claim, no: "Cancel",
        text: "Mark this stop as " + DONE[stops] + "? It is the last open stop, so the haul is closed as delivered. Nobody can claim or change it afterwards.",
        answers: [["Mark it and close the haul", () => mark(haul, part, stops, Number(index), true, true)]],
      };
    }
    return null;
  }

  function ask(key) {
    asking = { key, about: questionFor(known.get(chosen), key)?.about };
    tell("");
    draw();
    focusQuestion();
  }

  /** On the answer that changes nothing. */
  const focusQuestion = () => keyed("no:" + asking?.key)?.focus();

  function questionBox(key, { text, answers, no }) {
    const box = element("div", undefined, "community-confirm");
    box.setAttribute("role", "group");
    box.setAttribute("aria-labelledby", "haul-question");
    const words = element("p", text);
    words.id = "haul-question";
    const buttons = element("div", undefined, "community-row-actions");
    buttons.append(...answers.map(([label, work], index) => button(label, index ? "button" : "button primary", "yes" + index + ":" + key, work)),
      button(no, "button", "no:" + key, () => {
        asking = null;
        draw();
        keyed(key)?.focus();
      }));
    box.append(words, buttons);
    return box;
  }

  /* The list */

  const postedBy = (poster) => poster?.id === me ? "Posted by you" : "Posted by " + (poster?.name ?? "a former member");

  function haulRow(haul) {
    const row = element("li");
    const text = element("div");
    const name = element("p");
    const link = element("a", haul.title, "haul-link");
    link.href = "#hauls/" + encodeURIComponent(haul.id);
    link.dataset.key = "haul:" + haul.id;
    name.append(link);
    const route = [haul.from, haul.to].map((places) => places.map((place) => place.name).join(", ")).filter(Boolean).join(" → ");
    const facts = [scuText(haul.scu), postedBy(haul.poster), haul.mine > 0 && !haul.closed_at && "You fly " + plural(haul.mine, "part")];
    text.append(name, element("p", route), element("p", countParts(haul)), element("p", facts.filter(Boolean).join(" · "), "note"));
    row.append(text);
    return row;
  }

  function drawLists() {
    const waiting = trouble ? "This couldn't be loaded." : "Loading…";
    const groups = board ? groupHauls(board, me, known) : { yours: [], open: [], closed: [] };
    const none = !board ? waiting : groups.yours.length ? "No other open hauls." : HOW_TO_POST;
    for (const [kind, hauls] of Object.entries(groups)) {
      const cut = !whole[kind] && hauls.length > LONG_LIST;
      put("hauls-" + kind, [hauls, cut, me, kind === "open" && none], () =>
        hauls.length ? (cut ? hauls.slice(0, LONG_LIST) : hauls).map(haulRow) : kind === "open" ? [element("li", none, "note")] : []);
      const all = $("hauls-" + kind + "-all");
      all.hidden = hauls.length <= LONG_LIST;
      write(all, whole[kind] ? "Show fewer" : "Show all " + hauls.length);
      if (kind !== "open") $("hauls-" + kind + "-part").hidden = !hauls.length;
    }
  }

  /* One haul */

  function stopLine(haul, part, number, [kind, role], index, question) {
    const stop = part[kind][index];
    const key = "stop:" + part.id + ":" + kind + ":" + index;
    const row = element("li", undefined, role + (stop.done ? " done" : ""));
    const place = element("p");
    place.id = "haul-stop-" + number + "-" + kind + "-" + index;
    // Where the keyboard goes after the stop was marked. On a button, Enter pressed twice would do something else as well.
    place.tabIndex = -1;
    place.dataset.key = "at:" + part.id + ":" + kind + ":" + index;
    place.append(element("span", stop.done ? role === "pickup" ? "Picked up" : "Delivered" : role === "pickup" ? "Pick up" : "Deliver", "leg-kind"), element("strong", stop.place.name));
    row.append(place);
    const cargo = cargoText(stop);
    if (cargo) row.append(element("p", cargo, "note"));
    if (question && asking.key === key) row.append(questionBox(key, question));
    else if (partChoices(haul, part, { me, manage }).includes("mark")) {
      const last = !stop.done && isLastStop(haul, part.id, kind, index);
      const control = button(stop.done ? "Undo" : "Mark as " + DONE[kind], "button", key, last ? () => ask(key) : () => mark(haul, part, kind, index, !stop.done));
      control.setAttribute("aria-describedby", place.id);
      row.append(control);
    }
    return row;
  }

  function partRow(haul, part, index, question) {
    const row = element("li", undefined, "haul-part");
    const head = element("div", undefined, "haul-head");
    const words = element("div");
    const title = element("h3", haul.parts.length > 1 ? "Part " + (index + 1) : "The whole haul");
    // Also a place for the keyboard after something was done.
    title.tabIndex = -1;
    title.dataset.key = "part:" + part.id;
    words.append(title, element("p", partState(part, me), "note"));
    head.append(words);
    const name = partName(haul, part);
    for (const [choice, label, work, spoken] of [
      ["claim", "Claim", () => claim(haul, part), "Claim " + name],
      ["back", "Give back", () => ask("back:" + part.id), "Give back " + name],
      ["free", "Free it", () => ask("free:" + part.id), "Free " + name],
    ]) {
      if (!partChoices(haul, part, { me, manage }).includes(choice)) continue;
      const key = choice + ":" + part.id;
      head.append(question && asking.key === key ? questionBox(key, question) : button(label, "button", key, work, spoken));
    }
    row.append(head);
    if (haul.parts.find((it) => partChoices(haul, it, { me, manage }).includes("mark")) === part) {
      row.append(element("p", "Stops you mark here show on the board, but the plan in your app doesn't change with them.", "note"));
    }
    const stops = element("ul", undefined, "legs");
    stops.append(...ROLES.flatMap((role) => part[role[0]].map((_, at) => stopLine(haul, part, index + 1, role, at, question))));
    row.append(stops);
    return row;
  }

  function drawHaul() {
    const haul = known.get(chosen);
    // What the list knows already doesn't have to wait.
    const about = haul ?? [...board?.open ?? [], ...board?.closed ?? []].find(({ id }) => id === chosen);
    const waiting = trouble ? "This couldn't be loaded." : "Loading…";
    write($("haul-title"), about?.title ?? "Haul");
    const lines = about ? [
      postedBy(about.poster) + " on " + day(about.posted_at),
      about.closed_at && (about.outcome === "delivered" ? "Delivered " : "Cancelled ") + "on " + day(about.closed_at) + ". Closed hauls are deleted after 30 days at most.",
    ].filter(Boolean) : [];
    put("haul-facts", [lines, haul?.note], () => [...lines.map((line) => element("p", line, "note")), ...haul?.note ? [element("blockquote", haul.note)] : []]);
    let question = asking && questionFor(haul, asking.key);
    // Nobody may answer a question that is about somebody or something else by now.
    if (asking && question?.about !== asking.about) {
      asking = question = null;
      tell(CHANGED);
    }
    const asked = question && [asking.key, question.text];
    put("haul-parts", [haul ? "" : waiting, haul?.parts, haul?.closed_at, haul?.poster, manage, me, asked], () =>
      haul ? haul.parts.map((part, index) => partRow(haul, part, index, question)) : [element("li", waiting, "note")]);
    const may = Boolean(haul) && looksAfter(haul, { me, manage });
    put("haul-actions", [may, asked], () => !may ? [] :
      asking?.key === "close" ? [questionBox("close", question)] : [button("Close haul", "button", "close", () => ask("close"))]);
  }

  function draw() {
    root.hidden = !shown;
    if (!shown) return;
    write($("hauls-state"), trouble);
    $("hauls-lists").hidden = chosen !== null;
    $("haul").hidden = chosen === null;
    if (chosen === null) drawLists();
    else drawHaul();
  }

  /* Changes */

  /**
   * One at a time. `work(send)` returns what to say, or {ask, said} with the key of a question that has to be
   * answered first. `send` asks the community and takes in the haul that it answers with. `focus` finds the
   * keyboard's next place.
   */
  async function act(work, focus, claiming = false) {
    if (working) return;
    const turn = working = {};
    const where = chosen;
    const from = document.activeElement;
    const isThere = (node) => node === document.body || node === from || Boolean(from.dataset.key) && node.dataset.key === from.dataset.key;
    latest += 1; // An answer from before the change would undo it.
    clearTimeout(timer);
    root.setAttribute("aria-busy", "true");
    tell("");
    // Somebody else may be signed in when an answer comes, or nobody. It isn't for them, and nothing follows from it.
    const isOver = () => working !== turn;
    async function send(...request) {
      try {
        const answer = await call(...request);
        if (!isOver()) return learn(answer);
      } catch (error) {
        if (!isOver()) throw error;
      }
      throw new Error("This was asked by somebody else.");
    }
    let said;
    let question = null;
    let failed = null;
    try {
      said = await work(send);
      if (said.ask) ({ ask: question, said } = said);
    } catch (error) {
      failed = error;
      said = refusalText(error, claiming);
    }
    if (isOver()) return;
    working = null;
    root.removeAttribute("aria-busy");
    const stayed = shown && chosen === where;
    const follows = stayed && isThere(document.activeElement); // Unless the player went on to something else.
    if (stayed) asking = question && { key: question, about: questionFor(known.get(where), question)?.about };
    draw();
    tell(stayed ? said : (known.get(where)?.title ?? "Haul") + ": " + said);
    if (follows && asking) focusQuestion();
    else if (follows) (focus() ?? heading()).focus();
    if (failed?.code === "not_allowed") void recheck(); // Our own rank may have changed.
    void read();
  }

  /**
   * Changes a haul as it was seen, which the community refuses if it has changed since. Then it is read again, and
   * `decide(haul)` says anew what to do: {path, method, body, told}, or {told} if nothing has to be done. `told` is
   * what to say, or finds that in the changed haul. It throws if this isn't what the player wanted any more.
   */
  async function insist(send, id, decide) {
    for (let tries = 1; tries <= MOST_TRIES; tries++) {
      if (tries > 1) await send(path(id));
      const haul = known.get(id);
      const { told, ...change } = decide(haul);
      if (!change.path) return told;
      try {
        return told(await send(change.path, change.method, { ...change.body, version: haul.version }));
      } catch (error) {
        if (error.code !== "haul_changed") throw error;
      }
    }
    throw new Error(RESTLESS);
  }

  /** Whether an answer to a question still does what it did when the player gave it. */
  const holds = (haul, key, about) => {
    const question = questionFor(haul, key);
    return question !== null && question.about === about;
  };
  const refuse = (code) => { throw Object.assign(new Error(CHANGED), { code }); };

  function claim(haul, part) {
    void act(async (send) => {
      const now = await send(path(haul.id, "parts", part.id, "claim"), "POST", {});
      if (now.parts.find(({ id }) => id === part.id)?.holder?.id !== me) {
        void recheck();
        throw new Error("This part isn't yours. Somebody else may have signed in with this browser.");
      }
      return "You claimed " + partName(haul, part) + ". You can add it to your plan in the app: Community, Hauls, this haul, Add to plan.";
    }, () => partHeading("claim:" + part.id), true);
  }

  /** Gives the player's own part back, or takes it from the member that the question named. */
  function release(haul, part, key, said) {
    const isOwn = part.holder.id === me;
    const about = isOwn ? part.claim : part.holder.id;
    void act((send) => insist(send, haul.id, (now) => {
      const held = now.parts.find(({ id }) => id === part.id);
      if (now.closed_at) refuse("haul_closed");
      if (!isOwn && held && !held.holder) return { told: said };
      if (isOwn && held?.holder?.id !== me) refuse("part_taken");
      if (!holds(now, key, about)) refuse();
      return { path: path(haul.id, "parts", part.id, "claim"), method: "DELETE", body: isOwn ? { claim: part.claim } : {}, told: () => said };
    }), () => partHeading(key));
  }

  /** Marks one stop and leaves all others as they are by now. `agreed` is that this closes the haul. */
  function mark(haul, part, kind, index, done, agreed = false) {
    const key = "stop:" + part.id + ":" + kind + ":" + index;
    const told = (now) => now.closed_at ? now.outcome === "delivered" ? "That was the last stop. The haul is closed as delivered." : "The haul is cancelled." :
      (done ? "Marked as " : "No longer marked as ") + DONE[kind] + ": " + part[kind][index].place.name + ".";
    void act((send) => insist(send, haul.id, (now) => {
      const held = now.parts.find(({ id }) => id === part.id);
      if (held?.holder?.id !== me) refuse("part_taken");
      if (held.claim !== part.claim) refuse();
      if (held[kind][index].done === done) return { told: told(now) };
      if (now.closed_at) refuse("haul_closed");
      const last = holds(now, key, part.claim);
      if (last && !agreed) return { told: { ask: key, said: "This is the last open stop by now. Marking it closes the haul, so nothing was done yet." } };
      if (agreed && !last) refuse();
      return { path: path(haul.id, "parts", part.id, "progress"), method: "PUT", body: progressWith(held, kind, index, done), told };
    }), () => keyed("at:" + part.id + ":" + kind + ":" + index));
  }

  function close(id, outcome) {
    void act(async (send) => {
      const now = await send(path(id, "close"), "PUT", { outcome });
      // Somebody may have closed it first, in another way.
      return now.outcome === "delivered" ? "The haul is closed as delivered." : "The haul is cancelled.";
    }, () => null);
  }

  /** `haul` is what the address says after "#hauls/", or null for the list. Without an account, all is forgotten. */
  function show(next) {
    const identity = next.account?.id ?? null;
    if (identity !== me) {
      forget();
      me = identity;
    }
    manage = next.manage;
    if (next.shown && next.haul !== null && !isHaulId(next.haul)) {
      toList();
      tell(MISSING);
      return;
    }
    const haul = next.shown ? next.haul : null;
    if (next.shown === shown && haul === chosen) {
      draw();
      return;
    }
    const was = { shown, chosen };
    const follows = shown && next.shown && (root.contains(document.activeElement) || document.activeElement === document.body);
    shown = next.shown;
    chosen = haul;
    asking = null;
    if (was.shown) tell("");
    if (!shown) whole = {};
    draw();
    if (follows) {
      if (chosen !== null) root.scrollIntoView?.({ block: "start" });
      (chosen === null && keyed("haul:" + was.chosen) || heading()).focus();
    }
    latest += 1; // What is on its way is for another place.
    void read();
  }

  for (const kind of ["yours", "open", "closed"]) {
    $("hauls-" + kind + "-all").addEventListener("click", () => {
      whole[kind] = !whole[kind];
      draw();
    });
  }
  // A key that is held down presses a button once, and not whatever gets the focus after it as well.
  root.addEventListener("keydown", (event) => {
    if (event.repeat && event.key === "Enter") event.preventDefault();
  });

  return { show, refresh: read };
}

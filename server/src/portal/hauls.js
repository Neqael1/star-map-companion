// The portal's Hauls: what members have posted for others to fly, and what the player can do with it from any browser.
// Posting stays with the app, which has the missions. The server decides what is allowed.
import { cargoText, countParts, crewText, day, hasCrew, isCrew, MAX_SEATS, openSeats, partProgress, partState, plural, ROLES as CREW_ROLES, roleText, scuText, seatsText } from "./haul-text.js";

const ASK_EVERY = 15_000;
const LONG_LIST = 10;
const SEATS_AFTER = 600; // Arrow keys go through the numbers one by one.
const MOST_TRIES = 3; // For a change to a haul that others keep changing at the same time.
const HOW_TO_POST = "No open hauls. To share one, open Star Map Companion on your computer and choose Post to community on a mission.";
const MISSING = "That haul isn't here. It may have been deleted, or the link isn't complete.";
const OUTDATED = "What you see may be out of date.";
const CHANGED = "Something changed meanwhile, so nothing was done.";
const RESTLESS = "Others are changing this haul right now, so nothing was done. Try again in a moment.";
const NOT_IN_CREW = "You're not in this crew any more.";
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
    seats: haul.closed_at ? 0 : haul.parts.reduce((sum, part) => sum + openSeats(part), 0), crewed: haul.parts.filter((part) => isCrew(part, me)).length,
  };
}

/** The list in its three groups. A haul is in one of them only. `known` has whole hauls by ID, which can be newer. */
export function groupHauls({ open, closed }, me, known = new Map()) {
  const hauls = [...open, ...closed].map((summary) => caughtUp(summary, known.get(summary.id), me));
  const isOwn = ({ mine, crewed, poster }) => mine > 0 || crewed > 0 || poster?.id === me;
  const still = hauls.filter((haul) => !haul.closed_at);
  return { yours: still.filter(isOwn), open: still.filter((haul) => !isOwn(haul)), closed: hauls.filter((haul) => haul.closed_at) };
}

/** Whether somebody may close a haul and free its parts. `manage` is the permission to do so with all of them. */
export const looksAfter = (haul, { me, manage }) => !haul.closed_at && (manage || haul.poster?.id === me);

/**
 * What somebody can do with a part: "claim", "mark" its stops and give it "back", or "free" it. In a crew: "join" it,
 * "mark" its stops, change the "role" there or "leave" it. Of one's own part, "crew" is to see to who is in it, and
 * "seats" to say how many may come along, which a delivered part has no use for.
 */
export function partChoices(haul, part, who) {
  if (haul.closed_at) return [];
  const state = partProgress(part);
  if (part.holder?.id === who.me) return !part.claim ? [] : ["mark", "back", ...hasCrew(part) ? ["crew"] : [], ...hasCrew(part) && state !== "delivered" ? ["seats"] : []];
  if (state === "free") return ["claim"];
  const free = part.holder && state !== "delivered" && looksAfter(haul, who) ? ["free"] : [];
  if (isCrew(part, who.me)) return [...part.claim ? ["mark"] : [], "role", "leave", ...free];
  return [...openSeats(part) ? ["join"] : [], ...free];
}

/** What giving a part back or freeing it means for its crew, if it has any. `whose` is "your" or "their". */
const crewWarning = (part, whose) => {
  const count = part.crew?.length ?? 0;
  return !count ? "" : count === 1 ? " One person in " + whose + " crew loses their seat." : " " + count + " people in " + whose + " crew lose their seats.";
};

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
  const seats = new Map(); // By part ID: {haul, claim, count, name, timer} that was just chosen and isn't sent yet.
  let crewWanted = false; // Whether only those open hauls are listed that look for crew.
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
    dropSeats();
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

  /** Forgets a choice of seats that isn't sent yet, or all of them. */
  function dropSeats(part) {
    for (const id of part === undefined ? [...seats.keys()] : [part]) {
      clearTimeout(seats.get(id)?.timer);
      seats.delete(id);
    }
  }

  /** Nothing of whoever was signed in before stays, also not in the page. */
  function forget() {
    latest += 1;
    clearTimeout(timer);
    dropSeats();
    working = chosen = epoch = board = asking = null;
    crewWanted = false;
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
      // Somebody who has joined meanwhile makes this another question.
      const about = part.claim + " " + (part.crew?.length ?? 0);
      return {
        about, no: "Cancel",
        text: "Give back " + partName(haul, part) + "? Others can claim it then." + crewWarning(part, "your") + (loaded && !allDone(part.deliveries) ? " You marked cargo of it as picked up. Whoever claims it next starts from the beginning." : ""),
        answers: [["Give it back", () => release(haul, part, key, about, "You gave back " + partName(haul, part) + ".")]],
      };
    }
    if (kind === "free" && choices.includes("free")) {
      const name = partName(haul, part);
      const about = part.holder.id + " " + (part.crew?.length ?? 0);
      return {
        about, no: "Cancel",
        text: "Free " + name + "? " + part.holder.name + " loses it, and others can claim it." + crewWarning(part, "their") + (loaded ? " They have cargo of it aboard." : ""),
        answers: [["Free it", () => release(haul, part, key, about, name[0].toUpperCase() + name.slice(1) + " is free again.")]],
      };
    }
    if ((kind === "join" || kind === "role") && choices.includes(kind)) {
      const own = part.crew.find((mate) => mate.id === me);
      const name = partName(haul, part);
      return {
        about: part.holder.id, no: "Cancel",
        text: kind === "join" ? "Join the crew of " + name + "? Choose what you'll do." : "What do you do in the crew of " + name + "?",
        answers: CREW_ROLES.map(([role, label]) => [label, () => takeSeat(haul, part, role, Boolean(own)), own ? own.role === role : undefined]),
        plain: true,
      };
    }
    const mate = kind === "remove" && part?.crew?.find((it) => it.id === stops);
    if (mate && choices.includes("crew")) {
      return {
        about: part.claim, no: "Cancel",
        text: "Remove " + mate.name + " from your crew? They can't come back to " + partName(haul, part) + " while you have it.",
        answers: [["Remove " + mate.name, () => removeMate(haul, part, mate)]],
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

  function questionBox(key, { text, answers, no, plain }) {
    const box = element("div", undefined, "community-confirm");
    box.setAttribute("role", "group");
    box.setAttribute("aria-labelledby", "haul-question");
    const words = element("p", text);
    words.id = "haul-question";
    const buttons = element("div", undefined, "community-row-actions");
    const buttonsFor = answers.map(([label, work, pressed], index) => {
      const answer = button(label, index || plain ? "button" : "button primary", "yes" + index + ":" + key, work);
      if (pressed !== undefined) answer.setAttribute("aria-pressed", String(pressed));
      return answer;
    });
    buttons.append(...buttonsFor,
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
    const facts = [scuText(haul.scu), postedBy(haul.poster), haul.mine > 0 && !haul.closed_at && "You fly " + plural(haul.mine, "part"),
      haul.crewed > 0 && !haul.closed_at && "You're in the crew of " + plural(haul.crewed, "part")];
    text.append(name, element("p", route), element("p", countParts(haul)));
    if (haul.seats > 0 && !haul.closed_at) text.append(element("p", "Crew wanted: " + seatsText(haul.seats), "crew-wanted"));
    text.append(element("p", facts.filter(Boolean).join(" · "), "note"));
    row.append(text);
    return row;
  }

  function drawLists() {
    const waiting = trouble ? "This couldn't be loaded." : "Loading…";
    const groups = board ? groupHauls(board, me, known) : { yours: [], open: [], closed: [] };
    const none = !board ? waiting : groups.yours.length ? "No other open hauls." : HOW_TO_POST;
    const wanting = groups.open.filter((haul) => haul.seats > 0);
    const filter = $("hauls-crew");
    const focused = document.activeElement === filter;
    if (board && !wanting.length) crewWanted = false;
    if (crewWanted) groups.open = wanting;
    filter.hidden = !wanting.length;
    write(filter, "Crew wanted (" + wanting.length + ")");
    filter.setAttribute("aria-pressed", String(crewWanted));
    if (focused && filter.hidden) heading().focus({ preventScroll: true });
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
      ["join", "Join the crew", () => ask("join:" + part.id), "Join the crew of " + name],
      ["role", "Change role", () => ask("role:" + part.id), "Change your role in the crew of " + name],
      ["leave", "Leave the crew", () => leave(haul, part), "Leave the crew of " + name],
      ["free", "Free it", () => ask("free:" + part.id), "Free " + name],
    ]) {
      if (!partChoices(haul, part, { me, manage }).includes(choice)) continue;
      const key = choice + ":" + part.id;
      head.append(question && asking.key === key ? questionBox(key, question) : button(label, "button", key, work, spoken));
    }
    row.append(head, ...crewBox(haul, part, index, question));
    if (haul.parts.find((it) => partChoices(haul, it, { me, manage }).includes("mark")) === part) {
      row.append(element("p", "Stops you mark here are marked in the plan of your app too, from version 0.13.", "note"));
    }
    const stops = element("ul", undefined, "legs");
    stops.append(...ROLES.flatMap((role) => part[role[0]].map((_, at) => stopLine(haul, part, index + 1, role, at, question))));
    row.append(stops);
    return row;
  }

  /** Where the holder of a part says how many may come along. */
  function seatsLine(haul, part, index, name, open) {
    const { crew } = part;
    const line = element("div", undefined, "crew-seats");
    const label = element("label", "Seats for crew");
    const select = element("select");
    select.id = label.htmlFor = "crew-seats-" + index;
    select.dataset.key = "seats:" + part.id;
    select.setAttribute("aria-label", "Seats for crew on " + name);
    for (let count = 0; count <= MAX_SEATS; count++) {
      const option = element("option", String(count));
      option.value = String(count);
      // Somebody has to be removed first.
      option.disabled = count < crew.length;
      select.append(option);
    }
    select.value = String(seats.get(part.id)?.count ?? part.seats);
    select.addEventListener("change", () => {
      clearTimeout(seats.get(part.id)?.timer);
      seats.set(part.id, { haul: haul.id, claim: part.claim, count: Number(select.value), name, timer: setTimeout(sendSeats, SEATS_AFTER, part.id) });
    });
    line.append(label, select);
    if (open) line.append(element("span", seatsText(open), "note"));
    return line;
  }

  /** Who flies along on a part, and for whoever has it, how many may and who doesn't any more. */
  function crewBox(haul, part, index, question) {
    if (!hasCrew(part) || !part.holder) return [];
    const open = haul.closed_at ? 0 : openSeats(part);
    const { crew } = part;
    const words = open && !crew.length ? "Crew wanted: " + seatsText(open) : [crew.length && "Crew: " + crewText(part, me), open && seatsText(open)].filter(Boolean).join(". ");
    const choices = partChoices(haul, part, { me, manage });
    const maySeat = choices.includes("seats");
    if (!choices.includes("crew") || !maySeat && !crew.length) return words ? [element("p", words, open && !crew.length ? "crew-wanted" : "haul-crew")] : [];
    const name = partName(haul, part);
    const box = element("div", undefined, "haul-crew");
    if (maySeat) box.append(seatsLine(haul, part, index, name, open));
    if (crew.length) {
      const list = element("ul", undefined, "crew-list");
      list.setAttribute("aria-label", "Your crew on " + name);
      list.append(...crew.map((mate) => {
        const row = element("li");
        const key = "remove:" + part.id + ":" + mate.id;
        row.append(element("span", mate.name + " (" + roleText(mate.role).toLowerCase() + ")"));
        row.append(question && asking.key === key ? questionBox(key, question) :
          button("Remove", "button", key, () => ask(key), "Remove " + mate.name + " from your crew on " + name));
        return row;
      }));
      box.append(list);
    }
    return [box];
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
   * keyboard's next place. `later` is the haul of a change that is sent a while after it was made: the player may be
   * busy with something else by then, so an open question and the keyboard stay where they are.
   */
  async function act(work, focus, { claiming = false, later = null } = {}) {
    if (working) return;
    const turn = working = {};
    const where = later ?? chosen;
    const from = document.activeElement;
    const isThere = (node) => node === document.body || node === from || Boolean(from.dataset.key) && node.dataset.key === from.dataset.key;
    latest += 1; // An answer from before the change would undo it.
    clearTimeout(timer);
    root.setAttribute("aria-busy", "true");
    if (!later) tell("");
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
    // Unless the player went on to something else.
    const follows = !later && stayed && isThere(document.activeElement);
    if (!later && stayed) asking = question && { key: question, about: questionFor(known.get(where), question)?.about };
    const open = asking;
    draw();
    // A question that this has taken away is what has to be said then.
    if (!(later && open && !asking)) tell(stayed ? said : (known.get(where)?.title ?? "Haul") + ": " + said);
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
    }, () => partHeading("claim:" + part.id), { claiming: true });
  }

  /* Crews */

  const seatPath = (haul, part, ...account) => path(haul.id, "parts", part.id, "crew", ...account);

  /** Takes a seat in the crew of a part, or changes what the player does there. */
  function takeSeat(haul, part, role, had) {
    void act(async (send) => {
      let now;
      try {
        now = await send(seatPath(haul, part), "PUT", { role, holder: part.holder.id });
      } catch (error) {
        if (error.code === "part_taken") throw new Error(part.holder.name + " doesn't have this part any more. Look at it again first.");
        throw error;
      }
      if (!isCrew(now.parts.find(({ id }) => id === part.id), me)) {
        void recheck();
        throw new Error("You aren't in this crew. Somebody else may have signed in with this browser.");
      }
      if (had) return "Your role in the crew is " + roleText(role).toLowerCase() + " now.";
      return "You're in the crew of " + partName(haul, part) + " now (" + roleText(role).toLowerCase() + "). You can add it to your plan in the app: Community, Hauls, this haul, Add to plan.";
    }, () => partHeading("join:" + part.id));
  }

  function leave(haul, part) {
    void act(async (send) => {
      try {
        await send(seatPath(haul, part, me), "DELETE", { claim: part.claim });
      } catch (error) {
        // Whoever had the part has given it up, and the crew with it.
        if (error.code !== "part_taken") throw error;
        await send(path(haul.id));
      }
      return "You left the crew of " + partName(haul, part) + ".";
    }, () => partHeading("leave:" + part.id));
  }

  function removeMate(haul, part, mate) {
    void act(async (send) => {
      await send(seatPath(haul, part, mate.id), "DELETE", { claim: part.claim });
      return mate.name + " isn't in your crew any more.";
    }, () => partHeading("remove:" + part.id));
  }

  /** Sends the number of seats that was chosen last for a part, once nothing else is on its way. */
  function sendSeats(part) {
    const choice = seats.get(part);
    if (!choice) return;
    if (working) {
      choice.timer = setTimeout(sendSeats, SEATS_AFTER, part);
      return;
    }
    const { haul, claim, count, name } = choice;
    void act(async (send) => {
      try {
        await send(path(haul, "parts", part, "seats"), "PUT", { claim, seats: count });
      } finally {
        if (seats.get(part) === choice) {
          seats.delete(part);
          drawn.delete("haul-parts"); // The list shows what was chosen, which may not be so.
        }
      }
      return count ? plural(count, "seat") + " for crew on " + name + "." : "No seats for crew on " + name + ".";
    }, null, { later: haul });
  }

  /** Gives the player's own part back, or takes it from the member that the question named. */
  function release(haul, part, key, about, said) {
    const isOwn = part.holder.id === me;
    dropSeats(part.id); // They go with the part.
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
    const isMate = part.holder?.id !== me;
    const flies = (it) => isMate ? isCrew(it, me) : it?.holder?.id === me;
    void act((send) => insist(send, haul.id, (now) => {
      const held = now.parts.find(({ id }) => id === part.id);
      if (!flies(held)) refuse("part_taken");
      if (held.claim !== part.claim) refuse();
      if (held[kind][index].done === done) return { told: told(now) };
      if (now.closed_at) refuse("haul_closed");
      const last = holds(now, key, part.claim);
      if (last && !agreed) return { told: { ask: key, said: "This is the last open stop by now. Marking it closes the haul, so nothing was done yet." } };
      if (agreed && !last) refuse();
      return { path: path(haul.id, "parts", part.id, "progress"), method: "PUT", body: progressWith(held, kind, index, done), told };
    }).catch((error) => {
      if (isMate && error.code === "part_taken") throw new Error(NOT_IN_CREW);
      throw error;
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

  $("hauls-crew").addEventListener("click", () => {
    crewWanted = !crewWanted;
    draw();
  });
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

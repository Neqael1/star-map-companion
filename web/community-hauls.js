// Hauls that members post for others to help with: a section of the Community window, and the window for posting one.
import { cargoText, countParts, crewText, day, describeBoxes, hasCrew, isCrew, MAX_SEATS, openSeats, partProgress, partState, plural, ROLES, roleText, scuText, seatsText } from "./haul-text.js";
import {
  dropPart, followMarks, followNews, hasCargoAboard, haulNews, haulRequest, haulsToClose, isAboard, isAsSent, isFlying, isTickDue, joinDraft, divideDraft, draftProblem, enterLoad,
  aboardText, loadAmount, loseCrew, lostCrews, missingParts, missionsOfPart, nearParts, ownDoing, partFits, postKey, postReason, postTitle, putParts, restoreWhole, sameContractHauls, strayCargo,
  strayParts, suggestParts, takePart, wrongTotals,
} from "./hauls.js";

const OPEN_EVERY = 2000;
const CLOSED_EVERY = 10_000;
const CLOSE_AGAIN = 60_000; // A haul that couldn't be closed is tried again after this.
const LONG_LIST = 10;
const NEWS_AT_ONCE = 3;
const JUST_SAID = 4000; // What is said within this time after something else is added to it.
const LOOK_AGAIN = 300;
const TOGETHER = 200; // News that comes at almost the same time is one message.
const CLAIM_KNOWN = 1500; // The server collects changes for a moment before it tells the app of them.
const OFFER_AFTER = 1500; // Another tab may just be putting the part into the plan.
const READ_AFTER = 2000;
const LEFT_KEY = "star-map-companion-left-parts";
const PARTIES_KEY = "star-map-companion-haul-parties";
const LEFT_LIMIT = 200;
const SEATS_AFTER = 600; // Arrow keys go through the numbers one by one.
const MAX_SUITED = 5;
const FREE_EVERY = 10_000; // Free parts are asked for at most this often, however much goes on in the community,
const FREE_AGAIN = 60_000; // and after this if that failed.
const ROUTE_SETTLES = 300; // The plan often changes more than once at a time.
const SLICE = 8; // For how many milliseconds ships are packed before the page gets its turn.

/** When to ask the app for news again, or null while nobody can see it. */
export const haulDelay = ({ hidden, open }) => hidden ? null : open ? OPEN_EVERY : CLOSED_EVERY;

/** Whether there is anything to show. Until the first list has come, it isn't known whether the community has hauls. */
export const hasHauls = (news) => Boolean(news?.server) && ["ready", "loading", "unreachable"].includes(news.state) && news.revision != null;

/** The window's sections, with the one for hauls after the one for who is online. */
export function withHauls(sections, news) {
  if (!hasHauls(news)) return sections;
  if (!sections.length) return ["hauls", "account"];
  const at = sections.indexOf("online") + 1;
  return [...sections.slice(0, at), "hauls", ...sections.slice(at)];
}

export { cargoText, countParts, partState, scuText };

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text !== undefined) node.textContent = text;
  if (className) node.className = className;
  return node;
}

function button(label, className, key, onClick, name) {
  const node = element("button", label, className);
  node.type = "button";
  node.dataset.key = key;
  if (name) node.setAttribute("aria-label", name);
  // The second click of a double-click can land on what has just taken this button's place.
  node.addEventListener("click", (event) => { if (!(event.detail > 1)) onClick(event); });
  return node;
}

/** A key that is held down presses a button once, and not whatever gets the focus after it as well. */
export function ignoreHeldKeys(root) {
  root.addEventListener("keydown", (event) => {
    if (event.repeat && event.key === "Enter" && event.target.tagName.toLowerCase() !== "textarea") event.preventDefault();
  });
}

/** Changes text only if it is another one, so that a screen reader doesn't repeat it. */
const write = (node, text) => {
  if (node.textContent !== text) node.textContent = text;
};

const capital = (text) => text[0].toUpperCase() + text.slice(1);

const list = (names) => names.length < 2 ? names.join("") : names.slice(0, -1).join(", ") + " and " + names.at(-1);

/** What was marked on another device, in words: one text for each part and way. `marks` are those of followMarks. */
export function marksText(marks, placeName) {
  const groups = new Map();
  for (const mark of marks) {
    const key = JSON.stringify([mark.claim, mark.done, mark.logged]);
    groups.set(key, [...groups.get(key) ?? [], mark]);
  }
  return [...groups.values()].map((same) => {
    const [{ title, done, logged, crew }] = same;
    const what = [["pickup", "picked up at "], ["delivery", "delivered at "]].flatMap(([role, words]) => {
      const places = same.filter((mark) => mark.role === role).map(({ location }) => placeName(location));
      return places.length ? [words + list(places)] : [];
    });
    return (done ? "Marked" : "Undone") + (crew ? " by your crew or" : "") + " on another device: " + what.join(", ") + " for " + title + "." +
      (logged ? " The game's log says that it is done, so it is marked again." : "");
  });
}

/** What a part is called that isn't in the plan. */
export const offerText = ({ title, number, parts, crew }) => (crew ? "You're in the crew of " : "You hold ") + (parts > 1 ? "part " + number + " of " : "the haul ") + title + ", which isn't in your plan.";

/** What giving a part back or freeing it means for its crew, if it has any. `whose` is "your" or "their". */
export const crewWarning = (count, whose = "your") => !count ? "" : count === 1 ? " One person in " + whose + " crew loses their seat." : " " + count + " people in " + whose + " crew lose their seats.";

/** Why a free part suits the player: what nearParts found, and whether it `goes` along with the rest, if that is known. `alone` is without a rest. */
export function suitedText({ here, alone, extra, fits, goes }, placeName) {
  const stop = extra.length ? "one extra stop: " + placeName(extra[0]) + "." : "";
  return [
    here ? alone ? "Starts where you are." : "Starts where you are, " + (stop ? "with " + stop : "and the rest is on your route.") : stop ? capital(stop) : "All stops are on your route.",
    fits === null ? "Not all of its cargo is known, so check yourself whether it fits your ship." : goes === true ? "It goes along with what you have planned." : goes === "again" ? "It goes along, but you'd have to come back to a place." :
      goes === false ? "It needs another run." :
      goes === null ? "Not all cargo in your plan is known, so check yourself whether this fits beside it." : "",
  ].filter(Boolean).join(" ");
}

/**
 * How it is with the party for a haul: {state, members, other, leads, hidden}, with the state "in" for a member of it,
 * "there" for others and "none". `other` is another party of the player's, which they may lead. Null without a
 * connection, and where the community has no parties for hauls. `live` is the news about who is online.
 */
export function haulParty(live, id) {
  if (!live?.connected || !Array.isArray(live.haul_parties)) return null;
  const { party, visible, me } = live;
  if (party?.hauls?.includes(id)) return { state: "in", members: party.members.length, other: false, leads: party.leader === me, hidden: visible === false };
  const members = live.haul_parties.find(({ haul }) => haul === id)?.members ?? 0;
  return { state: members ? "there" : "none", members, other: Boolean(party), leads: party?.leader === me, hidden: visible === false };
}

/** What to ask before the player goes to the party for a haul: {text, yes}, or null if it does no more than they expect. */
export function partyQuestion({ state, other, leads, hidden }) {
  if (state === "there") return other ? { text: "You're in another party. Leave it and join this one?", yes: "Leave it and join" } : null;
  // A party that they lead already becomes the one for the haul as well.
  const leaves = other && !leads;
  if (!leaves && !hidden) return null;
  return {
    text: [
      hidden && "You appear offline. If you start a party, whoever posted this haul and everybody with a part of it will see that there is one, and its members will see you.",
      leaves ? "You're in another party. Leave it and start one for this haul?" : "Start it anyway?",
    ].filter(Boolean).join(" "),
    yes: leaves ? "Leave it and start one" : "Start it",
  };
}

/** News that can't be said yet: only so many, and how many more there were. `holds` tells whether one is still true. */
function waitingNews() {
  let items = [];
  let more = 0;
  return {
    /** What was there before goes in front. */
    add(news, before = false) {
      items = before ? [...news, ...items] : [...items, ...news];
      while (items.length > NEWS_AT_ONCE) {
        // Rather one that leads nowhere.
        const [{ count = 1, said }] = items.splice(Math.max(0, items.findIndex(({ work }) => !work)), 1);
        more += count;
        said?.();
      }
    },
    /** All of it, which doesn't wait any longer. */
    take() {
      const all = items.filter(({ holds }) => !holds || holds());
      if (more) all.push({ text: "And " + plural(more, "more change") + ".", count: more });
      items = [];
      more = 0;
      return all;
    },
  };
}

/**
 * Says the community's news outside its window, but never in the place of another message, such as one with "Undo".
 * `free` tells whether there is room, and `show(text, work, label)` says it. News is {text, work, label, holds, said}:
 * `work` is what can be done about it, `holds` tells whether it is still true, and `said` follows once it is said.
 * A `text` that changes is a function. `check` corrects a message that isn't true any more, or takes it away with `hide`.
 * News of one `group` leads to the same place, so it shares a message, also with one that is already there.
 * Call `next` when there may be room again, `closed` when a message has gone, and `replaced` when another takes its place.
 */
export function createNewsQueue({ free, show, hide }) {
  const waiting = waitingNews();
  let shown = null; // {items, at, text}
  function next() {
    if (!free()) return;
    const all = waiting.take();
    if (!all.length) return;
    // One message has room for one thing to do, which goes last. The rest doesn't have to wait for it.
    const first = all.find(({ work }) => work);
    const together = (item) => item === first || first?.group && item.group === first.group;
    waiting.add(all.filter((item) => item.work && !together(item)));
    say([...all.filter(({ work }) => !work), ...all.filter((item) => item.work && together(item))]);
  }
  const textOf = (items) => items.map(({ text }) => typeof text === "function" ? text() : text).join(" ");
  function put(items) {
    const { work, label } = items.at(-1);
    shown = { items, at: Date.now(), text: textOf(items) };
    show(shown.text, work, label);
  }
  function say(items) {
    put(items);
    for (const { said } of items) said?.();
  }
  return {
    next,
    add(news) {
      if (news.group && shown?.items.at(-1).group === news.group) {
        say([...shown.items.filter(({ group, holds }) => group === news.group && (!holds || holds())), news].slice(-NEWS_AT_ONCE));
        return;
      }
      waiting.add([news]);
      setTimeout(next, TOGETHER);
    },
    check() {
      if (!shown) return;
      const left = shown.items.filter(({ holds }) => !holds || holds());
      if (!left.length) hide();
      else if (textOf(left) !== shown.text) put(left);
    },
    closed() {
      shown = null;
    },
    replaced() {
      // It comes back if it could hardly be read, or if there was something to do.
      if (shown && (shown.items.at(-1).work || Date.now() - shown.at < READ_AFTER)) waiting.add(shown.items, true);
      shown = null;
    },
  };
}

/** Something that this device remembers, also in its other tabs and after a reload. Without storage, only this page does. */
export function kept(storage, key, otherwise) {
  let last = otherwise;
  return {
    read() {
      try {
        const value = storage.getItem(key);
        return value === null ? last : JSON.parse(value) ?? otherwise;
      } catch {
        return last;
      }
    },
    write(value) {
      last = value;
      try {
        storage.setItem(key, JSON.stringify(value));
      } catch { /* See above. */ }
    },
  };
}

/**
 * `call(path, method, body)` asks the app and throws what to say, with the `code` of a refusal. `changed` is told
 * when the section or what can be done with missions comes or goes, `settled` follows a redraw that may have taken
 * the keyboard's place away, and `openWindow` shows this section. `plan` is the player's plan:
 *   read() and write(plan) with {missions, splits, hauls, dismissed}, mission(id), newId(), definition(mission),
 *   postKey(id, fresh), placeName(id), which is empty for a place the map doesn't have, misfit(part) as fitProblem gives it,
 *   follow(change), which writes only what differs, where change(plan) returns {plan, claims} with the parts on which
 *   something was marked as done elsewhere, saved(), which is null while the app may not have the plan as it is and
 *   otherwise tells one plan from another, announce(text, work, label) for what is said outside the window about what the
 *   player did, with "Undo" or another thing to do, tell(news) for what others did, see createNewsQueue, route() with what is to be flown now,
 *   {ship, start, end, stops, key}, see nearParts, where `key` tells one from another, and goesAlong(part), which resolves to
 *   whether a part can be flown together with that, or null if it can't be told.
 * `offers` is {root, title}: where the missions are listed, for parts that aren't among them. `party` is the player's:
 * news(), look(), mark(), knows(mark) and forHaul(id, expect) as in createCommunityLive, and show(). `storage` is the
 * browser's, or null.
 */
export function createCommunityHauls({ root, dialog, offers, call, changed, settled, openWindow, plan, party, storage }) {
  const $ = (id) => root.querySelector("#" + id);
  let news = null;
  let before = null; // The answer before that, see followNews.
  let who = null;
  let open = false; // The window, whichever section it shows.
  let shown = false;
  let chosen = null; // The haul that is looked at.
  let asking = null; // The one question that is open: {key, text, words, answers}.
  let working = null; // What is being done: {aside} if that began by itself, see act.
  let latest = 0; // Only the newest answer is shown, so a slow one can't undo an action.
  const doing = new Map(); // What the player does themselves, see ownDoing, with whether that is {over}. It is no news.
  let unread = null; // {id, text} of a haul that couldn't be read, and what was said about it.
  let lost = null; // A haul that isn't in the community any more.
  const missed = waitingNews(); // What happened while the open window showed something else.
  let timer;
  let whole = { open: false, closed: false };
  let hurry = false; // Something is to be looked at again soon.
  let answers = 0; // How many times the community has told its hauls.
  let last = { text: "", until: 0 }; // What was said last, and how long more is added to it.
  let later = null; // What the player asked for while something else was being done, if that has to wait.
  let due = null; // {id, text} of the haul whose party is to be chosen or asked about, once the window shows it.
  let claimed = null; // {id, mark} of the haul that was claimed last, until there is newer news about parties. The mark is null at first.
  let stray = { server: null, parts: new Map() }; // Parts that aren't in the plan, by their claim, with {since, offered}.
  let adding = null; // The claim of the one that is being added.
  let shownOffers = "[]";
  const left = kept(storage, LEFT_KEY, []); // Claims that this device doesn't offer any more.
  const toldParties = kept(storage, PARTIES_KEY, {}); // {server, hauls} that are known to have a party.
  const telling = new Set(); // Hauls whose party is about to be told.
  let crewWanted = false; // Whether only hauls that look for crew are listed.
  const seats = new Map(); // By part ID: {haul, claim, count, name, timer} that was just chosen and isn't sent yet.
  let free = null; // {server, revisions, parts, until} as the community said last. It counts for these revisions of the hauls.
  let freeTimer;
  let askedFree = -Infinity;
  let readings = 0;
  let suited = []; // The free parts that are suggested: those of nearParts with {fits, goes}.
  let suitedFor = null; // What they were worked out from.
  let suiting = 0;
  let suitTimer;
  const fitting = new WeakMap(); // {ship, fits} of each free part, since packing a ship takes a while.
  let going = { key: null, parts: new Map() }; // What the planner said of parts with this route.
  const nameless = new Map(); // Hauls with a party, but no name so far, and how many answers there were then.
  const known = new Map(); // Whole hauls that were looked at or changed, by ID.
  const triedToClose = new Map();
  const drawn = new Map();

  const path = (...parts) => "/hauls" + parts.map((part) => "/" + encodeURIComponent(part)).join("");
  const tell = (text) => write($("community-hauls-status"), text);
  const keyed = (key) => root.querySelector('[data-key="' + CSS.escape(key) + '"]');
  const title = () => $("community-hauls-title");
  const placeName = ({ id, name }) => plan.placeName(id) || name;

  function learn(haul) {
    if (!(known.get(haul.id)?.version > haul.version)) known.set(haul.id, haul);
    return haul;
  }

  /** A part as it is by now. */
  const partNow = (haul, { id }) => wholeHaul(haul.id)?.parts.find((part) => part.id === id);

  const summaryOf = (id) => [...news?.open ?? [], ...news?.closed ?? []].find((haul) => haul.id === id);

  /** The newest that is known of a haul. */
  function wholeHaul(id) {
    const mine = news?.mine.find((haul) => haul.id === id);
    const read = known.get(id);
    return !mine || read?.version > mine.version ? read ?? null : mine;
  }

  /** Rebuilds a part of the page only when what it shows has changed, and keeps the keyboard's place in it. */
  function put(id, shows, nodes) {
    const signature = JSON.stringify(shows);
    if (drawn.get(id) === signature) return;
    drawn.set(id, signature);
    const box = $(id);
    const inside = box.contains(document.activeElement);
    const key = inside ? document.activeElement.dataset.key : null;
    box.replaceChildren(...nodes());
    if (inside) (key && keyed(key) || (chosen ? $("community-haul-title") : title())).focus({ preventScroll: true });
  }

  function question({ key, text, answers, no }) {
    const box = element("div", undefined, "community-confirm");
    box.setAttribute("role", "group");
    box.setAttribute("aria-label", text);
    const buttons = element("div", undefined, "community-row-actions");
    buttons.append(...answers.map(([label, work, chosen], index) => {
      const answer = button(label, index || chosen !== undefined ? "button" : "button primary", "yes" + index + ":" + key, work);
      if (chosen) answer.setAttribute("aria-pressed", "true");
      return answer;
    }),
      button(no, "button", "no:" + key, () => {
        asking = null;
        draw();
        keyed(key)?.focus();
      }));
    box.append(element("p", text), buttons);
    return box;
  }

  /**
   * An answer is [label, work], and the first one is the likely one. A third `chosen` is for a choice between equals.
   * `words` is the text, or returns it as it is by now, and null once there is nothing to ask any more.
   */
  function ask(key, words, ...answers) {
    const text = typeof words === "string" ? words : words();
    if (!text) return draw();
    // "Cancel" beside "Cancel the haul" would be easy to mix up.
    asking = { key, text, words, answers, no: key === "close" ? "Keep it open" : "Cancel" };
    due = null;
    tell("");
    draw();
    // The answer that changes nothing.
    keyed("no:" + key)?.focus();
  }

  /* The list */

  function haulRow(haul) {
    const row = element("li");
    const text = element("div");
    const name = element("p");
    name.append(button(haul.title, "community-haul-open", "haul:" + haul.id, () => choose(haul.id)));
    const route = [haul.from, haul.to].map((places) => places.map(placeName).join(", ")).filter(Boolean).join(" → ");
    const facts = [scuText(haul.scu), haul.poster?.id === news.me ? "Posted by you" : "Posted by " + (haul.poster?.name ?? "a former member"), haul.mine && !haul.closed_at && "You fly " + plural(haul.mine, "part"),
      haul.crewed && !haul.closed_at && "You're in the crew of " + plural(haul.crewed, "part")];
    text.append(name, element("p", route), element("p", countParts(haul)));
    if (haul.seats && !haul.closed_at) text.append(element("p", "Crew wanted: " + seatsText(haul.seats), "community-crew-wanted"));
    text.append(element("p", facts.filter(Boolean).join(" · "), "note"));
    row.append(text);
    return row;
  }

  function drawLists() {
    const wanting = news.open.filter((haul) => haul.seats);
    const filter = $("community-hauls-crew");
    const focused = document.activeElement === filter;
    if (!wanting.length) crewWanted = false;
    filter.hidden = !wanting.length;
    write(filter, "Crew wanted (" + wanting.length + ")");
    filter.setAttribute("aria-pressed", String(crewWanted));
    if (focused && filter.hidden) title().focus({ preventScroll: true });
    drawSuited();
    for (const [kind, hauls, none] of [["open", crewWanted ? wanting : news.open, "No open hauls. Post a mission from your Missions list to share it."], ["closed", news.closed, ""]]) {
      const cut = !whole[kind] && hauls.length > LONG_LIST;
      put("community-hauls-" + kind, [hauls, whole[kind], news.me], () =>
        hauls.length ? (cut ? hauls.slice(0, LONG_LIST) : hauls).map(haulRow) : none ? [element("li", none, "note")] : []);
      const all = $("community-hauls-" + kind + "-all");
      all.hidden = hauls.length <= LONG_LIST;
      write(all, whole[kind] ? "Show fewer" : "Show all " + hauls.length);
    }
    $("community-hauls-closed-part").hidden = !news.closed.length;
  }

  /* Free parts that suit the player. Everything about their plan is worked out here, and none of it is sent. */

  const mayLook = () => shown && !chosen && !document.hidden && news?.state === "ready" && news.crews === true;
  /** Whether a part is still free as far as the news tells, which comes more often than the free parts. */
  function isFree({ haul, part }) {
    const listed = news.open.find(({ id }) => id === haul);
    const read = known.get(haul);
    return Boolean(listed?.free) && !(read?.version >= listed.version && read.parts.find(({ id }) => id === part.id)?.holder);
  }

  /** Keeps the free parts up to date, but only while the list is in sight and the hauls have changed. */
  async function followFree() {
    clearTimeout(freeTimer);
    if (!mayLook()) return;
    if (!news.open.some((haul) => haul.free && haul.poster?.id !== news.me)) {
      free = null;
      return suit();
    }
    const { server, revision } = news;
    const now = Date.now();
    if (free?.server !== server || !free.revisions.includes(revision) || now >= free.until) {
      const wait = askedFree + FREE_EVERY - now;
      if (wait > 0) freeTimer = setTimeout(followFree, wait);
      else {
        askedFree = now;
        const before = free?.server === server ? free.parts : [];
        const answer = await call("/hauls/free-parts").catch(() => null);
        free = answer?.state === "ready" ? { server, revisions: [revision, answer.revision], parts: answer.parts, until: Infinity } :
          { server, revisions: [revision], parts: before, until: now + FREE_AGAIN };
        readings++;
      }
    }
    return suit();
  }

  /** Whether a part fits the ship by itself, see partFits. */
  function fitsShip(ship, part) {
    const last = fitting.get(part);
    if (last?.ship === ship) return last.fits;
    const fits = partFits(ship, part);
    fitting.set(part, { ship, fits });
    return fits;
  }

  /** Work out what to suggest, if anything that it depends on has changed. */
  async function suit() {
    if (!mayLook()) return;
    const route = plan.route();
    const parts = free?.server === news.server && route.ship ? free.parts : [];
    const basis = parts.length ? JSON.stringify([readings, route.key]) : "";
    if (basis === suitedFor) return;
    suitedFor = basis;
    const request = ++suiting;
    const isOver = () => {
      if (request !== suiting) return true;
      // It is taken up again once somebody can see it.
      if (!mayLook()) suitedFor = null;
      return suitedFor === null;
    };
    const found = [];
    let since = Date.now();
    for (const it of nearParts(parts, route, { me: news.me, missions: plan.read().missions, knows: plan.placeName })) {
      const fits = fitsShip(route.ship, it.part);
      if (fits !== false && found.push({ ...it, fits, alone: !route.stops.length }) >= MAX_SUITED) break;
      if (Date.now() - since < SLICE) continue;
      await new Promise((resolve) => setTimeout(resolve));
      if (isOver()) return;
      since = Date.now();
    }
    if (going.key !== route.key) going = { key: route.key, parts: new Map() };
    const said = going.parts;
    const withAnswers = () => found.map((it) => ({ ...it, goes: said.get(it.haul + " " + it.part.id) }));
    suited = withAnswers();
    draw();
    for (const { haul, part, alone, fits } of found) {
      const key = haul + " " + part.id;
      // Beside an empty plan it is enough that it fits by itself.
      if (alone || !fits || said.has(key)) continue;
      try {
        const goes = await plan.goesAlong(part);
        if (isOver()) return;
        said.set(key, goes);
      } catch {
        if (isOver()) return; // Nothing is said about it then.
      }
    }
    suited = withAnswers();
    draw();
  }

  function suitedRow(it) {
    const { haul, title: name, number, of, part, poster } = it;
    const row = element("li");
    const text = element("div");
    const heading = element("p");
    const called = (of > 1 ? "part " + number + " of " : "") + name;
    heading.append(button(name, "community-haul-open", "suited:" + haul + ":" + part.id, () => choose(haul), capital(called)));
    const route = [part.pickups, part.deliveries].map((stops) => [...new Set(stops.map(({ place }) => placeName(place)))].join(", ")).filter(Boolean).join(" → ");
    const facts = [of > 1 && "Part " + number + " of " + of, cargoText({ cargo: part.deliveries.flatMap(({ cargo }) => cargo), boxes: [] }), "Posted by " + (poster?.name ?? "a former member")];
    text.append(heading, element("p", route), element("p", suitedText(it, plan.placeName)), element("p", facts.filter(Boolean).join(" · "), "note"));
    const controls = element("div", undefined, "community-controls");
    controls.append(button("Claim", "button", "take:" + haul + ":" + part.id, () => claimSuited(it, called), "Claim " + called));
    row.append(text, controls);
    return row;
  }

  function drawSuited() {
    const ship = suited.length && mayLook() ? plan.route().ship : null;
    const rows = ship ? suited.filter(isFree) : [];
    put("community-hauls-suited", [rows, news.me], () => rows.map(suitedRow));
    write($("community-hauls-suited-note"), ship ? "Free parts for your " + ship.name + " and what you have planned. Only you see this list." : "");
    $("community-hauls-suited-part").hidden = !rows.length;
  }

  /** The list knows only the part, so the rest of its haul is read first. */
  function claimSuited({ haul: id, part: { id: partId } }, name) {
    void act(async () => {
      const haul = learn(await call(path(id)));
      const part = haul.parts.find((it) => it.id === partId);
      if (!part || haul.closed_at || partProgress(part) !== "free") throw new Error("Somebody else has just claimed this part.");
      return () => claim(haul, part, name, title);
    });
  }

  /* One haul */

  function choose(id) {
    chosen = id;
    asking = due = null;
    tell("");
    void read(id);
    draw();
    $("community-haul-title").focus();
    root.scrollIntoView?.({ block: "start" });
  }

  /** Where the keyboard goes when there is no better place. */
  const heading = () => chosen ? $("community-haul-title") : title();

  function back() {
    const id = chosen;
    chosen = asking = due = null;
    tell("");
    draw();
    (keyed("haul:" + id) ?? title()).focus();
    void followFree();
  }

  async function read(id) {
    try {
      learn(await call(path(id)));
      if (unread?.id === id) {
        if (chosen === id && $("community-hauls-status").textContent === unread.text) tell("");
        unread = null;
      }
    } catch (error) {
      if (chosen === id) {
        tell(error.message);
        if (error.code === "not_found") lost = id;
        else unread = { id, text: error.message };
      }
    }
    draw();
    askDue();
  }

  function stopLine(stop, role) {
    const row = element("li", undefined, role + (stop.done ? " done" : ""));
    const place = element("p");
    place.append(element("span", stop.done ? role === "pickup" ? "Picked up" : "Delivered" : role === "pickup" ? "Pick up" : "Deliver", "leg-kind"), element("strong", placeName(stop.place)));
    row.append(place);
    const cargo = cargoText(stop);
    if (cargo) row.append(element("p", cargo, "note"));
    return row;
  }

  /** What the player can do with a part: [label, key, work, name]. The first is the one that is likely wanted. */
  function choices(haul, part, index) {
    if (haul.closed_at || news.state !== "ready") return [];
    const name = haul.parts.length > 1 ? "part " + (index + 1) : "this haul";
    const mine = part.holder?.id === news.me;
    const delivered = partProgress(part) === "delivered";
    const freeing = part.holder && !delivered && (news.manage || haul.poster?.id === news.me) &&
      ["Free it", "free:" + part.id, () => askFree(haul, part, name), "Free " + name + ", claimed by " + part.holder.name];
    if (mine || isCrew(part, news.me)) {
      const flown = missionsOfPart(plan.read(), haul.id, part.id);
      const linked = flown.some((mission) => mission.haul?.claim === part.claim);
      return [
        !linked && (mine || !delivered) && [flown.length ? "Go on with it" : "Add to plan", "add:" + part.id, () => addToPlan(haul.id, part.id), (flown.length ? "Go on with " : "Add to plan: ") + name],
        ...mine ? [["Give back", "back:" + part.id, () => askBack(haul, part, name), "Give back " + name]] : [
          ["Change role", "role:" + part.id, () => askRole(haul, part, name), "Change your role in the crew of " + name],
          ["Leave the crew", "leave:" + part.id, () => askLeave(haul, part, name), "Leave the crew of " + name],
          freeing,
        ],
      ].filter(Boolean);
    }
    if (partProgress(part) === "free") return [["Claim", "claim:" + part.id, () => void claim(haul, part, name), "Claim " + name]];
    return [openSeats(part) && ["Join the crew", "join:" + part.id, () => askRole(haul, part, name), "Join the crew of " + name], freeing].filter(Boolean);
  }

  /** Who flies along on a part, and for whoever holds it, how many may and who doesn't any more. */
  function crewBox(haul, part, index) {
    if (!hasCrew(part) || !part.holder) return [];
    const open = haul.closed_at ? 0 : openSeats(part);
    const { crew } = part;
    const words = open && !crew.length ? "Crew wanted: " + seatsText(open) : [crew.length && "Crew: " + crewText(part, news.me), open && seatsText(open)].filter(Boolean).join(". ");
    const maySeat = partProgress(part) !== "delivered"; // It has no use for more.
    if (part.holder.id !== news.me || haul.closed_at || news.state !== "ready" || !maySeat && !crew.length) return words ? [element("p", words, "community-haul-crew")] : [];
    const name = haul.parts.length > 1 ? "part " + (index + 1) : "this haul";
    const box = element("div", undefined, "community-haul-crew");
    if (maySeat) box.append(seatsLine(haul, part, index, name, open));
    if (crew.length) {
      const list = element("ul", undefined, "community-crew");
      list.setAttribute("aria-label", "Your crew on " + name);
      list.append(...crew.map((member) => {
        const row = element("li");
        const key = "remove:" + part.id + ":" + member.id;
        row.append(element("span", member.name + " (" + roleText(member.role).toLowerCase() + ")"));
        row.append(asking?.key === key ? question(asking) :
          button("Remove", "button quiet", key, () => askRemove(haul, part, member, name), "Remove " + member.name + " from your crew on " + name));
        return row;
      }));
      box.append(list);
    }
    return [box];
  }

  /** Where the holder of a part says how many may fly along. */
  function seatsLine(haul, part, index, name, open) {
    const { crew } = part;
    const line = element("div", undefined, "community-crew-seats");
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
      dropSeats(part.id);
      seats.set(part.id, { haul: haul.id, claim: part.claim, count: Number(select.value), name, timer: setTimeout(sendSeats, SEATS_AFTER, part.id) });
    });
    line.append(label, select);
    if (open) line.append(element("span", seatsText(open), "note"));
    return line;
  }

  function partRow(haul, part, index) {
    const row = element("li", undefined, "community-haul-part");
    const head = element("div", undefined, "community-haul-head");
    const heading = element("h4", haul.parts.length > 1 ? "Part " + (index + 1) : "The whole haul");
    // Where the keyboard goes after something was done with this part. On another button, Enter pressed twice would do that as well.
    heading.tabIndex = -1;
    heading.dataset.key = "part:" + part.id;
    const words = element("div");
    words.append(heading, element("p", partState(part, news.me), "note"));
    head.append(words);
    const keys = choices(haul, part, index);
    if (asking && keys.some(([, key]) => key === asking.key)) head.append(question(asking));
    else {
      const controls = element("div", undefined, "community-controls");
      controls.append(...keys.map(([label, key, work, name], index) => button(label, index ? "button quiet" : "button", key, work, name)));
      if (keys.length) head.append(controls);
    }
    const stops = element("ul", undefined, "legs");
    stops.append(...part.pickups.map((stop) => stopLine(stop, "pickup")), ...part.deliveries.map((stop) => stopLine(stop, "delivery")));
    row.append(head, ...crewBox(haul, part, index), stops);
    const misfit = keys.some(([, key]) => key.startsWith("claim:")) && plan.misfit(part);
    if (misfit) row.append(element("p", misfit.text, "warning"));
    return row;
  }

  /* The party for a haul */

  const concerns = (haul) => !haul.closed_at && (haul.poster?.id === news.me || haul.parts.some((part) => isFlying(part, news.me)));

  /** How it is with the party for this haul, if that is anything to the player. */
  function partyOf(haul) {
    if (!haul || !concerns(haul)) return null;
    const about = haulParty(party.news(), haul.id);
    // Before the claim, nothing was said about a party there already is.
    if (claimed && (claimed.id === haul.id && about && about.state !== "none" || claimed.mark !== null && party.knows(claimed.mark))) claimed = null;
    return claimed?.id === haul.id ? null : about;
  }

  function waitForParty(id) {
    const wait = claimed = { id, mark: null };
    setTimeout(() => {
      wait.mark = party.mark();
      void party.look();
    }, CLAIM_KNOWN);
  }

  function drawParty(haul) {
    const about = partyOf(haul);
    // One that was asked about something else, such as a party that the player has left since, is no longer to be answered.
    if (asking?.key === "party" && asking.text !== (about && about.state !== "in" ? partyQuestion(about)?.text : undefined)) asking = null;
    const open = asking?.key === "party" && asking;
    put("community-haul-party", [about, open && open.text], () => {
      if (!about) return [];
      const { state, members, other, leads } = about;
      const text = state === "in" ? "You're in this haul's party." : state === "there" ? plural(members, "member") + (members === 1 ? " is" : " are") + " in this haul's party." :
        other && leads ? "The party that you lead will be the one for this haul too." : "";
      const words = element("p", text);
      // Where the keyboard goes afterwards, see partRow.
      words.tabIndex = -1;
      words.dataset.key = "party-state";
      if (open) return [...text ? [words] : [], question(open)];
      const [label, work] = state === "in" ? ["Show the party", () => party.show()] :
        [state === "there" ? "Join them" : "Start a party for this haul", () => goToParty(haul.id)];
      return [...text ? [words] : [], button(label, "button", "party", work, state === "there" ? "Join this haul's party" : undefined)];
    });
  }

  function goToParty(id) {
    const about = partyOf(wholeHaul(id));
    if (!about || about.state === "in") return draw();
    const doubt = partyQuestion(about);
    const go = () => enterParty(id, about, () => keyed("party-state"));
    if (doubt) ask("party", doubt.text, [doubt.yes, go]);
    else void go();
  }

  /** Start the party for a haul or join it, whichever the player saw. If it is the other by now, they choose again. */
  function enterParty(id, { state, leads }, focus, speak) {
    const expect = state === "there" ? "join" : "start";
    return act(async () => {
      try {
        const { party: now, me, more } = await party.forHaul(id, expect);
        // The answer may be without a party, if the connection was lost just then.
        const isTheirs = now?.hauls?.includes(id) && now.leader !== me;
        return (expect === "join" ? "You joined the party for this haul." : isTheirs ? "You're in this haul's party." :
          leads ? "Your party is the one for this haul too now." : "You started a party for this haul. Those with a part of it can join now.") + more;
      } catch (error) {
        if (error.code !== "party_changed") throw error;
        for (let tries = 0; tries < 5; tries++) {
          await party.look();
          if (haulParty(party.news(), id)?.state !== state) break;
          await new Promise((resolve) => setTimeout(resolve, LOOK_AGAIN));
        }
        return () => showParty({ id, text: error.message });
      }
    }, focus, speak);
  }

  /** Show a haul with the choice about its party, or the question that is due before it, and say why. */
  function showParty({ id, text }) {
    if (!shown || chosen !== id) {
      openWindow();
      choose(id);
    }
    due = { id, text };
    askDue();
  }

  /** The window may have to find out first who is signed in, and what the haul is. */
  function askDue() {
    if (!due || !shown || working || chosen !== due.id) return;
    const { id, text } = due;
    const about = partyOf(wholeHaul(id));
    if (!about) return;
    due = null;
    if (about.state !== "in" && partyQuestion(about)) goToParty(id);
    else (keyed(about.state === "in" ? "party-state" : "party") ?? $("community-haul-title")).focus();
    if (!text) return;
    last = { text, until: Infinity };
    tell(text);
  }

  /** From the message about a party. What has to be asked first is asked beside the haul. */
  function joinParty(id) {
    if (working) {
      later = () => joinParty(id);
      return;
    }
    const about = haulParty(party.news(), id);
    if (about?.state === "there" && !partyQuestion(about)) void enterParty(id, about, undefined, plan.announce);
    else showParty({ id });
  }

  /** Say that there is a party for a haul of the player's, once on this device. */
  function followParties() {
    const live = party.news();
    if (news?.state !== "ready" || working || !live?.connected || !Array.isArray(live.haul_parties) || live.me !== news.me) return;
    const { server } = news;
    const told = toldParties.read();
    const before = told.server === server && Array.isArray(told.hauls) ? told.hauls : [];
    const there = live.haul_parties.map(({ haul }) => haul);
    for (const id of nameless.keys()) if (!there.includes(id)) nameless.delete(id);
    const own = (id) => party.news()?.party?.hauls?.includes(id);
    const now = there.filter((id) => before.includes(id) || own(id));
    if (told.server !== server || JSON.stringify(now) !== JSON.stringify(before)) toldParties.write({ server, hauls: now });
    // It is told where there is something to do about it: beside the hauls, or outside the window once that is closed.
    if (open && !shown) return;
    const fresh = there.filter((id) => !now.includes(id) && !telling.has(id));
    // It may be a haul that the next answer brings.
    const waiting = fresh.filter((id) => !titleOf(id) && !(nameless.get(id) < answers));
    let ask = false;
    for (const id of waiting) if (!nameless.has(id)) {
      nameless.set(id, answers);
      ask = true;
    }
    const said = fresh.filter((id) => !waiting.includes(id));
    if (said.length) {
      for (const id of said) telling.add(id);
      const [first, ...others] = said;
      say({
        ...others.length ? { text: "There are parties for " + list(said.map((id) => titleOf(id) ?? "a haul")) + " now.", work: openWindow, label: "Show hauls" } :
          { text: "There is a party for " + (titleOf(first) ?? "a haul") + " now.", work: () => joinParty(first), label: "Join" },
        holds() {
          const holds = news?.server === server && said.some((id) => !own(id) && haulParty(party.news(), id)?.state === "there");
          if (!holds) for (const id of said) telling.delete(id);
          return holds;
        },
        said() {
          for (const id of said) telling.delete(id);
          const known = toldParties.read();
          toldParties.write({ server, hauls: [...new Set([...known.server === server ? known.hauls : [], ...said])] });
        },
      });
    }
    if (ask) void poll();
  }

  const titleOf = (id) => (summaryOf(id) ?? wholeHaul(id))?.title ?? null;

  /** What others did is told once, where the player is. `item` is as in createNewsQueue. */
  function say(item) {
    if (shown) {
      // What the player has just done stays to be read, and so does what was only just said.
      const now = Date.now();
      const goesOn = last.text && $("community-hauls-status").textContent === last.text && now <= last.until;
      last = { text: (goesOn ? last.text + " " : "") + item.text, until: goesOn && last.until !== Infinity ? last.until : now + JUST_SAID };
      tell(last.text);
      item.said?.();
    } else if (open) missed.add([item]);
    else plan.tell(item);
  }

  const mayClose = (haul) => !haul.closed_at && news.state === "ready" && (news.manage || haul.poster?.id === news.me);
  const canPutBack = (haul) => haul.closed_at && haul.outcome === "cancelled" && Boolean(plan.read().hauls[haul.id]?.original);

  function drawHaul() {
    const haul = wholeHaul(chosen);
    const summary = summaryOf(chosen);
    // What the list knows already doesn't have to wait.
    const about = haul ?? summary;
    const waiting = lost === chosen ? "" : "Loading…";
    write($("community-haul-title"), about?.title ?? "Haul");
    const lines = about ? [
      (about.poster?.id === news.me ? "Posted by you" : "Posted by " + (about.poster?.name ?? "a former member")) + " on " + day(about.posted_at),
      about.closed_at && (about.outcome === "delivered" ? "Delivered " : "Cancelled ") + "on " + day(about.closed_at) + ". Closed hauls are deleted after 30 days at most.",
    ].filter(Boolean) : [waiting].filter(Boolean);
    put("community-haul-facts", [lines, haul?.note], () => [...lines.map((line) => element("p", line, "note")), ...haul?.note ? [element("blockquote", haul.note)] : []]);
    if (asking && !haul) asking = null;
    if (typeof asking?.words === "function") {
      const text = asking.words();
      asking = text && { ...asking, text };
    }
    drawParty(haul);
    const flown = haul && plan.read().missions.map(({ haul: of, kept }) => of ?? kept).filter((of) => of?.id === haul.id);
    const question_ = asking && [asking.key, asking.text];
    put("community-haul-parts", [waiting, haul?.parts, haul?.closed_at, haul?.poster, news.state, news.manage, news.me, flown, question_, haul?.parts.map(({ id }) => seats.get(id)?.count), haul?.parts.map(plan.misfit)], () =>
      haul ? haul.parts.map((part, index) => partRow(haul, part, index)) : waiting ? [element("li", waiting, "note")] : []);
    put("community-haul-actions", [haul && mayClose(haul), haul && canPutBack(haul), question_], () => {
      if (!haul) return [];
      const keys = [
        mayClose(haul) && ["Close haul", "close", () => askClose(haul)],
        canPutBack(haul) && ["Put the mission back in my plan", "restore", () => putBack(haul)],
      ].filter(Boolean);
      if (asking && keys.some(([, key]) => key === asking.key)) return [question(asking)];
      return keys.map(([label, key, work]) => button(label, "button", key, work));
    });
    // A question that nothing shows any more, because the part is somebody else's by now, is closed.
    if (asking && !keyed("no:" + asking.key)) asking = null;
    if (summary && haul && summary.version > haul.version && !drawn.has("read:" + chosen + summary.version)) {
      drawn.set("read:" + chosen + summary.version, "");
      void read(chosen);
    }
  }

  function draw() {
    root.hidden = !shown || !hasHauls(news);
    if (root.hidden) return;
    write($("community-hauls-state"), news.state === "ready" ? "" : "The community can't be reached right now, so this may be out of date.");
    $("community-hauls-state").hidden = news.state === "ready";
    write($("community-hauls-unsent"), news.unsent ? "Your progress on " + plural(news.unsent, "part") + " hasn't been sent yet. The app keeps trying." : "");
    $("community-hauls-unsent").hidden = !news.unsent;
    $("community-hauls-lists").hidden = Boolean(chosen);
    $("community-haul").hidden = !chosen;
    if (chosen) drawHaul();
    else drawLists();
  }

  /* Actions */

  /**
   * One at a time. `work` returns what to say with `speak`, or what to do next. `focus` finds the keyboard's next place.
   * `aside` is the haul of something that is sent a while after the player chose it: they may be busy with something else
   * by then, so an open question and the keyboard stay where they are, and what they do meanwhile is done after it.
   */
  async function act(work, focus = () => null, speak = tell, aside = null) {
    if (working) {
      if (working.aside) later = () => act(work, focus, speak);
      return;
    }
    working = { aside };
    latest += 1;
    clearTimeout(timer);
    root.setAttribute("aria-busy", "true");
    if (!aside) {
      due = null;
      tell("");
    }
    const whose = who;
    let said;
    let failed = false;
    try {
      said = await work();
    } catch (error) {
      said = error.message;
      failed = true;
    }
    working = null;
    root.removeAttribute("aria-busy");
    if (whose === who && aside) {
      const open = asking;
      draw();
      // A question that this has taken away is what the player has to know of then. One that they have just answered isn't.
      if ((shown || failed) && !later && !(open && !asking)) {
        say({ text: chosen === aside ? said : (titleOf(aside) ?? "Haul") + ": " + said });
      }
      if (failed && chosen === aside) void read(chosen);
    } else if (whose === who) {
      asking = null;
      draw();
      if (typeof said === "function") said();
      else {
        // News may have come meanwhile.
        const heard = speak === tell && $("community-hauls-status").textContent;
        speak(heard ? said + " " + heard : said);
        last = { text: speak === tell ? $("community-hauls-status").textContent : "", until: Infinity };
        if (shown) (failed ? heading() : focus() ?? heading()).focus();
        if (failed && chosen) void read(chosen);
      }
    }
    void poll();
    const next = later;
    later = null;
    next?.();
  }

  const newPlan = (haul, options) => {
    learn(haul);
    const put = putParts(plan.read(), haul, { me: news.me, server: news.server, newId: plan.newId, ...options });
    offerAgain(haul.parts.filter(({ id }) => options.parts?.includes(id) ?? true).map((part) => part.claim));
    plan.write(put.plan);
  };

  const offerAgain = (claims) => {
    if (left.read().some((claim) => claims.includes(claim))) left.write(left.read().filter((claim) => !claims.includes(claim)));
  };

  /** Don't offer a part again that the player doesn't want in their plan. */
  const leave = (claim) => {
    if (claim) left.write([...left.read().filter((it) => it !== claim), claim].slice(-LEFT_LIMIT));
    drawOffers();
  };

  /** The places of a part that this version of the app doesn't have on its map. */
  const unknownPlaces = (part) => [...part.pickups, ...part.deliveries].filter(({ place }) => !plan.placeName(place.id));

  /** Returns what the player has to be asked first, if anything. Once they answered, `sure` says so. */
  async function bringIn(id, part, sure = false) {
    const haul = await call(path(id));
    // It may have been out of reach when it was asked last.
    if (!news) await poll();
    if (!news) throw new Error("Your community can't be reached right now. Try again in a moment.");
    const held = haul.parts.find((it) => it.id === part);
    learn(haul);
    if (!held || !isFlying(held, news.me)) throw new Error("This part isn't yours any more.");
    if (haul.closed_at) throw new Error("This haul has just been closed.");
    if (unknownPlaces(held).length) throw new Error("Your app's map doesn't have every place of this part. Update the app first.");
    const aboard = strayCargo(plan.read(), haul, [part]);
    if (aboard.length) throw new Error("Your plan has the whole contract, with cargo from " + list(aboard.map(plan.placeName)) + " aboard that isn't in this part. Undo that stop or finish it first.");
    const same = sameContractHauls(plan.read(), haul);
    if (same.length && !sure) return sameDoubt(same);
    newPlan(haul, { parts: [part] });
    return null;
  }

  const sameDoubt = (titles) => "Your plan already has a part of the same contract from another haul, " + titles[0] + ". It may be the same cargo.";

  function addToPlan(id, part, sure) {
    void act(async () => {
      const doubt = await bringIn(id, part, sure);
      return doubt ? () => askToAdd(id, part, doubt) : "It is in your plan.";
    }, () => keyed("part:" + part));
  }

  function askToAdd(id, part, doubt) {
    if (!shown || chosen !== id) {
      openWindow();
      choose(id);
    }
    ask("add:" + part, doubt + " Add it to your plan anyway?", ["Add it", () => addToPlan(id, part, true)]);
  }

  /* Parts that the player holds, but that aren't in this plan: beside the missions */

  /** Note which parts those are. One is only offered once it has been missing for a moment, and not while one is on its way. */
  function seekParts() {
    const before = stray.server === news.server ? stray.parts : new Map();
    const busy = working || post.isSending();
    const now = Date.now();
    stray = {
      server: news.server,
      parts: new Map(strayParts(plan.read(), news, wholeHaul).map((part) => {
        const was = before.get(part.claim);
        const offered = Boolean(was?.offered || was && !busy && now - was.since >= OFFER_AFTER);
        hurry ||= !offered && !left.read().includes(part.claim);
        return [part.claim, { ...part, offered, since: was && !busy ? was.since : now }];
      })),
    };
  }

  function drawOffers() {
    const current = plan.read();
    const skipped = left.read();
    const parts = [...stray.parts.values()].filter(({ offered, claim, haul, part }) => offered && !skipped.includes(claim) && !missionsOfPart(current, haul, part).length);
    const shows = JSON.stringify([parts.map(({ claim, title }) => [claim, title]), parts.some(({ claim }) => claim === adding) && adding]);
    if (shows === shownOffers) return;
    shownOffers = shows;
    const inside = offers.root.contains(document.activeElement);
    const key = inside ? document.activeElement.dataset.key : null;
    offers.root.replaceChildren(...parts.map((part) => {
      const row = element("li", undefined, "haul-offer");
      const name = (part.parts > 1 ? "part " + part.number + " of " : "") + part.title;
      const actions = element("div", undefined, "community-row-actions");
      const add = part.claim === adding ? "Adding…" : "Add to plan";
      actions.append(button(add, "button primary", "offer:" + part.claim, () => addOffered(part, name), add + " " + name),
        button("Not now", "button", "later:" + part.claim, () => {
          leave(part.claim);
          plan.announce("You can still add it under Hauls in the Community window.");
        }, "Not now: " + name));
      row.append(element("p", offerText(part)), actions);
      return row;
    }));
    offers.root.hidden = !parts.length;
    // Not on the next one, or a key pressed twice would answer that as well.
    if (inside) (key && offers.root.querySelector('[data-key="' + CSS.escape(key) + '"]') || offers.title).focus({ preventScroll: true });
  }

  function addOffered({ claim, haul, part }, name) {
    if (working) {
      if (claim !== adding) later = () => missionsOfPart(plan.read(), haul, part).length || addOffered({ claim, haul, part }, name);
      return;
    }
    adding = claim;
    drawOffers();
    void act(async () => {
      let doubt;
      try {
        doubt = await bringIn(haul, part);
      } finally {
        adding = null;
        drawOffers();
      }
      if (doubt) return () => askToAdd(haul, part, doubt);
      return capital(name) + " is in your plan now.";
    }, undefined, plan.announce);
  }

  /** `focus` is where the keyboard goes if that isn't to the part. Questions are asked beside it in any case. */
  function claim(haul, part, name, focus = () => keyed("part:" + part.id)) {
    if (unknownPlaces(part).length) {
      tell("Your app's map doesn't have every place of this part. Update the app to claim it.");
      return;
    }
    const current = plan.read();
    const stray = strayCargo(current, haul, [part.id]);
    const same = sameContractHauls(current, haul);
    const misfit = plan.misfit(part);
    const doubts = [
      misfit && misfit.text + (misfit.trips ? " You can split it into runs once it is in your plan." : ""),
      stray.length && "Your plan has the whole contract, with cargo from " + list(stray.map(plan.placeName)) + " aboard. That isn't in this part, and leaves your plan with the rest of the contract.",
      same.length && sameDoubt(same),
    ].filter(Boolean);
    const go = () => act(async () => {
      let answer;
      try {
        answer = await call(path(haul.id, "parts", part.id, "claim"), "POST", {});
      } catch (error) {
        if (error.code === "part_taken") throw new Error("Somebody else has just claimed this part.");
        if (error.code === "haul_closed") throw new Error("This haul has just been closed.");
        throw error;
      }
      waitForParty(haul.id);
      const held = learn(answer).parts.find((it) => it.id === part.id);
      if (held?.holder?.id !== news.me || !held.claim) throw new Error("Somebody else has just claimed this part.");
      const whole = plan.read().missions.length;
      // The plan may have changed while the community answered.
      const now = strayCargo(plan.read(), answer, [part.id]);
      newPlan(answer, { parts: [part.id], force: now.every((place) => stray.includes(place)) });
      return "You claimed " + name + ". It is in your plan." + (plan.read().missions.length <= whole ? " It takes the place of the whole contract." : "");
    }, focus);
    if (doubts.length && chosen !== haul.id) choose(haul.id);
    if (doubts.length) ask("claim:" + part.id, doubts.join(" ") + " Claim " + name + " anyway?", ["Claim it", go]);
    else void go();
  }

  /**
   * Tell the community that the player doesn't fly a part any more, or has left its `crew`. If they lost it already, that
   * is just as well. With `keep`, it stays in the plan until they decide about it.
   */
  async function release(id, part, claimed, { crew = false, keep = false } = {}) {
    dropSeats(part); // They go with the part.
    try {
      learn(await byMe(crew ? ownDoing.unseat(id, part, news.me) : ownDoing.free(id, part), () => call(crew ? path(id, "parts", part, "crew", news.me) : path(id, "parts", part, "claim"), "DELETE", claimed ? { claim: claimed } : {})));
    } catch (error) {
      if (!["part_taken", "haul_closed", "not_found"].includes(error.code)) throw error;
    }
    leave(claimed);
    plan.write((keep ? loseCrew : dropPart)(plan.read(), id, part));
  }

  /** Do what would be news if somebody else did it, until an answer that was asked for afterwards has told it. */
  async function byMe(key, work) {
    const own = { over: false };
    doing.set(key, own);
    try {
      return await work();
    } catch (error) {
      // Somebody else may have been faster, which is news.
      if (doing.get(key) === own) doing.delete(key);
      throw error;
    } finally {
      own.over = true;
    }
  }

  /* Crews */

  /** Say what the community answers in other words where the player can't know what it is about. */
  async function changeCrew(work, words) {
    try {
      return learn(await work());
    } catch (error) {
      throw words[error.code] ? Object.assign(new Error(words[error.code]), { code: error.code }) : error;
    }
  }

  const seatPath = (haul, part, account) => path(haul, "parts", part, "crew", ...account ? [account] : []);

  /** Choose what to do in the crew, which takes a seat in it or changes the role. */
  function askRole(haul, part, name) {
    const own = part.crew.find(({ id }) => id === news.me);
    const take = (role) => () => act(async () => {
      await changeCrew(() => call(seatPath(haul.id, part.id), "PUT", { role, holder: part.holder.id }), {
        part_taken: part.holder.name + " doesn't have this part any more. Look at it again first.",
        no_seat: "Somebody else has just taken the last seat.",
      });
      // Cargo that they kept in the plan since is as the community says again.
      if (!own && missionsOfPart(plan.read(), haul.id, part.id).some((mission) => mission.haul?.crew && mission.haul.claim === partNow(haul, part)?.claim)) newPlan(wholeHaul(haul.id), { parts: [part.id] });
      if (own) return "Your role in the crew is " + roleText(role).toLowerCase() + " now.";
      waitForParty(haul.id);
      offerAgain([partNow(haul, part)?.claim]);
      return "You're in the crew of " + name + " now (" + roleText(role).toLowerCase() + "). Add it to your plan if you want its stops there.";
    }, () => keyed("part:" + part.id));
    ask((own ? "role:" : "join:") + part.id, own ? "What do you do in the crew of " + name + "?" : "Join the crew of " + name + "? Choose what you'll do.",
      ...ROLES.map(([role, label]) => [label, take(role), own?.role === role]));
  }

  function askLeave(haul, part, name) {
    const flown = () => missionsOfPart(plan.read(), haul.id, part.id);
    const go = () => act(async () => {
      const keep = hasCargoAboard(flown());
      await release(haul.id, part.id, part.claim, { crew: true, keep });
      return "You left the crew of " + name + "." + (keep ? " It is still in your plan, where you can keep or remove it." : "");
    }, () => keyed("part:" + part.id));
    if (!flown().length) void go();
    else ask("leave:" + part.id, () => "Leave the crew of " + name + "? " + (hasCargoAboard(flown()) ? aboardText(true) + ", so it stays in your plan until you keep or remove it there." : "It leaves your plan."), ["Leave the crew", go]);
  }

  function askRemove(haul, part, { id, name: who }, name) {
    ask("remove:" + part.id + ":" + id, "Remove " + who + " from your crew? They can't come back to " + name + " while you have it.", ["Remove " + who, () => act(async () => {
      await changeCrew(() => byMe(ownDoing.unseat(haul.id, part.id, id), () => call(seatPath(haul.id, part.id, id), "DELETE", { claim: part.claim })), { part_taken: "You don't have this part any more." });
      return who + " isn't in your crew any more.";
    }, () => keyed("part:" + part.id))]);
  }

  /** Forget a choice of seats that isn't sent yet, or all of them. */
  function dropSeats(part) {
    for (const id of part === undefined ? [...seats.keys()] : [part]) {
      clearTimeout(seats.get(id)?.timer);
      seats.delete(id);
    }
  }

  /** Send the number of seats that was chosen last for a part, once nothing else is being done. */
  function sendSeats(part) {
    const choice = seats.get(part);
    if (!choice) return;
    if (working) {
      choice.timer = setTimeout(sendSeats, LOOK_AGAIN, part);
      return;
    }
    const { haul, claim, count, name } = choice;
    void act(async () => {
      try {
        await changeCrew(() => call(path(haul, "parts", part, "seats"), "PUT", { claim, seats: count }), {
          part_taken: "You don't have this part any more.", seats_taken: "Somebody has just joined, so your crew is bigger than that.",
        });
      } finally {
        // Another number may have been chosen meanwhile.
        if (seats.get(part) === choice) seats.delete(part);
      }
      return capital(name) + " has " + (count ? plural(count, "seat") : "no seats") + " for crew now.";
    }, undefined, tell, haul);
  }

  const backWarning = (missions, crewed) => hasCargoAboard(missions) ? " " + aboardText(crewed) + ". Whoever claims it next starts from the beginning." : "";

  function askBack(haul, part, name) {
    ask("back:" + part.id, () => {
      const count = partNow(haul, part)?.crew?.length;
      return "Give back " + name + "? Others can claim it then, and it leaves your plan." + crewWarning(count) + backWarning(missionsOfPart(plan.read(), haul.id, part.id), count > 0);
    }, ["Give it back", () => act(async () => {
      await release(haul.id, part.id, part.claim);
      return "You gave back " + name + ".";
    }, () => keyed("part:" + part.id))]);
  }

  function askFree(haul, part, name) {
    ask("free:" + part.id, () => {
      const { holder, crew, pickups } = partNow(haul, part) ?? {};
      // It isn't about somebody else who has it by now.
      if (holder?.id !== part.holder.id) return null;
      return "Free " + name + "? " + holder.name + " loses it, and others can claim it." + crewWarning(crew?.length, "their") + (pickups.some(({ done }) => done) ? " They have cargo of it aboard." : "");
    }, ["Free it", () => act(async () => {
      learn(await byMe(ownDoing.free(haul.id, part.id), () => call(path(haul.id, "parts", part.id, "claim"), "DELETE", {})));
      return capital(name) + " is free again.";
    }, () => keyed("part:" + part.id))]);
  }

  function askClose(haul) {
    const flying = haul.parts.filter((part) => part.holder && part.holder.id !== news.me && partProgress(part) !== "delivered").length;
    const close = (outcome, said) => () => act(async () => {
      learn(await byMe(ownDoing.close(haul.id), () => call(path(haul.id, "close"), "PUT", { outcome })));
      return said + (outcome === "cancelled" && plan.read().hauls[haul.id]?.original ? " You can put the mission back in your plan." : "");
    });
    ask("close", "Close this haul? Nobody can claim or change it afterwards." + (flying ? " Others still fly " + plural(flying, "part") + "." : ""),
      ["It was delivered", close("delivered", "The haul is closed as delivered.")], ["Cancel the haul", close("cancelled", "The haul is cancelled.")]);
  }

  function putBack(haul) {
    const { plan: next, reason } = restoreWhole(plan.read(), haul.id, haul, plan.newId);
    if (!reason) plan.write(next);
    asking = null;
    draw();
    tell(reason ?? "The mission is back in your plan.");
    $("community-haul-title").focus();
  }

  /** Undo a posting, which only works while nobody else has a part of it. */
  async function undoPost(id) {
    try {
      const now = learn(await call(path(id)));
      const others = now.parts.filter(({ holder }) => holder && holder.id !== news?.me).map(({ holder }) => holder.name);
      if (others.length && !now.closed_at) {
        plan.announce(list([...new Set(others)]) + " already claimed a part, so the haul stays. You can close it in the Community window.");
        return;
      }
      const closed = now.closed_at ? now : learn(await byMe(ownDoing.close(id), () => call(path(id, "close"), "PUT", { outcome: "cancelled" })));
      const { plan: next, reason } = restoreWhole(plan.read(), id, closed, plan.newId);
      if (!reason) plan.write(next);
      plan.announce(reason ?? "The haul is cancelled and the mission is back.");
    } catch (error) {
      plan.announce(error.message);
    }
    void poll();
  }

  /* News */

  /** `asked` is what plan.saved() was when this was asked for, and `done` what the player had done themselves by then. */
  function take(next, asked, done) {
    const could = canPost();
    const had = hasHauls(news);
    const previous = news;
    news = next;
    if (next?.state === "ready") {
      answers++;
      let marks = [];
      // What is marked elsewhere is told by the plan that the app had. If that isn't this one, what the player just did
      // would be undone, so it is asked for again.
      const fits = asked !== null && plan.saved() === asked;
      plan.follow((current) => {
        const followed = followNews(current, next, plan.newId, before);
        if (!fits) return { plan: followed, claims: [] };
        const marked = followMarks(followed, next);
        marks = marked.marks;
        return { plan: marked.plan, claims: marks.filter((mark) => mark.done).map(({ claim }) => claim) };
      });
      // The app may have to see what the game's log says once more, and soon.
      hurry ||= marks.length > 0 || !fits && next.elsewhere?.length > 0 || isTickDue(plan.read(), next.server);
      void tellNews(marksText(marks, plan.placeName), before, next, new Set(doing.keys()));
      for (const [key, own] of done) if (doing.get(key) === own) doing.delete(key);
      before = next;
      void closeEnded();
      seekParts();
      followParties();
    } else {
      if (!hasHauls(next)) before = null;
      // Without an answer it isn't known, so what is offered stays.
      if (next && (["signed_out", "unsupported"].includes(next.state) || next.server && next.server !== stray.server)) stray = { server: null, parts: new Map() };
    }
    if (!hasHauls(next)) chosen = asking = null;
    const focused = root.contains(document.activeElement);
    if (had !== hasHauls(next) || could !== canPost() || previous?.server !== next?.server) changed();
    draw();
    drawOffers();
    void followFree();
    if (chosen && unread?.id === chosen && next?.state === "ready") void read(chosen);
    if (focused && !root.contains(document.activeElement)) settled();
  }

  /** Say what has happened between two answers, after the `marks`. */
  async function tellNews(marks, was, now, own) {
    const unclear = lostCrews(was, now, own);
    // Without an answer, it is told without the reason.
    if (unclear.length) await Promise.allSettled(unclear.map(async (id) => learn(await call(path(id)))));
    const told = [...marks, ...now.server === news?.server ? haulNews(was, now, wholeHaul, own) : []];
    if (told.length) say({ text: told.slice(0, NEWS_AT_ONCE).join(" ") + (told.length > NEWS_AT_ONCE ? " And " + plural(told.length - NEWS_AT_ONCE, "more change") + "." : "") });
  }

  /** The game has ended contracts of the player's own hauls, so there is nothing left to fly. */
  async function closeEnded() {
    for (const { id, outcome } of haulsToClose(plan.read(), news)) {
      if (Date.now() - (triedToClose.get(id) ?? -Infinity) < CLOSE_AGAIN) continue;
      triedToClose.set(id, Date.now());
      try {
        learn(await call(path(id, "close"), "PUT", { outcome }));
      } catch { /* It is tried again. */ }
    }
  }

  async function poll() {
    clearTimeout(timer);
    if (document.hidden) return;
    const request = ++latest;
    const asked = plan.saved();
    const done = [...doing].filter(([, { over }]) => over);
    let next = null;
    try {
      next = await call("/hauls");
    } catch { /* An older app has no hauls, and without the app the rest of the page says so. */ }
    if (request !== latest) return;
    take(next, asked, done);
    schedule();
  }

  function schedule() {
    clearTimeout(timer);
    const delay = haulDelay({ hidden: document.hidden, open });
    if (delay !== null) timer = setTimeout(poll, hurry ? OPEN_EVERY : delay);
    hurry = false;
  }

  /** `identity` tells one sign-in from another, and is null while there is none. */
  function show(next) {
    if (next.identity && next.identity !== who) {
      // A haul can be opened from the missions before the window knows who is signed in.
      if (who !== null) chosen = null;
      who = next.identity;
      asking = claimed = free = null;
      dropSeats();
      doing.clear();
      suited = [];
      known.clear();
      drawn.clear();
      missed.take();
      telling.clear();
      tell("");
      if (chosen) void read(chosen);
    }
    if (next.open !== open) {
      open = next.open;
      if (!open) {
        chosen = due = null;
        for (const item of missed.take()) plan.tell(item);
      }
      void poll();
    }
    if (next.shown !== shown) {
      shown = next.shown;
      asking = null;
      whole = { open: false, closed: false };
      const items = shown ? missed.take() : [];
      last = { text: items.map(({ text }) => text).join(" "), until: Date.now() + JUST_SAID };
      tell(last.text);
      for (const { said } of items) said?.();
      draw();
      if (shown && chosen) $("community-haul-title").focus();
    }
    draw();
    followParties();
    askDue();
    void followFree();
  }

  const canPost = () => news?.state === "ready" && hasHauls(news);

  const post = createPostDialog({
    dialog, plan, call,
    known: () => news,
    posted(haul, { original, again }) {
      newPlan(haul, { original, log: original.log?.id });
      const own = missionsOwn(haul);
      plan.announce((again ? "This mission was already posted. It stays as it was then." : "Posted to the community.") +
        (own ? " " + plural(own, "part") + (own === 1 ? " stays" : " stay") + " in your plan." : " It left your plan."), () => void undoPost(haul.id));
      void poll();
    },
  });
  const missionsOwn = (haul) => haul.parts.filter(({ holder }) => holder?.id === news.me).length;

  $("community-haul-back").addEventListener("click", back);
  $("community-hauls-crew").addEventListener("click", () => {
    crewWanted = !crewWanted;
    draw();
  });
  for (const kind of ["open", "closed"]) {
    $("community-hauls-" + kind + "-all").addEventListener("click", () => {
      whole[kind] = !whole[kind];
      draw();
    });
  }
  ignoreHeldKeys(root);
  ignoreHeldKeys(dialog);
  document.addEventListener("visibilitychange", () => void poll());
  void poll();

  return {
    show,
    news: () => news,
    canPost,
    /** Whether a haul can be shown, such as the one that a mission is a part of. */
    knows: (server, id) => hasHauls(news) && news.server === server && Boolean(summaryOf(id) ?? wholeHaul(id)),
    isMine: (part) => canPost() && news.server === part.server,
    /** Whether the community may not know yet what the player did on their parts. */
    isBehind: () => !canPost() || news.unsent > 0,
    post: (mission) => post.open(mission),
    titleOf,
    /** The player has taken this part out of the plan, though it is still theirs. */
    leave,
    /** The plan may have other missions now. */
    planChanged: drawOffers,
    /** What is to be flown, or with which ship, may be another now. */
    routeChanged() {
      clearTimeout(suitTimer);
      suitTimer = setTimeout(() => void suit(), ROUTE_SETTLES);
    },
    /** How many people are in the crew of a part, as far as that is known. */
    crewOf: ({ id, part }) => wholeHaul(id)?.parts.find((it) => it.id === part)?.crew?.length ?? 0,
    /** There is news about the player's party or those for hauls. */
    partyChanged() {
      followParties();
      if (chosen && news && !root.hidden) drawParty(wholeHaul(chosen));
      askDue();
    },
    /** Ask for the news now. */
    look: () => poll(),
    open(id) {
      openWindow();
      choose(id);
    },
    /** Or leave its crew. */
    async giveBack({ id, part, claim: claimed, crew }) {
      await release(id, part, claimed, { crew });
      void poll();
    },
    async goOn({ id, part }) {
      const haul = learn(await call(path(id)));
      if (!missingParts({ missions: [] }, haul, news.me).some((it) => it.id === part)) throw new Error("This part isn't yours any more.");
      newPlan(haul, { parts: [part] });
      void poll();
    },
  };
}

/** The window for posting a mission. `posted(haul, {original, again})` follows. */
function createPostDialog({ dialog, plan, call, known, posted }) {
  const $ = (id) => dialog.querySelector("#" + id);
  let mission = null; // As it was when the window was opened.
  let draft = null;
  let editing = null; // {part, kind} of the open "Join" or "Divide".
  let sending = false;
  let doubted = ""; // What was said about amounts that don't add up, when Post was pressed.
  const say = (text) => write($("post-feedback"), text);
  const keyed = (key) => dialog.querySelector('[data-key="' + CSS.escape(key) + '"]');
  const stopsIn = ({ pickups, deliveries, log }) => JSON.stringify([pickups, deliveries, log?.id, log?.ended]);
  const place = (id) => ({ id, name: ([...plan.placeName(id)].slice(0, 80).join("") || id) });
  const nameOf = (id) => id === null ? "" : plan.placeName(id);

  const loadName = (load) => [nameOf(load.pickup) || (load.aboard ? "Aboard your ship" : "Pickup not known"), nameOf(load.delivery) || "delivery not known"].join(" → ");
  const cargoOf = (load) => {
    const amount = loadAmount(draft, load);
    return (amount === null ? load.commodity ?? "Cargo not known" : amount.toLocaleString("en-US") + " SCU of " + (load.commodity ?? "cargo")) + (load.boxes ? " (" + describeBoxes(load.boxes) + ")" : "");
  };

  function field(label, key, value, attributes, name) {
    const box = element("label", label, "field");
    const input = element("input");
    input.dataset.key = key;
    input.value = value;
    if (name) input.setAttribute("aria-label", name);
    for (const [attribute, setting] of Object.entries(attributes)) input.setAttribute(attribute, setting);
    box.append(input);
    return [box, input];
  }
  const NUMBER = { type: "text", inputmode: "numeric", autocomplete: "off", maxlength: "7" };
  const numberIn = (text) => /^\s*\d[\d,. ]*\s*$/.test(text) ? Number(text.replace(/[,. ]/g, "")) : NaN;

  function loadRow(load) {
    const row = element("li");
    row.append(element("p", loadName(load)));
    if (!load.open) {
      row.append(element("p", cargoOf(load), "note"));
      return row;
    }
    const fields = element("div", undefined, "post-fields");
    if (load.commodity === null || load.named) {
      const [box, input] = field("Cargo", "commodity:" + load.id, load.commodity ?? "", { type: "text", autocomplete: "off", maxlength: "80", placeholder: "Not known" }, "Cargo from " + loadName(load));
      input.addEventListener("input", () => { draft = enterLoad(draft, load.id, { amount: undefined, commodity: input.value }); });
      fields.append(box);
    } else row.append(element("p", load.commodity, "note"));
    const [box, input] = field("SCU", "amount:" + load.id, load.amount ?? "", NUMBER, "SCU from " + loadName(load));
    input.addEventListener("input", () => {
      const amount = input.value.trim() ? numberIn(input.value) : null;
      const good = amount === null || Number.isSafeInteger(amount) && amount >= 1 && amount <= 100_000;
      if (good) input.removeAttribute("aria-invalid");
      else input.setAttribute("aria-invalid", "true");
      draft = enterLoad(draft, load.id, { amount: good ? amount : null });
      say(good ? "" : "Enter whole SCU, from 1 to 100,000, or leave it empty.");
      hint();
    });
    fields.append(box);
    row.append(fields);
    return row;
  }

  /** What only the numbers change, without touching the fields that are typed in. */
  function hint() {
    for (const load of draft.parts.flatMap(({ loads }) => loads)) {
      const input = load.open && keyed("amount:" + load.id);
      if (!input) continue;
      const implied = load.amount === null ? loadAmount(draft, load) : null;
      input.setAttribute("placeholder", implied === null ? "Not known" : String(implied));
    }
    const wrong = wrongTotals(draft);
    const lines = draft.totals.flatMap((total) => {
      const amounts = total.items.filter(({ amount }) => amount !== null).map(({ commodity, amount }) => amount.toLocaleString("en-US") + " SCU of " + (commodity ?? "cargo"));
      const off = wrong.find(({ loads }) => loads === total.loads);
      return amounts.length ? ["The contract has " + list(amounts) + " in all " + (total.role === "delivery" ? "for " : "at ") + nameOf(total.location) + "." + (off ? " You entered " + off.entered.toLocaleString("en-US") + "." : "")] : [];
    });
    write($("post-totals"), lines.join(" "));
    $("post-totals").hidden = !lines.length;
    $("post-totals").className = wrong.length ? "warning" : "note";
  }

  function joinBox(part) {
    const box = element("div", undefined, "community-confirm");
    const label = element("label", "Join with", "field");
    const select = element("select");
    select.dataset.key = "with";
    draft.parts.forEach((other, index) => {
      if (other === part) return;
      const option = element("option", "Part " + (index + 1) + ": " + other.loads.slice(0, 2).map(loadName).join("; ") + (other.loads.length > 2 ? "…" : ""));
      option.value = other.id;
      select.append(option);
    });
    select.value = draft.parts.find((other) => other !== part).id;
    label.append(select);
    const answers = element("div", undefined, "community-row-actions");
    answers.append(button("Join", "button primary", "join-yes", () => edit(joinDraft(draft, part.id, select.value), "join:" + part.id, "The parts are one now.")), cancel(part));
    box.append(label, answers);
    return box;
  }

  function cancel(part) {
    return button("Cancel", "button", "edit-no", () => {
      const key = editing.kind + ":" + part.id;
      editing = null;
      render();
      say("");
      keyed(key)?.focus();
    });
  }

  function divideBox(part) {
    const box = element("div", undefined, "community-confirm");
    box.append(element("p", "What goes into a new part?"));
    const taken = [];
    for (const load of part.loads.filter(({ loose }) => !loose)) {
      const amount = loadAmount(draft, load);
      const group = element("fieldset");
      group.append(element("legend", loadName(load) + ", " + cargoOf(load)));
      if (load.boxes) {
        const sizes = element("div", undefined, "post-fields");
        const inputs = load.boxes.map(({ size, count }) => {
          const [label, input] = field(size + " SCU boxes, of " + count, "take:" + load.id + ":" + size, "", { ...NUMBER, placeholder: "0" });
          sizes.append(label);
          return [size, input];
        });
        group.append(sizes);
        taken.push(() => [load.id, inputs.some(([, input]) => input.value.trim()) ? Object.fromEntries(inputs.map(([size, input]) => [size, input.value.trim() ? numberIn(input.value) : 0])) : 0]);
      } else if (amount !== null) {
        const [label, input] = field("SCU, of " + amount.toLocaleString("en-US"), "take:" + load.id, "", { ...NUMBER, placeholder: "0" });
        group.append(label);
        taken.push(() => [load.id, input.value.trim() ? numberIn(input.value) : 0]);
      } else {
        const label = element("label", undefined, "check");
        const check = element("input");
        check.type = "checkbox";
        check.dataset.key = "take:" + load.id;
        label.append(check, element("span", "All of it"));
        group.append(label, element("p", "To divide this, enter how much it is first.", "note"));
        taken.push(() => [load.id, check.checked]);
      }
      box.append(group);
    }
    const answers = element("div", undefined, "community-row-actions");
    answers.append(button("Make a new part", "button primary", "divide-yes", () => {
      const at = draft.parts.indexOf(part);
      const result = divideDraft(draft, part.id, Object.fromEntries(taken.map((read) => read())));
      edit(result, result.reason ? "" : "divide:" + result.draft.parts[at + 1].id, "Part " + (at + 2) + " is new.");
    }), cancel(part));
    box.append(answers);
    return box;
  }

  /** Take over a changed draft, or say why it isn't one. */
  function edit({ draft: next, reason }, focus, said) {
    if (reason) {
      say(reason);
      return;
    }
    draft = next;
    editing = null;
    render();
    say(said);
    (keyed(focus) ?? $("post-title")).focus();
  }

  function begin(kind, part) {
    editing = { kind, part: part.id };
    say("");
    render();
    (kind === "join" ? keyed("with") : dialog.querySelector('[data-first="yes"]') ?? keyed("edit-no")).focus();
  }

  function partRow(part, index) {
    const row = element("li", undefined, "post-part");
    row.append(element("h3", "Part " + (index + 1)));
    const loads = element("ul", undefined, "post-loads");
    loads.append(...part.loads.map(loadRow));
    const mine = element("label", undefined, "check");
    const check = element("input");
    check.type = "checkbox";
    check.checked = part.mine;
    check.disabled = isAboard(part);
    check.dataset.key = "mine:" + part.id;
    check.addEventListener("change", () => {
      draft = takePart(draft, part.id, check.checked);
      summarize();
    });
    mine.append(check, element("span", isAboard(part) ? "I fly this part, its cargo is aboard my ship" : "I fly this part myself"));
    row.append(loads, mine);
    if (editing?.part === part.id) row.append(editing.kind === "join" ? joinBox(part) : divideBox(part));
    else {
      const actions = element("div", undefined, "community-row-actions");
      if (draft.parts.length > 1) actions.append(button("Join", "button", "join:" + part.id, () => begin("join", part), "Join part " + (index + 1) + " with another one"));
      if (part.loads.some(({ loose }) => !loose)) actions.append(button("Divide", "button", "divide:" + part.id, () => begin("divide", part), "Divide part " + (index + 1)));
      row.append(actions);
    }
    return row;
  }

  function summarize() {
    const mine = draft.parts.filter((part) => part.mine).length;
    write($("post-summary"), plural(draft.parts.length, "part") + ", " + (mine === draft.parts.length ? "all of them yours" : mine ? mine + " of them yours" : "none of them yours, so the mission leaves your plan") + ".");
  }

  function render() {
    $("post-parts").replaceChildren(...draft.parts.map(partRow));
    const first = dialog.querySelector(".community-confirm")?.querySelector("input");
    if (first) first.dataset.first = "yes";
    summarize();
    hint();
  }

  function start() {
    draft = suggestParts(mission);
    editing = null;
    doubted = "";
    render();
  }

  async function send() {
    if (sending) return;
    const now = plan.mission(mission.id);
    if (!now || postReason(now, known()?.shared_telemetry) !== "") {
      say("This mission isn't in your plan any more, or can't be posted now.");
      return;
    }
    if (stopsIn(now) !== stopsIn(mission)) {
      mission = structuredClone(now);
      start();
      say("The mission has changed, so the parts were made again. Check them, then post.");
      return;
    }
    if (dialog.querySelector('[aria-invalid="true"]')) {
      say("Enter whole SCU, from 1 to 100,000, or leave it empty.");
      dialog.querySelector('[aria-invalid="true"]').focus();
      return;
    }
    if (editing) {
      say("Finish what you began on part " + (draft.parts.findIndex(({ id }) => id === editing.part) + 1) + ", or cancel it.");
      return;
    }
    const problem = draftProblem(draft);
    if (problem) {
      say(problem);
      return;
    }
    // The line with the totals may be out of sight. The player can know better than the game's log, so once is enough.
    const totals = $("post-totals").textContent;
    if (wrongTotals(draft).length && doubted !== totals) {
      doubted = totals;
      say(totals + " Check the amounts, or press Post again to post it like this.");
      // Not on the button, or Enter pressed twice would post it unread.
      $("post-feedback").focus();
      return;
    }
    sending = true;
    // A button that is switched off loses the focus.
    const focused = document.activeElement;
    $("post-send").disabled = true;
    dialog.setAttribute("aria-busy", "true");
    say("Posting…");
    try {
      const request = () => haulRequest(mission, draft, { key: plan.postKey(mission.id), note: $("post-note").value, definition: plan.definition(mission), place });
      let sent = request();
      let haul = await call("/hauls", "POST", sent);
      if (haul.closed_at) {
        // It was posted and closed before.
        plan.postKey(mission.id, true);
        sent = request();
        haul = await call("/hauls", "POST", sent);
      }
      const original = plan.mission(mission.id) ?? mission;
      dialog.close();
      posted(haul, { original: structuredClone(original), again: !isAsSent(haul, sent) });
    } catch (error) {
      // The mission has a key of its own, so it is never posted twice.
      say(error.message + (["unreachable", "too_slow", undefined].includes(error.code) ? " You can safely try again." : ""));
    }
    sending = false;
    $("post-send").disabled = false;
    dialog.removeAttribute("aria-busy");
    if (dialog.open && focused === $("post-send")) focused.focus();
  }

  $("post-form").addEventListener("submit", (event) => {
    event.preventDefault();
    // Enter in a field of an open "Divide" is meant for that.
    if (editing && keyed("divide-yes")?.parentElement.parentElement.contains(document.activeElement)) keyed("divide-yes").click();
    else void send();
  });
  $("post-again").addEventListener("click", () => {
    start();
    say("The parts are as suggested again.");
  });
  for (const id of ["post-close", "post-cancel"]) $(id).addEventListener("click", () => dialog.close());

  return {
    isSending: () => sending,
    open(id) {
      const found = plan.mission(id);
      if (!found || sending) return;
      const reason = postReason(found, known()?.shared_telemetry);
      if (reason) plan.announce(reason);
      if (reason !== "") return;
      mission = structuredClone(found);
      write($("post-mission"), postTitle(mission));
      $("post-note").value = "";
      say("");
      const same = known()?.open.find(({ title }) => title === postTitle(mission));
      write($("post-same"), same ? (same.poster?.id === known().me ? "You have" : (same.poster?.name ?? "Somebody") + " has") + " already posted a haul with this title. If it is the same contract, claim a part of that one instead." : "");
      $("post-same").hidden = !same;
      start();
      dialog.showModal();
      $("post-title").focus();
    },
  };
}

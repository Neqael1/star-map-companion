// How operations are told in words, how their times are read, and what is new about them. Nothing here touches a page.
// The portal has its own copy of this file: run scripts/copy-community-panel.sh after changing it.
import { plural } from "./haul-text.js";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const MOST_AHEAD = 366 * DAY;
const GRACE = 5 * MINUTE; // For what starts right now.
const JUST_NOW = 5 * MINUTE; // An answer that is new since a look this short ago was given just now, such as on a phone.
const STALE = 2 * MINUTE; // For this long, an answer from before the player's own doing may still come.
export const MOST_ROLES = 12;
export const MOST_PLACES = 100;

/* Times. All are milliseconds since 1970 in UTC. `zone` is the name of a time zone, and the reader's own without one. */

const shown = (at, options, zone) => new Date(at).toLocaleString(undefined, { ...options, timeZone: zone });
const capital = (text) => text[0].toUpperCase() + text.slice(1);
const two = (number) => String(number).padStart(2, "0");

/** The name of the reader's time zone, such as "Europe/Berlin". */
export const ownZone = () => new Intl.DateTimeFormat().resolvedOptions().timeZone;

/** What the clock on the wall says then, as if it were UTC. Differences between two of these are those of the clocks. */
function wall(at, zone) {
  const parts = {};
  const format = new Intl.DateTimeFormat("en-US", { calendar: "gregory", numberingSystem: "latn", hourCycle: "h23", year: "numeric", month: "numeric", day: "numeric", hour: "numeric", minute: "numeric", second: "numeric", timeZone: zone });
  for (const { type, value } of format.formatToParts(at)) parts[type] = Number(value);
  return Date.UTC(parts.year, parts.month - 1, parts.day, parts.hour, parts.minute, parts.second) + at % 1000;
}

const offsetAt = (at, zone) => wall(at, zone) - at;

/** As the fields for a date and a time have it. */
export function fieldsOf(at, zone) {
  const date = new Date(wall(at, zone));
  return { date: date.getUTCFullYear() + "-" + two(date.getUTCMonth() + 1) + "-" + two(date.getUTCDate()), time: two(date.getUTCHours()) + ":" + two(date.getUTCMinutes()) };
}

/** What the fields say, as `wall` has it, or null while they aren't complete. */
function readFields(date, time) {
  const [, year, month, day] = /^(\d{4})-(\d\d)-(\d\d)$/.exec(date) ?? [];
  const [, hour, minute] = /^(\d\d):(\d\d)/.exec(time) ?? [];
  if (!day || !minute || year < 1970) return null;
  const at = Date.UTC(year, month - 1, day, hour, minute);
  return Number.isNaN(at) ? null : at;
}

/** When a clock in the zone shows this: once as a rule, never if the clocks skip it, and twice if they are set back. */
export function momentsOf(date, time, zone) {
  const wanted = readFields(date, time);
  if (wanted === null) return [];
  const offsets = new Set([-DAY - HOUR, 0, DAY + HOUR].map((aside) => offsetAt(wanted + aside, zone)));
  return [...offsets].map((offset) => wanted - offset).filter((at) => wall(at, zone) === wanted).sort((a, b) => a - b);
}

/** The change of the clocks around a local time: what they show just before it and right after. */
function clockChange(date, time, zone) {
  const wanted = readFields(date, time);
  let [from, to] = [wanted - DAY - HOUR, wanted + DAY + HOUR];
  const before = offsetAt(from, zone);
  const after = offsetAt(to, zone);
  while (to - from > 1000) {
    const middle = Math.floor((from + to) / 2000) * 1000;
    if (middle <= from) break;
    if (offsetAt(middle, zone) === before) from = middle;
    else to = middle;
  }
  return { from: shown(to + before, { timeStyle: "short" }, "UTC"), to: shown(to + after, { timeStyle: "short" }, "UTC") };
}

const dayNumber = (at, zone) => Math.floor(wall(at, zone) / DAY);
const yearOf = (at, zone) => new Date(wall(at, zone)).getUTCFullYear();

export const timeText = (at, zone) => shown(at, { timeStyle: "short" }, zone);

/** "Saturday, January 9", with the year if that isn't the current one. */
export const dateText = (at, now, zone) => shown(at, { weekday: "long", month: "long", day: "numeric", ...yearOf(at, zone) !== yearOf(now, zone) && { year: "numeric" } }, zone);

/** The day as a heading, or close by "Today" and so on. */
export function dayHeading(at, now, zone) {
  const ahead = dayNumber(at, zone) - dayNumber(now, zone);
  return { [-1]: "Yesterday", 0: "Today", 1: "Tomorrow" }[ahead] ?? dateText(at, now, zone);
}

/** In a sentence: "tomorrow at 8:00 PM". */
export function whenText(at, now, zone) {
  const ahead = dayNumber(at, zone) - dayNumber(now, zone);
  return ({ [-1]: "yesterday", 0: "today", 1: "tomorrow" }[ahead] ?? dateText(at, now, zone)) + " at " + timeText(at, zone);
}

const offsetText = (at, zone) => new Intl.DateTimeFormat("en", { timeZone: zone, timeZoneName: "shortOffset" }).formatToParts(at).find(({ type }) => type === "timeZoneName").value;

/** What the time zone is called then, which is another name in summer: "Central European Standard Time (GMT+1)". */
export function zoneText(at, zone) {
  const offset = offsetText(at, zone);
  const name = new Intl.DateTimeFormat(undefined, { timeZone: zone, timeZoneName: "long" }).formatToParts(at).find(({ type }) => type === "timeZoneName").value;
  return /^(GMT|UTC)/.test(name) ? offset : name + " (" + offset + ")";
}

export function lengthText(minutes) {
  const hours = Math.floor(minutes / 60);
  return [hours && hours + " h", minutes % 60 && minutes % 60 + " min"].filter(Boolean).join(" ");
}

export const endOf = ({ starts_at: start, minutes }) => start + minutes * MINUTE;
export const isOver = (operation, now) => now >= endOf(operation);
export const isOpen = (operation, now) => !operation.cancelled_at && !isOver(operation, now);

/** From when to when: the date, both times, the end's day if it is another one, and how long that is. */
export function spanText(operation, now, zone) {
  const { starts_at: start, minutes } = operation;
  const end = endOf(operation);
  const sameDay = dayNumber(start, zone) === dayNumber(end, zone);
  return dateText(start, now, zone) + ", " + timeText(start, zone) + " to " + (sameDay ? "" : dateText(end, now, zone) + ", ") + timeText(end, zone) + " (" + lengthText(minutes) + ")" +
    (offsetAt(start, zone) === offsetAt(end, zone) ? "" : ". The clocks change in between");
}

/** How far away it is: "in 3 hours", "started 20 minutes ago" or "over". */
export function untilText(operation, now, zone) {
  const left = operation.starts_at - now;
  if (isOver(operation, now)) return "over";
  if (Math.abs(left) < MINUTE) return left > 0 ? "starts in a moment" : "has just started";
  const amount = Math.abs(left);
  const text = amount < 2 * HOUR ? plural(Math.round(amount / MINUTE), "minute") : amount < 2 * DAY ? plural(Math.round(amount / HOUR), "hour") :
    plural(Math.abs(dayNumber(operation.starts_at, zone) - dayNumber(now, zone)), "day");
  return left > 0 ? "in " + text : "started " + text + " ago";
}

/** Operations in their order, under the day they start on. */
export function byDay(operations, now, zone) {
  const days = [];
  for (const operation of operations) {
    const heading = dayHeading(operation.starts_at, now, zone);
    if (days.at(-1)?.heading !== heading) days.push({ heading, operations: [] });
    days.at(-1).operations.push(operation);
  }
  return days;
}

/* Who comes */

/** How many more can have a place. */
export const freePlaces = ({ places, going }) => places === null ? Infinity : Math.max(0, places - going);

/** In the list: "Gunners: 2 free". */
export function roleSummary(role) {
  const free = freePlaces(role);
  return role.name + ": " + (role.places === null ? "open to all" : free ? free + " free" : "full");
}

/** For a role by itself: how many of its places are taken. */
export function placesText({ places, going }) {
  if (places === null) return going ? going + " going, no limit" : "No limit";
  if (going <= places) return going === places ? "Full: " + plural(places, "place") + " taken" : going + " of " + plural(places, "place") + " taken";
  return "Full: " + plural(places, "place") + " taken, " + (going - places) + " on reserve";
}

const roleName = ({ roles }, id) => roles.find((role) => role.id === id)?.name ?? null;

/** What the reader has answered, as the server says, or "" if they haven't. */
export function mineText(operation) {
  const { mine } = operation;
  if (!mine) return "";
  if (mine.answer === "maybe") return "You said maybe.";
  if (mine.answer === "no") return "You can't make it.";
  const name = roleName(operation, mine.role);
  if (!name) return "You're going, but your role is gone. Pick another one.";
  return mine.reserve ? "You're number " + mine.reserve + " on the reserve list for " + name + "." : "You're going: " + name + ".";
}

export const isComing = ({ mine }) => mine?.answer === "going" || mine?.answer === "maybe";

/** Whether the reader has answered for another time than it is now. */
export const isMoved = ({ mine, starts_at: start }) => Boolean(mine) && mine.signed_for !== start;

/** Whoever looks after an operation may edit and cancel it and remove sign-ups. `manage` is the permission for all of them. */
export const looksAfter = ({ creator }, { me, manage }) => manage || Boolean(me) && creator?.id === me;

/** What may be planned in one press. An evening is easier to change than to write. */
export const TEMPLATES = [
  { name: "Hauling", title: "Hauling evening", minutes: 180, roles: [["Haulers", 4], ["Loaders", 4], ["Escort", 2]] },
  { name: "Combat", title: "Combat evening", minutes: 120, roles: [["Pilots", 6], ["Gunners", 4], ["Medics", 1]] },
  { name: "Mining", title: "Mining evening", minutes: 180, roles: [["Miners", 4], ["Haulers", 1], ["Escort", 2]] },
  { name: "Salvage", title: "Salvage evening", minutes: 180, roles: [["Salvage crew", 4], ["Haulers", 1], ["Escort", 2]] },
  { name: "Social", title: "Social evening", minutes: 120, roles: [["Everyone", null]] },
];

/** How long an operation can be, as it is offered. One that another app made may have a length of its own. */
export function lengthChoices(minutes) {
  const choices = [15, 30, 45, 60, 90, 120, 150, 180, 210, 240, 300, 360, 420, 480, 600, 720, 960, 1200, 1440];
  return choices.includes(minutes) ? choices : [...choices, minutes].sort((a, b) => a - b);
}

/* What is being written. All of it is text as in the fields, so that it can be kept as it is. */

const roleDraft = ([name, places, id = null]) => ({ id, name, places: places === null ? "" : String(places) });

/** The next evening that isn't about to begin. */
function nextEvening(now, zone) {
  for (const ahead of [0, DAY]) {
    const { date } = fieldsOf(now + ahead, zone);
    const [at] = momentsOf(date, "20:00", zone);
    if (at - now > HOUR) return { date, time: "20:00" };
  }
  return { date: "", time: "" };
}

/** What an operation has that can be written. */
const plainOf = ({ title, description, place, starts_at, minutes, roles }) => ({ title, description, place, starts_at, minutes, roles: roles.map(({ id, name, places }) => ({ id, name, places })) });

/** One to write from the start. `key` tells the server that it is still the same one when it is sent again. */
export function newDraft(now, key, zone = ownZone()) {
  return { id: null, version: null, key, sent: [], base: null, zone, title: "", description: "", place: "", ...nextEvening(now, zone), which: null, minutes: 120, roles: [roleDraft(["Everyone", null])] };
}

/** One to change. */
export function draftOf(operation, zone = ownZone()) {
  const base = plainOf(operation);
  return {
    id: operation.id, version: operation.version, key: null, sent: [], base, zone, title: base.title, description: base.description ?? "", place: base.place ?? "",
    ...fieldsOf(base.starts_at, zone), which: null, minutes: base.minutes, roles: base.roles.map(({ id, name, places }) => roleDraft([name, places, id])),
  };
}

/**
 * Fills in a template: {draft, from}. `from` is what was filled in last, and not by the player: only what is still as then is
 * replaced, and only that is taken over into it.
 */
export function withTemplate(draft, from, { title, minutes, roles }, replaceRoles = false) {
  const as = (field) => JSON.stringify(draft[field]) === JSON.stringify(from[field]);
  const filled = {
    ...(as("title") || !draft.title.trim()) && { title },
    ...as("minutes") && { minutes },
    ...(replaceRoles || as("roles")) && { roles: roles.map(roleDraft) },
  };
  return { draft: { ...draft, ...filled }, from: { ...from, ...filled } };
}

/**
 * When the draft starts: {at}, or {text, twice} with what is wrong, and both moments if the clock shows that time twice.
 * A time that wasn't changed stays exactly the one it was.
 */
export function startOf(draft) {
  const { base, date, time, which, zone } = draft;
  if (!date) return { text: "Choose a date.", field: "date" };
  if (!time) return { text: "Choose a time.", field: "time" };
  const moments = momentsOf(date, time, zone);
  if (moments.length > 1) {
    const was = base && moments.find((at) => Math.abs(at - base.starts_at) < MINUTE);
    const at = moments.includes(which) ? which : was;
    return at === undefined || at === null ? { text: "That time comes twice on that day, since the clocks are set back. Choose which one you mean.", field: "twice", twice: moments } :
      { at: at === was ? base.starts_at : at, twice: moments };
  }
  if (base) {
    const was = fieldsOf(base.starts_at, zone);
    if (was.date === date && was.time === time) return { at: base.starts_at };
  }
  if (moments.length) return { at: moments[0] };
  if (readFields(date, time) === null) return { text: "Choose a date and a time.", field: "date" };
  const { from, to } = clockChange(date, time, zone);
  return { text: "That time doesn't exist on that day: the clocks go forward from " + from + " to " + to + ". Choose another one.", field: "time" };
}

/** Shows a draft in another time zone than it was written in, such as on a journey. It stays the same moment. */
export function inZone(draft, zone) {
  const { at } = startOf(draft);
  if (at === undefined) return { ...draft, zone, which: null };
  const fields = fieldsOf(at, zone);
  return { ...draft, zone, ...fields, which: momentsOf(fields.date, fields.time, zone).length > 1 ? at : null };
}

const plainName = (name) => name.trim().replace(/\s+/g, " ").toLowerCase();

/** What has to be put right before a draft can be sent, as {text, field} with the first one, or null. */
export function draftProblem(draft, now) {
  if (!draft.title.trim()) return { text: "Give the operation a title first.", field: "title" };
  const start = startOf(draft);
  if (start.at === undefined) return start;
  if (start.at !== draft.base?.starts_at) {
    if (start.at < now - GRACE) return { text: "That time is already over. Choose a later one.", field: "date" };
    if (start.at > now + MOST_AHEAD) return { text: "An operation can be planned a year ahead at most.", field: "date" };
  }
  if (!draft.roles.length) return { text: "Add at least one role, so that people can sign up.", field: "add-role" };
  const names = new Set();
  for (const [index, { name, places }] of draft.roles.entries()) {
    if (!name.trim()) return { text: "Give every role a name, or remove it.", field: "role:" + index };
    if (names.has(plainName(name))) return { text: "Two roles are called " + name.trim() + ". Give one of them another name.", field: "role:" + index };
    names.add(plainName(name));
    if (places.trim() && !(/^\d{1,3}$/.test(places.trim()) && places >= 1 && places <= MOST_PLACES)) {
      return { text: "A role has 1 to " + MOST_PLACES + " places. Leave the field empty if there is no limit.", field: "places:" + index };
    }
  }
  return null;
}

const orNull = (text) => text.trim() || null;
const asPlaces = (text) => text.trim() ? Number(text) : null;

/** What to send of a draft without a problem. */
export const requestOf = (draft) => ({
  title: draft.title.trim(), description: orNull(draft.description), place: orNull(draft.place), starts_at: startOf(draft).at, minutes: draft.minutes,
  roles: draft.roles.map(({ id, name, places }) => ({ ...id && { id }, name: name.trim(), places: asPlaces(places) })),
});

/** Whether an operation is what was asked for. The server leaves out some spaces and all that can't be seen, so only letters and digits count. */
export function isSameAs(operation, request) {
  const look = (text) => (text ?? "").replaceAll(/[^\p{L}\p{N}]|\p{Default_Ignorable_Code_Point}/gu, "");
  const all = ({ title, description, place, starts_at, minutes, roles }) => JSON.stringify([look(title), look(description), look(place), starts_at, minutes, roles.map(({ name, places }) => [look(name), places])]);
  return all(operation) === all(request);
}

/** Roles that the draft leaves out, or that have gone since, although people have signed up for them. */
export const lostRoles = (draft, operation) => operation.roles.filter((role) => role.going && !draft.roles.some(({ id }) => id === role.id));

/** An operation that a draft was sent for before, when no answer came, with what was written since. */
export function afterAll(draft, operation) {
  const ids = new Map(operation.roles.map(({ id, name }) => [plainName(name), id]));
  return { ...draft, id: operation.id, version: operation.version, base: plainOf(operation), roles: draft.roles.map((role) => ({ ...role, id: ids.get(plainName(role.name)) ?? null })) };
}

const quoted = (text) => "“" + text + "”";
const placesWords = (places) => places === null ? "no limit" : plural(places, "place");

/**
 * Somebody else has changed the operation while it was being edited: {draft, changes}. What was typed stays, what wasn't
 * touched is taken over, and `changes` says in words what is different.
 */
export function mergeDraft(draft, operation, now) {
  const { base, zone } = draft;
  const next = plainOf(operation);
  const merged = { ...draft, version: operation.version, base: next };
  const changes = [];
  const note = (words, isTyped) => changes.push(words + (isTyped ? " What you typed is kept and replaces it when you save." : ""));
  for (const [field, name] of [["title", "title"], ["place", "place"], ["description", "description"]]) {
    if (next[field] === base[field]) continue;
    const typed = orNull(draft[field]) !== base[field];
    if (!typed) merged[field] = next[field] ?? "";
    if (typed && orNull(draft[field]) === next[field]) continue;
    note(next[field] === null ? "The " + name + " was removed." : "The " + name + " is now " + quoted(next[field]) + ".", typed);
  }
  const start = startOf(draft).at;
  if (next.starts_at !== base.starts_at) {
    const typed = start !== base.starts_at;
    if (!typed) Object.assign(merged, fieldsOf(next.starts_at, zone), { which: null });
    if (start !== next.starts_at) note("It starts " + whenText(next.starts_at, now, zone) + " now.", typed);
  }
  if (next.minutes !== base.minutes) {
    const typed = draft.minutes !== base.minutes;
    if (!typed) merged.minutes = next.minutes;
    if (draft.minutes !== next.minutes) note("It lasts " + lengthText(next.minutes) + " now.", typed);
  }
  const old = new Map(base.roles.map((role) => [role.id, role]));
  const still = new Set(next.roles.map(({ id }) => id));
  merged.roles = draft.roles.flatMap((role) => {
    if (!role.id || still.has(role.id)) return [{ ...role }];
    const was = old.get(role.id);
    const typed = role.name.trim() !== was?.name || asPlaces(role.places) !== was?.places;
    note("The role " + quoted(was?.name ?? role.name) + " was removed.", typed);
    return typed ? [{ ...role, id: null }] : [];
  });
  for (const role of next.roles) {
    const was = old.get(role.id);
    const own = merged.roles.find(({ id }) => id === role.id);
    if (!was) {
      const same = merged.roles.find(({ id, name }) => !id && plainName(name) === plainName(role.name));
      if (same) same.id = role.id;
      else merged.roles.push(roleDraft([role.name, role.places, role.id]));
      if (!same || asPlaces(same.places) !== role.places) note("There is a new role " + quoted(role.name) + " with " + placesWords(role.places) + ".", Boolean(same));
      continue;
    }
    if (!own) continue; // It is being removed anyway.
    if (role.name !== was.name) {
      const typed = own.name.trim() !== was.name;
      if (!typed) own.name = role.name;
      if (own.name.trim() !== role.name || !typed) note("The role " + quoted(was.name) + " is now called " + quoted(role.name) + ".", typed);
    }
    if (role.places !== was.places) {
      const typed = asPlaces(own.places) !== was.places;
      if (!typed) own.places = roleDraft(["", role.places]).places;
      if (asPlaces(own.places) !== role.places || !typed) note("The role " + quoted(role.name) + " has " + placesWords(role.places) + " now.", typed);
    }
  }
  return { draft: merged, changes };
}

/* What is new, for an app that stays open. `told` is what this device has been told of already: {server, me, revision, at, known}. */

const recordOf = (operation, was, now) => ({
  start: operation.starts_at, cancelled: Boolean(operation.cancelled_at), changes: operation.changes, at: was?.changes === operation.changes ? was.at : now,
  mine: operation.mine && { answer: operation.mine.answer, role: operation.mine.role, reserve: Boolean(operation.mine.reserve), signed: operation.mine.signed_for },
  day: was?.day ?? null, soon: was?.soon ?? null,
});

/** Which reminder is due by now: a day before, or half an hour before and until the first half hour is over. */
function reminderDue(operation, now) {
  const left = operation.starts_at - now;
  if (!isOpen(operation, now) || !isComing(operation)) return null;
  return left > DAY ? null : left > 30 * MINUTE ? "day" : left > -30 * MINUTE ? "soon" : null;
}

/** Notes the reminder that would be due now as said. */
function withoutReminder(record, operation, now) {
  const due = reminderDue(operation, now);
  return !due ? record : { ...record, day: operation.starts_at, ...due === "soon" && { soon: operation.starts_at } };
}

const isSame = (told, news) => told?.server === news.server && told.me === news.me && Boolean(told.known);

/**
 * What there is to tell after an answer, as events {key, kind, id, back}, and `told` with all else taken over that needs no
 * words. An event comes again with each answer until `settle` has noted that it was said.
 */
export function operationEvents(told, news) {
  const { now, me, revision } = news;
  const first = !isSame(told, news);
  // An answer from before the last one, which another window had.
  if (!first && revision < told.revision) return { told, events: [] };
  const events = [];
  const known = {};
  for (const operation of news.upcoming) {
    const { id, starts_at: start, mine } = operation;
    if (isOver(operation, now)) continue;
    const was = first ? undefined : told.known[id];
    if (was && operation.changes < was.changes && now - was.at < STALE) {
      known[id] = was;
      continue;
    }
    const add = (kind, ...about) => events.push({ key: [kind, id, ...about].join(":"), kind, id });
    if (!was && !first && operation.creator?.id !== me && !operation.cancelled_at && !mine) {
      add("new");
      continue;
    }
    let record = recordOf(operation, was, now);
    const coming = isComing(operation);
    known[id] = record;
    if (operation.cancelled_at) {
      if (was && !was.cancelled && coming) {
        add("cancelled");
        record.cancelled = false;
      }
      continue;
    }
    if (!first && coming && !(was && isComing(was)) && now - told.at < JUST_NOW) record = known[id] = withoutReminder(record, operation, now);
    if (was?.mine?.reserve && mine?.answer === "going" && !mine.reserve && mine.role && mine.role === was.mine.role) {
      add("up", mine.role);
      record.mine = was.mine;
    }
    // Whoever has answered for this time since then knows it. One that was moved back is at the time of the answer as well.
    const back = mine?.signed_for === start;
    if (was && was.start !== start && coming && !(back && was.mine?.signed !== start)) {
      add("moved", start);
      if (back) events.at(-1).back = true;
      record.start = was.start;
      continue; // That says when it is, too.
    }
    const due = reminderDue(operation, now);
    if (due && record[due] !== start) add(due, start);
  }
  return { told: { server: news.server, me, revision, at: now, known }, events };
}

/** Notes that an event was said. */
export function settle(told, { kind, id }, news) {
  const operation = news.upcoming.find((it) => it.id === id);
  const was = told.known[id];
  if (!operation) return told;
  let record = was ?? recordOf(operation, null, news.now);
  if (kind === "cancelled") record = { ...record, cancelled: true };
  if (kind === "up") record = { ...record, mine: recordOf(operation, null, news.now).mine };
  if (kind === "moved") record = { ...record, start: operation.starts_at };
  if (kind === "moved" || kind === "day" || kind === "soon") record = withoutReminder(record, operation, news.now);
  return { ...told, known: { ...told.known, [id]: record } };
}

/** Takes over what the player has just done themselves, which is no news. */
export function noteOwn(told, operation, news) {
  if (!isSame(told, news)) return told;
  const now = operation.now ?? news.now;
  return { ...told, known: { ...told.known, [operation.id]: withoutReminder(recordOf(operation, told.known[operation.id], now), operation, now) } };
}

/** Whether an event that was noted is still so, when it is shown again. */
export function stillHolds({ key, kind, id, back }, news) {
  const operation = news.upcoming.find((it) => it.id === id);
  if (!operation || isOver(operation, news.now)) return false;
  if (kind === "cancelled") return Boolean(operation.cancelled_at);
  if (operation.cancelled_at) return false;
  if (kind === "moved") return key.endsWith(":" + operation.starts_at) && (back || isMoved(operation)) && isComing(operation);
  if (kind === "up") return operation.mine?.answer === "going" && !operation.mine.reserve && key.endsWith(":" + operation.mine.role);
  return kind === "new" || key.endsWith(":" + operation.starts_at) && isComing(operation) && Boolean(reminderDue(operation, news.now));
}

/** An event in words, or "" if the operation isn't there any more. */
export function eventText({ kind, id, back }, news, now = news.now, zone) {
  const operation = news.upcoming.find((it) => it.id === id);
  if (!operation) return "";
  const { title, starts_at: start } = operation;
  const when = whenText(start, now, zone);
  switch (kind) {
    case "new": return "New operation: " + title + ", " + when + ".";
    case "moved": return back ? title + " was moved back. It is " + when + " after all." : title + " was moved. It is " + when + " now. Can you still come?";
    case "cancelled": return title + ", planned for " + when + ", is cancelled.";
    case "up": return "You have a place now: " + (roleName(operation, operation.mine?.role) ?? "going") + " in " + title + ", " + when + ".";
    case "day": return title + " is " + when + ", " + untilText(operation, now, zone) + ". " + mineText(operation);
    default: {
      const until = untilText(operation, now, zone);
      return title + " " + (until.startsWith("in ") ? "starts " + until + ", at " + timeText(start, zone) : until) + ". " + mineText(operation);
    }
  }
}

const ORDER = ["soon", "cancelled", "moved", "day", "up", "new"];
const SENTENCES = 3;

/** All there is to tell, in one message. After a long time away it still is a short one. */
export function eventsText(events, news, now = news.now, zone) {
  const fresh = events.filter(({ kind }) => kind === "new");
  const sorted = [...events].sort((a, b) => ORDER.indexOf(a.kind) - ORDER.indexOf(b.kind)).filter(({ kind }) => kind !== "new" || fresh.length === 1);
  const said = sorted.map((event) => eventText(event, news, now, zone)).filter(Boolean);
  if (fresh.length > 1) said.push("There are " + fresh.length + " new operations.");
  const rest = said.length - SENTENCES;
  return [...said.slice(0, SENTENCES), ...rest > 0 ? ["And " + plural(rest, "more change") + " to operations."] : []].map(capital).join(" ");
}

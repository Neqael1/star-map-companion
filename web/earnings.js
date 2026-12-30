// What the player has earned, as a list of {id, title, at, amount, source} kept newest first.
// `at` is Unix milliseconds; `source` is "game", "entered" or null when the amount is unknown.
// Everything here is pure; inputs are never changed.

export const MAX_ENTRIES = 500;
const MAX_AMOUNT = 1_000_000_000_000;
const HOUR = 3_600_000;
/** A quiet stretch longer than this starts a new session. */
export const SESSION_GAP = 2 * HOUR;
/** The shortest measured time an hourly rate is worked out from. */
export const RATE_WINDOW = 10 * 60_000;

const isAmount = (value) => Number.isSafeInteger(value) && value >= 0 && value <= MAX_AMOUNT;
const newestFirst = (entries) => entries.sort((a, b) => b.at - a.at).slice(0, MAX_ENTRIES);

/** The id a mission earns under, shared by every trip of a split contract and every part of a haul. */
export function earningId(mission) {
  return String(mission.log?.id ?? mission.contract ?? mission.part?.of ?? mission.id);
}

/**
 * Note a finished mission, or add better data to its entry. Call it once the whole contract is
 * done. What the player entered wins, here or as the mission's reward, since other spending can
 * change the balance that `earned` is read from. Then comes `earned`, then what was already
 * recorded. The first recorded time is kept.
 * A contract that ended without completing is ignored. `at` is required.
 */
export function recordCompleted(earnings, mission, { at, earned } = {}) {
  if (mission.log?.ended && mission.log.ended !== "complete") return [...earnings];
  const id = earningId(mission);
  const existing = earnings.find((entry) => entry.id === id);
  if (!existing && !Number.isFinite(at)) throw new TypeError("recordCompleted needs the time of completion.");
  let { amount = null, source = null } = existing ?? {};
  if (source !== "entered") {
    const known = isAmount(mission.reward);
    amount = known ? mission.reward : isAmount(earned) ? earned : amount;
    source = known ? "entered" : amount === null ? null : "game";
  }
  const whole = String(mission.title ?? "").replace(/ \(trip \d+ of \d+\)$/, "");
  const title = (mission.haul || mission.kept ? whole.replace(/ \(part \d+ of \d+\)$/, "") : whole) || existing?.title || "Mission";
  const entry = { id, title, at: existing?.at ?? at, amount, source };
  return newestFirst([entry, ...earnings.filter((other) => other.id !== id)]);
}

/** Set what the player says an entry paid; null clears it so that the game can fill it again. */
export function setAmount(earnings, id, amount) {
  if (amount !== null && !isAmount(amount)) return [...earnings];
  return earnings.map((entry) => entry.id === id ?
    { ...entry, amount, source: amount === null ? null : "entered" } : entry);
}

export function removeEntry(earnings, id) {
  return earnings.filter((entry) => entry.id !== id);
}

/**
 * Read a typed amount such as "1,250,000", "125k", "1.2m" or "90000 aUEC" as whole credits.
 * Returns null for anything else: negatives, misplaced commas, or a fraction of a credit.
 */
export function parseAmount(text) {
  const match = /^\s*(\d{1,3}(?:,\d{3})+|\d+)(?:\.(\d+))?\s*([km])?\s*(?:a?uec)?\s*$/i.exec(String(text ?? ""));
  if (!match) return null;
  const [, whole, fraction = "", suffix = ""] = match;
  const scale = { k: 1_000, m: 1_000_000 }[suffix.toLowerCase()] ?? 1;
  if (fraction.length > 6) return null;
  const parts = Number(fraction || 0) * scale / 10 ** fraction.length;
  const amount = Number(whole.replaceAll(",", "")) * scale + parts;
  return isAmount(amount) ? amount : null;
}

/** "1,250,000", or an empty string when the amount is unknown. The unit is left to the caller. */
export function formatAmount(amount) {
  return Number.isFinite(amount) ? String(Math.round(amount)).replace(/\B(?=(\d{3})+(?!\d))/g, ",") : "";
}

function totals(entries) {
  return {
    total: entries.reduce((sum, { amount }) => sum + (amount ?? 0), 0),
    count: entries.length,
  };
}

const sameDay = (a, b) => new Date(a).toDateString() === new Date(b).toDateString();

/**
 * Totals for the current session, today (local calendar day) and all time, each {total, count},
 * with `missing` counting entries without an amount and `perHour` for the session.
 *
 * A session is the latest chain of completions no more than `sessionGap` apart, and it is over
 * once that long has passed since the last one. The hourly rate measures from the first
 * completion to the latest: what the first one paid was worked for before the clock started, so
 * it is left out. It is null until that covers ten minutes and has something paid in it.
 */
export function summarize(earnings, { now, sessionGap = SESSION_GAP }) {
  const entries = [...new Map(earnings.map((entry) => [entry.id, entry])).values()]
    .sort((a, b) => b.at - a.at);
  const session = [];
  let later = now;
  for (const entry of entries) {
    if (later - entry.at > sessionGap) break;
    session.push(entry);
    later = entry.at;
  }
  const span = session.length ? session[0].at - session.at(-1).at : 0;
  const measured = totals(session.slice(0, -1)).total;
  return {
    session: totals(session),
    today: totals(entries.filter(({ at }) => sameDay(at, now))),
    all: totals(entries),
    missing: entries.filter(({ amount }) => amount == null).length,
    perHour: span >= RATE_WINDOW && measured > 0 ? Math.round(measured * HOUR / span) : null,
  };
}

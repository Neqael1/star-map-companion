// How hauls are told in words, for the app's Community window and for the web portal.
// The portal has its own copy of this file: run scripts/copy-community-panel.sh after changing it.

export const plural = (count, one, many = one + "s") => count + " " + (count === 1 ? one : many);
export const day = (time) => new Date(time).toLocaleDateString(undefined, { dateStyle: "medium" });

export function describeBoxes(boxes) {
  return boxes.map(({ size, count }) => count + " × " + size + " SCU").join(" + ");
}

/** How far the parts of a listed haul are, in words. */
export function countParts({ parts, free, picked_up: loaded, delivered, closed_at: closed, outcome }) {
  if (closed) return (outcome === "delivered" ? "Delivered " : "Cancelled ") + day(closed);
  const claimed = Math.max(0, parts - free - loaded - delivered);
  return plural(parts, "part") + ": " + [free && free + " free", claimed && claimed + " claimed", loaded && loaded + " on the way", delivered && delivered + " delivered"].filter(Boolean).join(", ");
}

export const scuText = (scu) => scu === null ? "Amount not known" : scu.toLocaleString("en-US") + " SCU";

export function cargoText({ cargo, boxes }) {
  const amounts = cargo.map(({ commodity, amount }) => amount === null ? commodity : amount.toLocaleString("en-US") + " SCU of " + commodity).join(", ");
  return amounts + (boxes.length ? (amounts ? " (" : "") + describeBoxes(boxes) + (amounts ? ")" : "") : "");
}

/** How far a part is: "free", "claimed", "picked_up" or "delivered". */
export function partProgress({ holder, claim, pickups, deliveries }) {
  if ([...pickups, ...deliveries].every(({ done }) => done)) return "delivered";
  if (!holder && !claim) return "free";
  return pickups.every(({ done }) => done) ? "picked_up" : "claimed";
}

/** What a part is doing, for its heading. */
export function partState(part, me) {
  const state = partProgress(part);
  if (state === "free") return "Free";
  const you = part.holder?.id === me;
  if (state === "delivered") return !part.holder ? "Delivered" : you ? "You delivered it" : "Delivered by " + part.holder.name;
  if (!part.holder) return "Claimed";
  return state === "picked_up" ? (you ? "You are" : part.holder.name + " is") + " on the way" : "Claimed by " + (you ? "you" : part.holder.name);
}

/** What somebody in a crew does: how it is sent, and in words. */
export const ROLES = [["flying", "Flying"], ["loading", "Loading"], ["escort", "Escort"]];
export const MAX_SEATS = 7;
export const roleText = (role) => ROLES.find(([id]) => id === role)?.[1] ?? "Crew";

/** Servers before 0.11.0 say nothing about crews. */
export const hasCrew = (part) => Array.isArray(part?.crew);
export const isCrew = (part, me) => Boolean(part?.crew?.some(({ id }) => id === me));
/** Seats that somebody can still take. */
export const openSeats = (part) => hasCrew(part) && part.holder && partProgress(part) !== "delivered" ? Math.max(0, (part.seats ?? 0) - part.crew.length) : 0;
export const seatsText = (count) => plural(count, "open seat");

/** Who flies along, or "" if nobody does: "You (loading), Mira (escort)". */
export function crewText(part, me) {
  const crew = [...part?.crew ?? []].sort((a, b) => (b.id === me) - (a.id === me));
  return crew.map(({ id, name, role }) => (id === me ? "You" : name) + " (" + roleText(role).toLowerCase() + ")").join(", ");
}

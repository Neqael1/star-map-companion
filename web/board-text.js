// What the status board says and in which order, without the page.

/**
 * What a player can press for their party. `tone` is how urgent it is, `said` is what the others are told at once, and
 * `own` is the same for the player themselves.
 * The server doesn't know this list, so a newer app may have more.
 */
export const STATES = [
  { id: "ready", name: "Ready", tone: "ok" },
  { id: "not-ready", name: "Not ready", tone: "calm" },
  { id: "need-help", name: "Need help", tone: "danger", said: "needs help", own: "you need help" },
  { id: "under-attack", name: "Under attack", tone: "danger", said: "is under attack", own: "you're under attack" },
  { id: "shields-down", name: "Shields down", tone: "warning" },
  { id: "damaged", name: "Badly damaged", tone: "warning" },
  { id: "out-of-ammo", name: "Out of ammo", tone: "warning" },
  { id: "repairing", name: "Repairing", tone: "calm" },
  { id: "retreating", name: "Retreating", tone: "warning" },
  { id: "downed", name: "Downed", tone: "danger", said: "is downed", own: "you're downed" },
];
const URGENCY = ["need-help", "downed", "under-attack", "shields-down", "damaged", "out-of-ammo", "retreating"];

/** One that this app doesn't know is no state. */
export const stateOf = (card) => STATES.find(({ id }) => id === card?.state) ?? null;

/**
 * Why what is shown may not be how it is now: {title, text}, or null. `from` is the time of the last news, `old` whether
 * they are too old, `failed` how often the app didn't answer since, and `ended` whether a phone's sharing is over.
 */
export function oldText({ from, old, failed, ended, news }, paired) {
  const app = paired ? "Your computer" : "The app";
  if (!news) return ended ? { title: "Phone sharing ended", text: "Open a new code from your computer." } : failed > 1 ? { title: app + " can't be reached", text: "Trying again…" } : null;
  if (old) {
    return { title: "Old values, from " + from, text: ended ? "Phone sharing ended. Open a new code from your computer." :
      failed ? app + " can't be reached. Trying again…" : "Asking " + (paired ? "your computer" : "the app") + "…" };
  }
  return news.community === "lost" && news.party ? { title: "No connection to the community", text: "This is how your party was last." } : null;
}

/** What stands in the place of the party when there is none. Without news from the community, it isn't known whether there is. */
export function partyMissing({ community }, paired) {
  if (community === "connecting") return "Connecting to the community…";
  if (community === "lost") return "No connection to the community. Your party shows here once it's back.";
  return "You aren't in a party. Start or join one " + (paired ? "in Community on your computer" : "in Community") + ", and its members show here.";
}

/** What didn't get to the party, of `change` with a ship, a state or both. `reason` is null if it isn't known whether it did. */
export function untoldText(change, reason) {
  const state = stateOf(change);
  const what = state ? state.own ? "that " + state.own : "“" + state.name + "”" : change.state === null ? "that you took it back" :
    change.ship ? "that you fly the " + change.ship.name : "that you fly no ship";
  return reason === null ? "There was no answer. It isn't known whether your party was told " + what + "." : "Your party wasn't told " + what + ". " + reason;
}

const WARNINGS = {
  missile: ["Missile incoming", "danger"],
  hit: ["Taking hits", "danger"],
  proximity: ["Too close to something", "warning"],
  power: ["Power problem", "warning"],
  weapons: ["Weapon problem", "warning"],
  thrusters: ["Thruster problem", "warning"],
  shields: ["Shield problem", "warning"],
  cooling: ["Cooling problem", "warning"],
  quantum: ["Quantum drive problem", "warning"],
  radar: ["Radar problem", "warning"],
};
const LOW = 25;
const VERY_LOW = 10;
const HULL_LOW = 35;
const HULL_WORN = 70;

const known = (value) => typeof value === "number" && Number.isFinite(value);
export const percent = (value) => known(value) ? value + "%" : "";

/** How full each side of the shield is. Without its sides, what is known of all of it stands for them. */
export const facesOf = (vehicle) => vehicle?.shields?.faces?.length ? vehicle.shields.faces : known(vehicle?.shields?.level) ? [vehicle.shields.level] : [];

/** A shield that is down while the ship is landed is only switched off. */
const downFaces = (vehicle) => vehicle?.landed ? [] : facesOf(vehicle).flatMap((face, index) => face === 0 ? [index] : []);

/** The names of a shield's sides, as many as it has. The game gives front and back first. */
export const sidesOf = (faces) => {
  if (!Array.isArray(faces) || !faces.length) return [];
  return { 1: ["Shield"], 2: ["Front", "Back"], 4: ["Front", "Back", "Left", "Right"] }[faces.length] ?? faces.map((_, index) => "Side " + (index + 1));
};

/** How the shield lies around the ship. What the game sends counts for more than what is known of the hull. */
export const layoutOf = (vehicle, hull) => ({ 1: "bubble", 2: "front-back", 4: "quadrant" })[facesOf(vehicle).length] ?? hull?.shield ?? null;

/** Every problem the panel's lights show, the urgent ones first: {id, text, tone}. */
export const warningsOf = (vehicle) => (vehicle?.warnings ?? []).filter((id) => Object.hasOwn(WARNINGS, id))
  .map((id) => ({ id, text: WARNINGS[id][0], tone: WARNINGS[id][1] }))
  .sort((a, b) => (b.tone === "danger") - (a.tone === "danger"));

export const levelTone = (value, low = LOW, worn = 50) => !known(value) ? "unknown" : value <= low ? "danger" : value <= worn ? "warning" : "ok";
export const hullTone = (health) => levelTone(health, HULL_LOW, HULL_WORN);

const clock = (seconds) => Math.floor(seconds / 60) + ":" + String(Math.floor(seconds % 60)).padStart(2, "0");

/** What the ship is doing, in a few words. */
export function flightText(vehicle) {
  if (!vehicle) return "";
  const { quantum, landed, mode } = vehicle;
  const to = quantum?.destination ? " to " + quantum.destination : "";
  if (quantum?.state === "traveling") return "Quantum travel" + to + (known(quantum.eta) ? ", " + clock(quantum.eta) + " left" : "");
  if (landed) return "Landed";
  if (quantum?.state === "aligning") return "Lining up for quantum travel" + to;
  const flying = { scm: "SCM mode", nav: "NAV mode", stealth: "Stealth mode" }[mode] ?? "";
  if (quantum?.state === "cooldown") return [flying, "quantum drive cooling down"].filter(Boolean).join(", ");
  return flying;
}

/** What is left aboard, as [name, value], without what the game doesn't tell. */
export const storesOf = (vehicle) => [
  ["Weapons ready", known(vehicle?.weapons?.ready) && known(vehicle.weapons.total) && vehicle.weapons.total > 0 ? vehicle.weapons.ready + " of " + vehicle.weapons.total : ""],
  ["Decoys", known(vehicle?.decoys) ? String(vehicle.decoys) : ""],
  ["Noise", known(vehicle?.noise) ? String(vehicle.noise) : ""],
].filter(([, value]) => value);

const SEATS = { pilot: "At the controls", gunner: "In a gunner's seat", crew: "In a crew seat" };

/** The player as [{name, value, text, tone}]. Food and drink only matter once they run low. */
export function bodyOf(player) {
  if (!player) return [];
  const rows = [
    { name: "Health", value: player.health, always: true },
    { name: "Oxygen", value: player.oxygen, always: true },
    { name: "Food", value: player.hunger },
    { name: "Water", value: player.thirst },
  ];
  return rows.filter(({ value, always }) => known(value) && (always || value <= LOW))
    .map(({ name, value }) => ({ name, value, text: percent(value), tone: levelTone(value, name === "Food" || name === "Water" ? VERY_LOW : LOW) }));
}

/** Whether the player is up, and where: {text, tone}. */
export function conditionOf(player) {
  if (player?.condition === "dead") return { text: "Dead", tone: "danger" };
  if (player?.condition === "downed") return { text: "Downed", tone: "danger" };
  // Without a seat, they may be on foot, or somewhere that the game doesn't tell.
  return { text: SEATS[player?.seat] ?? "", tone: "ok" };
}

/**
 * What stands in the place of the ship when there is none: {title, text, connect}, or null. `connect` is for the
 * computer, where the game can be connected.
 */
export function shipMissing({ game, me }, paired) {
  if (me?.vehicle) return null;
  if (game === "off") {
    return paired ? { title: "The game isn't connected", text: "Connect it on your computer, and your ship shows here.", connect: false }
      : { title: "The game isn't connected", text: "Connect it to see your ship, its shields and how you are doing.", connect: true };
  }
  if (game !== "live") return { title: "Waiting for the game", text: "Your ship shows here once you are in the game.", connect: false };
  const seat = me?.player?.seat;
  if (seat === "gunner" || seat === "crew") return { title: "You aren't at the controls", text: "The game only tells whoever flies the ship how it is doing.", connect: false };
  return { title: "You aren't flying", text: "The game only tells whoever flies the ship how it is doing. Take the controls, and it shows here.", connect: false };
}

/** What the game leaves out about a vehicle that it does tell of. */
export function untold(vehicle) {
  if (!vehicle || known(vehicle.health) || facesOf(vehicle).length) return "";
  return vehicle.kind === "ground" ? "At the moment, the game doesn't seem to say how ground vehicles are doing." : "The game doesn't tell how this one is doing.";
}

/** `at` is in Unix seconds, on the server's clock, which may differ a little from this one. */
export function sinceText(at, now) {
  if (!known(at)) return "";
  const minutes = Math.floor((now / 1000 - at) / 60);
  if (minutes < 1) return "just now";
  if (minutes < 60) return minutes + " min ago";
  const hours = Math.floor(minutes / 60);
  return hours < 24 ? hours + " h ago" : "over a day ago";
}

/** How a member is doing: {text, tone}, from their own vitals where there are some, or from what they pressed. */
export function memberState({ online, card, vitals }) {
  const condition = conditionOf(vitals?.player);
  if (condition.tone === "danger") return condition;
  const state = stateOf(card);
  if (state && (state.tone !== "ok" || !vitals?.vehicle)) return { text: state.name, tone: state.tone };
  if (vitals?.vehicle) {
    const [first] = warningsOf(vitals.vehicle);
    const tone = hullTone(vitals.vehicle.health);
    if (first) return { text: first.text, tone: first.tone };
    if (tone === "danger") return { text: "Badly damaged", tone };
    if (downFaces(vitals.vehicle).length) return { text: "Shields down", tone: "warning" };
    if (tone === "warning") return { text: "Damaged", tone };
  }
  if (state) return { text: state.name, tone: state.tone };
  return online ? { text: "", tone: "unknown" } : { text: "", tone: "offline" };
}

function urgency(member) {
  const { tone } = memberState(member);
  const at = URGENCY.indexOf(stateOf(member.card)?.id);
  if (tone === "danger") return at < 0 ? 2.5 : Math.min(at, 2);
  if (tone === "warning") return at < 0 ? 7.5 : at;
  return member.online ? 10 : 20;
}

/**
 * The others in the order of their tiles, by ID: those in trouble first, then by name. While somebody reads or presses
 * (`held`), everybody stays where they are in `shown`, and only who is new or gone changes that.
 */
export function tileOrder(members, shown = [], held = false) {
  const wanted = members.filter(({ me }) => !me)
    .sort((a, b) => urgency(a) - urgency(b) || (a.name ?? "").localeCompare(b.name ?? "") || (a.id < b.id ? -1 : 1)).map(({ id }) => id);
  if (!held) return wanted;
  const stay = shown.filter((id) => wanted.includes(id));
  return [...stay, ...wanted.filter((id) => !stay.includes(id))];
}

const AT_ONCE = 3;
const sentence = ({ name, card }) => name + " " + stateOf(card).said + ".";

/** Those who pressed that they need the others, in words. */
export function troubleText(members) {
  const all = members.filter(({ me, card }) => !me && stateOf(card)?.said).sort((a, b) => urgency(a) - urgency(b));
  if (!all.length) return "";
  return all.slice(0, AT_ONCE).map(sentence).join(" ") + (all.length > AT_ONCE ? " And " + (all.length - AT_ONCE) + " more." : "");
}

/** Which change of a member this is, to say it only once. Null if there is nothing to say. */
export const troubleKey = ({ id, me, card }) => !me && stateOf(card)?.said ? id + " " + card.state + " " + (card.at ?? "") : null;

/**
 * What is worth hearing about the player's own ship and body: {id, text, flashes}. Numbers that go up and down aren't.
 * A light that `flashes` goes on again for the same reason.
 */
export function alertsOf(me) {
  const vehicle = me?.vehicle;
  const alerts = warningsOf(vehicle).map(({ id, text }) => ({ id, text, flashes: true }));
  const faces = facesOf(vehicle);
  const down = downFaces(vehicle);
  const names = sidesOf(faces);
  if (down.length && down.length === faces.length) alerts.push({ id: "face", text: "Shields down" });
  else alerts.push(...down.map((index) => ({ id: "face" + index, text: names[index] + " shield down" })));
  if (hullTone(vehicle?.health) === "danger") alerts.push({ id: "hull", text: "Hull badly damaged" });
  const condition = conditionOf(me?.player);
  if (condition.tone === "danger") alerts.push({ id: condition.text, text: condition.text });
  if (known(me?.player?.oxygen) && me.player.oxygen <= LOW) alerts.push({ id: "oxygen", text: "Oxygen low" });
  return alerts;
}

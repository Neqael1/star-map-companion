// Who is online in the community and the player's party: a section of the Community window, and the count beside its button.
const OPEN_EVERY = 1000;
const PARTY_EVERY = 3000; // The map shows where its members are.
const CLOSED_EVERY = 10_000;
const NAMES_AGAIN = 20_000; // The members are read again for an unknown one, but not more often than this.
const LONG_LIST = 10;
const NEWS_AT_ONCE = 3;
const SETTLE = 3000; // For this long, the app may still tell of the party as it was before the player changed it.

/** When to ask the app for news again, or null while nobody can see it. */
export const pollDelay = ({ hidden, open, party = false }) => hidden ? null : open ? OPEN_EVERY : party ? PARTY_EVERY : CLOSED_EVERY;

/** Whether this version of the app keeps everything from the game to itself, whatever was chosen before. */
const sharingPaused = (news) => news?.share?.state === "paused";

/** Whether the player has to be able to see this, even without a connection: it is on, or was until just now. */
const sharingMatters = (news) => Boolean(news?.share?.on || news?.share?.lingering);

/** The window's sections, with the one for who is online first where the community has it. */
export const withOnline = (sections, news) => {
  if (!sections.length && sharingMatters(news)) return ["online", "account"];
  return news && sections.length ? ["online", ...sections] : sections;
};

export const countOnline = (number) => number + (number === 1 ? " member online" : " members online");

export const badgeText = (number) => number > 99 ? "99+" : String(number);

/** Who is online: the player first, then by name. A name is null until it has been read. */
export function onlineRows(news, accounts, self) {
  const known = new Map(accounts.map((account) => [account.id, account]));
  const inParty = new Map((news.party?.members ?? []).map((member) => [member.id, member]));
  return news.online.map((id) => {
    const account = known.get(id);
    const rank = account && (account.role === "owner" ? "Owner" : account.rank?.name ?? "Member");
    const you = id === self;
    return { id, you, name: account?.name ?? inParty.get(id)?.name ?? null, summary: [you && "You", rank, you && !news.visible && "appearing offline"].filter(Boolean).join(" · ") };
  }).sort((a, b) => b.you - a.you || (a.name === null) - (b.name === null) || (a.name ?? "").localeCompare(b.name ?? "") || (a.id < b.id ? -1 : 1));
}

/** What others changed about the party, in words. Who comes and goes online is shown, but not said each time. */
export function partyNews(before, after, self) {
  if (!before) return "";
  if (!after) return "You are no longer in the party.";
  const has = (party, id) => party.members.some((member) => member.id === id);
  const said = [
    ...after.members.filter(({ id }) => id !== self && !has(before, id)).map(({ name }) => name + " joined the party."),
    ...before.members.filter(({ id }) => id !== self && !has(after, id)).map(({ name }) => name + " is no longer in the party."),
  ];
  if (after.leader !== before.leader) {
    said.push(after.leader === self ? "You lead the party now." : (after.members.find(({ id }) => id === after.leader)?.name ?? "Somebody else") + " leads the party now.");
  }
  if (after.code !== before.code) said.push("The party has a new code.");
  said.push(...squadNews(before, after, self));
  return said.join(" ");
}

/** Whether a party can be the one that the server answered with, which may have changed again since. */
const isSince = (party, answered) => answered ? party?.code === answered.code && (answered.hauls ?? []).every((id) => party.hauls?.includes(id)) : !party;

/** The hauls that the player's party has just become the one for. Whoever leads it did that, and knows. */
export function newHauls(before, after, self) {
  if (!Array.isArray(before?.hauls) || !Array.isArray(after?.hauls) || after.leader === self) return [];
  // Without the code or the leader in common it is another party, which the player has joined.
  if (before.code !== after.code && before.leader !== after.leader) return [];
  return after.hauls.filter((id) => !before.hauls.includes(id));
}

/** The squads that are new, renamed or gone, and what others changed about the player's own. */
function squadNews(before, after, self) {
  const squads = (party) => new Map((party.squads ?? []).map((squad) => [squad.id, squad]));
  const [old, now] = [squads(before), squads(after)];
  const own = (party, known) => known.get(party.members.find(({ id }) => id === self)?.squad);
  const [was, is] = [own(before, old), own(after, now)];
  const said = [
    ...[...now.values()].filter(({ id }) => !old.has(id)).map(({ name }) => "There is a new squad, " + name + "."),
    ...[...now.values()].filter(({ id, name }) => old.has(id) && old.get(id).name !== name).map(({ id, name }) => "The squad " + old.get(id).name + " is called " + name + " now."),
    ...[...old.values()].filter(({ id }) => !now.has(id)).map(({ name }) => "The squad " + name + " is gone."),
  ];
  if (was?.id !== is?.id) said.push(is ? "You are in the squad " + is.name + " now." : "You are in no squad now.");
  const [led, leads] = [was?.lead === self && was?.id === is?.id, is?.lead === self];
  if (is && leads !== led) said.push(leads ? "You lead " + is.name + " now." : "You don't lead " + is.name + " any more.");
  return said;
}

/** A ship and a place in words, or nothing if neither is known. `locate` finds the place on the map, or null. */
export function statusText(status, locate) {
  if (!status) return "";
  const ship = status.ship ? status.ship.name || status.ship.class.replaceAll("_", " ") : "";
  const known = locate(status.place);
  const place = known?.name ?? status.place.at(-1);
  if (!place) return ship;
  // The outermost name is the system.
  const at = (known || status.place.length > 1 ? "at " : "in ") + place;
  return ship ? ship + ", " + at : at[0].toUpperCase() + at.slice(1);
}

/** Whether the player's ship and location are being shared right now. `own` is what the server shows of the player. */
export function shareText({ on, state, lingering = false, elsewhere = false }, own, connected, locate) {
  if (state === "paused") {
    return "Sharing your ship and location is switched off for now, until RSI confirms that players may share game telemetry with each other.";
  }
  const seen = connected ? statusText(own, locate) : "";
  if (elsewhere && (!on || state === "no_game")) {
    return "This computer shares nothing right now, but another sign-in of yours does, such as on another computer. Your party sees: " + (seen || "neither ship nor location") + ".";
  }
  if (!on) {
    if (seen) return "Off on this computer, but your party still sees: " + seen + ".";
    if (lingering) return "Off on this computer, but your party may still see your ship and location for up to 3 more minutes.";
    return connected ? "Your party doesn't see your ship or location." : "This computer doesn't share your ship or location.";
  }
  if (state === "unsupported") return "This community's server doesn't have this yet, so your party sees neither.";
  if (!connected) return "There is no connection to the community. Your party stops seeing your ship and location within 3 minutes of losing it. Trying again…";
  if (state === "no_party") return "You're not in a party, so nobody sees them. The members of the next one will.";
  if (state === "no_game") return own ? "The game isn't connected any more. Your party still sees: " + (seen || "neither ship nor location") + "." : "Connect the game to share. Until then, your party sees nothing.";
  if (state !== "sharing") return seen ? "Your party sees: " + seen + ". Trying to update it…" : "Your party doesn't see them yet. Trying…";
  if (!own) return "Your party doesn't see them yet. Trying…";
  return seen ? "Your party sees: " + seen + "." : "The game doesn't say which ship you're in or where you are, so your party sees neither.";
}

/** The party's members by squad, and last those without one. Without squads there is one group. */
export function squadGroups(party) {
  const squads = party.squads ?? [];
  const without = party.members.filter(({ squad }) => !squads.some(({ id }) => id === squad));
  return [
    ...squads.map((squad) => ({ squad, members: party.members.filter((member) => member.squad === squad.id) })),
    ...without.length || !squads.length ? [{ squad: null, members: without }] : [],
  ];
}

/** The other members whose place is on the map. The player has a marker of their own there. */
export const membersOnMap = (party, self, locate) => (party?.members ?? []).flatMap(({ id, name, status }) => {
  const location = id !== self && status && locate(status.place);
  return location ? [{ name, location: location.id }] : [];
});

/**
 * `call(path, method, body)` asks the app and throws what to say. `changed` is told when the section comes or
 * goes, and `settled` follows a redraw that may have taken the keyboard's place away. `locate(names)` finds a
 * place on the map, `showPlace(id)` shows it there, `onMap(members)` is told who is where, and `connectGame`
 * leads to the game connection. `haulTitle(id)` is what a haul is called, if that is known, `lookForHauls` asks for the
 * news of hauls, `openHaul(id)` shows one, and `heard` is told after every answer. `announce(news)` says something outside
 * the window, see createNewsQueue.
 */
export function createCommunityLive({ root, opener, call, changed, settled, locate, showPlace, onMap, connectGame, haulTitle, lookForHauls, openHaul, heard: tellOthers, announce }) {
  const $ = (id) => root.querySelector("#" + id);
  const badge = opener.querySelector(".badge");
  let news = null; // The last answer. Null when signed out, or when the community has nothing of the kind.
  let heard = null; // The last one that came over a working connection, to tell what is new.
  let missed = ""; // What happened to the party while the open window showed something else.
  let answered = null; // {party, until} of the answer to what the player did last.
  let held = []; // The hauls it is for since then, which is also said when the window closes.
  let account = null;
  let who = null;
  let open = false; // The window, whichever section it shows.
  let shown = false;
  let accounts = null;
  let readAt = -Infinity;
  let namesFailed = false;
  let whole = false; // A long list is shown to its end.
  let asking = null; // The one question that is open, such as "remove:<id>".
  let naming = null; // What the open form names: "new", or a squad's ID.
  let working = false;
  let stopFailed = null; // What was said when the server couldn't be told to stop showing the ship and place.
  let count = 0; // Goes up with everything that is asked of the app, to tell which answer knows of what.
  let asOf = 0; // What `count` was when the news on show was asked for.
  let latest = 0; // Only the newest answer is shown, so a slow one can't undo an action.
  let timer;
  const drawn = new Map();

  const say = (id, text) => {
    // Unchanged text stays put, so a screen reader doesn't repeat it.
    if ($(id).textContent !== text) $(id).textContent = text;
  };
  const tell = (text) => say("community-live-status", text);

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
    node.addEventListener("click", onClick);
    return node;
  }

  const keyed = (key) => root.querySelector('[data-key="' + CSS.escape(key) + '"]');

  /** Rebuilds a list only when what it shows has changed, and keeps the keyboard's place in it. */
  function put(id, shows, nodes) {
    const signature = JSON.stringify(shows);
    if (drawn.get(id) === signature) return;
    drawn.set(id, signature);
    const list = $(id);
    const inside = list.contains(document.activeElement);
    const key = inside ? document.activeElement.dataset.key : null;
    list.replaceChildren(...nodes());
    if (!inside) return;
    // Whoever had the focus may be gone, and the list's heading is still near.
    const next = key && keyed(key) || $(list.getAttribute("aria-labelledby"));
    next.focus({ preventScroll: true });
  }

  function row(title, summary) {
    const item = element("li");
    const text = element("div");
    text.append(element("p", title));
    if (summary) text.append(element("p", summary, "note"));
    item.append(text);
    return item;
  }

  function question(key, text, answer, work) {
    const box = element("div", undefined, "community-confirm");
    box.setAttribute("role", "group");
    box.setAttribute("aria-label", text);
    const answers = element("div", undefined, "community-row-actions");
    if (answer) answers.append(button(answer, "button primary", "yes:" + key, work));
    answers.append(
      button("Cancel", "button", "no:" + key, () => {
        asking = null;
        draw();
        // It may have been asked from a member's other choices, which are closed now.
        (keyed(key) ?? keyed("move:" + key.split(":")[1]))?.focus();
      }),
    );
    box.append(element("p", text), answers);
    return box;
  }

  const leads = (party) => Boolean(party && account) && party.leader === account.id;
  const partyTitle = () => $("community-party-title");

  /** Whether the open question can still be answered. */
  function stands(party) {
    const [kind, id] = asking.split(":");
    if (kind === "delete") return leads(party) && Boolean(party.squads?.some((squad) => squad.id === id));
    if (!party?.members.some((member) => member.id === id)) return false;
    return kind === "move" ? party.squads?.length > 0 && (leads(party) || id === account?.id) : leads(party);
  }

  function ask(key) {
    asking = key;
    tell("");
    draw();
    // The answer that changes nothing.
    keyed("no:" + key)?.focus();
  }

  /** What can be done with this member: the squads to choose from, and what else the leader can do. */
  function memberChoices(member, party, others) {
    const you = member.id === account?.id;
    const box = question(asking, you ? "You" : member.name);
    const choices = [...party.squads, { id: null, name: "No squad" }].filter(({ id }) => id !== (member.squad ?? null));
    const squads = element("div", undefined, "community-row-actions");
    const label = element("span", "Move to squad", "note");
    squads.append(label, ...choices.map(({ id, name }) => button(name, "button", "to:" + id + ":" + member.id, () => {
      void act(() => call("/party/members/" + encodeURIComponent(member.id) + "/squad", "PUT", { squad: id }),
        () => (you ? "You are" : member.name + " is") + (id ? " in " + name + " now." : " in no squad now."),
        () => keyed("move:" + member.id) ?? partyTitle());
    }, id ? "Move " + (you ? "yourself" : member.name) + " to the squad " + name : "Take " + (you ? "yourself" : member.name) + " out of the squad")));
    box.lastChild.before(squads);
    box.lastChild.prepend(...others);
    return box;
  }

  function leadButton(member, squad) {
    const you = member.id === account?.id;
    const ends = squad.lead === member.id;
    const whom = you ? "yourself" : member.name;
    return button(ends ? "End squad lead" : "Make squad lead", "button", "squadlead:" + member.id, () => {
      void act(() => call("/party/squads/" + encodeURIComponent(squad.id), "PUT", { lead: ends ? null : member.id }),
        () => (ends ? "Nobody leads " : you ? "You lead " : member.name + " leads ") + squad.name + " now.",
        () => keyed("move:" + member.id) ?? partyTitle());
    }, ends ? "Don't have " + whom + " lead " + squad.name + " any more" : "Make " + whom + " the lead of " + squad.name);
  }

  function memberRow(member, party) {
    const you = member.id === account?.id;
    const squad = party.squads?.find(({ id }) => id === member.squad);
    const item = row(member.name, [you && "You", member.id === party.leader && "Leader", squad?.lead === member.id && "Squad lead", !member.online && "Offline"].filter(Boolean).join(" · "));
    const status = element("p", "", "community-whereabouts");
    status.dataset.status = member.id;
    item.firstChild.append(status);
    const questions = you || !leads(party) ? [] : [
      ["lead", "Make leader", "Make " + member.name + " the leader", "Make " + member.name + " the leader? You stay in the party, but only they can remove people or give the lead back.", "Make leader",
        () => act(() => call("/party/leader", "PUT", { id: member.id }), () => member.name + " leads the party now.")],
      ["remove", "Remove", "Remove " + member.name + " from the party", "Remove " + member.name + " from the party? The party gets a new code, so they can't come back with the old one.", "Remove",
        () => act(() => call("/party/members/" + encodeURIComponent(member.id), "DELETE"), () => member.name + " was removed. The party has a new code.")],
    ];
    const open = questions.find(([kind]) => asking === kind + ":" + member.id);
    if (open) {
      const [, , , text, answer, work] = open;
      item.append(question(asking, text, answer, work));
      return item;
    }
    const asks = (className) => questions.map(([kind, label, name]) => {
      const key = kind + ":" + member.id;
      return button(label, className, key, () => ask(key), name);
    });
    const move = "move:" + member.id;
    if (asking === move) {
      item.append(memberChoices(member, party, [...squad && leads(party) ? [leadButton(member, squad)] : [], ...asks("button")]));
      return item;
    }
    const controls = element("div", undefined, "community-controls");
    if (!you && party.squads && !sharingPaused(news)) {
      const show = button("Show on map", "button quiet", "map:" + member.id, () => {
        const status = news?.party?.members.find(({ id }) => id === member.id)?.status;
        const place = status && locate(status.place);
        if (place) showPlace(place.id);
        else tell("It isn't known where " + member.name + " is right now.");
      }, "Show " + member.name + " on the map");
      show.hidden = true; // Until it is known where they are.
      controls.append(show);
    }
    // With squads there is more to choose, so it is behind one button.
    if (!party.squads?.length) controls.append(...asks("button quiet"));
    else if (you) controls.append(button(squad ? "Change squad" : "Choose squad", "button quiet", move, () => ask(move)));
    else if (leads(party)) controls.append(button("Manage", "button quiet", move, () => ask(move), "Manage " + member.name));
    if (controls.children.length) item.append(controls);
    return item;
  }

  function deleteSquad(squad) {
    void act(() => call("/party/squads/" + encodeURIComponent(squad.id), "DELETE"), () => "The squad " + squad.name + " was deleted.", () => $("community-squad-new"));
  }

  function squadHead({ squad, members }, party, title) {
    const head = element("div", undefined, "community-squad-head");
    const text = element("div");
    const heading = element("h4", squad?.name ?? "Without a squad");
    heading.id = title;
    text.append(heading);
    head.append(text);
    if (!squad) return head;
    const lead = members.find(({ id }) => id === squad.lead);
    text.append(element("p", !members.length ? "Nobody is in it yet." : members.length + (members.length === 1 ? " member" : " members") + (lead ? ", led by " + lead.name : ""), "note"));
    if (!leads(party)) return head;
    const key = "delete:" + squad.id;
    if (asking === key) {
      head.append(question(key, "Delete the squad " + squad.name + "? Its members stay in the party.", "Delete", () => deleteSquad(squad)));
      return head;
    }
    const controls = element("div", undefined, "community-controls");
    controls.append(
      button("Rename", "button quiet", "rename:" + squad.id, () => openNaming(squad.id), "Rename the squad " + squad.name),
      button("Delete", "button quiet", key, () => members.length ? ask(key) : deleteSquad(squad), "Delete the squad " + squad.name),
    );
    head.append(controls);
    return head;
  }

  function memberGroups(party) {
    return squadGroups(party).map((group, index) => {
      const list = element("ul", undefined, "community-list");
      list.append(...group.members.map((member) => memberRow(member, party)));
      const title = party.squads?.length ? "community-squad-" + index : "community-party-title";
      list.setAttribute("aria-labelledby", title);
      if (!party.squads?.length) return list;
      const box = element("div", undefined, "community-squad");
      box.append(squadHead(group, party, title));
      if (group.members.length) box.append(list);
      return box;
    });
  }

  /** Changes often, so it neither rebuilds the list under the pointer nor is said each time. */
  function drawWhereabouts(party) {
    for (const { id, status } of party?.members ?? []) {
      const line = root.querySelector('[data-status="' + CSS.escape(id) + '"]');
      const text = status ? statusText(status, locate) || "Neither ship nor location known" : "";
      if (line.textContent !== text) line.textContent = text;
      const show = keyed("map:" + id);
      // It stays for as long as somebody is on it, or the keyboard would lose its place.
      if (show) show.hidden = !(status && locate(status.place)) && show !== document.activeElement;
    }
  }

  function drawShare() {
    const { connected, party, share, me } = news;
    // Whoever has it on can always switch it off.
    $("community-share").hidden = !party?.squads && !sharingMatters(news);
    $("community-share-on").checked = sharing.position(share.on);
    $("community-share-on").parentElement.hidden = $("community-share-note").hidden = sharingPaused(news);
    const own = party?.members.find(({ id }) => id === me)?.status;
    say("community-share-state", shareText(share, own, connected, locate));
    if (stopFailed && asOf > stopFailed.count && !share.lingering) {
      // It said that they may still see it, which isn't so any more.
      if ($("community-live-status").textContent === stopFailed.text) tell(shareText(share, own, connected, locate));
      stopFailed = null;
    }
    $("community-share-connect").hidden = !connected || share.state !== "no_game";
  }

  function drawNaming(party) {
    const may = leads(party) && Boolean(party.squads);
    if (!may || naming && naming !== "new" && !party.squads.some(({ id }) => id === naming)) naming = null;
    $("community-squad-form").hidden = !naming;
    $("community-squad-new").hidden = !may || naming === "new";
  }

  function openNaming(what) {
    const squad = news.party.squads.find(({ id }) => id === what);
    naming = what;
    asking = null;
    tell("");
    say("community-squad-label", squad ? "New name for " + squad.name : "Name of the new squad");
    say("community-squad-save", squad ? "Rename" : "Make squad");
    const field = $("community-squad-name");
    field.value = squad?.name ?? "";
    field.removeAttribute("aria-invalid");
    draw();
    field.focus();
    field.select();
  }

  function drawBadge() {
    const number = news?.online.length ?? 0;
    badge.hidden = !number;
    if (badge.textContent !== badgeText(number)) badge.textContent = badgeText(number);
    const label = number ? "Community, " + countOnline(number) : "Community";
    if (opener.getAttribute("aria-label") !== label) {
      opener.setAttribute("aria-label", label);
      opener.title = label;
    }
  }

  function draw() {
    drawBadge();
    onMap(membersOnMap(news?.party, news?.me, locate));
    root.hidden = !shown || !news;
    if (root.hidden) return;
    const { connected, online, visible, party } = news;
    say("community-online-count", connected ? countOnline(online.length) : visible === null ? "There is no connection. Trying again…" : "The connection was lost. Reconnecting…");
    const rows = onlineRows(news, accounts ?? [], account?.id);
    const cut = !whole && rows.length > LONG_LIST;
    put("community-online-list", [rows, whole, namesFailed, accounts === null], () => {
      if (!accounts) return rows.length ? [element("li", namesFailed ? "The names couldn't be loaded." : "Loading…", "note")] : [];
      return (cut ? rows.slice(0, LONG_LIST) : rows).map(({ name, summary }) => row(name ?? "A new member", summary));
    });
    $("community-online-all").hidden = !accounts || rows.length <= LONG_LIST;
    say("community-online-all", whole ? "Show fewer" : "Show all " + rows.length);
    $("community-appear-offline").checked = hiding.position(!visible);
    // It isn't known before the server has said anything.
    $("community-appear-offline").parentElement.hidden = $("community-appear-offline-note").hidden = visible === null;

    // Without a connection it isn't known whether there still is a party.
    $("community-party-section").hidden = !connected && !party && !sharingMatters(news);
    $("community-party-none").hidden = Boolean(party) || !connected;
    $("community-party").hidden = $("community-party-team").hidden = !party;
    drawShare();
    drawNaming(party);
    if (asking && !stands(party)) asking = null;
    say("community-party-code", party?.code ?? "");
    const flown = (party?.hauls ?? []).map((id) => [id, haulTitle(id) ?? "a haul"]);
    $("community-party-hauls").hidden = !flown.length;
    put("community-party-hauls", flown, () => flown.length ? [
      element("span", "This party is for", "note"),
      ...flown.map(([id, title]) => button(title, "community-haul-open", "haul:" + id, () => openHaul(id), "Show the haul " + title)),
    ] : []);
    const still = party && { ...party, members: party.members.map(({ status, ...member }) => member) };
    put("community-party-members", [still, asking, account?.id, sharingPaused(news)], () => party ? memberGroups(party) : []);
    drawWhereabouts(party);
  }

  /** `asked` is what `count` was then. `quiet` when the player did it, who is told in other words. */
  function take(next, asked, quiet = false) {
    const place = () => Boolean(news) + sharingMatters(news); // Whether the window has a section for this.
    const was = place();
    // A slow action's answer may have been asked for before the switches were used.
    news = next && news && asked < asOf ? { ...next, share: news.share, visible: news.visible } : next;
    // Nothing may be said or asked because of a state from before the player's own doing.
    if (answered && Date.now() > answered.until) answered = null;
    if (answered && news?.connected) {
      if (isSince(news.party, answered.party)) answered = null;
      else news = { ...news, party: answered.party };
    }
    // An older app of somebody else may still tell where they are, which isn't shown either.
    if (sharingPaused(news) && news.party) news = { ...news, party: { ...news.party, members: news.party.members.map(({ status, ...member }) => member) } };
    asOf = Math.max(asOf, asked);
    for (const it of [sharing, hiding]) it.heard();
    if (news?.connected) {
      const said = heard && !quiet ? partyNews(heard.party, news.party, account?.id) : "";
      const hauls = heard && !quiet ? newHauls(heard.party, news.party, news.me) : [];
      heard = news;
      if (said && shown) tell(said);
      else if (said && open) missed = said;
      if (hauls.length) void tellHauls(hauls, said);
    } else if (!news) heard = null;
    const focused = root.contains(document.activeElement) ? document.activeElement : null;
    if (was !== place()) changed();
    draw();
    tellOthers();
    void readNames();
    // Only when this took the control away: a player who is reading isn't moved every second. One that was
    // drawn anew has the keyboard's place already.
    const now = document.activeElement;
    if (!focused || root.contains(now) && now.getClientRects().length) return;
    if ($("community-party-title").getClientRects().length) $("community-party-title").focus();
    else settled();
  }

  const flownText = (ids) => {
    const names = ids.slice(0, NEWS_AT_ONCE).map((id) => haulTitle(id) ?? "a haul");
    if (ids.length > names.length) names.push(ids.length - names.length + " more");
    return "The party is for " + (names.length > 1 ? names.slice(0, -1).join(", ") + " and " : "") + names.at(-1) + " now. Whoever has a part of " + (ids.length > 1 ? "them" : "it") + " can join.";
  };
  /** Those that the player's party is still for. */
  const stillFlown = (ids) => ids.filter((id) => news?.party?.hauls?.includes(id));

  /** Told once, wherever the player is. `said` is what else is new. */
  async function tellHauls(ids, said) {
    const whose = who;
    // One that was only just posted has no name yet.
    if (ids.some((id) => !haulTitle(id))) await lookForHauls();
    if (whose !== who) return;
    if (open && !shown) held = [...new Set([...held, ...ids])];
    else if (shown) {
      const text = stillFlown(ids).length ? flownText(stillFlown(ids)) : "";
      if (text) tell(said && $("community-live-status").textContent === said ? said + " " + text : text);
    } else announceHauls(ids);
  }

  function announceHauls(ids) {
    const whose = who;
    announce({ text: flownText(ids), holds: () => whose === who && stillFlown(ids).length > 0, work: () => openHaul(ids[0]), label: "Show haul" });
  }

  async function readNames() {
    if (!shown || !news || Date.now() - readAt < NAMES_AGAIN) return;
    const known = new Set(accounts?.map(({ id }) => id));
    if (accounts && news.online.every((id) => known.has(id))) return;
    readAt = Date.now();
    const whose = who;
    try {
      const answer = await call("/accounts");
      if (whose !== who) return;
      accounts = answer.accounts;
      namesFailed = false;
    } catch {
      if (whose !== who) return;
      namesFailed = true;
    }
    draw();
  }

  async function poll() {
    clearTimeout(timer);
    if (document.hidden) return;
    const request = ++latest;
    const asked = ++count;
    let next = null; // Without the app itself there is nothing to show either.
    try {
      next = await call("/live");
    } catch { /* The rest of the page says when the app is gone. */ }
    if (request !== latest) return;
    // While an action runs, what changes is likely to be its doing.
    take(next, asked, working);
    schedule();
  }

  function schedule() {
    clearTimeout(timer);
    const delay = pollDelay({ hidden: document.hidden, open, party: Boolean(news?.party?.squads) });
    if (delay !== null) timer = setTimeout(poll, delay);
  }

  /** Have something changed and take over the answer, which is the news as it is then. `then` follows if that still matters. */
  async function change(work, then) {
    working = true;
    latest += 1; // An answer from before would undo it.
    schedule();
    root.setAttribute("aria-busy", "true");
    const whose = who;
    const asked = ++count;
    let failed = true;
    try {
      const next = await work();
      latest += 1; // So would one that is still on its way now.
      failed = false;
      if (whose === who) {
        asking = null;
        working = false;
        answered = null;
        take(next, asked, true);
        answered = { party: next.party, until: Date.now() + SETTLE };
        then();
      }
    } finally {
      working = false;
      root.removeAttribute("aria-busy");
      draw();
      // Part of it may have been done all the same.
      if (failed) void poll();
      else schedule();
    }
  }

  /** One action at a time. `done` returns what to say. */
  async function act(work, done, focus = () => $("community-party-title")) {
    if (working) return;
    tell("");
    const whose = who;
    try {
      await change(work, () => {
        tell(done());
        if (shown) focus()?.focus();
      });
    } catch (error) {
      if (whose === who) tell(error.message);
    }
  }

  /**
   * Start the party for a haul or join it, for the section that shows the haul. `expect` is which of the two the player
   * agreed to, "start" or "join". Returns {party, me} from the answer, and in `more` what to say about sharing.
   */
  async function forHaul(id, expect) {
    if (working) throw new Error("Your party is just being changed. Try again in a moment.");
    let answer;
    await change(async () => answer = await call("/hauls/" + encodeURIComponent(id) + "/party", "POST", { expect }), () => {});
    return { party: answer?.party ?? null, me: answer?.me, more: sharedToo() };
  }

  /**
   * A switch that neither waits for another action nor is undone by one: what the player chose last counts, and
   * stays on show until an answer knows of it. `urgent` is the position that is sent at once, even while the
   * other one is still on its way.
   */
  function keepSwitch(id, { urgent, send, done, failed = () => {} }) {
    let chosen = null;
    let sent = null;
    let open = 0;
    let crossed = false; // Two were on their way together, so it isn't known which came last.
    let settled = 0;
    let turn = 0; // Another sign-in has nothing to do with what was chosen before.

    async function go() {
      const position = sent = chosen;
      const mine = turn;
      open += 1;
      if (open > 1) crossed = true;
      let problem = null;
      try {
        await send(position);
      } catch (error) {
        problem = error.message;
      }
      if (mine !== turn) return;
      open -= 1;
      if (open) return;
      if (crossed || chosen !== sent) {
        crossed = false;
        void go();
        return;
      }
      settled = ++count;
      if (problem !== null) failed(position, problem);
      tell(problem ?? done(position));
      latest += 1; // An answer from before doesn't know of this.
      void poll();
    }

    $(id).addEventListener("change", (event) => {
      chosen = event.target.checked;
      tell("");
      if (!open || chosen === urgent) void go();
    });
    return {
      position: (known) => chosen ?? known,
      heard() {
        if (!open && asOf > settled) chosen = null;
      },
      forget() {
        turn += 1;
        chosen = null;
        open = 0;
        crossed = false;
      },
    };
  }

  /** `identity` tells one sign-in from another, and is null while there is none or the community is out of reach. */
  function show(next) {
    account = next.account;
    if (next.identity && next.identity !== who) {
      who = next.identity;
      accounts = asking = naming = heard = answered = null;
      readAt = -Infinity;
      namesFailed = whole = false;
      missed = "";
      held = [];
      stopFailed = null;
      sharing.forget();
      hiding.forget();
      tell("");
    }
    if (next.open !== open) {
      open = next.open;
      missed = "";
      if (!open && held.length) announceHauls(held);
      if (!open) held = [];
      void poll();
    }
    if (next.shown !== shown) {
      shown = next.shown;
      asking = naming = null;
      whole = false;
      // Names and ranks may have changed since.
      readAt = -Infinity;
      if (shown) accounts = null;
      tell(shown ? [missed, stillFlown(held).length && flownText(stillFlown(held))].filter(Boolean).join(" ") : "");
      missed = "";
      if (shown) held = [];
    }
    draw();
    void readNames();
  }

  /** The switch may have been on since the last party. */
  const sharedToo = () => news?.share?.on && news.party?.squads ? " Its members see your ship and location while you play." : "";

  const sharing = keepSwitch("community-share-on", {
    urgent: false,
    send(on) {
      stopFailed = null;
      return call("/live/share", "PUT", { on });
    },
    done: (on) => on ? "Sharing is on." : "Sharing is off on this computer.",
    failed(on, text) {
      if (!on) stopFailed = { text, count };
    },
  });
  const hiding = keepSwitch("community-appear-offline", {
    urgent: true,
    send: (hidden) => call("/live/visible", "PUT", { visible: !hidden }),
    done: (hidden) => hidden ? "You appear offline." : "Others can see when you're online.",
  });
  $("community-share-connect").addEventListener("click", () => connectGame());
  $("community-squad-new").addEventListener("click", () => openNaming("new"));
  $("community-squad-cancel").addEventListener("click", () => {
    const back = "rename:" + naming;
    naming = null;
    draw();
    (keyed(back) ?? $("community-squad-new")).focus();
  });
  $("community-squad-name").addEventListener("input", (event) => event.target.removeAttribute("aria-invalid"));
  $("community-squad-form").addEventListener("submit", (event) => {
    event.preventDefault();
    const field = $("community-squad-name");
    const name = field.value.trim();
    if (!name) {
      field.setAttribute("aria-invalid", "true");
      tell("Type a name for the squad first.");
      field.focus();
      return;
    }
    const id = naming === "new" ? null : naming;
    void act(() => id ? call("/party/squads/" + encodeURIComponent(id), "PUT", { name }) : call("/party/squads", "POST", { name }), () => {
      naming = null;
      draw();
      return id ? "The squad is called " + name + " now." : "The squad " + name + " was made.";
    }, () => id && keyed("rename:" + id) || $("community-squad-new"));
  });
  $("community-online-all").addEventListener("click", () => {
    whole = !whole;
    draw();
  });
  $("community-party-start").addEventListener("click", () => {
    void act(() => call("/party", "POST", {}), () => "Party started. Give the code to those who should join." + sharedToo(), () => $("community-party-copy"));
  });
  $("community-party-form").addEventListener("submit", (event) => {
    event.preventDefault();
    const field = $("community-party-field");
    const code = field.value.trim();
    if (!code) {
      field.setAttribute("aria-invalid", "true");
      tell("Type the party's code first.");
      field.focus();
      return;
    }
    void act(() => call("/party/join", "POST", { code }), () => {
      field.value = "";
      return "You joined the party." + sharedToo();
    });
  });
  $("community-party-field").addEventListener("input", (event) => event.target.removeAttribute("aria-invalid"));
  $("community-party-copy").addEventListener("click", async () => {
    const code = $("community-party-code");
    try {
      await navigator.clipboard.writeText(code.textContent);
      tell("Party code copied.");
    } catch {
      getSelection().selectAllChildren(code);
      tell("Copying isn't available. The code is selected, so copy it yourself.");
    }
  });
  $("community-party-leave").addEventListener("click", () => void act(() => call("/party", "DELETE"), () => "You left the party."));
  document.addEventListener("visibilitychange", () => void poll());
  void poll();

  return {
    show, news: () => news, forHaul,
    /** Ask for the news now. */
    look: () => poll(),
    /** Now, to tell with knows() whether the news on show was asked for after it. */
    mark: () => count,
    knows: (mark) => asOf > mark,
  };
}

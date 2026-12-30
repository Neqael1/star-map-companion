// Who is online in the community and the player's party: a section of the Community window, and the count beside its button.
const OPEN_EVERY = 1000;
const PARTY_EVERY = 3000; // The map shows where its members are.
const CLOSED_EVERY = 10_000;
const NAMES_AGAIN = 20_000; // The members are read again for an unknown one, but not more often than this.
const LONG_LIST = 10;

/** When to ask the app for news again, or null while nobody can see it. */
export const pollDelay = ({ hidden, open, party = false }) => hidden ? null : open ? OPEN_EVERY : party ? PARTY_EVERY : CLOSED_EVERY;

/** The window's sections, with the one for who is online first where the community has it. */
export const withOnline = (sections, news) => news && sections.length ? ["online", ...sections] : sections;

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

/** Whether the player's ship and location are being shared right now. `own` is what the party sees of the player. */
export function shareText({ on, state }, own, connected, locate) {
  const seen = statusText(own, locate);
  if (!on) return seen ? "Off on this computer, but your party still sees: " + seen + "." : "Your party doesn't see your ship or location.";
  if (state === "no_party") return "You're not in a party, so nobody sees them. The members of the next one will.";
  if (!connected) return "The connection was lost, so your party soon sees nothing of you. Trying again…";
  if (state === "no_game") return seen ? "The game isn't connected any more. Your party still sees: " + seen + "." : "Connect the game to share. Until then, your party sees nothing.";
  if (state === "sharing") return seen ? "Your party sees: " + seen + "." : "The game doesn't say which ship you're in or where you are, so your party sees neither.";
  return seen ? "Your party sees: " + seen + ". Trying to update it…" : "Your party doesn't see them yet. Trying…";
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
 * leads to the game connection.
 */
export function createCommunityLive({ root, opener, call, changed, settled, locate, showPlace, onMap, connectGame }) {
  const $ = (id) => root.querySelector("#" + id);
  const badge = opener.querySelector(".badge");
  let news = null; // The last answer. Null when signed out, or when the community has nothing of the kind.
  let heard = null; // The last one that came over a working connection, to tell what is new.
  let missed = ""; // What happened to the party while the open window showed something else.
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

  const leads = (party) => party?.leader === account?.id;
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

  /** The squads to choose from, and below them what else the leader can do with this member. */
  function squadChoice(member, party, others) {
    const you = member.id === account?.id;
    const box = question(asking, you ? "Which squad do you want to be in?" : "Which squad should " + member.name + " be in?");
    const choices = [...party.squads, { id: null, name: "No squad" }].filter(({ id }) => id !== (member.squad ?? null));
    const squads = element("div", undefined, "community-row-actions");
    squads.append(...choices.map(({ id, name }) => button(name, "button", "to:" + id + ":" + member.id, () => {
      void act(() => call("/party/members/" + encodeURIComponent(member.id) + "/squad", "PUT", { squad: id }),
        () => (you ? "You are" : member.name + " is") + (id ? " in " + name + " now." : " in no squad now."),
        () => keyed("move:" + member.id) ?? partyTitle());
    })));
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
      item.append(squadChoice(member, party, [...squad && leads(party) ? [leadButton(member, squad)] : [], ...asks("button")]));
      return item;
    }
    const controls = element("div", undefined, "community-controls");
    if (!you && party.squads) {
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
    // Also before joining a party, for who has it on already.
    $("community-share").hidden = !(party ? party.squads : connected && share.on);
    if (!working) $("community-share-on").checked = share.on;
    const own = party?.members.find(({ id }) => id === me)?.status;
    say("community-share-state", shareText(share, own, connected, locate));
    if (stopFailed && !share.on && connected && !own) {
      // It said that they may still see it, which isn't so any more.
      if ($("community-live-status").textContent === stopFailed) tell("Your party doesn't see your ship or location any more.");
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
    say("community-online-count", connected ? countOnline(online.length) : "The connection was lost. Reconnecting…");
    const rows = onlineRows(news, accounts ?? [], account?.id);
    const cut = !whole && rows.length > LONG_LIST;
    put("community-online-list", [rows, whole, namesFailed, accounts === null], () => {
      if (!accounts) return rows.length ? [element("li", namesFailed ? "The names couldn't be loaded." : "Loading…", "note")] : [];
      return (cut ? rows.slice(0, LONG_LIST) : rows).map(({ name, summary }) => row(name ?? "A new member", summary));
    });
    $("community-online-all").hidden = !accounts || rows.length <= LONG_LIST;
    say("community-online-all", whole ? "Show fewer" : "Show all " + rows.length);
    if (!working) $("community-appear-offline").checked = !visible;

    // Without a connection it isn't known whether there still is a party.
    $("community-party-section").hidden = !connected && !party;
    $("community-party-none").hidden = Boolean(party);
    $("community-party").hidden = $("community-party-team").hidden = !party;
    drawShare();
    drawNaming(party);
    if (asking && !stands(party)) asking = null;
    say("community-party-code", party?.code ?? "");
    const still = party && { ...party, members: party.members.map(({ status, ...member }) => member) };
    put("community-party-members", [still, asking, account?.id], () => party ? memberGroups(party) : []);
    drawWhereabouts(party);
  }

  /** `quiet` when the player did it, who is told in other words. */
  function take(next, quiet = false) {
    const was = Boolean(news);
    news = next;
    if (news?.connected) {
      const said = heard && !quiet ? partyNews(heard.party, news.party, account?.id) : "";
      heard = news;
      if (said && shown) tell(said);
      else if (said && open) missed = said;
    } else if (!news) heard = null;
    const focused = root.contains(document.activeElement) ? document.activeElement : null;
    if (was !== Boolean(news)) changed();
    draw();
    void readNames();
    // Only when this took the control away: a player who is reading isn't moved every second.
    if (!focused || focused.getClientRects().length) return;
    if ($("community-party-title").getClientRects().length) $("community-party-title").focus();
    else settled();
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
    if (document.hidden || working) return; // An action asks again when it is done.
    const request = ++latest;
    let next = null; // Without the app itself there is nothing to show either.
    try {
      next = await call("/live");
    } catch { /* The rest of the page says when the app is gone. */ }
    if (request !== latest) return;
    take(next);
    schedule();
  }

  function schedule() {
    clearTimeout(timer);
    const delay = pollDelay({ hidden: document.hidden, open, party: Boolean(news?.party?.squads) });
    if (delay !== null) timer = setTimeout(poll, delay);
  }

  /** One action at a time; each answers with the news as it is then. */
  async function act(work, done, focus = () => $("community-party-title")) {
    if (working) return;
    working = true;
    latest += 1; // An answer from before would undo it.
    clearTimeout(timer);
    root.setAttribute("aria-busy", "true");
    tell("");
    const whose = who;
    let failed = false;
    try {
      const next = await work();
      if (whose === who) {
        asking = null;
        working = false;
        take(next, true);
        tell(done());
        if (shown) focus()?.focus();
      }
    } catch (error) {
      failed = true;
      if (whose === who) tell(error.message);
    }
    working = false;
    root.removeAttribute("aria-busy");
    draw();
    // Part of it may have been done all the same.
    if (failed) void poll();
    else schedule();
  }

  /** `identity` tells one sign-in from another, and is null while there is none or the community is out of reach. */
  function show(next) {
    account = next.account;
    if (next.identity && next.identity !== who) {
      who = next.identity;
      accounts = asking = naming = heard = null;
      readAt = -Infinity;
      namesFailed = whole = false;
      missed = "";
      tell("");
    }
    if (next.open !== open) {
      open = next.open;
      missed = "";
      void poll();
    }
    if (next.shown !== shown) {
      shown = next.shown;
      asking = naming = null;
      whole = false;
      // Names and ranks may have changed since.
      readAt = -Infinity;
      if (shown) accounts = null;
      tell(shown ? missed : "");
      missed = "";
    }
    draw();
    void readNames();
  }

  /** The switch may have been on since the last party. */
  const sharedToo = () => news?.share?.on && news.party?.squads ? " Its members see your ship and location while you play." : "";

  $("community-share-on").addEventListener("change", (event) => {
    const on = event.target.checked;
    stopFailed = null;
    void act(async () => {
      try {
        return await call("/live/share", "PUT", { on });
      } catch (error) {
        if (!on) stopFailed = error.message;
        throw error;
      }
    }, () => on ? "Sharing is on." : "Sharing is off.", () => null);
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
  $("community-appear-offline").addEventListener("change", (event) => {
    const visible = !event.target.checked;
    void act(() => call("/live/visible", "PUT", { visible }), () => visible ? "Others can see when you're online." : "You appear offline.", () => null);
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

  return { show, news: () => news };
}

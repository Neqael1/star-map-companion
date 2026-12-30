// Who is online in the community and the player's party: a section of the Community window, and the count beside its button.
const OPEN_EVERY = 1000;
const CLOSED_EVERY = 10_000;
const NAMES_AGAIN = 20_000; // The members are read again for an unknown one, but not more often than this.
const LONG_LIST = 10;

/** When to ask the app for news again, or null while nobody can see it. */
export const pollDelay = ({ hidden, open }) => hidden ? null : open ? OPEN_EVERY : CLOSED_EVERY;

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
  return said.join(" ");
}

/**
 * `call(path, method, body)` asks the app and throws what to say. `changed` is told when the section comes or
 * goes, and `settled` follows a redraw that may have taken the keyboard's place away.
 */
export function createCommunityLive({ root, opener, call, changed, settled }) {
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
  let working = false;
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
    answers.append(
      button(answer, "button primary", "yes:" + key, work),
      button("Cancel", "button", "no:" + key, () => {
        asking = null;
        draw();
        keyed(key)?.focus();
      }),
    );
    box.append(element("p", text), answers);
    return box;
  }

  function memberRow(member, party) {
    const you = member.id === account?.id;
    const item = row(member.name, [you && "You", member.id === party.leader && "Leader", !member.online && "Offline"].filter(Boolean).join(" · "));
    if (you || party.leader !== account?.id) return item;
    const actions = [
      ["lead", "Make leader", "Make " + member.name + " the leader", "Make " + member.name + " the leader? You stay in the party, but only they can remove people or give the lead back.", "Make leader",
        () => act(() => call("/party/leader", "PUT", { id: member.id }), () => member.name + " leads the party now.")],
      ["remove", "Remove", "Remove " + member.name + " from the party", "Remove " + member.name + " from the party? The party gets a new code, so they can't come back with the old one.", "Remove",
        () => act(() => call("/party/members/" + encodeURIComponent(member.id), "DELETE"), () => member.name + " was removed. The party has a new code.")],
    ];
    const open = actions.find(([kind]) => asking === kind + ":" + member.id);
    if (open) {
      const [, , , text, answer, work] = open;
      item.append(question(asking, text, answer, work));
      return item;
    }
    const controls = element("div", undefined, "community-controls");
    controls.append(...actions.map(([kind, label, name]) => {
      const key = kind + ":" + member.id;
      return button(label, "button quiet", key, () => {
        asking = key;
        tell("");
        draw();
        keyed("no:" + key)?.focus();
      }, name);
    }));
    item.append(controls);
    return item;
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
    $("community-party").hidden = !party;
    if (asking && !party?.members.some(({ id }) => asking.endsWith(":" + id))) asking = null;
    if (asking && party.leader !== account?.id) asking = null;
    say("community-party-code", party?.code ?? "");
    put("community-party-members", [party, asking, account?.id], () => party?.members.map((member) => memberRow(member, party)) ?? []);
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
    const delay = pollDelay({ hidden: document.hidden, open });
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
      if (whose === who) tell(error.message);
    }
    working = false;
    root.removeAttribute("aria-busy");
    draw();
    schedule();
  }

  /** `identity` tells one sign-in from another, and is null while there is none or the community is out of reach. */
  function show(next) {
    account = next.account;
    if (next.identity && next.identity !== who) {
      who = next.identity;
      accounts = asking = heard = null;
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
      asking = null;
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

  $("community-online-all").addEventListener("click", () => {
    whole = !whole;
    draw();
  });
  $("community-appear-offline").addEventListener("change", (event) => {
    const visible = !event.target.checked;
    void act(() => call("/live/visible", "PUT", { visible }), () => visible ? "Others can see when you're online." : "You appear offline.", () => null);
  });
  $("community-party-start").addEventListener("click", () => {
    void act(() => call("/party", "POST", {}), () => "Party started. Give the code to those who should join.", () => $("community-party-copy"));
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
      return "You joined the party.";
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

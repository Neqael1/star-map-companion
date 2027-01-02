// The Community window: signing in to an invite-only server, and its members, invites, ranks and activity.
import { createCommunityHauls, hasHauls, haulDelay, kept, withHauls } from "./community-hauls.js";
import { createCommunityLive, withOnline } from "./community-live.js";
import { createCommunityPanel, sectionsFor } from "./community-panel.js";
import { rememberError, reportProblem } from "./feedback.js";
import { eventsText, noteOwn, operationEvents, settle, stillHolds } from "./operation-text.js";
import { createOperationsPanel, hasOperations, isOperationId, operationFromHash } from "./operations-panel.js";

export * from "./community-panel.js";

const WAIT = { signing_in: 1500, needs_invite: 5000, unreachable: 10_000, signed_in: 30_000 };
const TOLD_KEY = "star-map-companion-operations-told";
const TOLD_AGAIN = 60_000; // What only says when there was an answer is written down this often.
const NEWS_AT_ONCE = 3;
const UNAFFECTED = "The rest of the app works as usual.";

/** The host an invite link or server address points to, or null when it isn't one yet. */
export function hostOf(text) {
  const value = String(text ?? "").trim();
  if (!value || /\s/.test(value)) return null;
  try {
    const url = new URL(value.includes("://") ? value : "https://" + value);
    return /^https?:$/.test(url.protocol) && !url.username && !url.password && /[.:]|^localhost$/.test(url.hostname) ? url.host : null;
  } catch {
    return null;
  }
}

/** Only a web page may be opened as the sign-in page: https, or http on this computer for testing. */
export function isSignInUrl(value) {
  try {
    const { protocol, hostname } = new URL(value);
    return protocol === "https:" || protocol === "http:" && ["127.0.0.1", "localhost"].includes(hostname);
  } catch {
    return false;
  }
}

export const serverName = (server) => !server ? "the community" : server.name && server.name !== server.host ? server.name + " (" + server.host + ")" : server.host;

/** What the window shows for a status from the app. */
export function describe(status) {
  const { state, server = null, account = null, message = null, needs_invite: needsInvite = false, session_only: sessionOnly = false } = status;
  const view = {
    message: message ?? "", problem: false, intro: false, form: null, waiting: false, cancel: false,
    account: null, signOut: false, signOutEverywhere: false, remove: false, sessionNote: false,
    forget: false, updates: false, owner: false, sections: [], poll: WAIT[state] ?? null,
  };
  if (needsInvite && state !== "signed_in") {
    return {
      ...view, form: "invite", cancel: true, poll: WAIT.needs_invite,
      message: message ?? "This community is invite only. Paste your invite link to finish signing in.",
    };
  }
  if (state === "off" || state === "signed_out") {
    return { ...view, intro: true, form: server ? "remembered" : "link", forget: Boolean(server), problem: Boolean(message) };
  }
  if (state === "signing_in") {
    return { ...view, waiting: true, cancel: true, message: message ?? "Finish signing in to " + serverName(server) + " in your browser. This window updates by itself." };
  }
  view.account = account && { name: account.name, server: serverName(server), role: account.role === "owner" ? "Owner" : account.rank ?? "Member" };
  view.signOut = Boolean(account);
  view.forget = !account && Boolean(server);
  view.sessionNote = Boolean(account) && sessionOnly;
  if (state === "signed_in") {
    return { ...view, signOutEverywhere: true, remove: true, owner: account?.role === "owner", sections: sectionsFor(account) };
  }
  view.problem = true;
  if (state === "unreachable") view.message = (message ?? serverName(server) + " can't be reached right now.") + " " + UNAFFECTED;
  if (state === "update_required") {
    view.updates = true;
    view.message = "This community needs a newer version of Star Map Companion. Install it from App updates. " + UNAFFECTED;
  }
  if (state === "server_outdated") view.message = "This community's server is older than your app, so they can't talk yet. Ask its owner to update it. " + UNAFFECTED;
  return view;
}

/** The window's sections, with the one for operations after those for who is online and for hauls. */
export function withOperations(sections, news) {
  if (!hasOperations(news)) return sections;
  if (!sections.length) return ["operations", "account"];
  const at = Math.max(sections.indexOf("online"), sections.indexOf("hauls")) + 1;
  return [...sections.slice(0, at), "operations", ...sections.slice(at)];
}

/**
 * Reminds of operations and tells what is new about them, once on this device: `storage` is what its windows share.
 * `say({text, holds, said, ids})` says something where the player is, which may be later. `holds` tells whether it is still so.
 */
export function createOperationNews({ storage, say }) {
  const told = kept(storage, TOLD_KEY, null);
  const telling = new Set(); // What waits to be said, by its key.
  let news = null;
  const isSame = (a, b) => JSON.stringify({ ...a, at: 0 }) === JSON.stringify({ ...b, at: 0 });
  function look() {
    const before = told.read();
    const after = operationEvents(before, news);
    if (!isSame(before, after.told) || after.told.at - before.at > TOLD_AGAIN) told.write(after.told);
    return after.events;
  }
  return {
    /** After every answer. */
    heard(next) {
      news = next;
      if (next.state !== "ready") return;
      const events = look().filter(({ key }) => !telling.has(key));
      if (!events.length) return;
      const whose = next.server + " " + next.me;
      const said = new Set();
      for (const { key } of events) telling.add(key);
      /** Those that are still so, and that no other window has said meanwhile. */
      function left() {
        if (news.server + " " + news.me !== whose) return [];
        const open = new Set(operationEvents(told.read(), news).events.map(({ key }) => key));
        return events.filter((event) => (said.has(event.key) || open.has(event.key)) && stillHolds(event, news));
      }
      say({
        text: () => eventsText(left(), news),
        ids: () => [...new Set(left().map(({ id }) => id))],
        holds() {
          const holds = left().length > 0;
          if (!holds) for (const { key } of events) telling.delete(key);
          return holds;
        },
        said() {
          const now = left();
          told.write(now.reduce((all, event) => settle(all, event, news), told.read()));
          for (const { key } of now) said.add(key);
          for (const { key } of events) telling.delete(key);
        },
      });
    },
    /** The player has done something themselves, which is no news. */
    own(operation, now) {
      const before = told.read();
      if (before) told.write(noteOwn(before, operation, now));
    },
  };
}

/**
 * Where news of operations is said, as soon as the player can see it there, and not before: until then it isn't said.
 * `where()` is "away" while the window is closed, "covered" while the page or the window can't be seen, "section" while it shows
 * operations, and "box" for its other sections. `away(item)` and `section(item)` say it there, and `box(texts)` shows these.
 */
export function createNewsPlace({ where, away, section, box }) {
  let waiting = [];
  let shown = []; // In the box, as {item, text}. The words stay as they are, or a screen reader would say them again each minute.
  function look() {
    const place = where();
    if (place === "away" || place === "section") shown = [];
    shown = shown.filter(({ item }) => item.holds());
    waiting = waiting.filter((item) => item.holds());
    if (place === "away" || place === "section") {
      const all = waiting;
      waiting = [];
      for (const item of all) (place === "away" ? away : section)(item);
    }
    // More than that has to wait until there is room.
    while (place === "box" && waiting.length && shown.length < NEWS_AT_ONCE) {
      const item = waiting.shift();
      shown.push({ item, text: item.text() });
      item.said();
    }
    box(shown.map(({ text }) => text));
  }
  return {
    look,
    add(item) {
      waiting.push(item);
      look();
    },
    /** Which operations the box is about. */
    ids: () => [...new Set(shown.flatMap(({ item }) => item.ids()))],
  };
}

/**
 * For `locate`, `showPlace` and `onMap`, see createCommunityLive, and for `plan`, `offers` and `storage` createCommunityHauls. `suggest` has the
 * names of places() and ships() to choose from for an operation, and `drafts` keeps what is being written in this tab, see createOperationsPanel.
 * `haulsChanged` is told when what can be done with missions changes. Returns the hauls, or null where
 * there are none.
 */
export function bindCommunity({ hidden, locate, showPlace, onMap, plan, offers, storage, drafts, suggest, haulsChanged }) {
  const $ = (id) => document.getElementById(id);
  const open = $("open-community");
  open.hidden = hidden;
  if (hidden) return null;

  const dialog = $("community-dialog");
  const field = $("community-link");
  let status = null;
  let timer;
  let latest = 0; // Only the newest answer is shown, so a slow check can't undo a newer action.
  let busy = false;
  let problem = "";
  let fault = false; // The problem came from the app or the server, not from what the player did.
  let signInUrl = null;
  let tabOpened = false;
  let section = "online";
  let chosen = null; // The section the player went to, which is shown again the next time.
  let wanted = null; // One that is to be shown as soon as it is there.
  const say = (id, text) => {
    // Unchanged text stays put, so a screen reader doesn't repeat it at every check.
    if ($(id).textContent !== text) $(id).textContent = text;
  };

  async function call(path, method = "GET", body) {
    // Only which part of the community it was is remembered for a report, and the kind of refusal. The rest can have names in it.
    const failed = (why) => rememberError("Community, " + (path.split(/[/?]/)[1] || "status") + ": " + why);
    let response;
    try {
      response = await fetch("/api/community" + path, {
        method, cache: "no-store",
        ...body && { headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) },
      });
    } catch (error) {
      failed("no answer from the app");
      throw error;
    }
    const result = response.status === 204 ? {} : await response.json().catch(() => undefined);
    if (!response.ok || result === undefined) {
      failed(result?.code || "status " + response.status);
      throw Object.assign(new Error(result?.message ?? result?.error ?? "The companion could not reach the community."), { code: result?.code, refused: response.status < 500 && result !== undefined });
    }
    return result;
  }

  function trouble(error) {
    problem = error.message;
    fault = !error.refused;
  }

  function showHost() {
    const kind = status && describe(status).form;
    const host = kind === "remembered" ? status.server.host : hostOf(field.value);
    say("community-host", !host ? kind === "invite" && status.server ? "Server: " + serverName(status.server) : "" : kind === "remembered" ? "Server: " + serverName(status.server)
      : kind === "invite" ? "Invite for " + host + "." : "You'll be signing in to the server at " + host + ".");
  }

  function render() {
    const view = status ? describe(status) : null;
    const state = $("community-status");
    state.dataset.phase = problem || view?.problem ? "blocked" : "";
    say("community-status", problem || (view ? view.message : "Checking…"));
    $("community-sign-in").hidden = !view?.form;
    $("community-intro").hidden = $("community-privacy").hidden = $("community-live-privacy").hidden = $("community-operations-privacy").hidden = !view?.intro;
    $("community-link-field").hidden = view?.form === "remembered";
    say("community-continue", view?.form === "invite" ? "Continue" : "Sign in");
    showHost();
    const link = $("community-open-link");
    link.hidden = !view?.waiting || !signInUrl;
    if (signInUrl) link.href = signInUrl;
    say("community-open-link", tabOpened ? "Open the sign-in page again" : "Open the sign-in page");
    $("community-cancel").hidden = !view?.cancel;
    const sections = withOperations(withHauls(withOnline(view?.sections ?? [], live.news()), view?.account ? hauls.news() : null), view?.account ? operations.news() : null);
    const tabbed = sections.length > 0;
    if (sections.includes(wanted)) {
      section = wanted;
      wanted = null;
    }
    if (tabbed && !sections.includes(section)) section = "account";
    $("community-tabs").hidden = !tabbed;
    for (const tab of $("community-tabs").children) {
      tab.hidden = !sections.includes(tab.dataset.section);
      tab.setAttribute("aria-pressed", String(tab.dataset.section === section));
    }
    const account = !tabbed || section === "account";
    $("community-account").hidden = !view?.account || !account;
    say("community-name", view?.account?.name ?? "");
    say("community-server", view?.account?.server ?? "");
    say("community-role", view?.account?.role ?? "");
    say("community-role-label", view?.sections.length && status.account.role !== "owner" ? "Rank" : "Role");
    $("community-session-note").hidden = !view?.sessionNote;
    $("community-sign-out").hidden = !view?.signOut;
    $("community-sign-out-all").hidden = !view?.signOutEverywhere;
    $("community-delete").hidden = !view?.remove;
    if (!view?.remove || !account) $("community-delete-confirm").hidden = true;
    $("community-forget").hidden = !view?.forget;
    $("community-updates").hidden = !view?.updates;
    $("community-report").hidden = !(problem && fault || ["unreachable", "server_outdated"].includes(status?.state));
    // A server without ranks shows its owner the three lists below the account.
    const signedIn = view?.account && status.state === "signed_in" ? status.account : null;
    const lists = tabbed ? !["online", "hauls", "operations", "account"].includes(section) && section : view?.owner && "all";
    const identity = signedIn ? status.server.host + " " + signedIn.id : null;
    // Sharing can be switched off even while the server is out of reach.
    const own = view?.account ? status.account : null;
    live.show({ account: own, identity: own && status.server.host + " " + own.id, open: dialog.open, shown: dialog.open && tabbed && section === "online" });
    hauls.show({ identity: own && status.server.host + " " + own.id, open: dialog.open, shown: dialog.open && tabbed && section === "hauls" });
    operations.show({ identity: own && status.server.host + " " + own.id, open: dialog.open, shown: dialog.open && tabbed && section === "operations" });
    newsPlace.look();
    panel.show({
      account: signedIn,
      identity,
      section: signedIn && lists || null,
      visible: dialog.open,
    });
    keepFocus();
  }

  /** A control that goes away must not take the keyboard's place with it. */
  function keepFocus() {
    const focused = document.activeElement;
    if (!dialog.open || focused !== document.body && focused !== dialog && !(dialog.contains(focused) && !focused.getClientRects().length)) return;
    const next = [field, $("community-continue"), $("community-cancel"), $("community-tabs").querySelector("[aria-pressed=true]"), $("community-sign-out")].find((node) => node.getClientRects().length);
    (next ?? $("close-community")).focus();
  }

  function show(next) {
    if (next.state !== status?.state || next.needs_invite !== status?.needs_invite) problem = "";
    // What was typed before isn't the invite now being asked for.
    if (next.needs_invite && !status?.needs_invite) field.value = "";
    if (next.state === "signed_in") field.value = "";
    if (next.state !== "signing_in") signInUrl = null;
    status = next;
    render();
  }

  function schedule() {
    clearTimeout(timer);
    const delay = dialog.open && !busy ? status ? describe(status).poll : 5000 : null;
    if (delay) timer = setTimeout(check, delay);
  }

  async function check(refresh = false) {
    const request = ++latest;
    try {
      // Asking the server who we are shows a new rank at once. The last status does if that fails.
      const next = refresh ? await call("/refresh", "POST", {}).catch(() => call("")) : await call("");
      if (request === latest) {
        // Only the timed check retries, so a failing list can't ask over and over.
        if (!refresh) panel.retry();
        show(next);
      }
    } catch (error) {
      // Said in this window only: the rest of the app is unaffected.
      if (request === latest && !status) {
        trouble(error);
        render();
      }
    }
    if (request === latest) schedule();
  }

  /** One action at a time; each answers with the new status. */
  async function act(work, leaves = false) {
    if (busy) return;
    busy = true;
    latest += 1;
    clearTimeout(timer);
    problem = "";
    dialog.setAttribute("aria-busy", "true");
    try {
      const next = await work();
      latest += 1;
      if (leaves) operations.forgetDraft();
      show(next);
    } catch (error) {
      trouble(error);
      render();
    }
    busy = false;
    dialog.removeAttribute("aria-busy");
    schedule();
  }

  async function signIn(link) {
    // The tab has to open during the click, or the browser blocks it.
    const tab = window.open("", "_blank");
    if (tab) tab.opener = null;
    signInUrl = null;
    tabOpened = false;
    await act(async () => {
      try {
        const { url } = await call("/sign-in", "POST", { link });
        if (!isSignInUrl(url)) throw new Error("The server's sign-in address isn't a secure web address.");
        signInUrl = url;
        if (tab && !tab.closed) {
          tab.location.replace(url);
          tabOpened = true;
        }
        return await call("");
      } catch (error) {
        if (!tabOpened) tab?.close();
        throw error;
      }
    });
  }

  const panel = createCommunityPanel({ root: $("community-panels"), call, recheck: () => check(true), settled: keepFocus, hasHauls: () => hauls.canPost(), hasOperations: () => operations.news()?.state === "ready" });
  const hauls = createCommunityHauls({
    root: $("community-hauls"), dialog: $("post-dialog"), call, settled: keepFocus, plan, offers, storage,
    party: {
      news: () => live.news(),
      forHaul: (id, expect) => live.forHaul(id, expect),
      look: () => live.look(),
      mark: () => live.mark(),
      knows: (mark) => live.knows(mark),
      show() {
        section = "online";
        render();
        $("community-party-title").focus({ preventScroll: true });
        $("community-party-title").scrollIntoView({ block: "start" });
      },
    },
    changed() {
      if (status) render();
      haulsChanged();
    },
    openWindow() {
      section = "hauls";
      if (dialog.open) render();
      else openDialog();
    },
  });
  const live = createCommunityLive({
    root: $("community-live"), opener: open, call, changed: () => status && render(), settled: keepFocus, locate, onMap,
    haulTitle: (id) => hauls.titleOf(id), lookForHauls: () => hauls.look(), openHaul: (id) => hauls.open(id), heard: () => hauls.partyChanged(),
    announce: (news) => plan.tell(news),
    showPlace(id) {
      dialog.close();
      showPlace(id);
    },
    connectGame() {
      dialog.close();
      $("open-telemetry").click();
    },
  });

  /* Operations */

  let lastOperations = null;
  const operations = createOperationsPanel({
    root: $("community-operations"), call, settled: keepFocus, storage: drafts, suggest, recheck: () => check(true), delay: haulDelay,
    async read() {
      try {
        lastOperations = await call("/operations");
      } catch (error) {
        // An older app has no operations. One that doesn't answer may be back in a moment, with what was typed still there.
        lastOperations = "refused" in error || !lastOperations ? null : { ...lastOperations, state: "unreachable", message: "The app doesn't answer right now." };
      }
      return lastOperations;
    },
    changed: () => status && render(),
    heard: (news) => {
      operationNews.heard(news);
      newsPlace.look();
    },
    did: (operation, news) => operationNews.own(operation, news),
  });
  // A message outside the window would only come once it is closed, which is late for a reminder. So the window has its own.
  const newsPlace = createNewsPlace({
    where: () => document.hidden ? "covered" : !dialog.open ? "away" : document.querySelectorAll("dialog[open]").length > 1 ? "covered" : operations.isShown() ? "section" : "box",
    away: (item) => plan.tell({ text: item.text, holds: item.holds, said: item.said, label: "Show", work: () => showOperations(item.ids()) }),
    section(item) {
      operations.say(item.text());
      item.said();
    },
    box(texts) {
      const box = $("community-operations-news");
      const focused = box.contains(document.activeElement);
      box.hidden = !texts.length;
      say("community-operations-news-text", texts.join(" "));
      if (focused && box.hidden) keepFocus();
    },
  });
  const operationNews = createOperationNews({ storage, say: newsPlace.add });

  /** Shows one operation, or the list if it is about several. */
  function showOperations(ids) {
    wanted = "operations";
    if (dialog.open) render();
    else openDialog();
    operations.open(ids.length === 1 ? ids[0] : null);
  }

  /** "#operations" and "#operations/<id>" in the page's address open the window there. */
  function followAddress() {
    const id = operationFromHash(location.hash);
    if (id === null && location.hash !== "#operations") return;
    history.replaceState(null, "", location.pathname + location.search);
    showOperations(id !== null && isOperationId(id) ? [id] : []);
  }

  function openDialog() {
    dialog.showModal();
    problem = "";
    render();
    void check(true);
  }

  open.addEventListener("click", () => {
    section = chosen ?? "online";
    openDialog();
  });
  const close = () => {
    if (!operations.holdsBack()) dialog.close();
  };
  $("close-community").addEventListener("click", close);
  // Esc.
  dialog.addEventListener("cancel", (event) => {
    if (event.target === dialog && operations.holdsBack()) event.preventDefault();
  });
  window.addEventListener("beforeunload", (event) => {
    // What was typed is kept once the window is closed.
    if (dialog.open && operations.isWriting()) event.preventDefault();
  });
  dialog.addEventListener("close", () => {
    clearTimeout(timer);
    wanted = null;
    $("community-delete-confirm").hidden = true;
    panel.close();
    live.show({ account: null, identity: null, open: false, shown: false });
    hauls.show({ identity: null, open: false, shown: false });
    operations.show({ identity: null, open: false, shown: false });
    newsPlace.look();
  });
  $("community-operations-news-show").addEventListener("click", () => showOperations(newsPlace.ids()));
  $("community-tabs").addEventListener("click", (event) => {
    const next = event.target.dataset.section;
    wanted = null;
    if (!next || next === section) return;
    section = chosen = next;
    render();
    dialog.scrollTop = 0;
  });
  field.addEventListener("input", () => {
    if (field.hasAttribute("aria-invalid")) {
      field.removeAttribute("aria-invalid");
      problem = "";
      render();
    } else showHost();
  });
  $("community-form").addEventListener("submit", (event) => {
    event.preventDefault();
    if (busy || !status) return;
    const kind = describe(status).form;
    const link = field.value.trim();
    if (kind !== "remembered" && !link) {
      fault = false;
      problem = kind === "invite" ? "Paste your invite link first." : "Paste an invite link or a server address first.";
      field.setAttribute("aria-invalid", "true");
      render();
      field.focus();
    } else if (kind === "invite") void act(() => call("/invite", "POST", { link }));
    else void signIn(kind === "remembered" ? null : link);
  });
  $("community-cancel").addEventListener("click", () => {
    signInUrl = null;
    void act(() => call("/cancel", "POST", {}));
  });
  $("community-sign-out").addEventListener("click", () => void act(() => call("/sign-out", "POST", { everywhere: false }), true));
  $("community-sign-out-all").addEventListener("click", () => void act(() => call("/sign-out", "POST", { everywhere: true }), true));
  $("community-forget").addEventListener("click", () => void act(() => call("", "DELETE"), true));
  $("community-report").addEventListener("click", () => reportProblem({ kind: "community" }));
  $("community-updates").addEventListener("click", () => {
    dialog.close();
    $("open-update").click();
  });
  $("community-delete").addEventListener("click", () => {
    say("community-delete-question", "Delete your account on " + serverName(status.server) + "? This removes the account, what you sign in with (your Discord name and ID, or your username and password), and your sign-ins on all devices. Copies can stay in the server's backups for up to 14 days. "
      + (hasHauls(hauls.news()) ? "Hauls you posted are closed and parts you have are free again, and so are your seats in crews. The title and note you wrote stay until the haul is deleted. " : "")
      + (hasOperations(operations.news()) ? "Your sign-ups for operations are removed, and those you planned stay without your name. " : "")
      + "Your plan, missions and earnings on this computer are kept. You'd need a new invite to join again.");
    $("community-delete-confirm").hidden = false;
    $("community-delete-no").focus();
  });
  $("community-delete-no").addEventListener("click", () => {
    $("community-delete-confirm").hidden = true;
    $("community-delete").focus();
  });
  $("community-delete-yes").addEventListener("click", () => void act(() => call("/account", "DELETE"), true));
  window.addEventListener("hashchange", followAddress);
  followAddress();
  return hauls;
}

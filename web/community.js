// The Community window: signing in to an invite-only server, and its members, invites, ranks and activity.
import { createCommunityHauls, hasHauls, withHauls } from "./community-hauls.js";
import { createCommunityLive, withOnline } from "./community-live.js";
import { createCommunityPanel, sectionsFor } from "./community-panel.js";
import { rememberError, reportProblem } from "./feedback.js";

export * from "./community-panel.js";

const WAIT = { signing_in: 1500, needs_invite: 5000, unreachable: 10_000, signed_in: 30_000 };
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

/**
 * For `locate`, `showPlace` and `onMap`, see createCommunityLive, and for `plan`, `offers` and `storage` createCommunityHauls.
 * `haulsChanged` is told when what can be done with missions changes. Returns the hauls, or null where
 * there are none.
 */
export function bindCommunity({ hidden, locate, showPlace, onMap, plan, offers, storage, haulsChanged }) {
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
    $("community-intro").hidden = $("community-privacy").hidden = $("community-live-privacy").hidden = !view?.intro;
    $("community-link-field").hidden = view?.form === "remembered";
    say("community-continue", view?.form === "invite" ? "Continue" : "Sign in");
    showHost();
    const link = $("community-open-link");
    link.hidden = !view?.waiting || !signInUrl;
    if (signInUrl) link.href = signInUrl;
    say("community-open-link", tabOpened ? "Open the sign-in page again" : "Open the sign-in page");
    $("community-cancel").hidden = !view?.cancel;
    const sections = withHauls(withOnline(view?.sections ?? [], live.news()), view?.account ? hauls.news() : null);
    const tabbed = sections.length > 0;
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
    const lists = tabbed ? !["online", "hauls", "account"].includes(section) && section : view?.owner && "all";
    const identity = signedIn ? status.server.host + " " + signedIn.id : null;
    // Sharing can be switched off even while the server is out of reach.
    const own = view?.account ? status.account : null;
    live.show({ account: own, identity: own && status.server.host + " " + own.id, open: dialog.open, shown: dialog.open && tabbed && section === "online" });
    hauls.show({ identity: own && status.server.host + " " + own.id, open: dialog.open, shown: dialog.open && tabbed && section === "hauls" });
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
  async function act(work) {
    if (busy) return;
    busy = true;
    latest += 1;
    clearTimeout(timer);
    problem = "";
    dialog.setAttribute("aria-busy", "true");
    try {
      const next = await work();
      latest += 1;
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

  const panel = createCommunityPanel({ root: $("community-panels"), call, recheck: () => check(true), settled: keepFocus, hasHauls: () => hauls.canPost() });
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
  $("close-community").addEventListener("click", () => dialog.close());
  dialog.addEventListener("close", () => {
    clearTimeout(timer);
    $("community-delete-confirm").hidden = true;
    panel.close();
    live.show({ account: null, identity: null, open: false, shown: false });
    hauls.show({ identity: null, open: false, shown: false });
  });
  $("community-tabs").addEventListener("click", (event) => {
    const next = event.target.dataset.section;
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
  $("community-sign-out").addEventListener("click", () => void act(() => call("/sign-out", "POST", { everywhere: false })));
  $("community-sign-out-all").addEventListener("click", () => void act(() => call("/sign-out", "POST", { everywhere: true })));
  $("community-forget").addEventListener("click", () => void act(() => call("", "DELETE")));
  $("community-report").addEventListener("click", () => reportProblem({ kind: "community" }));
  $("community-updates").addEventListener("click", () => {
    dialog.close();
    $("open-update").click();
  });
  $("community-delete").addEventListener("click", () => {
    say("community-delete-question", "Delete your account on " + serverName(status.server) + "? This removes the account, what you sign in with (your Discord name and ID, or your username and password), and your sign-ins on all devices. Copies can stay in the server's backups for up to 14 days. "
      + (hasHauls(hauls.news()) ? "Hauls you posted are closed and parts you have are free again, and so are your seats in crews. The title and note you wrote stay until the haul is deleted. " : "")
      + "Your plan, missions and earnings on this computer are kept. You'd need a new invite to join again.");
    $("community-delete-confirm").hidden = false;
    $("community-delete-no").focus();
  });
  $("community-delete-no").addEventListener("click", () => {
    $("community-delete-confirm").hidden = true;
    $("community-delete").focus();
  });
  $("community-delete-yes").addEventListener("click", () => void act(() => call("/account", "DELETE")));
  return hauls;
}

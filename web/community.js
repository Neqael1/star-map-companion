// The Community window: signing in to an invite-only server, and its owner's invites, members and removed players.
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
    forget: false, updates: false, owner: false, poll: WAIT[state] ?? null,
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
    return { ...view, waiting: true, cancel: true, message: message ?? "Finish signing in to " + serverName(server) + " with Discord in your browser. This window updates by itself." };
  }
  view.account = account && { name: account.name, server: serverName(server), role: account.role === "owner" ? "Owner" : "Member" };
  view.signOut = Boolean(account);
  view.forget = !account && Boolean(server);
  view.sessionNote = Boolean(account) && sessionOnly;
  if (state === "signed_in") {
    return { ...view, signOutEverywhere: true, remove: true, owner: account?.role === "owner" };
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

const day = (time) => new Date(time).toLocaleDateString(undefined, { dateStyle: "medium" });

export function inviteSummary({ uses_left: uses, expires_at: expires }) {
  return uses + (uses === 1 ? " use left" : " uses left") + " · expires " + day(expires);
}

export function memberSummary({ role, joined_at: joined, last_seen_at: seen }, self) {
  return [self ? "You" : "", role === "owner" ? "Owner" : "Member", joined ? "joined " + day(joined) : "", seen ? "last seen " + day(seen) : ""].filter(Boolean).join(" · ");
}

// The server only names the day, so it must not shift with the time zone.
export const removedSummary = ({ blocked_at: at }) => "Removed " + new Date(at).toLocaleDateString(undefined, { dateStyle: "medium", timeZone: "UTC" });

export function bindCommunity({ hidden }) {
  const $ = (id) => document.getElementById(id);
  const open = $("open-community");
  open.hidden = hidden;
  if (hidden) return;

  const dialog = $("community-dialog");
  const field = $("community-link");
  let status = null;
  let timer;
  let latest = 0; // Only the newest answer is shown, so a slow check can't undo a newer action.
  let busy = false;
  let problem = "";
  let signInUrl = null;
  let tabOpened = false;
  let ownerLoaded = false;

  const say = (id, text) => {
    // Unchanged text stays put, so a screen reader doesn't repeat it at every check.
    if ($(id).textContent !== text) $(id).textContent = text;
  };

  async function call(path, method = "GET", body) {
    const response = await fetch("/api/community" + path, {
      method, cache: "no-store",
      ...body && { headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) },
    });
    const result = response.status === 204 ? {} : await response.json().catch(() => null);
    if (!response.ok || !result) throw new Error(result?.message ?? result?.error ?? "The companion could not reach the community.");
    return result;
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
    $("community-intro").hidden = $("community-privacy").hidden = !view?.intro;
    $("community-link-field").hidden = view?.form === "remembered";
    say("community-continue", view?.form === "invite" ? "Continue" : "Sign in with Discord");
    showHost();
    const link = $("community-open-link");
    link.hidden = !view?.waiting || !signInUrl;
    if (signInUrl) link.href = signInUrl;
    say("community-open-link", tabOpened ? "Open the sign-in page again" : "Open the sign-in page");
    $("community-cancel").hidden = !view?.cancel;
    $("community-account").hidden = !view?.account;
    say("community-name", view?.account?.name ?? "");
    say("community-server", view?.account?.server ?? "");
    say("community-role", view?.account?.role ?? "");
    $("community-session-note").hidden = !view?.sessionNote;
    $("community-sign-out").hidden = !view?.signOut;
    $("community-sign-out-all").hidden = !view?.signOutEverywhere;
    $("community-delete").hidden = !view?.remove;
    if (!view?.remove) $("community-delete-confirm").hidden = true;
    $("community-forget").hidden = !view?.forget;
    $("community-updates").hidden = !view?.updates;
    $("community-owner").hidden = !view?.owner;
    if (!view?.owner) {
      ownerLoaded = false;
      $("community-invites").replaceChildren();
      $("community-members").replaceChildren();
      showRemoved([]);
      say("community-owner-status", "");
    } else if (!ownerLoaded && dialog.open) {
      ownerLoaded = true;
      void loadOwner();
    }
    keepFocus();
  }

  /** A control that goes away must not take the keyboard's place with it. */
  function keepFocus() {
    const focused = document.activeElement;
    if (!dialog.open || focused !== document.body && focused !== dialog && !(dialog.contains(focused) && !focused.getClientRects().length)) return;
    const next = [field, $("community-continue"), $("community-cancel"), $("community-sign-out")].find((node) => node.getClientRects().length);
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

  async function check() {
    const request = ++latest;
    try {
      const next = await call("");
      if (request === latest) show(next);
    } catch (error) {
      // Said in this window only: the rest of the app is unaffected.
      if (request === latest && !status) {
        problem = error.message;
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
      problem = error.message;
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

  function button(label, className, onClick, name) {
    const node = document.createElement("button");
    node.type = "button";
    node.className = className;
    node.textContent = label;
    if (name) node.setAttribute("aria-label", name);
    node.addEventListener("click", onClick);
    return node;
  }

  function row(title, summary, ...controls) {
    const item = document.createElement("li");
    const text = document.createElement("div");
    const heading = document.createElement("p");
    const note = document.createElement("p");
    heading.textContent = title;
    note.textContent = summary;
    note.className = "note";
    text.append(heading, note);
    item.append(text, ...controls);
    return item;
  }

  const ownerSays = (text) => say("community-owner-status", text);

  async function copy(link, source) {
    try {
      await navigator.clipboard.writeText(link);
      ownerSays("Invite link copied.");
    } catch {
      getSelection().selectAllChildren(source);
      ownerSays("Copying isn't available. The link is selected, so copy it yourself.");
    }
  }

  function inviteRow(invite) {
    const what = "invite, " + inviteSummary(invite);
    const controls = document.createElement("div");
    controls.className = "community-row-actions";
    const item = row(invite.link, inviteSummary(invite), controls);
    controls.append(
      button("Copy", "button", () => void copy(invite.link, item.querySelector("p")), "Copy " + what),
      button("Remove", "button quiet", () => void ownerAction(async () => {
        await call("/invites/" + encodeURIComponent(invite.id), "DELETE");
        item.remove();
        $("community-create").focus();
        ownerSays("Invite removed. Its link no longer works.");
      }), "Remove " + what),
    );
    return item;
  }

  function memberRow(member) {
    const self = member.id === status.account?.id;
    const summary = memberSummary(member, self);
    if (self || member.role === "owner") return row(member.name, summary);
    const confirm = document.createElement("div");
    confirm.className = "community-confirm";
    confirm.hidden = true;
    const question = document.createElement("p");
    question.textContent = "Remove " + member.name + "? Their account is deleted and that Discord user can't rejoin unless you let them back in.";
    const remove = button("Remove", "button quiet", () => {
      confirm.hidden = false;
      remove.hidden = true;
      keep.focus();
    }, "Remove " + member.name);
    const keep = button("Keep", "button", () => {
      confirm.hidden = true;
      remove.hidden = false;
      remove.focus();
    });
    const yes = button("Remove for good", "button primary", () => void ownerAction(async () => {
      await call("/accounts/" + encodeURIComponent(member.id), "DELETE");
      item.remove();
      $("community-members-title").focus();
      ownerSays(member.name + " was removed.");
      showRemoved((await call("/blocked")).blocked);
    }));
    const answers = document.createElement("div");
    answers.className = "community-row-actions";
    answers.append(yes, keep);
    confirm.append(question, answers);
    const item = row(member.name, summary, remove, confirm);
    return item;
  }

  function removedRow(player) {
    const back = button("Let back in", "button", () => void ownerAction(async () => {
      await call("/blocked/" + encodeURIComponent(player.id), "DELETE");
      item.remove();
      $("community-removed-section").hidden = !$("community-removed").children.length;
      $("community-members-title").focus();
      ownerSays(player.name + " can join again, but needs a new invite.");
    }), "Let " + player.name + " back in");
    const item = row(player.name, removedSummary(player), back);
    return item;
  }

  function showRemoved(players) {
    $("community-removed").replaceChildren(...players.map(removedRow));
    $("community-removed-section").hidden = !players.length;
  }

  async function ownerAction(work) {
    ownerSays("");
    try {
      await work();
    } catch (error) {
      ownerSays(error.message);
      void check(); // The sign-in may have ended or the server gone away.
    }
  }

  function loadOwner() {
    return ownerAction(async () => {
      const [{ invites }, { accounts }, { blocked }] = await Promise.all([call("/invites"), call("/accounts"), call("/blocked")]);
      $("community-invites").replaceChildren(...invites.map(inviteRow));
      $("community-members").replaceChildren(...accounts.map(memberRow));
      showRemoved(blocked);
    });
  }

  open.addEventListener("click", () => {
    dialog.showModal();
    problem = "";
    ownerLoaded = false;
    render();
    void check();
  });
  $("close-community").addEventListener("click", () => dialog.close());
  dialog.addEventListener("close", () => {
    clearTimeout(timer);
    $("community-delete-confirm").hidden = true;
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
  $("community-updates").addEventListener("click", () => {
    dialog.close();
    $("open-update").click();
  });
  $("community-delete").addEventListener("click", () => {
    say("community-delete-question", "Delete your account on " + serverName(status.server) + "? This removes the account, your Discord name and ID, and your sign-ins on all devices. Copies can stay in the server's backups for up to 14 days. "
      + "Your plan, missions and earnings on this computer are kept. You'd need a new invite to join again.");
    $("community-delete-confirm").hidden = false;
    $("community-delete-no").focus();
  });
  $("community-delete-no").addEventListener("click", () => {
    $("community-delete-confirm").hidden = true;
    $("community-delete").focus();
  });
  $("community-delete-yes").addEventListener("click", () => void act(() => call("/account", "DELETE")));
  $("community-invite-form").addEventListener("submit", (event) => {
    event.preventDefault();
    void ownerAction(async () => {
      const invite = await call("/invites", "POST", { uses: Number($("community-uses").value), days: Number($("community-days").value) });
      const item = inviteRow(invite);
      $("community-invites").prepend(item);
      item.querySelector("button").focus();
      ownerSays("Invite created. Copy the link and send it to who you're inviting.");
    });
  });
}

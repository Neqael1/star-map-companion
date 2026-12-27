// The web portal: joining with an invite link, and looking after a community from any browser.
// The session is a cookie this script can't read; the server decides what it allows.
import { createCommunityPanel, may } from "./community-panel.js";

const CHECK_EVERY = 60_000;
const ENDED = "Your sign-in has ended. Sign in again.";

/** What to say for the fixed words the server sends back after Discord; nothing for any other. */
export function problemText(code, community) {
  return {
    cancelled: "Sign-in was cancelled.",
    failed: "Signing in didn't work. Try again.",
    invite_required: "Joining " + community + " takes an invite. Paste your invite link below.",
    invite_invalid: "That invite link doesn't work. It may be used up or expired. Ask for a new one and paste it below.",
    blocked: "You were removed from " + community + ", so you can't join it again.",
  }[Object.hasOwn(Object.prototype, code) ? "" : code] ?? null;
}

export const inviteFromPath = (path) => /^\/invite\/([^/]{1,100})\/?$/.exec(path)?.[1] ?? null;

/** What was pasted, as `{invite}` to send or `{problem}` to say. A link must be for this community. */
export function pastedInvite(text, host) {
  const value = String(text ?? "").trim();
  if (!value) return { problem: "Paste your invite link first." };
  if (/^[0-9a-z-]{12,20}$/i.test(value)) return { invite: value };
  try {
    const url = new URL(value.includes("://") ? value : "https://" + value);
    const invite = inviteFromPath(url.pathname);
    if (invite && url.host === host) return { invite };
    if (invite) return { problem: "That link is for another community, at " + url.host + ". Open it in your browser." };
  } catch {
    // Said below, as for any other text.
  }
  return { problem: "That isn't a complete invite link. Copy the whole link and paste it again." };
}

/** Only the server's answer of a secure page, or one on this computer for testing, is gone to. */
export function isSignInUrl(value) {
  try {
    const { protocol, hostname } = new URL(value);
    return protocol === "https:" || protocol === "http:" && ["127.0.0.1", "localhost"].includes(hostname);
  } catch {
    return false;
  }
}

/** Inviting comes first for whoever may. */
export const portalSections = (account) => [may(account, "invite") && "invites", "members", "ranks", may(account, "view_log") && "activity", "account"].filter(Boolean);

export function sectionFor(hash, account) {
  const sections = portalSections(account);
  const wanted = String(hash).replace(/^#/, "");
  return sections.includes(wanted) ? wanted : sections[0];
}

export const roleName = (account) => account.role === "owner" ? "Owner" : account.rank?.name ?? "Member";

export const shareData = (community, link) => ({ title: "Star Map Companion", text: "Join " + community + " on Star Map Companion", url: link });

function start() {
  const $ = (id) => document.getElementById(id);
  const community = document.querySelector('meta[name="community"]').content;
  const invite = inviteFromPath(location.pathname);
  const views = ["loading", "down", "sign-in", "welcome", "app"];
  let view = null;
  let account = null;
  let checks = 0; // Only the newest answer about who we are counts.
  let notice = "";

  async function api(path, method = "GET", body) {
    let response;
    try {
      response = await fetch("/v1" + path, {
        method, cache: "no-store",
        headers: { "x-star-map-api": "1", ...body && { "Content-Type": "application/json" } },
        ...body && { body: JSON.stringify(body) },
      });
    } catch {
      throw Object.assign(new Error("Can't reach " + community + ". Check your connection and try again."), { status: 0 });
    }
    const result = response.status === 204 ? {} : await response.json().catch(() => null);
    if (response.ok && result) return result;
    throw Object.assign(new Error(result?.message ?? community + " can't be reached right now."), { status: response.status });
  }

  /** As `api`, for what only somebody signed in may ask. */
  async function call(path, method, body) {
    try {
      return await api(path, method, body);
    } catch (error) {
      if (error.status === 401) ended(ENDED);
      throw error;
    }
  }

  const share = navigator.share ? (link) => navigator.share(shareData(community, link)) : null;
  const panel = createCommunityPanel({ root: $("community-panels"), call, recheck: check, share, featureNew: true, subheading: "h3" });

  const say = (id, text) => {
    // Unchanged text stays put, so a screen reader doesn't repeat it.
    if ($(id).textContent !== text) $(id).textContent = text;
  };

  function banner(text, retry = false) {
    $("banner").hidden = !text;
    $("banner-retry").hidden = !retry;
    say("banner-text", text);
  }

  /** Changes what the page shows. After the first time the keyboard goes to the new heading. */
  function go(next) {
    const moved = view && view !== "loading" && view !== next;
    view = next;
    for (const name of views) $("view-" + name).hidden = name !== next;
    if (moved) $("view-" + next).querySelector("h1").focus();
  }

  function ended(text) {
    if (!account) return;
    account = null;
    checks += 1;
    notice = text;
    renderApp();
    banner("");
    signInPage();
  }

  function signInPage() {
    const invited = Boolean(invite);
    $("sign-title").textContent = invited ? "You're invited to " + community : community;
    say("sign-about", invited ? community + " is a private community of Star Citizen players. Joining takes a Discord account." : "A private community of Star Citizen players.");
    $("signed-already").hidden = !account;
    say("signed-already-text", account ? "You're already signed in as " + account.name + "." : "");
    $("sign-in").hidden = Boolean(account);
    $("sign-in").textContent = invited ? "Join with Discord" : "Sign in with Discord";
    $("paste-form").hidden = invited || Boolean(account);
    $("privacy").hidden = Boolean(account);
    $("have-app").hidden = !invited;
    $("sign-notice").hidden = !notice;
    say("sign-notice", notice);
    go("sign-in");
  }

  function renderApp() {
    const section = account && sectionFor(location.hash, account);
    if (account) {
      if (location.hash && location.hash !== "#" + section) history.replaceState(null, "", "#" + section);
      const sections = portalSections(account);
      for (const link of $("nav").children) {
        link.hidden = !sections.includes(link.dataset.section);
        if (link.dataset.section === section) link.setAttribute("aria-current", "page");
        else link.removeAttribute("aria-current");
      }
      say("who", account.name + " · " + roleName(account));
      say("account-name", account.name);
      say("account-role", roleName(account));
      say("account-role-label", account.role === "owner" ? "Role" : "Rank");
    }
    $("account").hidden = section !== "account";
    panel.show({ account, identity: account?.id ?? null, section: section && section !== "account" ? section : null, visible: true });
  }

  /** Asks who we are, so that a new rank or an ended sign-in shows. */
  async function check() {
    if (!account) return;
    const request = ++checks;
    try {
      const next = await api("/me");
      if (request !== checks) return;
      account = next;
      banner("");
      if (view === "app") renderApp();
    } catch (error) {
      if (request !== checks) return;
      if (error.status === 401) ended(ENDED);
      else banner(error.message, true);
    }
  }

  async function boot() {
    const address = new URL(location.href);
    const problem = address.searchParams.get("problem");
    const joined = address.searchParams.has("joined");
    if (problem !== null || joined) history.replaceState(null, "", address.pathname + address.hash);
    notice = problem === null ? "" : problemText(problem, community) ?? "";
    go("loading");
    try {
      account = await api("/me");
    } catch (error) {
      if (error.status !== 401) {
        say("down-text", error.message);
        go("down");
        return;
      }
      account = null;
      if (joined) notice = "Signing in didn't stick. Allow cookies for this site, then sign in again.";
    }
    if (account) sessionStorage.removeItem("invite");
    // A link that didn't get through is kept, so it needn't be found again.
    else if (problem === "cancelled" || problem === "failed") $("paste").value = sessionStorage.getItem("invite") ?? "";
    if (invite || !account) {
      signInPage();
      if (!invite && problem?.startsWith("invite_")) $("paste").focus();
      return;
    }
    banner(notice);
    if (joined) go("welcome");
    else {
      go("app");
      renderApp();
    }
  }

  /** Off to Discord. Only ever from a press, so opening a link never joins anything. */
  async function signIn(code) {
    const buttons = [$("sign-in"), $("paste-join"), $("sign-again")];
    for (const button of buttons) button.disabled = true;
    $("sign-notice").hidden = true;
    say("sign-notice", "");
    try {
      const { url } = await api("/web/sign-in", "POST", { invite: code });
      if (!isSignInUrl(url)) throw new Error("The server's sign-in address isn't a secure web address.");
      if (code) sessionStorage.setItem("invite", code);
      location.assign(url);
    } catch (error) {
      for (const button of buttons) button.disabled = false;
      notice = error.message;
      $("sign-notice").hidden = false;
      say("sign-notice", notice);
    }
  }

  async function copy(text, source, status) {
    try {
      await navigator.clipboard.writeText(text);
      status.textContent = "Copied.";
    } catch {
      if (source) getSelection().selectAllChildren(source);
      status.textContent = source ? "Copying isn't available. It is selected, so copy it yourself." : "Copying isn't available. Copy the address from your browser.";
    }
  }

  async function leave(path, text) {
    say("account-problem", "");
    try {
      await call(path, "DELETE");
      history.replaceState(null, "", "/");
      ended(text);
    } catch (error) {
      say("account-problem", error.message);
      void check();
    }
  }

  $("sign-in").addEventListener("click", () => void signIn(invite));
  $("sign-again").addEventListener("click", () => void signIn(invite));
  $("paste-form").addEventListener("submit", (event) => {
    event.preventDefault();
    const pasted = pastedInvite($("paste").value, location.host);
    say("paste-problem", pasted.problem ?? "");
    $("paste").setAttribute("aria-invalid", String(Boolean(pasted.problem)));
    if (pasted.problem) $("paste").focus();
    else void signIn(pasted.invite);
  });
  $("paste").addEventListener("input", () => {
    say("paste-problem", "");
    $("paste").removeAttribute("aria-invalid");
  });
  $("copy-link").addEventListener("click", () => void copy(location.origin + location.pathname, null, $("link-copied")));
  for (const code of document.querySelectorAll("[data-address]")) code.textContent = location.origin;
  for (const button of document.querySelectorAll("[data-copy-address]")) {
    const where = button.closest("#account") ?? $("view-welcome");
    button.addEventListener("click", () => void copy(location.origin, where.querySelector("[data-address]"), where.querySelector("[data-address-copied]")));
  }
  $("welcome-continue").addEventListener("click", () => {
    go("app");
    renderApp();
  });
  $("down-retry").addEventListener("click", () => void boot());
  $("banner-retry").addEventListener("click", () => {
    panel.retry();
    void check();
  });
  $("sign-out").addEventListener("click", () => void leave("/session", "You're signed out."));
  $("sign-out-all").addEventListener("click", () => void leave("/sessions", "You're signed out on all devices."));
  $("delete").addEventListener("click", () => {
    $("delete-confirm").hidden = false;
    $("delete-no").focus();
  });
  $("delete-no").addEventListener("click", () => {
    $("delete-confirm").hidden = true;
    $("delete").focus();
  });
  $("delete-yes").addEventListener("click", () => void leave("/me", "Your account was deleted."));
  window.addEventListener("hashchange", () => {
    if (view !== "app" || !account) return;
    $("delete-confirm").hidden = true;
    say("account-problem", "");
    renderApp();
    void check();
  });
  // Coming back from Discord with the Back button finds the buttons as they were left.
  window.addEventListener("pageshow", () => {
    for (const button of [$("sign-in"), $("paste-join"), $("sign-again")]) button.disabled = false;
  });
  const timed = () => {
    if (document.visibilityState !== "visible" || view !== "app") return;
    panel.retry();
    void check();
  };
  setInterval(timed, CHECK_EVERY);
  document.addEventListener("visibilitychange", timed);
  window.addEventListener("online", timed);

  void boot();
}

if (typeof document !== "undefined") start();

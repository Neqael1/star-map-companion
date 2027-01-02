// The web portal: joining with an invite link, and looking after a community from any browser.
// The session is a cookie this script can't read; the server decides what it allows.
import { createCommunityPanel, may } from "./community-panel.js";
import { createHaulBoard, haulFromHash } from "./hauls.js";
import { createOperationsPanel, operationFromHash } from "./operations-panel.js";
import { bindForm, isSignInUrl, talkTo } from "./private-account.js";

const CHECK_EVERY = 60_000;
const OPERATIONS_EVERY = 15_000;
const WITHIN = 20_000; // Hauls and operations do one thing at a time, so they can't wait for an answer that never comes.
/** What an address leads to also after signing in first: hauls, operations, or one of these. */
const LINKED = /^#(?:hauls|operations)(?:\/.+)?$/s;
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

/** Inviting comes first for whoever may. */
export const portalSections = (account) => [may(account, "invite") && "invites", "hauls", "operations", "members", "ranks", may(account, "view_log") && "activity", "account"].filter(Boolean);

export function sectionFor(hash, account) {
  const sections = portalSections(account);
  const wanted = haulFromHash(hash) !== null ? "hauls" : operationFromHash(hash) !== null ? "operations" : String(hash).replace(/^#/, "");
  return sections.includes(wanted) ? wanted : sections[0];
}

export const roleName = (account) => account.role === "owner" ? "Owner" : account.rank?.name ?? "Member";

export const shareData = (community, link) => ({ title: "Star Map Companion", text: "Join " + community + " on Star Map Companion", url: link });

/** What this tab keeps for itself. A browser can refuse that. */
function tabStorage() {
  try {
    return sessionStorage;
  } catch {
    return null;
  }
}

function start() {
  const $ = (id) => document.getElementById(id);
  const community = document.querySelector('meta[name="community"]').content;
  // Whether the server also has accounts with only a username and a password.
  const accounts = document.querySelector('meta[name="private-accounts"]').content === "on";
  const api = talkTo(community);
  const invite = inviteFromPath(location.pathname);
  const views = ["loading", "down", "sign-in", "create", "welcome", "app"];
  let view = null;
  let account = null;
  let checks = 0; // Only the newest answer about who we are counts.
  let notice = "";
  let joining = null; // The invite a private account is being made with.
  let another = false; // Somebody signed in wants to use the link with another account.

  /** As `api`, for what only somebody signed in may ask. */
  async function call(path, method, body, within) {
    const whose = account?.id;
    try {
      return await api(path, method, body, within);
    } catch (error) {
      if (error.status === 401 && whose === account?.id) ended(ENDED);
      throw error;
    }
  }

  const share = navigator.share ? (link) => navigator.share(shareData(community, link)) : null;
  const panel = createCommunityPanel({ root: $("community-panels"), call, recheck: check, share, featureNew: true, subheading: "h3", resetPasswords: accounts });
  const hauls = createHaulBoard({
    root: $("hauls-section"), recheck: check,
    call: (path, method, body) => call(path, method, body, WITHIN),
    toList() {
      history.replaceState(null, "", "#hauls");
      renderApp();
    },
  });

  const noOperations = { state: "loading", server: location.host, revision: 0, upcoming: [], past: [] };
  let heard = noOperations; // What the server said last about operations.
  const operations = createOperationsPanel({
    root: $("operations-section"), level: 2, recheck: check, waiting: noOperations, storage: tabStorage(),
    call: (path, method, body) => call(path, method, body, WITHIN),
    delay: ({ hidden, shown }) => hidden || !shown ? null : OPERATIONS_EVERY,
    async read() {
      const own = { me: account?.id, manage: may(account, "manage_operations") };
      try {
        heard = { ...noOperations, ...await call("/operations", "GET", undefined, WITHIN), state: "ready" };
      } catch (error) {
        heard = { ...heard, state: "unreachable", message: error.message };
      }
      return { ...heard, ...own };
    },
    address: (id) => "#operations" + (id === null ? "" : "/" + encodeURIComponent(id)),
    linkTo: (id) => location.origin + "/#operations/" + encodeURIComponent(id),
    goTo(id, replace) {
      history[replace ? "replaceState" : "pushState"](null, "", "#operations" + (id === null ? "" : "/" + encodeURIComponent(id)));
      renderApp();
    },
  });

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
    const choosing = !account || another;
    $("sign-title").textContent = invited ? "You're invited to " + community : community;
    say("sign-about", invited ? community + " is a private community of Star Citizen players. " + (accounts ? "Join with Discord, or with only a username and a password." : "Joining takes a Discord account.") : "A private community of Star Citizen players.");
    $("signed-already").hidden = !account;
    say("signed-already-text", account ? "You're already signed in as " + account.name + "." : "");
    $("sign-again").hidden = $("sign-again-note").hidden = another;
    $("sign-in").hidden = !choosing;
    $("sign-in").textContent = invited ? "Join with Discord" : "Sign in with Discord";
    $("paste-form").hidden = invited || Boolean(account);
    $("private-join").hidden = !accounts || !invited || !choosing;
    $("private-or").hidden = !accounts || invited || !choosing;
    if (!accounts || !choosing || !invited) $("private-form").hidden = !accounts || !choosing;
    $("privacy").hidden = !choosing;
    $("have-app").hidden = !invited;
    $("sign-notice").hidden = !notice;
    say("sign-notice", notice);
    go("sign-in");
  }

  function renderApp() {
    const section = account && sectionFor(location.hash, account);
    const haul = section === "hauls" ? haulFromHash(location.hash) : null;
    const operation = section === "operations" ? operationFromHash(location.hash) : null;
    if (account) {
      if (location.hash && location.hash !== "#" + section && haul === null && operation === null) history.replaceState(null, "", "#" + section);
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
      const own = account.sign_in === "private";
      $("password-part").hidden = !accounts || !own;
      $("password-form").elements.username.value = own ? account.name : "";
      say("delete-question", "Delete your account in " + community + "? This removes the account, your " + (own ? "username and password" : "Discord name and ID") + ", and your sign-ins on all devices. Your sign-ups for operations are removed, and those you planned stay without your name. Copies can stay in the server's backups for up to 14 days. You'd need a new invite to join again.");
    }
    $("account").hidden = section !== "account";
    panel.show({ account, identity: account?.id ?? null, section: section && !["account", "hauls", "operations"].includes(section) ? section : null, visible: true });
    hauls.show({ account, manage: may(account, "manage_hauls"), shown: section === "hauls", haul });
    if (!account) heard = noOperations;
    operations.show({ identity: account?.id ?? null, open: Boolean(account), shown: section === "operations", operation });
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
    if (account) {
      sessionStorage.removeItem("invite");
      // The link to a haul or an operation that led here before signing in.
      const link = sessionStorage.getItem("link");
      sessionStorage.removeItem("link");
      if (link && !invite && !location.hash) history.replaceState(null, "", link);
    }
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

  /** Signing in leads away from this page, and back without what its address said about a haul or an operation. */
  function keepLink() {
    if (LINKED.test(location.hash)) sessionStorage.setItem("link", location.hash);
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
      keepLink();
      location.assign(url);
    } catch (error) {
      for (const button of buttons) button.disabled = false;
      notice = error.message;
      $("sign-notice").hidden = false;
      say("sign-notice", notice);
    }
  }

  /** Where the server says after a sign-in with a password. It is always this page again. */
  function arrive({ url }) {
    if (!["/", "/?joined=1"].includes(url)) throw new Error("The server's answer isn't one this page knows.");
    keepLink();
    location.assign(url);
  }

  function createWith(code) {
    joining = code;
    go("create");
  }

  /** The invite that was pasted. Otherwise says what is wrong with it. */
  function readPasted() {
    const pasted = pastedInvite($("paste").value, location.host);
    say("paste-problem", pasted.problem ?? "");
    $("paste").setAttribute("aria-invalid", String(Boolean(pasted.problem)));
    if (pasted.problem) $("paste").focus();
    return pasted.invite ?? null;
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
      operations.forgetDraft();
      history.replaceState(null, "", "/");
      ended(text);
    } catch (error) {
      say("account-problem", error.message);
      void check();
    }
  }

  $("sign-in").addEventListener("click", () => void signIn(invite));
  $("sign-again").addEventListener("click", () => {
    if (!accounts) return void signIn(invite);
    another = true;
    signInPage();
    $("sign-in").focus();
  });
  $("paste-form").addEventListener("submit", (event) => {
    event.preventDefault();
    const pasted = readPasted();
    if (pasted) void signIn(pasted);
  });
  $("paste-create").addEventListener("click", () => {
    const pasted = readPasted();
    if (pasted) createWith(pasted);
  });
  $("create").addEventListener("click", () => createWith(invite));
  $("create-back").addEventListener("click", () => {
    creating.clear();
    signInPage();
  });
  $("private-open").addEventListener("click", () => {
    const form = $("private-form");
    form.hidden = !form.hidden;
    $("private-open").setAttribute("aria-expanded", String(!form.hidden));
    if (!form.hidden) form.elements.username.focus();
  });
  bindForm($("private-form"), async ({ username, current }) => {
    arrive(await api("/web/private/sign-in", "POST", { username, password: current, invite }));
  });
  const creating = bindForm($("create-form"), async ({ username, password }) => {
    arrive(await api("/web/private/account", "POST", { username, password, invite: joining }));
  });
  const changing = bindForm($("password-form"), async ({ current, password }) => {
    say("password-changed", "");
    await call("/web/private/password", "POST", { current, new: password });
    changing.clear();
    say("password-changed", "Your password is changed. You're signed out everywhere else.");
  });
  $("password-form").addEventListener("input", () => say("password-changed", ""));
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
    void hauls.refresh();
    void operations.look();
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
    void hauls.refresh();
    void operations.look();
    void check();
  };
  setInterval(timed, CHECK_EVERY);
  document.addEventListener("visibilitychange", timed);
  window.addEventListener("online", timed);
  window.addEventListener("beforeunload", (event) => {
    if (operations.isWriting()) event.preventDefault();
  });

  if (accounts) {
    $("paste-create").hidden = false;
    say("sign-again-note", "For joining with another account, or for a link that makes you an owner.");
    say("welcome-sign-in", "Sign in there the same way as here. No invite is needed for that.");
    say("privacy", "With Discord, this community's server stores your Discord name and ID. With a private account, it stores your username and a hash of your password, from which the password can't be read. It gets no email address, and nothing from the game unless you share it in the app. Other members see your name, rank, when you joined and the hauls you post, fly parts of or join the crew of, and how you answer for operations, and the activity log keeps what was done for 90 days. Signing in here keeps this browser signed in for 7 days with a cookie. With a password, another cookie lets the server know this browser for a year, so that others who guess at your password can't keep you out.");
  }
  void boot();
}

if (typeof document !== "undefined") start();

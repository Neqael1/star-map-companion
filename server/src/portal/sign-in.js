// The page the app opens for signing in. It ends at the app on this computer, with a one-time code for it.
import { bindForm, isSignInUrl, talkTo } from "./private-account.js";

/** What the app put in the address. The server checks it. */
export function appFrom(search) {
  const asked = new URLSearchParams(search);
  return { port: Number(asked.get("port")), state: asked.get("state"), challenge: asked.get("challenge") };
}

/** Only the app that asked is gone back to. */
export function isAppAddress(value, port) {
  try {
    return new URL(value).origin === "http://127.0.0.1:" + port;
  } catch {
    return false;
  }
}

function start() {
  const $ = (id) => document.getElementById(id);
  const api = talkTo(document.querySelector('meta[name="community"]').content);
  const app = appFrom(location.search);

  function back(url) {
    if (!isAppAddress(url, app.port)) throw new Error("The server's answer doesn't lead back to Star Map Companion.");
    location.assign(url);
  }
  bindForm($("private-form"), async ({ username, current }) => {
    back((await api("/web/private/sign-in", "POST", { username, password: current, app })).url);
  });
  const create = bindForm($("create-form"), async ({ username, password }) => {
    back((await api("/web/private/account", "POST", { username, password, app })).url);
  });

  function go(view) {
    for (const name of ["sign-in", "create"]) $("view-" + name).hidden = name !== view;
  }
  $("create").addEventListener("click", () => {
    go("create");
    $("view-create").querySelector("h1").focus();
  });
  $("create-back").addEventListener("click", () => {
    create.clear();
    go("sign-in");
    $("create").focus();
  });
  $("sign-in").addEventListener("click", async () => {
    $("sign-in").disabled = true;
    $("sign-notice").textContent = "";
    try {
      const { url } = await api("/web/sign-in", "POST", { app });
      if (!isSignInUrl(url)) throw new Error("The server's sign-in address isn't a secure web address.");
      location.assign(url);
    } catch (error) {
      $("sign-in").disabled = false;
      $("sign-notice").textContent = error.message;
    }
  });
  // Coming back from Discord with the Back button finds the button as it was left.
  window.addEventListener("pageshow", () => { $("sign-in").disabled = false; });
}

if (typeof document !== "undefined") start();

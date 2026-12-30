// The page for a link to set a new password. Opening it asks the server nothing, so it uses nothing up.
import { bindForm, talkTo } from "./private-account.js";

export const resetFromPath = (path) => /^\/reset\/([\w-]{43})\/?$/.exec(path)?.[1] ?? null;

function start() {
  const $ = (id) => document.getElementById(id);
  const api = talkTo(document.querySelector('meta[name="community"]').content);
  const code = resetFromPath(location.pathname);

  bindForm($("reset-form"), async ({ password }) => {
    if (!code) throw new Error("This link isn't complete. Copy the whole link and open it again.");
    const { url, username } = await api("/web/private/reset", "POST", { code, password });
    // The link is used up, so it needn't stay in the history.
    if (url === "/") {
      location.replace(url);
      return;
    }
    history.replaceState(null, "", "/reset/done");
    $("done-text").textContent = "The new password for " + username + " is set. Sign in with it in Star Map Companion, under Community.";
    $("view-reset").hidden = true;
    $("view-done").hidden = false;
    $("view-done").querySelector("h1").focus();
  });
}

if (typeof document !== "undefined") start();

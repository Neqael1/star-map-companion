const LEGACY_STORAGE_KEY = "star-map-companion-telemetry";
const POLL_INTERVAL_MS = 3000;

function takeLegacySettings() {
  try {
    const value = localStorage.getItem(LEGACY_STORAGE_KEY);
    localStorage.removeItem(LEGACY_STORAGE_KEY);
    const saved = JSON.parse(value);
    return saved && typeof saved.passphrase === "string" && saved.passphrase.trim() ? saved : null;
  } catch {
    return null;
  }
}

export function createLiveTelemetry({ onSnapshot, onStatus, shared = false }) {
  const endpoint = shared ? "/api/mobile-telemetry" : "/api/telemetry";
  let background = {};
  let monitoring = false;
  let migrationChecked = shared;
  let generation = 0;
  let lastStatus;
  let lastSnapshot;

  function status(message, phase) {
    const state = [message, phase, background.configured, background.remembered].join("|");
    if (lastStatus === state) return;
    lastStatus = state;
    onStatus(message, phase);
  }

  function settings() {
    const { configured, remembered } = background;
    return { configured, remembered };
  }

  function apply(next) {
    background = next;
    if (next.snapshot && next.updated_at !== lastSnapshot) {
      lastSnapshot = next.updated_at;
      onSnapshot(next.snapshot);
    } else if (!next.snapshot) {
      lastSnapshot = null;
    }
    const message = shared && next.phase === "idle" ?
      "Waiting for game telemetry from your computer." : next.message;
    status(!shared && next.warning ? message + " " + next.warning : message, next.phase);
  }

  async function read(path, options) {
    const response = await fetch(path, options);
    const result = await response.json().catch(() => null);
    if (!response.ok || typeof result?.phase !== "string") {
      const closed = shared && [401, 403].includes(response.status);
      throw Object.assign(new Error(closed ? "Phone sharing ended. Open a new code from your computer." :
        result?.error || "Could not read background telemetry."), { phase: closed ? "ended" : "offline" });
    }
    return result;
  }

  async function command(path, method, data) {
    if (shared) return;
    const action = ++generation;
    migrationChecked = true;
    try {
      const options = data ? { method, headers: { "Content-Type": "application/json" }, body: JSON.stringify(data) } : { method };
      const state = await read(path, options);
      if (generation === action) apply(state);
    } catch (error) {
      if (generation === action) status(error.message, "blocked");
    }
  }

  async function refresh() {
    const request = generation;
    try {
      const state = await read(endpoint);
      if (request !== generation) return;
      apply(state);
      if (!migrationChecked && state.phase !== "restoring") {
        migrationChecked = true;
        const old = takeLegacySettings();
        if (old && !state.configured && !state.remembered) {
          await command(endpoint, "POST", {
            passphrase: old.passphrase,
            remember: true,
            enabled: old.enabled === true,
          });
        }
      }
    } catch (error) {
      if (request === generation) {
        // A failed fetch only carries the browser's own wording.
        status(error.phase ? error.message : shared ? "Could not reach your computer. Trying again." :
          "Could not reach Star Map Companion. Check that it is still running.", error.phase ?? "offline");
      }
    } finally {
      setTimeout(refresh, POLL_INTERVAL_MS);
    }
  }

  function start(passphrase, remember) {
    takeLegacySettings();
    return command(endpoint, "POST", { passphrase, remember });
  }

  function stop() {
    return command(endpoint + "/pause", "POST");
  }

  function forget() {
    takeLegacySettings();
    return command(endpoint, "DELETE");
  }

  function resume(userInitiated = false) {
    if (userInitiated) return command(endpoint + "/resume", "POST");
    if (!monitoring) {
      monitoring = true;
      void refresh();
    }
  }

  return { start, stop, forget, settings, resume };
}

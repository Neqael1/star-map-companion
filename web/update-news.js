/** What to tell the player about an update, or null if there is nothing they weren't told. */
export function updateNews({ state, latest, version, can_install: canInstall, automatic }, told) {
  if (!latest || latest === version) return null;
  const ready = state === "installed";
  // One that is about to be installed by itself is worth a word when it is ready.
  if (!ready && !(state === "available" && !(automatic && canInstall))) return null;
  const key = state + " " + latest;
  if (key === told) return null;
  return { key, text: ready ? "Version " + latest + " is ready. Restart when it suits you." : "Version " + latest + " is available." };
}

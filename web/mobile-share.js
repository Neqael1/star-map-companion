export const planStorageKey = "star-map-companion-plan";
export const pairedView = document.documentElement.dataset.companion === "paired";

function drawCode(matrix) {
  const modules = 4;
  const pixels = 8;
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = (matrix.length + 2 * modules) * pixels;
  canvas.setAttribute("role", "img");
  canvas.setAttribute("aria-label", "QR code for the mobile companion");
  const context = canvas.getContext("2d");
  context.fillStyle = "#fff";
  context.fillRect(0, 0, canvas.width, canvas.height);
  context.fillStyle = "#000";
  for (const [y, row] of matrix.entries()) {
    for (const [x, filled] of row.entries()) {
      if (filled) context.fillRect((x + modules) * pixels, (y + modules) * pixels, pixels, pixels);
    }
  }
  return canvas;
}

function readPlan() {
  try {
    const plan = JSON.parse(localStorage.getItem(planStorageKey));
    if (plan && typeof plan.start === "string" && Array.isArray(plan.missions)) {
      const { start, end, ship, placements, missions, followGame, dismissedHauls, dismissedContract } = plan;
      const aboard = ship && placements?.[ship] ? { [ship]: placements[ship] } : {};
      return { start, end, ship, placements: aboard, missions, followGame, dismissedHauls, dismissedContract };
    }
  } catch {
    // The mobile browser can open an empty plan on its own.
  }
  return null;
}

let pendingShare;

/** Keep the companion's copy current, so a phone paired later starts from the latest plan. */
export function sharePlan() {
  clearTimeout(pendingShare);
  pendingShare = setTimeout(() => {
    const plan = readPlan();
    if (!plan) return;
    fetch("/api/mobile-share", {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(plan),
    }).catch(() => {}); // The next change, or starting to share, sends the plan again.
  }, 300);
}

export function bindPhoneSharing() {
  const open = document.getElementById("open-mobile");
  if (pairedView) {
    open.hidden = true;
    return;
  }

  const dialog = document.getElementById("mobile-dialog");
  const start = document.getElementById("mobile-share-start");
  const stop = document.getElementById("mobile-share-stop");
  const status = document.getElementById("mobile-share-status");
  const preview = document.getElementById("mobile-share-preview");
  const code = document.getElementById("mobile-share-qr");
  const link = document.getElementById("mobile-share-url");
  let invite = null;

  function render(message) {
    start.hidden = Boolean(invite);
    stop.hidden = !invite;
    preview.hidden = !invite;
    status.textContent = message || (invite ? "Scan the code with your phone or tablet camera." : "");
    link.value = invite?.url ?? "";
    code.replaceChildren(...(invite ? [drawCode(invite.qr)] : []));
  }

  async function update(method) {
    start.disabled = stop.disabled = true;
    try {
      const response = await fetch("/api/mobile-share", {
        method,
        ...(method === "POST" && {
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(readPlan()),
        }),
      });
      const result = response.status === 204 ? null : await response.json();
      if (!response.ok) throw new Error(result?.error || "Could not change phone sharing.");
      invite = result;
      render(method === "DELETE" ? "Phone sharing stopped." : "");
    } catch (error) {
      render(error.message || "Could not change phone sharing.");
    } finally {
      start.disabled = stop.disabled = false;
    }
  }

  open.addEventListener("click", () => {
    dialog.showModal();
    void update("GET");
  });
  document.getElementById("close-mobile").addEventListener("click", () => dialog.close());
  start.addEventListener("click", () => void update("POST"));
  stop.addEventListener("click", () => void update("DELETE"));
  link.addEventListener("focus", () => link.select());
}

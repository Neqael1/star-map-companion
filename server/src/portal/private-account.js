// Forms for private accounts, which have a username and a password, and how these pages talk to the server.
const USERNAME = /^[a-z0-9][a-z0-9_.-]{2,23}$/i;

/** Only the server's answer of a secure page, or one on this computer for testing, is gone to. */
export function isSignInUrl(value) {
  try {
    const { protocol, hostname } = new URL(value);
    return protocol === "https:" || protocol === "http:" && ["127.0.0.1", "localhost"].includes(hostname);
  } catch {
    return false;
  }
}

/**
 * Returns what asks the server of this page, and throws what to say if that fails. With `within`, an answer that
 * isn't there whole after so many milliseconds isn't waited for any longer. What was asked may still be done.
 */
export function talkTo(community) {
  return async function api(path, method = "GET", body, within = null) {
    const limit = new AbortController();
    const timer = within === null ? undefined : setTimeout(() => limit.abort(), within);
    let response;
    let result;
    try {
      response = await fetch("/v1" + path, {
        method, cache: "no-store",
        headers: { "x-star-map-api": "1", ...body && { "Content-Type": "application/json" } },
        ...body && { body: JSON.stringify(body) },
        ...within !== null && { signal: limit.signal },
      });
      result = response.status === 204 ? {} : await response.json().catch((error) => {
        if (limit.signal.aborted) throw error;
        return null;
      });
    } catch {
      throw Object.assign(new Error("Can't reach " + community + ". Check your connection and try again."), { status: 0 });
    } finally {
      clearTimeout(timer);
    }
    if (response.ok && result) return result;
    throw Object.assign(new Error(result?.message ?? community + " can't be reached right now."), { status: response.status, code: result?.error });
  };
}

/**
 * What is wrong with a form, as `{field, text}`, or null. `current` is a password one has, `password` a new one and
 * `again` the same. The server has the last word, and more reasons to refuse a password.
 */
export function formProblem({ username, current, password, again }) {
  if (username !== undefined && !username.trim()) return { field: "username", text: "Enter your username." };
  if (password !== undefined && username !== undefined && !USERNAME.test(username.trim())) {
    return { field: "username", text: "A username has 3 to 24 letters from A to Z, digits, or the characters _ - and . and starts with a letter or a digit." };
  }
  if (current === "") return { field: "current", text: "Enter your password." };
  if (password === undefined) return null;
  const length = [...password].length;
  if (length < 10 || length > 128) return { field: "password", text: "A password has 10 to 128 characters." };
  return again === password ? null : { field: "again", text: "The two passwords aren't the same." };
}

/** The server's reasons that are about one field, in the words of a page where one can try again at once. */
export function refusal({ code, message }) {
  if (code === "username_taken") return { field: "username", text: "Somebody in this community already has this username. Choose another." };
  return { field: code === "wrong_password" ? "current" : null, text: message };
}

/** `send(values)` does what the form is for, and throws what to say. */
export function bindForm(form, send) {
  const problem = form.querySelector("[role=alert]");
  const show = form.querySelector("[data-show]");
  const inputs = [...form.querySelectorAll("input")];
  const secret = inputs.filter((input) => input.type === "password");
  let busy = false;

  function reveal(shown) {
    for (const input of secret) input.type = shown ? "text" : "password";
    const many = secret.length > 1 ? "passwords" : "password";
    show.textContent = (shown ? "Hide " : "Show ") + many;
  }
  function say(found) {
    problem.textContent = found?.text ?? "";
    for (const input of inputs) {
      if (input.name === found?.field) input.setAttribute("aria-invalid", "true");
      else input.removeAttribute("aria-invalid");
    }
    if (found?.field) form.elements[found.field].focus();
  }
  function clear() {
    reveal(false);
    say(null);
    for (const input of secret) input.value = "";
  }

  reveal(false);
  show.addEventListener("click", () => reveal(secret[0].type === "password"));
  form.addEventListener("input", () => {
    if (problem.textContent) say(null);
  });
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (busy) return;
    // Browsers only offer to keep what is in a password field, and remember what is in others.
    reveal(false);
    const values = Object.fromEntries(inputs.map((input) => [input.name, input.value]));
    const found = formProblem(values);
    say(found);
    if (found) return;
    busy = true;
    form.setAttribute("aria-busy", "true");
    try {
      await send(values);
    } catch (error) {
      say(refusal(error));
    }
    busy = false;
    form.removeAttribute("aria-busy");
  });
  // Going back to this page must not bring a password back with it.
  window.addEventListener("pagehide", clear);
  return { clear };
}

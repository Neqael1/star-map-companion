// "Report a problem": the window, and the page's memory of its own errors. The page loads this by itself, before the
// planner and without any other script, so that a problem can also be reported when the planner doesn't start.

const PLAN_KEY = "star-map-companion-plan";
const REPORT_KEY = "star-map-companion-report";
const TYPING_PAUSE = 400;
const MAX_ERRORS = 20;
const MAX_ERROR = 500;
const MAX_SIDE = 1920;
const MAX_PICTURE = 1_000_000;
const MAX_FILE = 40_000_000;
const MAX_PIXELS = 60_000_000; // More than three 4K screens beside each other. Larger ones could fill the memory.

export const KINDS = {
  mission: "A mission or its places", cargo: "Cargo and loading", route: "Route and map",
  community: "Community", other: "Something else", idea: "An idea",
};
const KIND_OF_SCREEN = { plan: "route", map: "route", cargo: "cargo", missions: "mission", community: "community" };

/** What a report is about when it is begun on this screen, such as "missions" or "missions, community". */
export function kindFor(screen) {
  const names = String(screen).split(/[ ,]+/);
  return KIND_OF_SCREEN[names.includes("community") ? "community" : names[0]] ?? "other";
}

/** The pieces that are ticked until the player says otherwise. */
export const usualPieces = (kind) => ({ plan: !["idea", "community"].includes(kind), log: true, errors: kind !== "idea", from: false });

const cut = (text, length) => [...text].slice(0, length).join("");
const plural = (count, one, many = one + "s") => count + " " + (count === 1 ? one : many);
const list = (names) => names.length < 2 ? names.join("") : names.slice(0, -1).join(", ") + " and " + names.at(-1);

/* The page's own errors */

/** An error's text without what could tell who the player is: addresses, keys, and names in paths. */
export function cleanError(text, origin = "") {
  let clean = String(text ?? "");
  if (origin) clean = clean.replaceAll(origin + "/", "/");
  clean = clean
    // A file that can't be read is quoted by the browser.
    .replace(/(?:Unexpected|Expected|Unterminated|Bad)[^\n]* is not valid JSON/g, "Text that is not valid JSON")
    .replace(/\b[a-z][a-z0-9+.-]*:\/\/[^\s"'<>)]+/gi, "(address)")
    .replace(/[\w.+-]+@[\w-]+\.[\w.-]+/g, "(address)")
    .replace(/\b\d{1,3}(?:\.\d{1,3}){3}(?::\d+)?\b/g, "(address)")
    .replace(/([\\/](?:home|Users)[\\/]+)[^\\/\n"'<>:]+/gi, "$1…")
    // Only paths of the page itself have a query, and it can hold a key.
    .replace(/(\/[\w./-]*)[?#][^\s"':)]+/g, "$1")
    .replace(/[A-Za-z0-9_-]{20,}/g, (word) => /\d/.test(word) ? "(key)" : word)
    .replace(/[^\S\n]+/g, " ").replace(/\p{C}/gu, (sign) => sign === "\n" ? sign : "");
  return cut(clean.trim(), MAX_ERROR);
}

/** What went wrong and where, in a few lines. */
export function describeError(error, origin = "") {
  if (!(error instanceof Error)) return typeof error === "string" ? error : "Unknown error";
  const places = [...String(error.stack ?? "").matchAll(/(?:at )?([\w$.<>]*) ?[@(]*((?:https?:\/\/[^\s/)]+)\/[^\s)]*:\d+:\d+)/g)]
    .filter(([, , place]) => !origin || place.startsWith(origin + "/")).slice(0, 4)
    .map(([, name, place]) => "at " + (name && name !== "at" ? name + " " : "") + place);
  return [error.name + ": " + error.message, ...places].join("\n");
}

/** The last errors. One that comes again and again is kept once, with how often it came. */
export function createErrorMemory({ now = Date.now, origin = "" } = {}) {
  const kept = new Map();
  return {
    add(error) {
      const text = cleanError(error instanceof Error ? describeError(error, origin) : error, origin);
      if (!text) return;
      const key = text.replace(/\d+/g, "#");
      const times = (kept.get(key)?.times ?? 0) + 1;
      kept.delete(key);
      kept.set(key, { at: now(), text, times });
      if (kept.size > MAX_ERRORS) kept.delete(kept.keys().next().value);
    },
    list: () => [...kept.values()].map(({ at, text, times }) => {
      const often = times > 1 ? " (" + times + " times)" : "";
      return { at, text: cut(text, MAX_ERROR - often.length) + often };
    }),
  };
}

/** Remembers what nothing else in the page has caught. */
export function watchErrors(memory, target) {
  target.addEventListener("error", (event) => {
    const from = event.target;
    // A script, style or picture that didn't load has no message, only an element.
    if (from && from !== target) memory.add("Couldn't load " + (from.src || from.href || from.tagName));
    else if (!/ResizeObserver loop/.test(event.message) && !/-extension:/.test(event.filename)) {
      const { error, message, filename, lineno, colno } = event;
      const told = error instanceof Error && /:\d+:\d+/.test(error.stack ?? "");
      // A script that can't be read has no stack, only a place.
      memory.add(told ? error : message + (filename ? "\nat " + filename + ":" + lineno + ":" + colno : ""));
    }
  }, true);
  target.addEventListener("unhandledrejection", ({ reason }) => memory.add(reason instanceof Error ? reason : "Unhandled: " + describeError(reason)));
}

/* The picture */

/**
 * Writes a picture anew so that it has at most 1920 px and 1 MB. `encode({width, height}, quality)` gives a file.
 * What it draws is all that is left of the original, so nothing hidden in that goes along.
 */
export async function fitPicture({ width, height }, encode) {
  let scale = Math.min(1, MAX_SIDE / Math.max(width, height));
  for (let attempt = 0; attempt < 8; attempt++, scale *= .7) {
    const size = { width: Math.max(1, Math.round(width * scale)), height: Math.max(1, Math.round(height * scale)) };
    for (const quality of [.9, .75, .6]) {
      const blob = await encode(size, quality);
      if (!blob?.size) throw new Error("The browser couldn't write this picture.");
      if (blob.size <= MAX_PICTURE) return { blob, ...size };
    }
  }
  throw new Error("This picture couldn't be made small enough.");
}

/** Why a file can't be used as the picture, or "" when it's worth a try. */
export function pictureProblem({ type, size }) {
  if (!/^image\/(?!svg)/.test(type)) return "That isn't a picture the app can use. Choose a JPEG, PNG or WebP.";
  if (!size) return "That picture is empty.";
  return size > MAX_FILE ? "That picture is too big. Choose one below 40 MB." : "";
}

/** Draws a picture on white, as a JPEG has no see-through parts and would show them black. */
export function paint(context, picture, { width, height }) {
  context.imageSmoothingQuality = "high";
  context.fillStyle = "#fff";
  context.fillRect(0, 0, width, height);
  context.drawImage(picture, 0, 0, width, height);
}

async function shrinkPicture(file) {
  const problem = pictureProblem(file);
  if (problem) throw new Error(problem);
  const address = URL.createObjectURL(file);
  try {
    const picture = new Image();
    await new Promise((resolve, reject) => {
      picture.onload = resolve;
      picture.onerror = () => reject(new Error("That picture can't be read. It may be broken."));
      picture.src = address;
    });
    // The size is known before the picture is unpacked.
    const { naturalWidth: width, naturalHeight: height } = picture;
    if (!width || !height) throw new Error("That picture can't be read. It may be broken.");
    if (width * height > MAX_PIXELS) throw new Error("That picture is too big, " + width + " × " + height + " pixels.");
    await picture.decode().catch(() => { throw new Error("That picture can't be read. It may be broken."); });
    const canvas = document.createElement("canvas");
    const context = canvas.getContext("2d", { alpha: false });
    if (!context) throw new Error("The browser couldn't read this picture.");
    return await fitPicture({ width, height }, (size, quality) => {
      if (canvas.width !== size.width || canvas.height !== size.height) {
        Object.assign(canvas, size);
        try {
          paint(context, picture, size);
        } catch {
          throw new Error("That picture can't be read. It may be broken.");
        }
      }
      return new Promise((resolve) => canvas.toBlob(resolve, "image/jpeg", quality));
    });
  } finally {
    URL.revokeObjectURL(address);
  }
}

const base64 = (blob) => new Promise((resolve, reject) => {
  const reader = new FileReader();
  reader.onload = () => resolve(reader.result.slice(reader.result.indexOf(",") + 1));
  reader.onerror = () => reject(new Error("The picture couldn't be read."));
  reader.readAsDataURL(blob);
});

/* A report in words */

const SYSTEMS = { linux: "Linux", windows: "Windows", macos: "macOS" };
const asList = (value) => Array.isArray(value) ? value : [];

function stopLines(mission, placeName) {
  return [["Pick up at ", asList(mission?.pickups)], ["Deliver to ", asList(mission?.deliveries)]].flatMap(([verb, stops]) => stops.map((stop) => {
    const cargo = asList(stop?.cargo).map(({ commodity, amount, unit } = {}) => [amount, amount == null ? "" : unit ?? "SCU", amount != null && commodity && "of", commodity].filter(Boolean).join(" ")).filter(Boolean);
    return verb + (placeName(stop?.location) || stop?.location || "an unknown place") + (cargo.length ? ": " + cargo.join(", ") : "") + (stop?.completed ? " (done)" : "");
  }));
}

/** Everything in a report as [name, lines], in the order that somebody reads it. The raw text has every detail. */
export function readable(report, placeName = () => "") {
  const { kind, what, expected, app = {}, screen, ship, mission, plan, errors, log, from } = report;
  const place = (id) => placeName(id) || id;
  const missions = asList(plan?.missions);
  return [
    ["About", [KINDS[kind] ?? String(kind)]],
    [kind === "idea" ? "The idea" : "What happened", [what]],
    expected && ["What you expected", [expected]],
    ["App", ["Version " + app?.version + " on " + (SYSTEMS[app?.system] ?? "another system") + ", seen on a " + (app?.device === "phone" ? "phone or tablet" : "computer"), app?.browser]],
    ["Screen", [screen]],
    ship && ["Ship", [ship]],
    mission && ["Mission", [mission.title, ...stopLines(mission, placeName)]],
    plan && ["Plan", [
      plan.start && "Start: " + place(plan.start), plan.end && "Finish: " + place(plan.end),
      ...missions.flatMap((each) => [each?.title, ...stopLines(each, placeName)]),
      !missions.length && "No missions",
    ]],
    asList(errors).length && ["Errors", errors.map(({ at, text }) => new Date(at).toLocaleTimeString() + " " + text)],
    log && ["Game log", asList(log.lines)],
    from && ["Your name", [from]],
  ].filter(Boolean).map(([name, lines]) => [name, lines.filter(Boolean).map(String)]);
}

/**
 * What to report about an update that failed, or "" when the app can't be at fault: GitHub couldn't be reached or
 * asked, or another copy of the app was busy with it.
 */
export function updateProblem({ state, message }) {
  if (state !== "failed" || /^(?:Could not reach |GitHub |Another copy )/.test(message ?? "")) return "";
  return message ? "Updating the app failed: " + message : "The update couldn't be installed.";
}

/** What goes along, in one line. */
export function pieces({ mission, plan, errors, log, from }, picture = null) {
  return list([
    "what you wrote", "the app's version", "your system", mission && "the mission", plan && "your plan",
    log && plural(asList(log.lines).length, "line") + " of the game's log", asList(errors).length && plural(errors.length, "error"),
    picture && "the picture", from && "your name",
  ].filter(Boolean));
}

/** Only the form for a new issue on GitHub may be opened for a public report. */
export function publicAddress(value) {
  try {
    const url = new URL(value);
    return url.protocol === "https:" && url.host === "github.com" && !url.username && !url.password && /^\/[\w.-]+\/[\w.-]+\/issues\/new\/?$/.test(url.pathname) ? url : null;
  } catch {
    return null;
  }
}

/* The window */

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text !== undefined) node.textContent = text;
  if (className) node.className = className;
  return node;
}

/** Changes text only if it is another one, so that a screen reader doesn't repeat it. */
const write = (node, text) => {
  if (node.textContent !== text) node.textContent = text;
};

const CHECK = "This is what will be sent. Check it, then press the button again.";
const NOT_PRIVATELY = "This can't be sent privately any more, because you aren't signed in to a community that takes reports now.";
/** Refusals that say nothing against the report itself. */
const AGAIN = [undefined, "", "unreachable", "too_slow", "feedback_unavailable"];

/**
 * `call(path, method, body)` asks the app and throws what to say, with the `code` and `status` of a refusal.
 * `planner()` tells about the planner: {plan, missions: [{id, title}], ship, placeName(id), announce(text, action, label)}.
 * `screen()` names what is open, `save(id)` saves the report as a file, `shrink(file)` gives {blob, width, height} and
 * `encode(blob)` its base64. `storage` keeps what was typed while the page is loaded again.
 */
export function createFeedback({ dialog, call, planner, screen, memory, save, shrink, encode, storage, device, browser, clipboard }) {
  const $ = (id) => dialog.querySelector("#" + id);
  const say = (text) => write($("feedback-status"), text);
  let about = null; // The page as it was when the report was begun: {plan, missions, ship, placeName, screen, errors}.
  let form = null; // What the player sees in the fields, and which of them they changed.
  let draft = null; // The report that is shown: {signature, report, ways, tried, picture}.
  let asked = null; // The signature of the draft that the app is making.
  let latest = 0; // Only the newest answer is used.
  let timer;
  let ways = null; // As the app told last.
  let picture = null; // {blob, width, height, address}
  let reading = 0; // A picture that is being made smaller, which a newer one replaces.
  let sending = false;
  let step = "write";
  let next = null; // What "Start again" begins with.
  let kept = {}; // About the note above an earlier report: {now, isOther}.
  let held; // The draft that was on the screen when a button was pressed down.
  let checkNext = ""; // The button with which the player tried to send something they hadn't seen.
  let failed = ""; // Why the app couldn't make the report.

  /** Whether the community takes reports: "takes", "none", or "unknown" while it can't be asked. */
  const offer = () => ways && (ways.state ?? (ways.community === null ? "none" : "takes"));

  /* What is asked for */

  const mission = () => form.kind === "idea" ? null : form.mission || null;
  const text = () => form.what.trim();

  function request() {
    const parts = { ...form.pieces, log: form.pieces.log && Boolean(mission()) };
    return {
      kind: form.kind, what: text(), expected: form.kind === "idea" ? null : form.expected.trim() || null,
      screen: about.screen, ship: parts.plan ? about.ship : null, browser, device,
      errors: parts.errors ? about.errors : [],
      // The app finds the mission in the plan, so that is needed for either.
      plan: parts.plan || mission() ? about.plan : null, mission: mission(), with: parts,
    };
  }

  const signature = () => JSON.stringify(request());
  /**
   * Whether what is shown is what the fields say. A report that may have arrived already keeps its picture, since the
   * community takes each report once.
   */
  const isFresh = () => Boolean(draft && !draft.isOld && text() && draft.signature === signature() && (!draft.tried || draft.picture === picture));

  async function make() {
    clearTimeout(timer);
    if (!text() || isFresh() || sending) return;
    const wanted = signature();
    if (asked === wanted) return;
    const turn = ++latest;
    asked = wanted;
    let made;
    let problem = "";
    try {
      made = await call("/draft", "POST", JSON.parse(wanted));
      if (typeof made?.report?.id !== "string" || !made.ways) throw new Error("The app couldn't make the report.");
    } catch (error) {
      problem = error.message;
    }
    if (turn !== latest) return;
    asked = null;
    if (!problem) {
      draft = { signature: wanted, report: made.report, ways: made.ways, cut: asList(made.left_out).map(String), tried: false, picture: null };
      ways = made.ways;
    }
    render();
    if (problem) say(problem);
    else if (checkNext) say(checkNext === "feedback-send" && offer() === "none" ? NOT_PRIVATELY + " Save it as a file" + (ways.public ? ", or report it in public." : ".") : CHECK);
    else if (failed) say("");
    failed = problem;
    checkNext = "";
  }

  /** After every change by the player. Nothing is asked while they are typing. */
  function changed({ now = false } = {}) {
    form.touched = true;
    keep();
    clearTimeout(timer);
    checkNext = "";
    if (!failed) say("");
    if (!text()) {
      latest++;
      asked = null;
    }
    render();
    if (!text() || isFresh()) return;
    if (now) void make();
    else timer = setTimeout(make, TYPING_PAUSE);
  }

  /* What is kept until it is sent */

  const hasContent = () => Boolean(form && (text() || form.expected.trim() || picture || form.lostPicture));

  /** All but the picture, which is too big, so only that there was one. */
  function keep() {
    if (!hasContent()) return forget();
    try {
      storage?.setItem(REPORT_KEY, JSON.stringify({ ...form, chosen: [...form.chosen], lostPicture: Boolean(picture) || form.lostPicture }));
    } catch { /* It is still kept while the page stays open. */ }
  }

  function forget() {
    try {
      storage?.removeItem(REPORT_KEY);
    } catch { /* There was nothing to remove. */ }
  }

  function readKept() {
    try {
      const saved = JSON.parse(storage?.getItem(REPORT_KEY) ?? "null");
      return saved && typeof saved.what === "string" ? saved : null;
    } catch {
      return null;
    }
  }

  /* The fields */

  function look() {
    const { plan = null, missions = [], ship = null, placeName = () => "" } = planner() ?? {};
    // A copy, since the planner goes on with its own: the game's log changes missions at any time.
    about = { ...JSON.parse(JSON.stringify({ plan, missions, ship })), placeName, screen: cut(screen(), 40), errors: memory.list() };
  }

  /** With one mission, a report about missions is about that one. */
  const usualMission = (kind) => ["mission", "cargo"].includes(kind) && about.missions.length === 1 ? about.missions[0].id : "";

  /** `context` is what a button fills in. `saved` is what the player had changed before the page was loaded again. */
  function begin(context = {}, saved = null) {
    look();
    const { kind = null, mission: id = null, what = "" } = context;
    const of = saved && saved.kind in KINDS ? saved.kind : kind ?? kindFor(about.screen);
    const known = (it) => about.missions.some((each) => each.id === it) ? it : "";
    const usual = usualPieces(of);
    form = {
      context, kind: of, what: saved?.what ?? what, expected: String(saved?.expected ?? ""),
      mission: saved ? known(saved.mission) : known(id) || usualMission(of),
      pieces: Object.fromEntries(Object.entries(usual).map(([piece, is]) => [piece, typeof saved?.pieces?.[piece] === "boolean" ? saved.pieces[piece] : is])),
      chosen: new Set(saved ? ["mission", ...asList(saved.chosen)] : id ? ["mission"] : []),
      // Whether the player changed something, tried to send it, and whether it may have arrived, also before the page was
      // loaded again.
      touched: Boolean(saved), tried: Boolean(saved?.tried), unsure: Boolean(saved?.unsure), wasUnsure: Boolean(saved?.unsure),
      lostPicture: Boolean(saved?.lostPicture),
    };
    latest++;
    asked = draft = null;
    setPicture(null);
    step = "write";
    failed = "";
    say("");
    fill();
    keep();
  }

  /** Puts the form into the fields. */
  function fill() {
    const titles = about.missions.map(({ title }) => title);
    $("feedback-mission").replaceChildren(...[{ id: "", title: "None of them" }, ...about.missions].map(({ id, title }, index) => {
      const same = titles.filter((other) => other === title).length > 1;
      const option = element("option", cut(title || "Mission", 80) + (id && same ? " (number " + index + ")" : ""));
      option.value = id;
      return option;
    }));
    $("feedback-kind").value = form.kind;
    $("feedback-mission").value = form.mission;
    $("feedback-what").value = form.what;
    $("feedback-expected").value = form.expected;
    ticks();
  }

  function ticks() {
    for (const piece of Object.keys(form.pieces)) $("feedback-with-" + piece).checked = form.pieces[piece];
  }

  /* Drawing */

  let drawn = null;

  /** The report as it was made, and nothing else. */
  function drawReport() {
    const key = draft && draft.report;
    if (drawn === key) return;
    drawn = key;
    $("feedback-raw").open = false;
    write($("feedback-raw-text"), draft ? JSON.stringify(draft.report, null, 2) : "");
    $("feedback-report").replaceChildren(...draft ? readable(draft.report, about.placeName).flatMap(([name, lines]) => {
      const box = element("dd");
      if (lines.length > 8) {
        const more = element("details");
        more.append(element("summary", "Show all " + lines.length + " lines"), ...lines.map((line) => element("p", line)));
        box.append(more);
      } else box.append(...lines.map((line) => element("p", line)));
      return [element("dt", name), box];
    }) : []);
  }

  /**
   * The community is the first way where there is one, also while it can't be reached. The others are apart from it, so
   * that they aren't mixed up.
   */
  function drawWays() {
    const known = ways !== null;
    const isAlone = offer() === "none"; // Without a community
    const isPublic = Boolean(ways?.public);
    const first = isAlone ? $("feedback-actions") : $("feedback-others");
    const focused = document.activeElement;
    for (const id of ["feedback-file", "feedback-public"]) if (!first.contains($(id))) first.append($(id));
    if (["feedback-file", "feedback-public"].includes(focused?.id)) focused.focus();
    if (focused?.id === "feedback-send" && isAlone) $("feedback-title").focus();
    $("feedback-send").hidden = isAlone;
    write($("feedback-send"), known ? "Send privately" : "Send");
    $("feedback-public").hidden = !isPublic;
    $("feedback-file").hidden = !known;
    $("feedback-public").className = isAlone ? "button primary" : "button";
    $("feedback-other-ways").hidden = !known || isAlone;
    write($("feedback-who"), {
      takes: "Only the people who look after Star Map Companion for " + ways?.community + " can read it.",
      unknown: "Your community can't be reached right now. Your report is kept: press the button to try again, or use another way.",
      none: isPublic ? "You aren't in a community that takes reports, so this goes to a public page on GitHub, or into a file." : "You aren't in a community that takes reports, so this can only be saved as a file.",
    }[offer()] ?? "");
    $("feedback-with-from-row").hidden = (!known || isAlone) && !form.pieces.from;
  }

  function render() {
    const idea = form.kind === "idea";
    const fresh = isFresh();
    write($("feedback-title"), { write: idea ? "Share an idea" : "Report a problem", public: "Report in public", sent: "Thank you" }[step]);
    for (const [id, each] of [["feedback-write", "write"], ["feedback-public-step", "public"], ["feedback-sent", "sent"]]) $(id).hidden = step !== each;
    write($("feedback-what-label"), idea ? "What is your idea?" : "What happened?");
    $("feedback-expected-field").hidden = idea;
    $("feedback-mission-field").hidden = idea || !about.missions.length;
    $("feedback-with-plan-row").hidden = !about.plan;
    $("feedback-with-log-row").hidden = !mission();
    $("feedback-with-errors-row").hidden = !about.errors.length;
    write($("feedback-with-errors-count"), plural(about.errors.length, "error") + " that this page had");
    drawReport();
    drawWays();
    write($("feedback-shown-title"), offer() === "none" ? "What's in the report" : "What will be sent");
    const waiting = Boolean(text()) && !fresh;
    $("feedback-shown").setAttribute("data-old", String(waiting));
    write($("feedback-shown-note"), !text() ? "Write what happened, and everything that will be sent shows up here." : waiting ? "Bringing this up to date…" : ["This is the whole report. Untick above what you'd rather leave out.", ...draft.cut].join(" "));
    $("feedback-raw").hidden = !draft || !text();
    $("feedback-report").hidden = !draft || !text();
    $("feedback-picture").hidden = !picture;
    write($("feedback-pieces"), fresh && offer() !== "none" ? "Goes along: " + pieces(draft.report, picture) + "." : "");
    for (const id of ["feedback-send", "feedback-file", "feedback-public"]) $(id).setAttribute("aria-disabled", String(!fresh || sending || reading > 0));
  }

  /* The picture */

  function setPicture(value) {
    if (picture?.address) URL.revokeObjectURL(picture.address);
    picture = value;
    $("feedback-picture").hidden = !picture;
    if (!picture) {
      $("feedback-thumbnail").removeAttribute("src");
      return;
    }
    picture.address = URL.createObjectURL(picture.blob);
    // The very file that is sent, not the one that was picked.
    $("feedback-thumbnail").setAttribute("src", picture.address);
    write($("feedback-picture-size"), picture.width + " × " + picture.height + ", " + Math.max(1, Math.round(picture.blob.size / 1000)) + " KB");
  }

  let turnOfPicture = 0;

  async function takePicture(file) {
    if (sending) return;
    const turn = ++turnOfPicture;
    const report = form;
    reading++;
    render();
    say("Reading the picture…");
    let said = "The picture is added. Names in it stay visible.";
    try {
      const made = await shrink(file);
      if (turn !== turnOfPicture || report !== form) return;
      setPicture(made);
      form.lostPicture = false;
      drawKept();
    } catch (error) {
      if (turn !== turnOfPicture || report !== form) return;
      said = error.message;
    } finally {
      reading--;
      render();
    }
    changed({ now: true });
    say(said);
  }

  function pasted(event) {
    const { clipboardData: data } = event;
    const file = [...data?.files ?? []].find(({ type }) => type.startsWith("image/"));
    // Text copied from a page can bring a picture of itself.
    if (!file || step !== "write" || event.target?.tagName?.toLowerCase() === "textarea" && data.getData("text/plain")) return;
    event.preventDefault();
    void takePicture(file);
  }

  async function pasteFromClipboard() {
    try {
      for (const item of await clipboard.read()) {
        const type = item.types.find((each) => each.startsWith("image/"));
        if (type) return void takePicture(await item.getType(type));
      }
      say("There's no picture to paste. Take a screenshot first, or choose a file.");
    } catch {
      say("The browser didn't let the app read what you copied. Press Ctrl+V here instead, or choose a file.");
    }
  }

  /* The ways */

  /**
   * Whether the report on the screen can go out now. One that was made after the button was pressed down hasn't been
   * seen, so it takes another press.
   */
  function isReady(button) {
    const seen = held === undefined ? draft : held;
    held = undefined;
    if (sending) return false;
    if (!text()) {
      say(form.kind === "idea" ? "Write down your idea first." : "Write what happened first.");
      $("feedback-what").focus();
      return false;
    }
    if (reading) {
      say("The picture is still being read. Try again in a moment.");
      return false;
    }
    if (!isFresh()) {
      checkNext = button;
      say("One moment, the report is still being made.");
      void make();
      return false;
    }
    if (seen !== draft) {
      say(CHECK);
      return false;
    }
    return true;
  }

  function show(name) {
    step = name;
    render();
    dialog.scrollTop = 0;
    $("feedback-title").focus();
  }

  /** Runs one way at a time while the fields stand still, and says what went wrong. */
  async function busy(button, said, work) {
    sending = true;
    clearTimeout(timer);
    $("feedback-fields").inert = true;
    dialog.setAttribute("aria-busy", "true");
    say(said);
    render();
    let problem = null;
    try {
      await work();
    } catch (error) {
      problem = error;
    }
    sending = false;
    $("feedback-fields").inert = false;
    dialog.removeAttribute("aria-busy");
    if (problem?.status === 404) {
      // The app was started again and doesn't know this report, or the community stopped taking them. Both show in a new one.
      draft = null;
      checkNext = button;
      render();
      say("The report has to be made again…");
      await make();
      return null;
    }
    render();
    return problem;
  }

  async function send() {
    if (!isReady("feedback-send") || offer() === "none") return;
    const { report } = draft;
    const { community } = draft.ways;
    // From here on it may have arrived, whatever the answer is.
    const { unsure } = form;
    Object.assign(draft, { tried: true, picture });
    Object.assign(form, { tried: true, unsure: true });
    keep();
    let done = false;
    const problem = await busy("feedback-send", "Sending…", async () => {
      const screenshot = picture && { type: "image/jpeg", data: await encode(picture.blob) };
      const answer = await call("/send", "POST", { id: report.id, screenshot });
      if (answer?.sent !== true) throw new Error("The app didn't say whether the report was sent.");
      done = true;
    });
    if (done) {
      write($("feedback-sent-text"), "Your report was sent to the people who look after Star Map Companion for " + community + ".");
      write($("feedback-sent-answer"), report.from ? "They can see that it is from you, so they may ask you about it in " + community + ". No answer comes back through the app." :
        "It doesn't have your name, so no answer comes back.");
      finished();
      show("sent");
      if (!dialog.open) planner()?.announce?.("Your report was sent. Thank you.");
      return;
    }
    const again = Boolean(problem) && AGAIN.includes(problem.code);
    form.unsure = unsure || again;
    keep();
    // Some of the server's own words say what to do already.
    const advice = /save it as a file/.test(problem?.message) ? " It can't arrive twice." : " Press the button to try again. It can't arrive twice. You can also save it as a file.";
    if (problem) say(problem.message + (again ? advice : ""));
    if (!dialog.open) planner()?.announce?.("Your report wasn't sent yet.", () => open(), "Open it");
  }

  /** Nothing of a report stays once it was sent. */
  function finished() {
    forget();
    latest++;
    clearTimeout(timer);
    asked = draft = null;
    setPicture(null);
    Object.assign(form, { what: "", expected: "", lostPicture: false });
    fill();
  }

  async function toFile() {
    if (!isReady("feedback-file")) return;
    const { id } = draft.report;
    let done = false;
    const problem = await busy("feedback-file", "Saving…", async () => {
      await save(id);
      done = true;
    });
    if (problem) say(problem.message);
    else if (done) say("The report is saved as a file, where your browser keeps downloads." + (picture ? " The picture isn't in it." : ""));
  }

  /** Only shows what would be public, and the warning. Going there takes another press. */
  async function toPublic() {
    if (!isReady("feedback-public")) return;
    const { id, from } = draft.report;
    let address = null;
    const problem = await busy("feedback-public", "One moment…", async () => {
      address = publicAddress((await call("/" + encodeURIComponent(id) + "/public")).url);
      if (!address) throw new Error("The app gave an address that isn't a new report on GitHub, so it isn't opened.");
    });
    if (problem) say(problem.message);
    if (!address) return;
    say("");
    const { title, body, ...others } = Object.fromEntries(address.searchParams);
    write($("feedback-public-text"), [title, body, ...Object.entries(others).map(([name, value]) => name + ": " + value)].filter(Boolean).join("\n\n"));
    write($("feedback-public-missing"), "Your plan, the game's log" + (picture ? " and the picture aren't in it. To add them" : " and the errors may not be in it. To add them") + ", go back, save the report as a file, and attach that" + (picture ? " and your picture" : "") + " on GitHub.");
    $("feedback-public-name").hidden = !from;
    write($("feedback-public-said"), "");
    $("feedback-public-link").setAttribute("href", address.href);
    show("public");
  }

  function leavePublic() {
    $("feedback-public-link").removeAttribute("href");
    show("write");
    $("feedback-public").focus();
  }

  /** Says that the window shows an earlier report, and what of it is missing. */
  function drawKept() {
    const box = $("feedback-kept");
    box.hidden = !kept.now;
    if (box.hidden) dialog.removeAttribute("aria-describedby");
    else dialog.setAttribute("aria-describedby", "feedback-kept-text");
    write($("feedback-kept-text"), [
      form.wasUnsure ? "You tried to send this report before the page was loaded again, so it may have arrived already." :
        kept.isOther ? "This is an earlier report that you haven't sent yet." : "You haven't sent this report yet.",
      form.lostPicture && "Its picture is gone, because pictures aren't kept when the page is loaded again. Add it again if you need it.",
    ].filter(Boolean).join(" "));
    write($("feedback-new"), kept.isOther ? "Begin the new report instead" : "Start again");
  }

  /**
   * What the player changed or tried to send stays, also if they come from another button. What a button filled in stays
   * until they come from another one, and is filled in anew, so that it is about the plan as it is now.
   */
  function open(context) {
    if (dialog.open) return;
    if (!sending) {
      if (step !== "write") $("feedback-public-link").removeAttribute("href");
      const here = step !== "sent" && hasContent();
      const earlier = here ? form : readKept();
      const mine = earlier && (earlier.touched || earlier.tried);
      const isOther = Boolean(context && earlier) && JSON.stringify(context) !== JSON.stringify(earlier.context);
      step = "write";
      next = context ?? null;
      if (!mine) begin(context ?? earlier?.context);
      else if (!here) begin(earlier.context ?? {}, earlier);
      kept = { now: Boolean(mine || earlier && !context && text()), isOther };
      drawKept();
      // The community may be there by now. What may have arrived stays the same report.
      if (draft && !draft.tried && offer() !== "takes") draft.isOld = true;
      say("");
      render();
      if (!isFresh()) void make();
    }
    dialog.showModal();
    dialog.scrollTop = 0;
    const field = $("feedback-what");
    field.focus();
    field.setSelectionRange?.(field.value.length, field.value.length);
  }

  /* Events */

  /** The second click of a double-click can land on what has just taken a button's place. */
  const press = (id, work) => $(id).addEventListener("click", (event) => { if (!(event.detail > 1)) void work(event); });

  press("feedback-close", () => dialog.close());
  press("feedback-done", () => dialog.close());
  press("feedback-send", send);
  press("feedback-file", toFile);
  press("feedback-public", toPublic);
  press("feedback-back", leavePublic);
  press("feedback-new", () => {
    forget();
    begin(next ?? {});
    kept = {};
    drawKept();
    render();
    void make();
    $("feedback-what").focus();
  });
  for (const id of ["feedback-send", "feedback-file", "feedback-public"]) {
    for (const type of ["pointerdown", "keydown"]) $(id).addEventListener(type, (event) => {
      if (type === "pointerdown" || ["Enter", " "].includes(event.key)) held = draft;
    });
    // Pressed down here, but let go somewhere else.
    $(id).addEventListener("blur", () => { held = undefined; });
  }
  $("feedback-public-link").addEventListener("click", (event) => {
    if (event.detail > 1) event.preventDefault();
    else write($("feedback-public-said"), "GitHub opens in a new tab. What you wrote stays here until you send it or close this page.");
  });
  dialog.addEventListener("keydown", (event) => {
    // A key that is held down since the window was opened isn't meant for it.
    const writes = event.target.tagName.toLowerCase() === "textarea" && form.touched;
    if (event.repeat && event.key === "Enter" && !writes) event.preventDefault();
  });
  for (const name of ["what", "expected"]) {
    $("feedback-" + name).addEventListener("input", () => {
      form[name] = $("feedback-" + name).value;
      changed();
    });
    // The player is done with the field.
    $("feedback-" + name).addEventListener("change", () => void make());
  }
  $("feedback-kind").addEventListener("change", () => {
    form.kind = $("feedback-kind").value;
    const usual = usualPieces(form.kind);
    for (const piece of Object.keys(usual)) if (!form.chosen.has(piece)) form.pieces[piece] = usual[piece];
    if (!form.chosen.has("mission")) $("feedback-mission").value = form.mission = usualMission(form.kind);
    ticks();
    changed({ now: true });
  });
  $("feedback-mission").addEventListener("change", () => {
    form.mission = $("feedback-mission").value;
    form.chosen.add("mission");
    changed({ now: true });
  });
  for (const piece of ["plan", "log", "errors", "from"]) {
    $("feedback-with-" + piece).addEventListener("change", () => {
      form.pieces[piece] = $("feedback-with-" + piece).checked;
      form.chosen.add(piece);
      changed({ now: true });
    });
  }
  const input = $("feedback-pick-file");
  press("feedback-pick", () => input.click());
  input.addEventListener("change", () => {
    const [file] = input.files ?? [];
    if (file) void takePicture(file);
    // The same file can be picked again.
    input.value = "";
  });
  $("feedback-paste").hidden = typeof clipboard?.read !== "function";
  press("feedback-paste", pasteFromClipboard);
  dialog.addEventListener("paste", pasted);
  press("feedback-unpick", () => {
    turnOfPicture++;
    setPicture(null);
    changed({ now: true });
    say("The picture is removed.");
    $("feedback-pick").focus();
  });

  return { open };
}

/* In the page */

const root = typeof document === "undefined" ? null : document.getElementById?.("feedback-dialog");
const memory = createErrorMemory({ origin: root ? location.origin : "" });
let planner = null;
let feedback = null;

/** The planner tells here what a report can say about it, once it runs. `ask()` gives what `planner` in createFeedback does. */
export function describePlanner(ask) { planner = ask; }

/** Remember an error that the player was shown. It must not have names or addresses of a community in it. */
export function rememberError(error) { memory.add(error); }

/** Opens the window, with what is known already: {kind, mission, what}. */
export function reportProblem(context) { feedback?.open(context); }

/** The plan that this browser has kept, for when the planner didn't start and may have stumbled over it. */
function savedPlanner() {
  try {
    const plan = JSON.parse(localStorage.getItem(PLAN_KEY));
    if (!plan || typeof plan !== "object") return {};
    const { earnings, ...others } = plan;
    return { plan: others, missions: asList(plan.missions).filter((it) => typeof it?.id === "string").map(({ id, title }) => ({ id, title: String(title ?? "") })), ship: null };
  } catch {
    return {};
  }
}

function askPlanner() {
  try {
    return planner?.() ?? savedPlanner();
  } catch (error) {
    memory.add(error);
    return savedPlanner();
  }
}

/** The view, and the window that is open over it. */
function currentScreen() {
  const windows = [...document.querySelectorAll("dialog[open]")].map(({ id }) => id.replace("-dialog", ""));
  const recent = new URLSearchParams(location.search).get("queue") === "recent";
  return [document.body.dataset.view ?? "start", recent && "recent missions", ...windows.filter((id) => id !== "feedback")].filter(Boolean).join(", ");
}

if (root) {
  const paired = document.documentElement.dataset.companion === "paired";
  const failure = (status, answer) => Object.assign(new Error(paired && [401, 403].includes(status) ? "Phone sharing ended. Open a new code from your computer. What you wrote is kept." :
    answer?.message || answer?.error || "The app couldn't do that."), { code: answer?.code, status });
  const ask = async (path, options) => {
    let response;
    try {
      response = await fetch("/api/feedback" + path, { cache: "no-store", ...options });
    } catch {
      throw Object.assign(new Error(paired ? "Your computer can't be reached. What you wrote is kept." : "Star Map Companion isn't running. Start it again. What you wrote is kept."), { code: "app_offline" });
    }
    if (!response.ok) throw failure(response.status, await response.json().catch(() => null));
    return response;
  };
  let storage = null;
  try {
    storage = sessionStorage;
  } catch { /* The browser keeps nothing for this page. */ }

  watchErrors(memory, window);
  feedback = createFeedback({
    dialog: root, memory, planner: askPlanner, screen: currentScreen, shrink: shrinkPicture, encode: base64, storage,
    device: paired ? "phone" : "computer", browser: cut(navigator.userAgent, 200), clipboard: navigator.clipboard,
    async call(path, method = "GET", body) {
      const response = await ask(path, { method, ...body && { headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) } });
      const answer = await response.json().catch(() => null);
      if (!answer) throw new Error("The app gave an empty answer.");
      return answer;
    },
    async save(id) {
      const address = URL.createObjectURL(await (await ask("/" + encodeURIComponent(id) + "/file")).blob());
      const link = element("a");
      Object.assign(link, { href: address, download: "star-map-report-" + id.replace(/[^\w-]/g, "") + ".json" });
      link.click();
      // The browser reads it after this.
      setTimeout(() => URL.revokeObjectURL(address), 60_000);
    },
  });
  document.getElementById("open-feedback").addEventListener("click", () => reportProblem());
}

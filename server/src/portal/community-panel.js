// A community's members, invites, ranks and activity, for the app's Community window and for the web portal.
// The portal has its own copy of this file: run scripts/copy-community-panel.sh after changing it.
const LONG_LIST = 10;
const MOST_RANKS = 20;

export const PERMISSIONS = [
  ["invite", "Invite people", "Make invite links, and see and remove the ones they made."],
  ["remove_members", "Remove members", "Remove members below their rank, at most 20 a day, let those back in whom no owner removed, and see on which day members were last there."],
  ["assign_ranks", "Give ranks", "Give members below their rank another one that is below their own and allows no more."],
  ["view_log", "Read activity", "See the log of what has been done."],
  ["manage_hauls", "Manage hauls", "Close any haul, and free parts that others have claimed."],
  ["manage_operations", "Manage operations", "Plan operations, change and cancel any, and remove sign-ups."],
];

export const may = (account, permission) => account?.role === "owner" || Boolean(account?.permissions?.includes(permission));

/** The sections to switch between. A server without ranks reports no permissions and gets none. */
export function sectionsFor(account) {
  if (!Array.isArray(account?.permissions)) return [];
  return ["account", "members", may(account, "invite") && "invites", "ranks", may(account, "view_log") && "activity"].filter(Boolean);
}

const day = (time) => new Date(time).toLocaleDateString(undefined, { dateStyle: "medium" });

export function inviteSummary({ uses_left: uses, expires_at: expires, by }) {
  return uses + (uses === 1 ? " use left" : " uses left") + " · expires " + day(expires) + (by ? " · made by " + by : "");
}

// Which day the server names must not shift with the time zone.
const utcDay = (time) => new Date(time).toLocaleDateString(undefined, { dateStyle: "medium", timeZone: "UTC" });

/**
 * A server only names a day once it is over, so somebody who is there right now was "last seen" earlier. Older
 * servers name today too.
 */
function lastSeen(time, now) {
  const today = now - now % 86_400_000;
  return time < today ? "last seen before today: " + utcDay(time) : "seen today";
}

export function memberSummary({ role, rank, joined_at: joined, last_seen_at: seen }, self, now = Date.now()) {
  return [self ? "You" : "", role === "owner" ? "Owner" : rank?.name ?? "Member", joined ? "joined " + day(joined) : "", seen ? lastSeen(seen, now) : ""].filter(Boolean).join(" · ");
}

export const removedSummary = ({ blocked_at: at }) => "Removed " + utcDay(at);

export function rankSummary({ members, default: given }) {
  const count = members === 0 ? "No members" : members === 1 ? "1 member" : members + " members";
  return count + (given ? " · New players get this rank" : "");
}

export function permissionNames({ permissions }) {
  const names = PERMISSIONS.filter(([key]) => permissions.includes(key)).map(([, name]) => name);
  return names.length ? "May: " + names.join(", ").toLowerCase() : "No extra permissions";
}

/** The order to send when a rank moves one step up (-1) or down (1), or null when it can't. The default rank stays last. */
export function movedOrder(ranks, id, step) {
  const order = ranks.filter((rank) => !rank.default).map((rank) => rank.id);
  const from = order.indexOf(id);
  const to = from + step;
  if (from < 0 || to < 0 || to >= order.length) return null;
  [order[from], order[to]] = [order[to], order[from]];
  return order;
}

const named = (name) => ({ name });

/**
 * One line of the activity log, as text and `{name}`s in turn. Players choose their names, which could read like
 * a sentence of their own, so names are shown apart. A name is null once that player is no longer known.
 */
export function logParts({ kind, actor = null, subject = null, detail = {} }) {
  const line = (texts, ...values) => texts.flatMap((text, index) => [text, values[index]]).filter((part) => part !== "" && part !== undefined);
  const who = actor ? named(actor) : "A former member";
  const whom = subject ? named(subject) : "a former member";
  const Whom = subject ? named(subject) : "A former member";
  const rank = (name) => named(name ?? "");
  const title = named(detail.title ?? "");
  const count = (number, one) => number + " " + one + (number === 1 ? "" : "s");
  switch (kind) {
    case "joined": return actor ? line`${Whom} joined with an invite from ${who}.` : line`${Whom} joined.`;
    case "left": return detail.rank === "Owner" ? ["An owner left the community."] : detail.rank ? line`Someone with the rank ${rank(detail.rank)} left the community.` : ["Someone left the community."];
    case "removed": return line`${who} removed ${subject ? whom : "a player"}.`;
    // Letting somebody back in also forgets who they were.
    case "let_back_in": return line`${who} let ${subject ? whom : "a removed player"} back in.`;
    case "invite_made": return line`${who} made an invite for ${count(detail.uses, "use")}, valid for ${count(detail.days, "day")}.`;
    case "invite_deleted": return line`${who} removed an invite.`;
    case "rank_given": return detail.from ? line`${who} gave ${whom} the rank ${rank(detail.to)} (was ${rank(detail.from)}).` : line`${who} gave ${whom} the rank ${rank(detail.to)}.`;
    case "rank_made": return line`${who} made the rank ${rank(detail.name)}.`;
    case "rank_changed": return detail.was && detail.was !== detail.name ? line`${who} renamed the rank ${rank(detail.was)} to ${rank(detail.name)}.` : line`${who} changed the rank ${rank(detail.name)}.`;
    case "rank_deleted": return line`${who} deleted the rank ${rank(detail.name)}.`;
    case "ranks_ordered": return line`${who} changed the order of the ranks.`;
    // No name can mean the server's own invite or an owner who has since left, so neither is claimed.
    case "owner_made": return actor ? line`${who} made ${whom} an owner.` : line`${Whom} became an owner.`;
    // No name can mean the server itself or an owner who has since left.
    case "password_reset_made": return actor ? line`${who} made a link for ${whom} to set a new password.` : line`A link was made for ${whom} to set a new password.`;
    case "haul_posted": return line`${who} posted the haul ${title}.`;
    case "haul_closed": {
      const outcome = detail.outcome === "delivered" ? "delivered" : "cancelled";
      return line`${who} closed the haul ${title} of ${whom} as ${outcome}.`;
    }
    case "part_freed": return line`${who} freed a part of the haul ${title} that ${whom} had claimed.`;
    case "operation_created": return line`${who} planned the operation ${title}.`;
    case "operation_changed": return line`${who} changed the operation ${title}.`;
    case "operation_cancelled": return line`${who} cancelled the operation ${title}.`;
    case "operation_deleted": return line`${who} removed the operation ${title} from the list.`;
    case "signup_removed": return line`${who} removed the sign-up of ${whom} for the operation ${title}.`;
    case "owner_stepped_down": return line`${actor ? who : Whom} stepped down as owner.`;
    default: return ["Something happened that this version of the app can't describe."];
  }
}

export const logSentence = (entry) => logParts(entry).map((part) => part.name ?? part).join("");

export function dayHeading(at, now = Date.now()) {
  const date = new Date(at);
  const before = (days) => {
    const other = new Date(now);
    other.setDate(other.getDate() - days);
    return other.toDateString() === date.toDateString();
  };
  return before(0) ? "Today" : before(1) ? "Yesterday" : date.toLocaleDateString(undefined, { dateStyle: "long" });
}

/** Entries, newest first, under the day they happened. */
export function logDays(entries, now) {
  const days = [];
  for (const entry of entries) {
    const heading = dayHeading(entry.at, now);
    if (days.at(-1)?.heading !== heading) days.push({ heading, entries: [] });
    days.at(-1).entries.push(entry);
  }
  return days;
}

/**
 * The lists themselves, in the elements under `root`. They are told who is looking with show() and ask the
 * community through `call(path, method, body)`, which answers with JSON or throws what to say.
 * `recheck` asks who we are again, `settled` follows a late redraw. `share(link)` and `featureNew` are for
 * showing a new invite large, and `subheading` is the level under the sections' headings. `resetPasswords` offers
 * owners a link for members who forgot their password, which is of use only where private accounts exist.
 * `hasHauls()` and `hasOperations()` tell whether the server has those: one without them refuses a rank with that permission.
 */
export function createCommunityPanel({ root, call, recheck, settled = () => {}, share = null, featureNew = false, subheading = "h4", resetPasswords = false, hasHauls = () => true, hasOperations = () => true }) {
  const $ = (id) => root.querySelector("#" + id);
  let account = null;
  let section = null; // Which list is shown, "all" for a server without ranks, or none.
  let fresh = null; // The invite just made.
  let reset = null; // The link for a new password just made, and whom it is for. It can't be read again.
  let data = {}; // What has been read: accounts, ranks, invites, blocked, log.
  let reads = 0; // Only the newest answer is shown, so a slow read can't undo a newer action.
  let working = false;
  let failed = false; // The lists couldn't be read; retry() tries again.
  let loadedFor = null;
  let who = null;
  let asking = null; // The one question that is open, such as "remove:<id>".
  let editor = null; // The rank being written. Its node is kept, so nothing typed is lost.
  const picks = new Map(); // Ranks chosen but not yet given.
  const drawn = new Map();

  const say = (id, text) => {
    // Unchanged text stays put, so a screen reader doesn't repeat it.
    if ($(id).textContent !== text) $(id).textContent = text;
  };

  function forget() {
    reads += 1;
    data = {};
    failed = false;
    asking = editor = loadedFor = fresh = reset = null;
    picks.clear();
    drawn.clear();
    for (const id of ["community-invites", "community-members", "community-removed", "community-ranks", "community-rank-new", "community-log"]) $(id).replaceChildren();
    $("community-filter").value = "";
    say("community-owner-status", "");
  }

  function button(label, className, onClick, name, key) {
    const node = document.createElement("button");
    node.type = "button";
    node.className = className;
    node.textContent = label;
    if (name) node.setAttribute("aria-label", name);
    if (key) node.dataset.key = key;
    node.addEventListener("click", onClick);
    return node;
  }

  function element(tag, text, className) {
    const node = document.createElement(tag);
    if (text !== undefined) node.textContent = text;
    if (className) node.className = className;
    return node;
  }

  function row(title, summary, ...controls) {
    const item = element("li");
    const text = element("div");
    text.append(element("p", title), element("p", summary, "note"));
    item.append(text, ...controls);
    return item;
  }

  const ownerSays = (text) => say("community-owner-status", text);
  const keyed = (key) => root.querySelector('[data-key="' + CSS.escape(key) + '"]');
  const focusKey = (...keys) => keys.map(keyed).find((node) => node && !node.disabled)?.focus();

  /** Rebuilds a list only when what it shows has changed, and keeps the keyboard's place in it. */
  function put(id, shows, nodes) {
    const signature = JSON.stringify(shows);
    if (drawn.get(id) === signature) return;
    drawn.set(id, signature);
    const list = $(id);
    const key = list.contains(document.activeElement) ? document.activeElement.dataset.key : null;
    list.replaceChildren(...nodes());
    if (key) keyed(key)?.focus({ preventScroll: true });
  }

  /** A question asked in place, so nothing is done by one press. */
  function question(key, text, answer, work) {
    const box = element("div", undefined, "community-confirm");
    box.setAttribute("role", "group");
    box.setAttribute("aria-label", text);
    const answers = element("div", undefined, "community-row-actions");
    answers.append(
      button(answer, "button primary", work, undefined, "yes:" + key),
      button(/^(Remove|Delete)/.test(answer) ? "Keep" : "Cancel", "button", () => {
        asking = null;
        draw();
        focusKey(key);
      }, undefined, "no:" + key),
    );
    box.append(element("p", text), answers);
    return box;
  }

  function ask(key) {
    asking = key;
    ownerSays("");
    draw();
    focusKey("no:" + key);
  }

  async function copy(link, source, copied = "Invite link copied.") {
    try {
      await navigator.clipboard.writeText(link);
      ownerSays(copied);
    } catch {
      getSelection().selectAllChildren(source);
      ownerSays("Copying isn't available. The link is selected, so copy it yourself.");
    }
  }

  function inviteRow(invite) {
    const summary = inviteSummary(account?.role === "owner" ? invite : { ...invite, by: null });
    const what = "invite, " + summary;
    const controls = element("div", undefined, "community-row-actions");
    const item = row(invite.link, summary, controls);
    const large = featureNew && invite.id === fresh;
    if (large) item.className = "community-new";
    if (large && share) controls.append(button("Share", "button primary", () => void sendOn(invite.link), "Share " + what, "share:" + invite.id));
    controls.append(
      button(large ? "Copy link" : "Copy", large && !share ? "button primary" : "button", () => void copy(invite.link, item.querySelector("p")), "Copy " + what, "copy:" + invite.id),
      button("Remove", "button quiet", () => void change(async () => {
        await call("/invites/" + encodeURIComponent(invite.id), "DELETE");
        data.invites = data.invites.filter((other) => other.id !== invite.id);
        draw();
        $("community-create").focus();
        ownerSays("Invite removed. Its link no longer works.");
      }), "Remove " + what, "uninvite:" + invite.id),
    );
    return item;
  }

  async function sendOn(link) {
    try {
      await share(link);
    } catch (error) {
      // Closing the share sheet isn't a failure.
      if (error.name !== "AbortError") ownerSays("Sharing didn't work. Copy the link instead.");
    }
  }

  function rankPicker(member, controls) {
    const current = member.rank?.id;
    const choices = (data.ranks ?? []).filter((rank) => rank.assignable || rank.id === current);
    if (!choices.some((rank) => rank.assignable)) return null;
    const select = element("select");
    select.setAttribute("aria-label", "Rank of " + member.name);
    select.dataset.key = "rank:" + member.id;
    select.append(...choices.map((rank) => new Option(rank.name, rank.id, rank.id === current, rank.id === current)));
    if (choices.some((rank) => rank.id === picks.get(member.id))) select.value = picks.get(member.id);
    const pending = element("div", undefined, "community-pick");
    const note = element("p", undefined, "note community-note");
    const settle = () => {
      const rank = choices.find((choice) => choice.id === select.value);
      const changed = rank.id !== current;
      if (changed) picks.set(member.id, rank.id);
      else picks.delete(member.id);
      pending.hidden = !changed;
      const loses = changed && !rank.permissions.includes("invite") && choices.find((choice) => choice.id === current)?.permissions.includes("invite");
      note.textContent = loses ? rank.name + " can't invite, so invite links " + member.name + " made will stop working." : "";
    };
    select.addEventListener("change", settle);
    pending.append(
      button("Save rank", "button primary", () => void change(async () => {
        const rank = choices.find((choice) => choice.id === select.value);
        await call("/accounts/" + encodeURIComponent(member.id) + "/rank", "PUT", { rank: rank.id });
        picks.delete(member.id);
        member.rank = { id: rank.id, name: rank.name };
        draw();
        focusKey("rank:" + member.id);
        ownerSays(member.name + " now has the rank " + rank.name + ".");
      }), "Save rank of " + member.name, "give:" + member.id),
      button("Cancel", "button", () => {
        select.value = current;
        settle();
        select.focus();
      }, "Cancel the new rank of " + member.name, "keep:" + member.id),
    );
    controls.append(select, pending);
    settle();
    return note;
  }

  function memberRow(member) {
    const self = member.id === account?.id;
    // A server without ranks doesn't say what may be done: its owner can remove the other members.
    const can = member.can ?? (!self && member.role !== "owner" ? ["remove"] : []);
    const controls = element("div", undefined, "community-controls");
    const item = row(member.name, memberSummary(member, self), controls);
    item.dataset.name = member.name.toLocaleLowerCase();
    const note = can.includes("rank") ? rankPicker(member, controls) : null;
    const path = "/accounts/" + encodeURIComponent(member.id);
    const actions = [
      ["make_owner", "owner", "Make owner", "Make " + member.name + " an owner", "Make " + member.name + " an owner? Owners may do everything, including changing ranks and making more owners. You can't take it back: only they can step down.", "Make owner",
        async () => {
          await call(path + "/role", "PUT", { role: "owner" });
          focusHeading("community-members-title");
          ownerSays(member.name + " is now an owner.");
        }],
      ["step_down", "step", "Step down", "Step down as owner", "Step down as owner? You get a member's rank again, and only another owner can make you an owner. If that rank can't invite, invite links you made stop working.", "Step down",
        async () => {
          await call(path + "/role", "PUT", { role: "member" });
          await recheck(); // We may now see and do less.
          focusHeading("community-members-title");
          ownerSays("You are no longer an owner.");
        }],
      ["remove", "remove", "Remove", "Remove " + member.name, "Remove " + member.name + "? Their account is deleted and they can't rejoin with it unless you let them back in.", "Remove for good",
        async () => {
          await call(path, "DELETE");
          data.accounts = data.accounts.filter((other) => other.id !== member.id);
          draw();
          focusHeading("community-members-title");
          ownerSays(member.name + " was removed.");
        }],
    ];
    if (resetPasswords) actions.unshift(["reset_password", "reset", "Reset password", "Reset the password of " + member.name, "Make a link with which " + member.name + " can set a new password? It works once, for 24 hours. Whoever has it can get into the account, so send it only to them. An earlier link stops working.", "Make link",
      async () => {
        const { link } = await call(path + "/password-reset", "POST");
        reset = { id: member.id, link };
        ownerSays("Link made. Copy it now, as it isn't shown again, and send it only to " + member.name + ".");
        draw();
        focusKey("copy-reset:" + member.id);
      }]);
    let open = null;
    for (const [allowed, kind, label, name, text, answer, work] of actions) {
      if (!can.includes(allowed)) continue;
      const key = kind + ":" + member.id;
      controls.append(button(label, "button quiet", () => ask(key), name, key));
      if (asking === key) open = question(key, text, answer, () => void change(async () => {
        asking = null;
        await work();
      }));
    }
    if (note) item.append(note);
    if (reset?.id === member.id) item.append(resetLink(member));
    if (open) {
      controls.hidden = true;
      item.append(open);
    }
    if (!controls.children.length) controls.remove();
    return item;
  }

  function resetLink(member) {
    const box = element("div", undefined, "community-confirm");
    box.setAttribute("role", "group");
    box.setAttribute("aria-label", "Link for " + member.name + " to set a new password");
    const link = element("p", reset.link);
    const controls = element("div", undefined, "community-row-actions");
    controls.append(
      button("Copy link", "button primary", () => void copy(reset.link, link, "Link copied. Send it only to " + member.name + "."), undefined, "copy-reset:" + member.id),
      button("Done", "button", () => {
        reset = null;
        ownerSays("");
        draw();
        focusKey("reset:" + member.id);
      }, "Hide the link for " + member.name, "hide-reset:" + member.id),
    );
    box.append(link, controls);
    return box;
  }

  // The list is read again after this, so the heading is where the keyboard can safely wait.
  const focusHeading = (id) => $(id).focus();

  function removedRow(player) {
    // A server without ranks doesn't say, and only lets owners see this.
    if (player.can && !player.can.includes("let_back_in")) return row(player.name, removedSummary(player) + " · only an owner can let them back in");
    return row(player.name, removedSummary(player), button("Let back in", "button", () => void change(async () => {
      await call("/blocked/" + encodeURIComponent(player.id), "DELETE");
      data.blocked = data.blocked.filter((other) => other.id !== player.id);
      draw();
      focusHeading("community-members-title");
      ownerSays(player.name + " can join again, but needs a new invite.");
    }), "Let " + player.name + " back in", "back:" + player.id));
  }

  function rankEditor(rank) {
    const form = element("form", undefined, "community-editor");
    form.setAttribute("aria-label", rank ? "Change the rank " + rank.name : "New rank");
    const label = element("label", "Rank name", "field");
    const name = element("input");
    name.value = rank?.name ?? "";
    name.autocomplete = "off";
    name.dataset.key = "editor-name";
    label.append(name);
    const fields = element("fieldset");
    fields.append(element("legend", "What this rank may do"));
    const offered = PERMISSIONS.filter(([key]) => (key !== "manage_hauls" || hasHauls()) && (key !== "manage_operations" || hasOperations()));
    const boxes = offered.map(([key, title, explained]) => {
      const check = element("label", undefined, "check");
      const box = element("input");
      box.type = "checkbox";
      box.value = key;
      box.checked = Boolean(rank?.permissions.includes(key));
      box.dataset.key = "editor-" + key;
      const words = element("span", title);
      words.append(element("span", explained, "note"));
      check.append(box, words);
      fields.append(check);
      return box;
    });
    const answers = element("div", undefined, "community-row-actions");
    const save = button(rank ? "Save" : "Add rank", "button primary", () => {}, undefined, "editor-save");
    save.type = "submit";
    const back = rank ? "edit:" + rank.id : "community-rank-add";
    const close = () => {
      editor = null;
      draw();
      if (rank) focusKey(back);
      else $(back).focus();
    };
    answers.append(save, button("Cancel", "button", close, undefined, "editor-cancel"));
    form.append(label, fields);
    if (rank) form.append(element("p", "Members who lose the permission to invite also lose the invite links they made.", "note"));
    form.append(answers);
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      if (!name.value.trim()) {
        ownerSays("Give the rank a name first.");
        name.focus();
        return;
      }
      void change(async () => {
        // Permissions that weren't offered are not ours to take away. The server leaves those alone that it isn't told of.
        const knows = offered.map(([key]) => key);
        const unknown = (rank?.permissions ?? []).filter((key) => !knows.includes(key));
        const body = { name: name.value.trim(), permissions: [...boxes.filter((box) => box.checked).map((box) => box.value), ...unknown], ...rank && { knows } };
        const saved = await call(rank ? "/ranks/" + encodeURIComponent(rank.id) : "/ranks", rank ? "PUT" : "POST", body);
        data.ranks = rank ? data.ranks.map((other) => other.id === rank.id ? saved : other) : [...data.ranks.slice(0, -1), saved, data.ranks.at(-1)];
        // Said first, so that the focus is scrolled clear of the message.
        ownerSays(rank ? "Saved the rank " + saved.name + "." : "Added the rank " + saved.name + ".");
        close();
      });
    });
    return form;
  }

  function edit(rank) {
    editor = { id: rank?.id ?? null, node: rankEditor(rank) };
    asking = null;
    ownerSays("");
    draw();
    focusKey("editor-name");
  }

  function move(rank, step) {
    const order = movedOrder(data.ranks, rank.id, step);
    if (!order) return;
    void change(async () => {
      await call("/ranks", "PUT", { order });
      data.ranks = [...order.map((id) => data.ranks.find((other) => other.id === id)), data.ranks.at(-1)];
      draw();
      focusKey((step < 0 ? "up:" : "down:") + rank.id, (step < 0 ? "down:" : "up:") + rank.id);
      ownerSays(rank.name + " moved " + (step < 0 ? "up." : "down."));
    });
  }

  function rankRow(rank, ranks, owner) {
    if (owner && editor?.id === rank.id) {
      const item = element("li");
      item.append(editor.node);
      return item;
    }
    const item = element("li");
    const text = element("div");
    text.append(element(subheading, rank.name), element("p", rankSummary(rank), "note"), element("p", permissionNames(rank), "note"));
    item.append(text);
    if (!owner) return item;
    const controls = element("div", undefined, "community-controls");
    controls.append(button("Edit", "button", () => edit(rank), "Edit the rank " + rank.name, "edit:" + rank.id));
    if (!rank.default) {
      const up = button("Up", "button quiet", () => move(rank, -1), "Move " + rank.name + " up", "up:" + rank.id);
      const down = button("Down", "button quiet", () => move(rank, 1), "Move " + rank.name + " down", "down:" + rank.id);
      up.disabled = !movedOrder(ranks, rank.id, -1);
      down.disabled = !movedOrder(ranks, rank.id, 1);
      controls.append(up, down, button("Delete", "button quiet", () => ask("delete:" + rank.id), "Delete the rank " + rank.name, "delete:" + rank.id));
    }
    item.append(controls);
    const key = "delete:" + rank.id;
    if (asking === key) {
      controls.hidden = true;
      const given = ranks.find((other) => other.default)?.name ?? "the default rank";
      const who = rank.members === 0 ? "Nobody has it." : (rank.members === 1 ? "The member who has it gets" : "The " + rank.members + " members who have it get") + " the rank " + given + ".";
      item.append(question(key, "Delete the rank " + rank.name + "? " + who + " Anyone who loses the permission to invite also loses the invite links they made.", "Delete rank", () => void change(async () => {
        asking = null;
        await call("/ranks/" + encodeURIComponent(rank.id), "DELETE");
        data.ranks = data.ranks.filter((other) => other.id !== rank.id);
        draw();
        focusHeading("community-ranks-title");
        ownerSays("Deleted the rank " + rank.name + ".");
      })));
    }
    return item;
  }

  function logDay({ heading, entries }) {
    const block = element("section");
    const list = element("ul");
    list.append(...entries.map((entry) => {
      const item = element("li");
      item.tabIndex = -1;
      item.dataset.key = "log:" + entry.id;
      const time = element("time", new Date(entry.at).toLocaleTimeString(undefined, { timeStyle: "short" }));
      time.dateTime = new Date(entry.at).toISOString();
      const line = element("span");
      line.append(...logParts(entry).map((part) => typeof part === "string" ? part : element("b", part.name)));
      item.append(time, line);
      return item;
    }));
    block.append(element(subheading, heading), list);
    return block;
  }

  function filter() {
    const wanted = $("community-filter").value.trim().toLocaleLowerCase();
    const rows = [...$("community-members").querySelectorAll("li[data-name]")];
    // A server without ranks keeps the plain list it had.
    const ranked = sectionsFor(account).length > 0;
    const long = ranked && rows.length > LONG_LIST;
    $("community-filter-field").hidden = !long;
    let found = 0;
    for (const item of rows) {
      item.hidden = long && Boolean(wanted) && !item.dataset.name.includes(wanted);
      if (!item.hidden) found += 1;
    }
    say("community-filter-count", !ranked || !rows.length ? "" : found === rows.length ? rows.length + (rows.length === 1 ? " member" : " members") : found + " of " + rows.length + " members");
  }

  /** Shows what has been read. What hasn't been is left empty. */
  function draw() {
    const owner = account?.role === "owner";
    const waiting = failed ? "This couldn't be loaded." : "Loading…";
    const loading = () => [element("li", waiting, "note")];
    put("community-invites", [data.invites, owner, fresh, failed], () => data.invites?.map(inviteRow) ?? loading());
    put("community-members", [data.accounts, data.ranks, account?.id, asking, reset, failed], () => data.accounts?.map(memberRow) ?? loading());
    put("community-removed", [data.blocked], () => (data.blocked ?? []).map(removedRow));
    $("community-removed-section").hidden = !data.blocked?.length || $("community-members-section").hidden;
    filter();

    const ranks = data.ranks;
    if (!owner) editor = null;
    else if (editor?.id && ranks && !ranks.some((rank) => rank.id === editor.id)) editor = null;
    put("community-ranks", [ranks, owner, asking, editor?.id, failed], () => ranks?.map((rank) => rankRow(rank, ranks, owner)) ?? loading());
    put("community-rank-new", [editor && editor.id === null], () => editor && editor.id === null ? [editor.node] : []);
    const full = (ranks?.length ?? 0) >= MOST_RANKS;
    const add = $("community-rank-add");
    add.hidden = !owner || !ranks || editor?.id === null;
    add.disabled = full;
    add.textContent = full ? "A community can have " + MOST_RANKS + " ranks" : "Add a rank";

    const log = data.log;
    put("community-log", [log?.entries, dayHeading(Date.now()), failed], () => !log ? [element("p", waiting, "note")]
      : log.entries.length ? logDays(log.entries).map(logDay) : [element("p", "Nothing has happened in the last 90 days.", "note")]);
    $("community-log-more").hidden = !log?.more;
  }

  /** What the section on screen is made of. */
  async function read() {
    const tabbed = section !== "all";
    const shows = (name) => tabbed ? section === name : name === "invites" || name === "members";
    const wanted = {};
    if (shows("invites")) wanted.invites = async () => (await call("/invites")).invites;
    if (shows("members")) {
      wanted.accounts = async () => (await call("/accounts")).accounts;
      if (!tabbed || may(account, "remove_members")) wanted.blocked = async () => (await call("/blocked")).blocked;
      else delete data.blocked;
      if (tabbed && may(account, "assign_ranks")) wanted.ranks = async () => (await call("/ranks")).ranks;
    }
    if (shows("ranks")) wanted.ranks = async () => (await call("/ranks")).ranks;
    if (shows("activity")) wanted.log = () => call("/log");
    const names = Object.keys(wanted);
    const results = await Promise.all(names.map((name) => wanted[name]()));
    return Object.fromEntries(names.map((name, index) => [name, results[index]]));
  }

  async function load() {
    const request = ++reads;
    try {
      const next = await read();
      if (request !== reads) return;
      Object.assign(data, next);
      if (failed) ownerSays("");
      failed = false;
      draw();
      settled();
    } catch (error) {
      if (request !== reads) return;
      failed = true;
      ownerSays(error.message);
      draw();
      void recheck(); // The sign-in may have ended or the server gone away.
    }
  }

  /** One change to the community at a time, and what it touched is read again afterwards. */
  async function change(work) {
    if (working) return;
    working = true;
    reads += 1; // An answer from before the change would undo it.
    root.setAttribute("aria-busy", "true");
    ownerSays("");
    try {
      await work();
    } catch (error) {
      ownerSays(error.message);
      await recheck(); // Our own rank may have changed.
    }
    working = false;
    root.removeAttribute("aria-busy");
    draw();
    if (loadedFor) await load();
  }

  /** `identity` tells one sign-in from another, and is null when signed out. */
  function show(next) {
    account = next.account;
    if (next.identity !== who) {
      who = next.identity;
      forget();
    }
    if (next.section !== section) {
      section = next.section;
      asking = fresh = reset = null;
      failed = false;
      delete data.log; // The log starts from the newest again.
      say("community-owner-status", "");
    }
    const tabbed = section !== "all";
    root.hidden = !section;
    root.classList.toggle("community-tabbed", tabbed);
    for (const name of ["invites", "members", "ranks", "activity"]) $("community-" + name + "-section").hidden = tabbed ? section !== name : name !== "invites" && name !== "members";
    // Read again when the section changes, or what we may do in it.
    const key = who && section ? JSON.stringify([who, section, account.role, account.rank, account.permissions]) : null;
    if (key !== loadedFor && next.visible) {
      loadedFor = key;
      if (key) void load();
    }
    if (account) draw();
  }

  /** Read again at the next show(), if the last read failed. */
  function retry() {
    if (failed) loadedFor = null;
  }

  /** What was half done is dropped, and read again at the next show(). */
  function close() {
    asking = editor = loadedFor = fresh = reset = null;
    picks.clear();
    drawn.clear();
    say("community-owner-status", "");
  }

  $("community-filter").addEventListener("input", filter);
  $("community-rank-add").addEventListener("click", () => edit(null));
  $("community-log-more").addEventListener("click", async () => {
    const request = reads;
    const shown = data.log;
    try {
      const older = await call("/log?before=" + encodeURIComponent(shown.entries.at(-1).id));
      if (request !== reads || shown !== data.log) return;
      data.log = { entries: [...shown.entries, ...older.entries], more: older.more };
      draw();
      if (older.entries.length) focusKey("log:" + older.entries[0].id);
    } catch (error) {
      ownerSays(error.message);
      void recheck();
    }
  });
  $("community-invite-form").addEventListener("submit", (event) => {
    event.preventDefault();
    void change(async () => {
      const invite = await call("/invites", "POST", { uses: Number($("community-uses").value), days: Number($("community-days").value) });
      data.invites = [invite, ...data.invites ?? []];
      fresh = invite.id;
      // Said first, so that the focus is scrolled clear of the message.
      ownerSays("Invite created. " + (featureNew && share ? "Share" : "Copy") + " the link and send it to who you're inviting.");
      draw();
      focusKey("share:" + invite.id, "copy:" + invite.id);
    });
  });

  return { show, retry, close };
}

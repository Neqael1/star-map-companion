import assert from "node:assert/strict";
import test from "node:test";
import {
  afterAll, byDay, dayHeading, draftOf, draftProblem, endOf, eventsText, fieldsOf, freePlaces, inZone, isMoved, isOver, lengthText, lostRoles, looksAfter, mergeDraft, mineText, momentsOf, newDraft,
  noteOwn, operationEvents, placesText, requestOf, roleSummary, settle, spanText, startOf, stillHolds, TEMPLATES, untilText, whenText, withTemplate, zoneText,
} from "../web/operation-text.js";
import { NOW, operationServer } from "./operations-server.mjs";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const BERLIN = "Europe/Berlin";
const YORK = "America/New_York";
const utc = (...parts) => Date.UTC(...parts);
/** Newer versions of Node put a narrow space before PM. */
const plain = (text) => text.replaceAll(/\s/g, " ");
const op = (extra) => ({ id: "o", version: 1, changes: 1, title: "Mining", place: null, starts_at: NOW + DAY, minutes: 180, creator: { id: "a1", name: "Ada" }, cancelled_at: null, roles: [{ id: "r1", name: "Gunners", places: 2, going: 0 }], maybe: 0, mine: null, ...extra });

test("a time is the reader's own, in any time zone", () => {
  const at = utc(2027, 0, 9, 19);
  assert.deepEqual(fieldsOf(at, BERLIN), { date: "2027-01-09", time: "20:00" });
  assert.deepEqual(fieldsOf(at, "Asia/Kolkata"), { date: "2027-01-10", time: "00:30" });
  assert.deepEqual(fieldsOf(at, "Pacific/Kiritimati"), { date: "2027-01-10", time: "09:00" });
  for (const zone of ["UTC", BERLIN, YORK, "Asia/Kathmandu", "Australia/Lord_Howe", "Pacific/Apia"]) {
    for (let month = 0; month < 12; month++) {
      const then = utc(2027, month, 15, 23, 45);
      const { date, time } = fieldsOf(then, zone);
      assert.deepEqual(momentsOf(date, time, zone), [then], zone + " " + month);
    }
  }
  assert.match(zoneText(at, BERLIN), /^Central European Standard Time \(GMT\+1\)$/);
  assert.match(zoneText(utc(2027, 6, 1), BERLIN), /Summer Time \(GMT\+2\)/);
});

test("a time that the clocks skip can't be chosen, and one that comes twice is asked about", () => {
  assert.deepEqual(momentsOf("2027-03-28", "02:30", BERLIN), []);
  assert.deepEqual(momentsOf("2027-10-31", "02:30", BERLIN), [utc(2027, 9, 31, 0, 30), utc(2027, 9, 31, 1, 30)]);
  // Half an hour there.
  assert.deepEqual(momentsOf("2027-10-03", "02:15", "Australia/Lord_Howe"), []);
  assert.equal(momentsOf("2027-04-04", "01:45", "Australia/Lord_Howe").length, 2);
  const draft = { ...newDraft(NOW, "k", BERLIN), title: "Night", date: "2027-03-28", time: "02:30" };
  const gone = startOf(draft);
  assert.equal(gone.at, undefined);
  assert.equal(plain(gone.text), "That time doesn't exist on that day: the clocks go forward from 2:00 AM to 3:00 AM. Choose another one.");
  const twice = { ...draft, date: "2027-10-31" };
  assert.equal(startOf(twice).at, undefined);
  assert.equal(draftProblem(twice, NOW).field, "twice");
  for (const which of startOf(twice).twice) assert.equal(requestOf({ ...twice, which }).starts_at, which);
  // One that is edited keeps the one it was, to the millisecond.
  const second = op({ starts_at: utc(2027, 9, 31, 1, 30, 7, 5) });
  for (const it of [second, op({ starts_at: NOW + DAY + 7005 })]) assert.equal(startOf(draftOf(it, BERLIN)).at, it.starts_at);
});

test("days, midnight, the turn of the year and a change of the clocks during an operation are told", () => {
  const eve = op({ starts_at: utc(2026, 11, 31, 21), minutes: 240 });
  const before = utc(2026, 11, 31, 12);
  assert.equal(plain(spanText(eve, before, BERLIN)), "Thursday, December 31, 10:00 PM to Friday, January 1, 2027, 2:00 AM (4 h)");
  assert.equal(plain(whenText(eve.starts_at, utc(2027, 0, 1, 1), BERLIN)), "yesterday at 10:00 PM");
  // 23:30 and 0:30 are an hour apart and on different days.
  const late = utc(2027, 0, 9, 22, 30);
  assert.equal(dayHeading(late, late, BERLIN), "Today");
  assert.equal(dayHeading(late + HOUR, late, BERLIN), "Tomorrow");
  assert.equal(untilText(op({ starts_at: late + HOUR }), late, BERLIN), "in 60 minutes");
  assert.equal(plain(spanText(op({ starts_at: utc(2027, 2, 28, 0), minutes: 120 }), NOW, BERLIN)), "Sunday, March 28, 1:00 AM to 4:00 AM (2 h). The clocks change in between");
  assert.deepEqual(byDay([op({ id: "a", starts_at: late }), op({ id: "b", starts_at: late + 20 * MINUTE }), op({ id: "c", starts_at: late + HOUR })], late, BERLIN).map(({ heading, operations }) => [heading, operations.map(({ id }) => id)]), [["Today", ["a", "b"]], ["Tomorrow", ["c"]]]);
  assert.deepEqual([45, 60, 150].map(lengthText), ["45 min", "1 h", "2 h 30 min"]);
});

test("how far away it is, until it is over", () => {
  const it = op();
  const at = (left) => untilText(it, it.starts_at - left, BERLIN);
  assert.deepEqual([3 * HOUR, 90 * MINUTE, MINUTE, 1000, -1000, -20 * MINUTE].map(at), ["in 3 hours", "in 90 minutes", "in 1 minute", "starts in a moment", "has just started", "started 20 minutes ago"]);
  assert.equal(untilText(it, endOf(it) - 1, BERLIN), "started 3 hours ago");
  assert.equal(untilText(it, endOf(it), BERLIN), "over");
  assert.ok(isOver(it, endOf(it)));
});

test("places and the reserve are told as the server counts them", () => {
  const role = (places, going) => ({ name: "Gunners", places, going });
  assert.deepEqual([role(4, 1), role(2, 2), role(2, 5), role(null, 7)].map(roleSummary), ["Gunners: 3 free", "Gunners: full", "Gunners: full", "Gunners: open to all"]);
  assert.deepEqual([role(4, 1), role(1, 1), role(2, 5), role(null, 7), role(null, 0)].map(placesText), ["1 of 4 places taken", "Full: 1 place taken", "Full: 2 places taken, 3 on reserve", "7 going, no limit", "No limit"]);
  assert.equal(freePlaces(role(2, 5)), 0);
  const mine = (extra) => mineText(op({ mine: { answer: "going", role: "r1", ship: null, reserve: null, signed_for: NOW + DAY, ...extra } }));
  assert.equal(mine({ reserve: 1 }), "You're number 1 on the reserve list for Gunners.");
  assert.equal(mine(), "You're going: Gunners.");
  assert.equal(mine({ role: null }), "You're going, but your role is gone. Pick another one.");
  assert.ok(looksAfter(op(), { me: "a1", manage: false }) && looksAfter(op(), { me: "b2", manage: true }) && !looksAfter(op(), { me: "b2", manage: false }));
  assert.ok(!looksAfter(op({ creator: null }), { me: undefined, manage: false }));
});

test("a template is ready to be created, and replaces nothing that was typed", () => {
  const fresh = newDraft(NOW, "k", BERLIN);
  assert.deepEqual([fresh.date, fresh.time], ["2027-01-09", "20:00"]);
  assert.equal(newDraft(utc(2027, 0, 9, 18, 30), "k", BERLIN).date, "2027-01-10", "not one that begins within the hour");
  for (const template of TEMPLATES) {
    const { draft } = withTemplate(fresh, fresh, template);
    assert.equal(draftProblem(draft, NOW), null, template.name);
    assert.ok(requestOf(draft).roles.every((role) => !("id" in role)));
  }
  const mining = withTemplate(fresh, fresh, TEMPLATES[2]);
  const combat = withTemplate({ ...mining.draft, title: "Our night", place: "Lyria" }, mining.from, TEMPLATES[1]);
  assert.deepEqual([combat.draft.title, combat.draft.place, combat.draft.minutes, combat.draft.roles[0].name], ["Our night", "Lyria", 120, "Pilots"]);
  // Nor does the one after that, or one after a length was chosen.
  const salvage = withTemplate({ ...combat.draft, minutes: 300 }, combat.from, TEMPLATES[3]);
  const social = withTemplate(salvage.draft, salvage.from, TEMPLATES[4]);
  assert.deepEqual([social.draft.title, social.draft.minutes, social.draft.roles[0].name], ["Our night", 300, "Everyone"]);
});

test("what the server would refuse is said before", () => {
  const good = { ...newDraft(NOW, "k", BERLIN), title: "Night" };
  const field = (extra) => draftProblem({ ...good, ...extra }, NOW)?.field;
  const role = (name, places = "") => ({ id: null, name, places });
  assert.equal(field({}), undefined);
  assert.equal(field({ title: "  " }), "title");
  assert.equal(field({ date: "" }), "date");
  assert.equal(field({ date: "2027-01-08" }), "date");
  assert.equal(field({ date: "2028-01-12" }), "date");
  assert.equal(field({ roles: [] }), "add-role");
  assert.equal(field({ roles: [role("Gunners"), role(" gunners ")] }), "role:1");
  for (const places of ["0", "101", "-1", "1.5", "x"]) assert.equal(field({ roles: [role("A", places)] }), "places:0", places);
  // One that has begun can still be edited.
  assert.equal(draftProblem(draftOf(op({ starts_at: NOW - HOUR }), BERLIN), NOW), null);
});

test("a draft stays the same moment in another time zone", () => {
  const draft = { ...newDraft(NOW, "k", BERLIN), date: "2027-01-09", time: "20:00" };
  const there = inZone(draft, YORK);
  assert.deepEqual([there.date, there.time, startOf(there).at], ["2027-01-09", "14:00", startOf(draft).at]);
});

test("after somebody else's change, what was typed stays and the rest is taken over", () => {
  const old = op({ description: "Bring tools", roles: [{ id: "r1", name: "Gunners", places: 2, going: 1 }, { id: "r2", name: "Pilots", places: 1, going: 0 }] });
  const draft = { ...draftOf(old, BERLIN), title: "My title" };
  const theirs = { ...old, version: 2, title: "Their title", place: "Lyria", starts_at: old.starts_at + HOUR, roles: [{ ...old.roles[0], places: 3 }, { id: "r3", name: "Medics", places: null, going: 0 }] };
  const { draft: merged, changes } = mergeDraft(draft, theirs, NOW);
  assert.deepEqual([merged.version, merged.title, merged.place, startOf(merged).at], [2, "My title", "Lyria", theirs.starts_at]);
  assert.deepEqual(merged.roles, [{ id: "r1", name: "Gunners", places: "3" }, { id: "r3", name: "Medics", places: "" }]);
  assert.deepEqual(changes.map(plain).map((text) => text.split(".")[0]), ["The title is now “Their title”", "The place is now “Lyria”", "It starts tomorrow at 11:00 AM now", "The role “Pilots” was removed", "The role “Gunners” has 3 places now", "There is a new role “Medics” with no limit"]);
  assert.match(changes[0], /What you typed is kept/);
  assert.doesNotMatch(changes[1], /typed/);
  // Own typing in a role that is gone isn't lost, it is a new one.
  const typed = { ...draft, roles: [draft.roles[0], { ...draft.roles[1], name: "Aces" }] };
  assert.deepEqual(mergeDraft(typed, theirs, NOW).draft.roles.map(({ id, name }) => [id, name]), [["r1", "Gunners"], [null, "Aces"], ["r3", "Medics"]]);
  assert.deepEqual(lostRoles({ roles: [] }, old).map(({ name }) => name), ["Gunners"], "nobody has signed up for the other");
  // Sent without an answer: the same one, with its roles found again.
  const fresh = { ...newDraft(NOW, "k", BERLIN), sent: true, roles: [{ id: null, name: "gunners", places: "5" }] };
  const again = afterAll(fresh, old);
  assert.deepEqual([again.id, again.version, again.roles[0].id, again.roles[0].places], [old.id, 1, "r1", "5"]);
});

/** One device that hears what the server says, and says all there is at once. */
function device(server, me, told = null) {
  return {
    hear(news = server.news(me)) {
      const after = operationEvents(told, news);
      told = after.events.reduce((all, event) => settle(all, event, news), after.told);
      return after.events.map(({ kind }) => kind);
    },
    own(operation) { told = noteOwn(told, operation, server.news(me)); },
  };
}
const ROLES = [{ name: "Gunners", places: 1 }, { name: "Pilots", places: null }];
const plan = (server, left = 5 * DAY, me = "a1") => server.create(me, { title: "Night", starts_at: server.now + left, roles: ROLES });
const going = (server, me, it, role = 0, answer = "going") => server.signUp(me, it.id, { answer, role: answer === "going" ? server.get(me, it.id).roles[role].id : null, starts_at: server.get(me, it.id).starts_at });

test("the first look tells nothing, and what is new afterwards once", () => {
  const server = operationServer();
  plan(server);
  const bo = device(server, "b2");
  assert.deepEqual(bo.hear(), []);
  plan(server);
  assert.deepEqual(bo.hear(), ["new"]);
  assert.deepEqual(bo.hear(), []);
  const ada = device(server, "a1");
  ada.hear();
  plan(server);
  assert.deepEqual(ada.hear(), [], "not her own");
});

test("reminders come once a day and once half an hour before, by the server's clock", () => {
  const server = operationServer();
  const it = plan(server, 25 * HOUR);
  for (const me of ["b2", "c3"]) going(server, me, it, 1, me === "b2" ? "going" : "maybe");
  const [bo, cy, ada] = ["b2", "c3", "a1"].map((me) => device(server, me));
  for (const each of [bo, cy, ada]) each.hear();
  const at = (left) => { server.now = it.starts_at - left; return [bo, cy, ada].map((each) => each.hear().join()); };
  assert.deepEqual(at(DAY + 1), ["", "", ""]);
  assert.deepEqual(at(DAY), ["day", "day", ""]);
  assert.deepEqual(at(HOUR), ["", "", ""]);
  assert.deepEqual(at(30 * MINUTE), ["soon", "soon", ""]);
  assert.deepEqual(at(0), ["", "", ""]);
  // Missed ones: only the one that is still of use, and none once it has long begun.
  const late = operationServer();
  const other = plan(late, 3 * DAY);
  going(late, "b2", other, 1);
  const [early, tooLate] = [device(late, "b2"), device(late, "b2")];
  early.hear();
  tooLate.hear();
  late.now = other.starts_at - 10 * MINUTE;
  assert.deepEqual(early.hear(), ["soon"]);
  late.now = other.starts_at + 31 * MINUTE;
  assert.deepEqual(tooLate.hear(), []);
});

test("cancelled, moved and moved up are told to those who come, and own doing to nobody", () => {
  const server = operationServer();
  const it = plan(server);
  going(server, "b2", it);
  going(server, "c3", it);
  const [bo, cy] = [device(server, "b2"), device(server, "c3")];
  bo.hear();
  cy.hear();
  bo.own(server.takeBack("b2", it.id));
  assert.deepEqual([bo.hear(), cy.hear()], [[], ["up"]]);
  const { version, roles } = server.get("a1", it.id);
  server.edit("a1", it.id, { version, title: "Night", starts_at: it.starts_at + HOUR, minutes: 60, roles });
  assert.deepEqual([bo.hear(), cy.hear(), cy.hear()], [[], ["moved"], []]);
  assert.ok(isMoved(server.get("c3", it.id)));
  server.cancel("a1", it.id);
  assert.deepEqual([bo.hear(), cy.hear(), cy.hear()], [[], ["cancelled"], []]);
  // Signing up an hour before is no reason to be reminded of it right away.
  const soon = plan(server, HOUR);
  bo.hear();
  // However long ago the last look was.
  server.now += 10 * MINUTE;
  bo.own(going(server, "b2", soon));
  assert.deepEqual(bo.hear(), []);
});

test("one that is moved back is told as well, but not to whoever has answered for that time since", () => {
  const server = operationServer();
  const it = plan(server);
  for (const me of ["b2", "c3"]) going(server, me, it, 1);
  const [bo, cy] = [device(server, "b2"), device(server, "c3")];
  const move = (starts_at) => {
    const { version, roles } = server.get("a1", it.id);
    server.edit("a1", it.id, { version, title: "Night", starts_at, minutes: 60, roles });
  };
  bo.hear();
  cy.hear();
  move(it.starts_at + HOUR);
  assert.deepEqual([bo.hear(), cy.hear()], [["moved"], ["moved"]]);
  // On another device, for the new time.
  going(server, "c3", it, 1);
  assert.deepEqual(cy.hear(), []);
  move(it.starts_at);
  const news = server.news("b2");
  assert.deepEqual([bo.hear(), bo.hear(), cy.hear(), cy.hear()], [["moved"], [], ["moved"], []]);
  const event = { key: "moved:" + it.id + ":" + it.starts_at, kind: "moved", id: it.id, back: true };
  assert.match(eventsText([event], news, news.now, BERLIN), /^Night was moved back\. It is .* after all\.$/);
  assert.ok(stillHolds(event, news));
  // Moved and back again before anybody was told is no news.
  move(it.starts_at + HOUR);
  move(it.starts_at);
  assert.deepEqual(bo.hear(), []);
  move(it.starts_at + HOUR);
  going(server, "b2", it, 1);
  assert.deepEqual(bo.hear(), []);
});

test("what is removed from the list is no news", () => {
  const server = operationServer();
  const it = plan(server);
  going(server, "b2", it);
  const bo = device(server, "b2");
  bo.hear();
  server.cancel("a1", it.id);
  server.remove("a1", it.id);
  assert.deepEqual(bo.hear(), []);
});

test("an answer that is older than the last one changes nothing", () => {
  const server = operationServer();
  const it = plan(server);
  going(server, "b2", it);
  const bo = device(server, "b2");
  const old = server.news("b2");
  bo.hear();
  server.cancel("a1", it.id);
  assert.deepEqual(bo.hear(), ["cancelled"]);
  assert.deepEqual(bo.hear(old), []);
  assert.deepEqual(bo.hear(), []);
  // Nor is one new again that it doesn't know yet.
  plan(server);
  assert.deepEqual([bo.hear(), bo.hear(old), bo.hear()], [["new"], [], []]);
});

test("a week away is one short message", () => {
  const server = operationServer();
  const mine = [1, 2, 3, 4, 5].map((day) => plan(server, (10 + day) * DAY));
  for (const it of mine) going(server, "b2", it, 1);
  const { told } = operationEvents(null, server.news("b2"));
  server.now += 7 * DAY;
  for (const it of mine) server.cancel("a1", it.id);
  for (let count = 0; count < 20; count++) plan(server, 30 * DAY);
  const news = server.news("b2");
  const { events } = operationEvents(told, news);
  assert.equal(events.length, 25);
  const text = eventsText(events, news, news.now, BERLIN);
  assert.ok(text.length < 300, text);
  assert.match(text, /And 3 more changes to operations\.$/);
  assert.ok(events.every((event) => stillHolds(event, news)));
});

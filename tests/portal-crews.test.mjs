import assert from "node:assert/strict";
import test, { mock } from "node:test";
import { createHaulBoard, groupHauls, haulFromHash, partChoices } from "../server/src/portal/hauls.js";
import { pageFrom } from "./small-dom.mjs";

const NAMES = { a1: "Ada", b2: "Bo", c3: "Cy" };
const person = (id) => ({ id, name: NAMES[id] });

/** What was asked for is done once everything that was waiting has run. Nothing here waits for a clock. */
const settled = () => new Promise((resolve) => setImmediate(resolve));

const stop = (id) => ({ place: { id, name: id[0].toUpperCase() + id.slice(1) }, cargo: [{ commodity: "Copper", amount: 60 }], boxes: [], done: false });
const part = (id, holder, { seats = 0, crew = [] } = {}) => ({
  id, holder: holder ? person(holder) : null, claim: holder ? "claim-" + id : null, pickups: [stop("north")], deliveries: [stop("depot")],
  seats, crew: crew.map(([who, role]) => ({ ...person(who), role })),
});

const refusal = (code, message = code) => Object.assign(new Error(message), { code });

/** The page of a member, with one haul that Cy posted. `haul` is as the community has it, and can be changed at any time. */
async function opened(me, parts, { hash = "#hauls/h1", manage = false } = {}) {
  const root = pageFrom("server/src/portal/index.html", "hauls-section");
  const haul = { id: "h1", version: 1, title: "Metals", note: null, poster: person("c3"), posted_at: 0, closed_at: null, outcome: null, parts };
  const page = {
    root, haul, hash, calls: [], fail: null, others: [], // Summaries of more open hauls.
    $: (id) => root.querySelector("#" + id),
    key: (key) => root.querySelector('[data-key="' + key + '"]'),
    said: () => root.querySelector("#hauls-status").textContent,
    text: () => root.querySelector("#haul-parts").textContent,
    question: () => root.querySelector("#haul-question")?.textContent,
    changes: () => page.calls.filter(([method]) => method !== "GET"),
    async press(key) {
      const node = page.key(key) ?? page.$(key);
      node.focus();
      node.click();
      await settled();
    },
    async wait(time = 15_000) {
      mock.timers.tick(time);
      await settled();
    },
    choose(key, value) {
      const select = page.key(key);
      select.focus();
      select.value = value;
      select.dispatchEvent(new Event("change"));
    },
    render() {
      page.board.show({ account: person(me), manage, shown: true, haul: haulFromHash(page.hash) });
    },
  };
  const summary = () => ({
    id: haul.id, version: haul.version, title: haul.title, poster: haul.poster, posted_at: 0, closed_at: haul.closed_at, outcome: null, scu: 120, from: [], to: [],
    parts: haul.parts.length, free: haul.parts.filter((it) => !it.holder).length, picked_up: 0, delivered: 0,
    mine: haul.parts.filter((it) => it.holder?.id === me).length,
    seats: haul.parts.reduce((sum, it) => sum + (it.holder ? it.seats - it.crew.length : 0), 0),
    crewed: haul.parts.filter((it) => it.crew.some(({ id }) => id === me)).length,
  });
  /** What the community does with a request, as far as these tests need it. */
  const answer = (path, method, body) => {
    const [, id, , partId, what, account] = path.split("/").slice(1).map(decodeURIComponent);
    if (!id) return { epoch: "e1", revision: haul.version, open: [summary(), ...page.others], closed: [] };
    const it = haul.parts.find((one) => one.id === partId);
    if (method !== "GET") {
      if (what === "seats") {
        if (body.claim !== it.claim) throw refusal("part_taken");
        if (body.seats < it.crew.length) throw refusal("seats_taken", "More are in this crew than that.");
        it.seats = body.seats;
      } else if (what === "crew" && method === "PUT") {
        if (it.holder?.id !== body.holder) throw refusal("part_taken");
        const own = it.crew.find((mate) => mate.id === me);
        if (own) own.role = body.role;
        else if (it.crew.length >= it.seats) throw refusal("no_seat", "There is no open seat in this crew.");
        else it.crew.push({ ...person(me), role: body.role });
      } else if (what === "crew") {
        if (body.claim !== it.claim) throw refusal("part_taken");
        it.crew = it.crew.filter((mate) => mate.id !== account);
      } else if (what === "progress") {
        if (it.holder?.id !== me && !it.crew.some((mate) => mate.id === me)) throw refusal("part_taken");
        body.pickups.forEach((done, at) => { it.pickups[at].done = done; });
        body.deliveries.forEach((done, at) => { it.deliveries[at].done = done; });
      } else if (method === "DELETE") {
        if (body.version !== haul.version) throw refusal("haul_changed");
        Object.assign(it, { holder: null, claim: null, seats: 0, crew: [] });
      }
      haul.version++;
    }
    const seen = structuredClone(haul);
    for (const one of seen.parts) if (one.holder?.id !== me && !one.crew.some((mate) => mate.id === me)) one.claim = null;
    return { epoch: "e1", ...seen };
  };
  page.board = createHaulBoard({
    root,
    recheck() {},
    toList() {
      page.hash = "#hauls";
      page.render();
    },
    async call(path, method = "GET", body) {
      page.calls.push([method, path, body]);
      if (page.fail) throw page.fail;
      return answer(path, method, body);
    },
  });
  page.render();
  await settled();
  return page;
}

/** Runs with timers that stand still until they are told. */
const screen = (name, run) => test(name, async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    await run();
  } finally {
    mock.timers.reset();
  }
});

test("everybody can do only what is theirs to do in a crew", () => {
  const haul = { poster: person("c3"), closed_at: null };
  const held = part("q", "a1", { seats: 2, crew: [["b2", "loading"]] });
  const choices = (it, me, manage = false) => partChoices(haul, it, { me, manage }).join(" ");
  assert.equal(choices(held, "a1"), "mark back crew seats");
  assert.equal(choices(held, "b2"), "mark role leave");
  assert.equal(choices(held, "c3"), "join free", "the poster is a member like any other");
  assert.equal(choices({ ...held, seats: 1 }, "d4"), "", "no seat is open");
  const delivered = { ...held, pickups: [{ done: true }], deliveries: [{ done: true }] };
  assert.equal(choices(delivered, "d4"), "");
  assert.equal(choices(delivered, "b2"), "mark role leave", "the haul is still open");
  assert.equal(choices(delivered, "a1"), "mark back crew", "only no seats to offer");
  assert.equal(partChoices({ ...haul, closed_at: 5 }, held, { me: "b2" }).length, 0);
});

test("a haul in whose crew the player is counts as theirs", () => {
  const summary = { id: "h1", version: 1, poster: person("c3"), closed_at: null, mine: 0, crewed: 1, seats: 0 };
  assert.equal(groupHauls({ open: [summary], closed: [] }, "a1").yours.length, 1);
  const haul = { ...summary, version: 2, parts: [part("q", "b2", { seats: 3 })] };
  const { open, yours } = groupHauls({ open: [summary], closed: [] }, "a1", new Map([["h1", haul]]));
  assert.deepEqual([yours.length, open[0].seats, open[0].crewed], [0, 3, 0], "as the newer haul has it");
});

screen("the list says where crew is wanted, and shows only that if asked", async () => {
  const page = await opened("a1", [part("q1", "b2", { seats: 2 })], { hash: "#hauls" });
  assert.match(page.$("hauls-open").textContent, /Crew wanted: 2 open seats/);
  const filter = page.$("hauls-crew");
  assert.deepEqual([filter.hidden, filter.textContent, filter.getAttribute("aria-pressed")], [false, "Crew wanted (1)", "false"]);
  page.others = [{ ...structuredClone({ id: "h2", version: 1, poster: person("c3"), posted_at: 0, closed_at: null, outcome: null, scu: 8, from: [], to: [], parts: 1, free: 1, picked_up: 0, delivered: 0, mine: 0, seats: 0, crewed: 0 }), title: "Quartz" }];
  page.haul.version++;
  await page.wait();
  assert.equal(page.$("hauls-open").children.length, 2);
  await page.press("hauls-crew");
  assert.equal(filter.getAttribute("aria-pressed"), "true");
  assert.match(page.$("hauls-open").textContent, /^Metals(?!.*Quartz)/);
  // Nobody looks for any more.
  page.haul.parts[0].seats = 0;
  page.haul.version++;
  await page.wait();
  assert.equal(filter.hidden, true);
  assert.match(page.$("hauls-open").textContent, /Metals.*Quartz/);
  assert.doesNotMatch(page.$("hauls-open").textContent, /Crew wanted/);
});

screen("a seat is taken with a role, which can be changed, and left again", async () => {
  const page = await opened("a1", [part("q1", "b2", { seats: 2, crew: [["c3", "escort"]] })]);
  assert.match(page.text(), /Crew: Cy \(escort\)\. 1 open seat/);
  await page.press("join:q1");
  assert.match(page.question(), /^Join the crew of this haul\?/);
  assert.equal(page.changes().length, 0);
  assert.equal(document.activeElement, page.key("no:join:q1"));
  await page.press("yes1:join:q1");
  assert.deepEqual(page.changes().at(-1), ["PUT", "/hauls/h1/parts/q1/crew", { role: "loading", holder: "b2" }]);
  assert.match(page.said(), /^You're in the crew of this haul now \(loading\)\./);
  assert.match(page.text(), /Crew: You \(loading\), Cy \(escort\)/);
  assert.equal(page.key("join:q1"), null);
  await page.press("role:q1");
  assert.deepEqual([0, 1, 2].map((at) => page.key("yes" + at + ":role:q1").getAttribute("aria-pressed")), ["false", "true", "false"]);
  await page.press("yes0:role:q1");
  assert.equal(page.said(), "Your role in the crew is flying now.");
  await page.press("leave:q1");
  assert.deepEqual(page.changes().at(-1), ["DELETE", "/hauls/h1/parts/q1/crew/a1", { claim: "claim-q1" }]);
  assert.equal(page.said(), "You left the crew of this haul.");
  assert.ok(page.key("join:q1"));
});

screen("the question about a seat goes away with the seat, and what is too late is said", async () => {
  const page = await opened("a1", [part("q1", "b2", { seats: 1 })]);
  await page.press("join:q1");
  page.haul.parts[0].crew = [{ ...person("c3"), role: "flying" }];
  page.haul.version++;
  await page.wait();
  assert.deepEqual([page.question(), page.changes().length], [undefined, 0]);
  assert.match(page.said(), /nothing was done/);
  page.haul.parts[0].crew = [];
  page.haul.version++;
  await page.wait();
  await page.press("join:q1");
  page.haul.parts[0].seats = 0;
  await page.press("yes0:join:q1");
  assert.equal(page.said(), "There is no open seat in this crew.");
});

screen("the crew marks stops, until it isn't the crew any more", async () => {
  const page = await opened("a1", [part("q1", "b2", { seats: 1, crew: [["a1", "loading"]] }), part("q2", null)]);
  await page.press("stop:q1:pickups:0");
  assert.deepEqual(page.changes().at(-1), ["PUT", "/hauls/h1/parts/q1/progress", { claim: "claim-q1", pickups: [true], deliveries: [false], version: 1 }]);
  assert.equal(page.said(), "Marked as picked up: North.");
  page.haul.parts[0].crew = [];
  await page.press("stop:q1:deliveries:0");
  assert.equal(page.said(), "You're not in this crew any more.");
});

screen("the holder offers seats, once the choice has settled", async () => {
  const page = await opened("a1", [part("q1", "a1", { crew: [] })]);
  page.choose("seats:q1", "2");
  await page.wait(300);
  page.choose("seats:q1", "3");
  await page.wait(599);
  assert.equal(page.changes().length, 0);
  await page.wait(1);
  assert.deepEqual(page.changes(), [["PUT", "/hauls/h1/parts/q1/seats", { claim: "claim-q1", seats: 3 }]]);
  assert.equal(page.said(), "3 seats for crew on this haul.");
  assert.equal(page.key("seats:q1").value, "3");
  assert.equal(document.activeElement, page.key("seats:q1"));
  // Refused: what is shown is what the community has.
  page.haul.parts[0].crew = [{ ...person("b2"), role: "flying" }];
  page.choose("seats:q1", "0");
  await page.wait(600);
  assert.equal(page.said(), "More are in this crew than that.");
  await page.wait();
  assert.equal(page.key("seats:q1").value, "3");
});

screen("somebody is removed only after a question, which says they can't come back", async () => {
  const page = await opened("a1", [part("q1", "a1", { seats: 2, crew: [["b2", "flying"]] })]);
  await page.press("remove:q1:b2");
  assert.equal(page.question(), "Remove Bo from your crew? They can't come back to this haul while you have it.");
  assert.equal(page.changes().length, 0);
  await page.press("no:remove:q1:b2");
  assert.equal(document.activeElement, page.key("remove:q1:b2"));
  await page.press("remove:q1:b2");
  await page.press("yes0:remove:q1:b2");
  assert.deepEqual(page.changes(), [["DELETE", "/hauls/h1/parts/q1/crew/b2", { claim: "claim-q1" }]]);
  assert.equal(page.said(), "Bo isn't in your crew any more.");
  assert.equal(page.key("remove:q1:b2"), null);
});

screen("giving back says who loses their seat, and asks again if that has changed", async () => {
  const page = await opened("a1", [part("q1", "a1", { seats: 2, crew: [["b2", "flying"]] })]);
  await page.press("back:q1");
  assert.match(page.question(), /One person in your crew loses their seat\./);
  page.haul.parts[0].crew.push({ ...person("c3"), role: "escort" });
  page.haul.version++;
  await page.press("yes0:back:q1");
  assert.equal(page.haul.parts[0].holder.id, "a1", "nothing was done");
  assert.match(page.said(), /nothing was done/);
  await page.press("back:q1");
  assert.match(page.question(), /2 people in your crew lose their seats\./);
  await page.press("yes0:back:q1");
  assert.equal(page.haul.parts[0].holder, null);
});

screen("who may free a part is told that its crew goes with it", async () => {
  const page = await opened("c3", [part("q1", "b2", { seats: 1, crew: [["a1", "flying"]] })]);
  await page.press("free:q1");
  assert.match(page.question(), /Bo loses it.* One person in their crew loses their seat\./);
});

/** Both stops of a part are done, as another one of the crew marks them. The haul stays open. */
function deliver(page, at = 0) {
  for (const it of [...page.haul.parts[at].pickups, ...page.haul.parts[at].deliveries]) it.done = true;
  page.haul.version++;
}

screen("a delivered part of an open haul keeps its crew, which can be seen to", async () => {
  const page = await opened("a1", [part("q1", "a1", { seats: 2, crew: [["b2", "flying"]] }), part("q2", null)]);
  await page.press("remove:q1:b2");
  deliver(page);
  await page.wait();
  assert.equal(page.question(), "Remove Bo from your crew? They can't come back to part 1 while you have it.");
  assert.equal(page.key("seats:q1"), null);
  await page.press("yes0:remove:q1:b2");
  assert.equal(page.said(), "Bo isn't in your crew any more.");
  const mate = await opened("b2", [part("q1", "a1", { seats: 1, crew: [["b2", "flying"]] }), part("q2", null)]);
  deliver(mate);
  await mate.wait();
  assert.ok(mate.key("role:q1"));
  await mate.press("leave:q1");
  assert.equal(mate.said(), "You left the crew of part 1.");
});

screen("seats that are sent a while after they were chosen leave an open question alone", async () => {
  const page = await opened("a1", [part("q1", "a1", { seats: 1, crew: [["b2", "flying"]] })]);
  page.choose("seats:q1", "3");
  await page.press("remove:q1:b2");
  await page.wait(600);
  assert.equal(page.changes().length, 1);
  assert.ok(page.question(), "still asked");
  assert.equal(document.activeElement, page.key("no:remove:q1:b2"));
  assert.equal(page.key("seats:q1").value, "3");
});

screen("seats that are sent later take the keyboard from nowhere", async () => {
  const page = await opened("a1", [part("q1", "a1", { seats: 1 })]);
  page.choose("seats:q1", "3");
  page.key("back:q1").focus();
  await page.wait(600);
  assert.equal(page.changes().length, 1);
  assert.equal(document.activeElement, page.key("back:q1"));
});

screen("seats that are sent after the player went elsewhere say which haul they were for", async () => {
  const page = await opened("a1", [part("q1", "a1")]);
  page.choose("seats:q1", "3");
  page.hash = "#hauls";
  page.render();
  await settled();
  await page.wait(600);
  assert.equal(page.changes().length, 1);
  assert.equal(page.said(), "Metals: 3 seats for crew on this haul.");
});

screen("seats chosen for two parts are both sent, and none for a part that is given back", async () => {
  const page = await opened("a1", [part("q1", "a1"), part("q2", "a1")]);
  page.choose("seats:q1", "2");
  page.choose("seats:q2", "4");
  await page.wait(600);
  await page.wait(600);
  assert.deepEqual(page.haul.parts.map((it) => it.seats), [2, 4]);
  page.choose("seats:q1", "5");
  await page.press("back:q1");
  await page.press("yes0:back:q1");
  await page.wait(600);
  assert.equal(page.said(), "You gave back part 1.");
});

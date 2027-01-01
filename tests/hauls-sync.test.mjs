import assert from "node:assert/strict";
import test from "node:test";
import { answerWhole, coveredContracts, dropPart, followLog, followNews, hasCargoAboard, haulRequest, linkState, loseCrew, partOf, postKey, postReason, putParts, restoreWhole, suggestParts, takePart, wholeQuestion } from "../web/hauls.js";
import { createMissionSync } from "../web/mission-sync.js";
import { mergePlans } from "../web/plan-sync.js";
import { followContract, splitMission } from "../web/runs.js";
import { haulServer } from "./hauls-server.mjs";

const copy = (value) => JSON.parse(JSON.stringify(value));
const stop = (location, completed = false, rest = {}) => ({ location, completed, ...rest });
const place = (id) => ({ id, name: id });
const PICKUPS = ["everus", "baijini", "seraphim"];
const whole = (id = "w", rest = {}) => ({
  id, title: "Rank | Haul", included: true, log: { id: "c1" }, pickups: PICKUPS.map((at) => stop(at)), deliveries: [stop("levski")], ...rest,
});
const plan = (missions = [], rest = {}) => ({ missions, dismissedHauls: [], ...rest });

function freeze(value) {
  if (value && typeof value === "object") Object.values(Object.freeze(value)).forEach(freeze);
  return value;
}

/** Merge frozen copies, and check what must hold for every merge. */
function merge(base, mine, theirs, merger = mergePlans) {
  const inputs = [base, mine, theirs].map((side) => freeze(copy(side)));
  const merged = merger(...inputs);
  assert.deepEqual(merger(...inputs), merged, "the same input gives the same plan");
  assert.deepEqual(merger(inputs[0], inputs[1], merged), merged, "merging the same change again changes nothing");
  assert.deepEqual(merger(merged, merged, merged), merged, "a merged plan is already tidy");
  return merged;
}

/** What the page does: hauls.js calls the removed contracts `dismissed`, and leaves out what isn't its own. */
const read = (whole) => ({ missions: whole.missions, splits: whole.splits ?? {}, hauls: whole.hauls ?? {}, dismissed: whole.dismissedHauls });
const write = (whole, { missions, splits, hauls, dismissed }) => ({ ...whole, missions, splits, hauls, dismissedHauls: dismissed });

const community = () => {
  const server = haulServer();
  const sent = (mission, mine = []) => haulRequest(mission, mine.reduce((draft, id) => takePart(draft, id, true), suggestParts(mission)), { key: postKey(mission) ?? mission.id, note: "", place });
  return { server, sent };
};
const into = (whole, haul, me, prefix, options) => {
  let next = 0;
  return write(whole, putParts(read(whole), haul, { me, server: "club/a", newId: () => prefix + ++next, ...options }).plan);
};
const parts = ({ missions }) => missions.map((mission) => partOf(mission)?.part ?? mission.id);

test("two devices that put the same part into the plan end with one mission", () => {
  const { server, sent } = community();
  const haul = server.post("a1", sent(whole()));
  const claimed = server.claim("b2", haul.id, "q1");
  const base = plan();
  const mine = into(base, claimed, "b2", "zz");
  const theirs = into(base, claimed, "b2", "aa");
  theirs.missions[0].pickups[0].completed = true;
  for (const merged of [merge(base, mine, theirs), merge(base, theirs, mine)]) {
    assert.deepEqual(merged.missions.map(({ id, haul, pickups }) => [id, haul.claim, pickups[0].completed]), [["aa1", claimed.parts[0].claim, true]]);
    assert.deepEqual(Object.keys(merged.hauls), [haul.id]);
  }
});

test("two tabs that post the same mission end with its parts once", () => {
  const { server, sent } = community();
  const base = plan([whole()]);
  const haul = server.post("a1", sent(whole(), ["p1", "p2"]));
  const tabs = ["x", "y"].map((prefix) => into(base, haul, "a1", prefix, { original: base.missions[0], log: "c1" }));
  const merged = merge(base, ...tabs);
  assert.deepEqual(parts(merged), ["q1", "q2"]);
  assert.equal(merged.hauls[haul.id].original.id, "w");
});

test("work on the whole mission on a phone is taken over when the computer posts or claims meanwhile", () => {
  const { server, sent } = community();
  const base = plan([whole()]);
  const haul = server.post("a1", sent(whole(), ["p1"]));
  const computer = into(base, haul, "a1", "x", { original: base.missions[0], log: "c1" });
  const phone = copy(base);
  phone.missions[0].pickups[0].completed = true;
  for (const merged of [merge(base, computer, phone), merge(base, phone, computer)]) {
    assert.deepEqual(parts(merged), ["q1"]);
    assert.equal(merged.missions[0].pickups[0].completed, true);
  }
  // Cargo aboard that is in none of the parts keeps the mission, and the page asks.
  phone.missions[0].pickups[0].completed = false;
  phone.missions[0].pickups[1].completed = true;
  for (const merged of [merge(base, computer, phone), merge(base, phone, computer)]) {
    assert.deepEqual(parts(merged).sort(), ["q1", "w"]);
    const left = merged.missions.find(({ id }) => id === "w");
    assert.deepEqual(wholeQuestion(read(merged), left).stray, ["baijini"]);
    const answered = write(merged, answerWhole(read(merged), left, haul.id, true));
    assert.deepEqual(parts(merge(merged, answered, merged)), ["q1"]);
  }
});

test("a phone that imports or splits the whole contract late doesn't bring it back", () => {
  const { server, sent } = community();
  const haul = server.post("a1", sent(whole()));
  const claimed = server.claim("b2", haul.id, "q1");
  const base = plan();
  const computer = into(base, claimed, "b2", "x");
  assert.deepEqual(parts(merge(base, computer, plan([whole("late")]))), ["q1"]);
  assert.deepEqual(parts(merge(base, plan([whole("late")]), computer)), ["q1"]);
  const before = plan([whole()]);
  const trips = [1, 2].map((number) => ({ ...whole("t" + number, { part: { of: "w", number, count: 2 }, contract: "c1" }), log: undefined }));
  const split = { ...plan(trips), splits: { w: whole() } };
  for (const merged of [merge(before, into(before, claimed, "b2", "x"), split), merge(before, split, into(before, claimed, "b2", "x"))]) {
    assert.deepEqual([parts(merged), merged.splits ?? {}], [["q1"], {}]);
  }
});

test("a page of an older version changes the plan without losing what it doesn't know", () => {
  const { server, sent } = community();
  const haul = server.post("a1", sent(whole(), ["p1"]));
  const base = into(plan([whole()]), haul, "a1", "x", { original: whole(), log: "c1" });
  const { hauls, ...older } = copy(base);
  older.missions[0].pickups[0].completed = true;
  const merged = merge(base, older, base);
  assert.deepEqual([merged.hauls, merged.missions[0].haul, merged.missions[0].pickups[0].completed], [base.hauls, base.missions[0].haul, true]);
});

test("a plan without hauls doesn't get any", () => {
  assert.ok(!("hauls" in merge(plan(), plan([whole()]), plan())));
});

test("a haul that is freed on one device and ticked on another keeps both", () => {
  const { server, sent } = community();
  const haul = server.post("a1", sent(whole()));
  const claimed = server.claim("b2", haul.id, "q1");
  const base = into(plan(), claimed, "b2", "x");
  server.free("a1", haul.id, "q1");
  const computer = write(base, followNews(read(base), server.news("b2"), () => "n"));
  const phone = copy(base);
  phone.missions[0].pickups[0].completed = true;
  const merged = merge(base, computer, phone);
  assert.deepEqual([merged.missions[0].haulState, merged.missions[0].pickups[0].completed], ["freed", true]);
  const removed = write(merged, dropPart(read(merged), haul.id, "q1"));
  assert.deepEqual(merge(merged, removed, merged), { ...removed, splits: {}, hauls: {} });
});

test("what was done on a part that one device only kept isn't brought to the claim under which another goes on", () => {
  const { server, sent } = community();
  const haul = server.post("a1", sent(whole(), ["p1"]));
  const [{ id: part, claim }] = haul.parts;
  server.seats("a1", haul.id, part, { claim, seats: 1 });
  const crewed = (holder) => server.join("b2", haul.id, part, { role: "loading", holder });
  const phone = into(plan(), crewed("a1"), "b2", "x");
  phone.missions[0].pickups[0].completed = true;
  const keeps = write(phone, dropPart(read(phone), haul.id, part, { keep: true }));
  server.free("a1", haul.id, part);
  const next = server.claim("c3", haul.id, part).parts[0].claim;
  server.seats("c3", haul.id, part, { claim: next, seats: 1 });
  const computer = into(plan(), crewed("c3"), "b2", "y");
  for (const other of [phone, keeps]) for (const merged of [merge(plan(), computer, other), merge(plan(), other, computer)]) {
    const [mission, ...rest] = merged.missions;
    assert.equal(rest.length, 0);
    if (other === keeps || mission.haul.claim === next) assert.deepEqual([mission.haul.claim, mission.kept, mission.pickups[0].completed], [next, undefined, false]);
    else assert.equal(mission.pickups[0].completed, true, "the claim and its marks stay together");
  }
  // The same if the other device has made trips of it.
  const trips = structuredClone(computer);
  const [mission] = trips.missions;
  mission.pickups[0].cargo = mission.deliveries[0].cargo = [{ commodity: "Quartz", amount: 64, unit: "SCU" }];
  let ids = 0;
  const { parts } = splitMission(mission, null, 32, () => "trip" + ++ids);
  Object.assign(trips, { missions: parts, splits: { [mission.id]: mission } });
  for (const inGame of [false, true]) {
    if (inGame) phone.missions[0].pickups[0].loggedComplete = true;
    for (const merged of [merge(plan(), trips, phone), merge(plan(), phone, trips)]) {
      assert.deepEqual(merged.missions.map(({ haul, pickups }) => [haul.claim, Boolean(pickups[0].completed)]), parts.map(() => [next, inGame]));
    }
  }
  // The game's word counts under any claim.
  keeps.missions[0].pickups[0].loggedComplete = true;
  assert.equal(merge(plan(), computer, keeps).missions[0].pickups[0].completed, true);
});

/** Numbers that look random and are the same for a seed on every computer. */
function randomSource(seed) {
  let state = seed * 2654435761 >>> 0 || 1;
  const next = () => (state = Math.imul(state ^ state >>> 15, 2246822519) + 1 >>> 0) / 2 ** 32;
  const below = (limit) => Math.floor(next() * limit);
  return { below, chance: (part) => next() < part, pick: (list) => list[below(list.length)] };
}

// To also try this with a page from before there were hauls, name its plan-sync.js here.
const older = process.env.OLDER_PLAN_SYNC ? (await import(process.env.OLDER_PLAN_SYNC)).mergePlans : null;
const LOCATIONS = [...PICKUPS, "levski"].map((id) => ({ id, name: id, kind: "station" }));

/**
 * The devices of one player, who posts and claims, ticks stops and answers questions on any of them, while
 * others claim, free and close, the game's log goes on, and changes reach the other devices late.
 */
function simulate(seed) {
  const random = randomSource(seed);
  const club = haulServer();
  const me = "a1";
  let ids = 0;
  let gone = 0;
  const newId = () => "id" + random.below(1000) + "-" + ++ids;
  const importer = createMissionSync({ cargoLocations: LOCATIONS, newId });
  const logged = [];
  const ended = [];
  const removed = new Set();
  // Which stops may be done on a part that the player flies along on: those that the community once had as done for the
  // same claim, and those that they ticked themselves, on it or on the whole contract.
  const may = new Set();
  const mark = (...what) => may.add(JSON.stringify(what));
  const told = () => {
    for (const { parts } of club.hauls.values()) for (const part of parts) {
      for (const key of ["pickups", "deliveries"]) for (const { done, place: { id } } of part[key]) if (done) mark(part.claim, key, id);
    }
  };
  let shared = plan([], { hauls: undefined });
  const devices = ["computer", "tab", "phone", ...(older ? ["older"] : [])].map((name) => ({ name, base: copy(shared), plan: copy(shared), heard: null, merge: name === "older" ? older : mergePlans }));
  const send = (device) => {
    const mine = device.name === "older" ? Object.fromEntries(Object.entries(device.plan).filter(([key]) => key !== "hauls")) : device.plan;
    device.plan = device.merge(device.base, { ...device.base, ...mine }, shared);
    shared = copy(device.plan);
    device.base = copy(shared);
  };
  const isComputer = ({ name }) => name === "computer" || name === "tab";
  const change = (device, next) => { device.plan = write(device.plan, next); };
  const open = () => [...club.hauls.values()].filter((haul) => !haul.closed_at);
  const attempt = (work) => { try { return work(); } catch (error) { if (!error.code) throw error; return null; } };

  const follow = (device) => {
    const before = device.heard;
    device.heard = club.news(me, (device.plan.missions).flatMap((mission) => mission.haul?.id ?? []));
    change(device, followNews(read(device.plan), device.heard, newId, before));
  };
  const look = (device) => {
    const missions = copy(device.plan.missions);
    const dismissed = new Set([...device.plan.dismissedHauls, ...(device.name === "older" ? [] : coveredContracts(read(device.plan)))]);
    importer.importHauls(missions, { hauls: logged, ended }, dismissed);
    device.plan = { ...device.plan, missions };
    if (device.name === "older") return;
    change(device, followLog(read(device.plan), { hauls: logged, ended }).plan);
    device.plan.missions = followContract(device.plan.missions, ended).missions;
  };
  const actions = {
    contract() {
      const id = "c" + ++ids;
      const marker = (location) => ({ location, options: [], completed: false, objective: null });
      logged.push({ id, definition: "d", title: "Haul " + id, system: null, objective: null, pickups: PICKUPS.map(marker), deliveries: [marker("levski")] });
    },
    game() {
      const haul = random.pick(logged);
      if (!haul) return;
      random.pick([...haul.pickups, ...haul.deliveries]).completed = true;
      if (random.chance(0.15)) ended.push(...logged.splice(logged.indexOf(haul), 1).map(({ id }) => ({ id, outcome: "Complete" })));
    },
    look,
    follow(device) { if (isComputer(device)) follow(device); },
    tick(device) {
      const mission = random.pick(device.plan.missions);
      if (!mission) return;
      device.plan = copy(device.plan);
      const target = device.plan.missions.find(({ id }) => id === mission.id);
      const key = target.pickups.some(({ completed }) => !completed) ? "pickups" : "deliveries";
      const next = target[key].find(({ completed }) => !completed);
      if (!next) return;
      next.completed = true;
      mark(target.contract ?? target.log?.id, key, next.location);
    },
    post(device) {
      const mission = random.pick(device.plan.missions.filter((it) => postReason(it) === "" && !wholeQuestion(read(device.plan), it)));
      if (!mission || !isComputer(device)) return;
      const draft = suggestParts(mission).parts.reduce((it, part) => random.chance(0.4) ? takePart(it, part.id, true) : it, suggestParts(mission));
      const haul = club.post(me, haulRequest(mission, draft, { key: postKey(mission) ?? mission.id, note: "", place }));
      if (haul.closed_at || random.chance(0.2)) return; // The answer is lost.
      change(device, putParts(read(device.plan), haul, { me, server: club.server, newId, original: mission, log: mission.log?.id }).plan);
    },
    other() {
      const id = random.pick(logged)?.id;
      if (!id) return;
      const mission = whole("o" + ++ids, { title: "Haul " + id, log: { id } });
      club.post("b2", haulRequest(mission, suggestParts(mission), { key: "k" + ids, note: "", place }));
    },
    claim(device) {
      const haul = random.pick(open());
      const part = haul && random.pick(haul.parts);
      if (!part || !isComputer(device)) return;
      const answer = attempt(() => club.claim(me, haul.id, part.id));
      if (!answer || random.chance(0.2)) return;
      removed.delete(haul.id + part.id);
      change(device, putParts(read(device.plan), answer, { me, server: club.server, newId, parts: [part.id] }).plan);
    },
    others(device) {
      // Mostly what the player has to do with, or nothing would come of it.
      const flown = device.plan.missions.flatMap((it) => partOf(it) ? [partOf(it)] : []);
      const all = open().flatMap((haul) => haul.parts.map((part) => [haul, part]));
      const near = all.filter(([{ id }, part]) => flown.some((it) => it.id === id && it.part === part.id));
      const [haul, part] = random.pick(near.length && random.chance(0.7) ? near : all) ?? [];
      if (!part) return;
      attempt(() => {
        // Whoever has it next has another claim.
        if (part.holder?.id === "a1" || part.holder && random.chance(0.4)) return club.free("b2", haul.id, part.id);
        // Their parts have room for a crew, and now and then somebody is removed from one.
        const { claim, pickups, deliveries } = club.claim("b2", haul.id, part.id).parts.find(({ id }) => id === part.id);
        if (random.chance(0.4)) club.progress("b2", haul.id, part.id, { claim, pickups: pickups.map(() => random.chance(0.6)), deliveries: deliveries.map(() => false) });
        return random.chance(0.2) ? club.unseat("b2", haul.id, part.id, me, claim) : club.seats("b2", haul.id, part.id, { claim, seats: 2 });
      });
    },
    crew(device) {
      const all = open().flatMap((haul) => haul.parts.filter(({ seats }) => seats).map((part) => [haul, part]));
      const before = all.filter(([{ id }, part]) => device.plan.missions.some((it) => partOf(it)?.id === id && partOf(it).part === part.id));
      const [haul, part] = random.pick(before.length ? before : all) ?? [];
      if (!part || !isComputer(device)) return;
      const answer = attempt(() => club.join(me, haul.id, part.id, { role: "loading", holder: part.holder.id }));
      if (!answer || random.chance(0.3)) return;
      const { claim } = answer.parts.find(({ id }) => id === part.id);
      // They may still have it from before, under another claim.
      if (device.plan.missions.some((it) => partOf(it)?.id === haul.id && partOf(it).part === part.id && partOf(it).claim !== claim)) gone++;
      change(device, putParts(read(device.plan), answer, { me, server: club.server, newId, parts: [part.id] }).plan);
    },
    leave(device) {
      const mission = random.pick(device.plan.missions.filter(({ haul }) => haul?.crew));
      if (!mission || !isComputer(device)) return;
      const { id, part } = mission.haul;
      attempt(() => club.unseat(me, id, part, me));
      change(device, hasCargoAboard([mission]) ? loseCrew(read(device.plan), id, part) : dropPart(read(device.plan), id, part));
    },
    goOn(device) {
      const mission = random.pick(device.plan.missions.filter((it) => ["again", "joined"].includes(linkState(it))));
      const haul = mission && isComputer(device) && club.get(me, mission.haul.id);
      if (!haul || haul.closed_at) return;
      change(device, putParts(read(device.plan), haul, { me, server: club.server, newId, parts: [mission.haul.part] }).plan);
      gone++;
    },
    close() {
      const haul = random.pick(open());
      if (haul && random.chance(0.3)) club.close("b2", haul.id, "cancelled");
    },
    drop(device) {
      const mission = random.pick(device.plan.missions.filter((it) => partOf(it)));
      if (!mission || device.name === "older") return;
      const { id, part } = partOf(mission);
      const keep = Boolean(linkState(mission)) && random.chance(0.6);
      if (!keep) removed.add(id + part);
      change(device, dropPart(read(device.plan), id, part, { keep }));
    },
    undo(device) {
      const [id] = random.pick(Object.entries(device.plan.hauls ?? {}).filter(([, record]) => record.original)) ?? [];
      const haul = id && club.hauls.get(id);
      if (!haul || !isComputer(device) || haul.parts.some(({ holder }) => holder && holder.id !== me)) return;
      const { plan: next, reason } = restoreWhole(read(device.plan), id, club.close(me, id, "cancelled"), newId);
      if (!reason) change(device, next);
    },
    send,
  };
  for (let step = 0; step < 120; step++) {
    const name = random.pick([...Object.keys(actions), "send", "send", "follow", "follow", "follow", "look", "tick", "crew", "crew", "crew", "leave", "others", "others", "others", "goOn", "goOn"]);
    actions[name](random.pick(devices));
    told();
  }

  for (let round = 0; round < 8; round++) {
    for (const device of devices) {
      look(device);
      if (isComputer(device)) follow(device);
      send(device);
    }
  }
  const settled = JSON.stringify(shared);
  for (const device of devices) {
    look(device);
    if (isComputer(device)) follow(device);
    send(device);
  }
  assert.deepEqual(shared, JSON.parse(settled), "every device is quiet");
  const { missions, hauls = {} } = shared;
  assert.equal(new Set(missions.map(({ id }) => id)).size, missions.length, "every mission once");
  const seen = missions.filter(partOf).map((mission) => partOf(mission).id + partOf(mission).part);
  assert.equal(new Set(seen).size, seen.length, "every part once");
  const contracts = missions.flatMap(({ log }) => log?.id && !log.ended ? [log.id] : []);
  assert.equal(new Set(contracts).size, contracts.length, "every contract once");
  for (const mission of missions.filter((it) => !partOf(it) && it.log?.id && !it.log.ended)) {
    const covered = coveredContracts(read(shared)).has(mission.log.id);
    if (covered) assert.ok(wholeQuestion(read(shared), mission)?.stray.length, "cargo is planned twice without asking");
  }
  for (const id of Object.keys(hauls)) {
    const used = missions.some((mission) => partOf(mission)?.id === id);
    assert.ok(used || hauls[id].posted, "a record without use");
  }
  const along = missions.filter((mission) => partOf(mission)?.crew);
  assert.ok(along.every(({ reward }) => reward == null));
  // The game's log also says it of a contract that ended.
  for (const mission of along.filter((it) => it.haul && !linkState(it) && !ended.some(({ id }) => id === it.contract))) {
    for (const key of ["pickups", "deliveries"]) for (const { completed, loggedComplete, location } of mission[key]) {
      assert.ok(!completed || loggedComplete || [mission.haul.claim, mission.contract].some((it) => may.has(JSON.stringify([it, key, location]))), "nobody did " + key + " at " + location);
    }
  }
  return [seen.length, along.length, gone];
}

test("devices agree on hauls and never have cargo twice, whatever happens and in whatever order", () => {
  const first = Number(process.env.HAUL_SEED ?? 1);
  const count = Number(process.env.HAUL_RUNS ?? 300);
  let [flown, crewed, goneOn] = [0, 0, 0];
  for (let seed = first; seed < first + count; seed++) {
    try {
      const [parts, along, gone] = simulate(seed);
      goneOn += gone;
      flown += parts;
      crewed += along;
    } catch (error) {
      throw new Error("HAUL_SEED=" + seed + " fails: " + error.message, { cause: error });
    }
  }
  assert.ok(flown > count / 4, "only " + flown + " parts were flown");
  assert.ok(goneOn > count / 10, "only " + goneOn + " were gone on with");
  assert.ok(crewed > count / 10, "only " + crewed + " of them in a crew");
});

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { validatePlacements } from "../web/crate-fit.js";
import { buildLoadingPlan, loadingForAction, loadingLayoutForAction, pinOptions } from "../web/loading-plan.js";

const ship = {
  id: "test-hauler",
  bays: [
    { id: "forward", name: "Forward bay", capacity: 10 },
    { id: "aft", name: "Aft bay", capacity: 8 },
  ],
};

const action = (mission, type, location) => ({ mission, action: type, location });
const visit = (number, location, ...actions) => ({ number, location, actions });
const lot = (id, mission, commodity, amount, pickup, delivery, aboard = false) => ({
  id, mission, commodity, amount, unit: "SCU", pickup, delivery, aboard,
});
const { ships } = JSON.parse(readFileSync(new URL("../data/cargo-ships.json", import.meta.url), "utf8"));

test("preserves current bay placement when replanning while cargo is aboard", () => {
  const carried = lot("m1:carbon", 0, "Carbon", 6, "start", "final", true);
  const plan = buildLoadingPlan(
    ship,
    [carried],
    [visit(1, "final", action(0, "delivery", "final"))],
    { "m1:carbon": [{ bay: "aft", amount: 6 }] },
  );

  assert.deepEqual(plan.assignments.get("m1:carbon"), [{ bay: "aft", amount: 6 }]);
  assert.deepEqual(plan.onboard.find(({ id }) => id === "aft").loads.map(({ lot }) => lot.commodity), ["Carbon"]);
  const unload = loadingForAction(plan, action(0, "delivery", "final"));
  assert.equal(unload.length, 1);
  assert.equal(unload[0].spaces[0].bay, "aft");
});

test("loads and unloads cargo in route order and reuses the cleared bay", () => {
  const first = lot("m1:carbon", 0, "Carbon", 6, "pickup-a", "deliver-a");
  const second = lot("m2:titanium", 1, "Titanium", 8, "pickup-b", "deliver-b");
  const plan = buildLoadingPlan(ship, [first, second], [
    visit(1, "pickup-a", action(0, "pickup", "pickup-a")),
    visit(2, "deliver-a", action(0, "delivery", "deliver-a")),
    visit(3, "pickup-b", action(1, "pickup", "pickup-b")),
    visit(4, "deliver-b", action(1, "delivery", "deliver-b")),
  ]);

  assert.deepEqual(loadingForAction(plan, action(0, "pickup", "pickup-a"))[0].spaces, [
    { bay: "aft", amount: 6 },
  ]);
  assert.deepEqual(loadingForAction(plan, action(1, "pickup", "pickup-b"))[0].spaces, [
    { bay: "aft", amount: 8 },
  ]);
  assert.equal(plan.peak, 8);
  assert.deepEqual(plan.unassigned, []);
});

test("keeps separate mission deliveries in separate bays when each load fits", () => {
  const carbon = lot("m1:carbon", 0, "Carbon", 8, "pickup", "drop-a");
  const titanium = lot("m2:titanium", 1, "Titanium", 8, "pickup", "drop-b");
  const plan = buildLoadingPlan(ship, [carbon, titanium], [
    visit(1, "pickup", action(0, "pickup", "pickup"), action(1, "pickup", "pickup")),
    visit(2, "drop-a", action(0, "delivery", "drop-a")),
    visit(3, "drop-b", action(1, "delivery", "drop-b")),
  ]);

  const carbonBay = plan.assignments.get("m1:carbon")[0].bay;
  const titaniumBay = plan.assignments.get("m2:titanium")[0].bay;
  assert.notEqual(carbonBay, titaniumBay);
  assert.deepEqual(plan.unassigned, []);
});

test("separates different commodities on the same mission when bays are free", () => {
  const carbon = lot("m1:carbon", 0, "Carbon", 3, "pickup", "drop");
  const titanium = lot("m1:titanium", 0, "Titanium", 3, "pickup", "drop");
  const plan = buildLoadingPlan(ship, [carbon, titanium], [
    visit(1, "pickup", action(0, "pickup", "pickup")),
    visit(2, "drop", action(0, "delivery", "drop")),
  ]);
  assert.notEqual(plan.assignments.get(carbon.id)[0].bay, plan.assignments.get(titanium.id)[0].bay);
});

test("splits a lot across bays when it fits overall and reports shortfall otherwise", () => {
  const split = lot("m1:quantum", 0, "Quantanium", 15, "pickup", "drop");
  const fit = buildLoadingPlan(ship, [split], [
    visit(1, "pickup", action(0, "pickup", "pickup")),
    visit(2, "drop", action(0, "delivery", "drop")),
  ]);
  assert.deepEqual(fit.assignments.get("m1:quantum"), [
    { bay: "forward", amount: 10 },
    { bay: "aft", amount: 5 },
  ]);
  assert.equal(fit.unassigned.length, 0);

  const overflow = lot("m2:ore", 1, "Ore", 20, "pickup", "drop");
  const full = buildLoadingPlan(ship, [overflow], [
    visit(1, "pickup", action(1, "pickup", "pickup")),
    visit(2, "drop", action(1, "delivery", "drop")),
  ]);
  assert.equal(full.assignments.has("m2:ore"), false);
  assert.equal(full.unassigned[0].shortfall, 2);
});

test("recommends a single bay for mixed whole boxes and preserves it after pickup", () => {
  const caterpillar = ships.find(({ id }) => id === "caterpillar");
  const shipment = { ...lot("mixed", 0, "Potassium", 40, "mine", "hub"),
    boxes: [{ size: 16, count: 2 }, { size: 4, count: 2 }] };
  const delivery = visit(2, "hub", action(0, "delivery", "hub"));
  const preview = buildLoadingPlan(caterpillar, [shipment], [visit(1, "mine", action(0, "pickup", "mine")), delivery]);
  const saved = preview.assignments.get("mixed");
  assert.equal(saved.length, 1);
  assert.equal(saved[0].amount, 40);
  assert.equal(saved[0].placements.length, 4);
  const replanned = buildLoadingPlan(caterpillar, [{ ...shipment, aboard: true }], [delivery], { mixed: saved });
  assert.deepEqual(replanned.assignments.get("mixed"), saved);
  assert.deepEqual(loadingForAction(replanned, action(0, "delivery", "hub"))[0].spaces, saved);
});

test("a 32-SCU box stays whole and follows the selected ship's grid limits", () => {
  const shipment = { ...lot("large-crate", 0, "Carbon", 32, "mine", "hub"), boxes: [{ size: 32, count: 1 }] };
  const visits = [visit(1, "mine", action(0, "pickup", "mine")), visit(2, "hub", action(0, "delivery", "hub"))];
  const caterpillar = buildLoadingPlan(ships.find(({ id }) => id === "caterpillar"), [shipment], visits);
  assert.equal(caterpillar.assignments.has(shipment.id), false);
  assert.match(caterpillar.unassigned[0].reason, /32 SCU boxes exceed/);
  const railen = buildLoadingPlan(ships.find(({ id }) => id === "railen"), [shipment], visits);
  assert.equal(railen.assignments.get(shipment.id)[0].placements.length, 1);
  assert.equal(railen.unassigned.length, 0);
});

test("action layouts show placed boxes at pickup and delivery with onboard context", () => {
  const caterpillar = ships.find(({ id }) => id === "caterpillar");
  const carbon = { ...lot("carbon", 0, "Carbon", 8, "mine", "hub"), boxes: [{ size: 8, count: 1 }] };
  const titanium = { ...lot("titanium", 1, "Titanium", 4, "mine", "far-hub"), boxes: [{ size: 4, count: 1 }] };
  const visits = [
    visit(1, "mine", action(0, "pickup", "mine"), action(1, "pickup", "mine")),
    visit(2, "hub", action(0, "delivery", "hub")),
    visit(3, "far-hub", action(1, "delivery", "far-hub")),
  ];
  const plan = buildLoadingPlan(caterpillar, [carbon, titanium], visits);

  const carbonPickup = loadingLayoutForAction(plan, action(0, "pickup", "mine"));
  const titaniumPickup = loadingLayoutForAction(plan, action(1, "pickup", "mine"));
  const carbonDelivery = loadingLayoutForAction(plan, action(0, "delivery", "hub"));
  assert.equal(carbonPickup.target.length, 1);
  assert.equal(carbonPickup.target[0].lot.id, carbon.id);
  assert.equal(carbonPickup.target[0].placement.crateId, JSON.stringify([carbon.id, 8, 0]));
  assert.deepEqual(carbonPickup.target[0].placement.dimensions,
    plan.assignments.get(carbon.id)[0].placements[0].dimensions);
  assert.deepEqual(carbonPickup.context, []);
  assert.equal(titaniumPickup.target[0].lot.id, titanium.id);
  assert.deepEqual(titaniumPickup.context.map(({ lot: contextLot }) => contextLot.id), [carbon.id]);
  assert.equal(carbonDelivery.target[0].lot.id, carbon.id);
  assert.deepEqual(carbonDelivery.context.map(({ lot: contextLot }) => contextLot.id), [titanium.id]);
  assert.deepEqual(carbonDelivery.unpositioned, []);
});

test("action layouts report volume-only cargo without inventing box positions", () => {
  const estimate = lot("estimate", 0, "Ore", 5, "pickup", "drop");
  const plan = buildLoadingPlan(ship, [estimate], [
    visit(1, "pickup", action(0, "pickup", "pickup")),
    visit(2, "drop", action(0, "delivery", "drop")),
  ]);
  const pickup = loadingLayoutForAction(plan, action(0, "pickup", "pickup"));
  assert.deepEqual(pickup.target, []);
  assert.deepEqual(pickup.context, []);
  assert.deepEqual(pickup.unpositioned, [{ lot: estimate, spaces: [{ bay: "aft", amount: 5 }] }]);
  assert.deepEqual(loadingLayoutForAction(null, action(0, "pickup", "pickup")), {
    target: [], context: [], unpositioned: [], unpositionedContext: [],
  });
});

test("action layouts show estimated bay space occupied by other cargo", () => {
  const first = lot("estimate-a", 0, "Ore", 5, "pickup", "drop-a");
  const second = lot("estimate-b", 1, "Gas", 4, "pickup", "drop-b");
  const plan = buildLoadingPlan(ship, [first, second], [
    visit(1, "pickup", action(0, "pickup", "pickup"), action(1, "pickup", "pickup")),
    visit(2, "drop-a", action(0, "delivery", "drop-a")),
    visit(3, "drop-b", action(1, "delivery", "drop-b")),
  ]);
  const secondPickup = loadingLayoutForAction(plan, action(1, "pickup", "pickup"));
  assert.deepEqual(secondPickup.unpositionedContext, [{
    lot: first,
    spaces: plan.assignments.get(first.id),
  }]);
});

test("fits a big box alongside small ones collected first at the same stop", () => {
  const freelancer = ships.find(({ id }) => id === "freelancer-max");
  const box = (id, mission, size, count) => ({
    id, mission, commodity: id, pickup: "mine", delivery: "city", amount: size * count, boxes: [{ size, count }],
  });
  const small = box("small", 0, 8, 2);
  const large = box("large", 1, 32, 1);
  const visits = [visit(1, "mine", action(0, "pickup", "mine"), action(1, "pickup", "mine")),
    visit(2, "city", action(0, "delivery", "city"), action(1, "delivery", "city"))];
  const plan = buildLoadingPlan(freelancer, [small, large], visits);
  assert.deepEqual(plan.unassigned, []);
  assert.equal(plan.peak, 48);
  const first = loadingLayoutForAction(plan, visits[0].actions[0]);
  assert.deepEqual(first.target.map(({ lot }) => lot.id), ["small", "small"]);
  assert.deepEqual(first.context, [], "the second pickup is not aboard yet");
});

const oneDrop = [visit(1, "pickup", action(0, "pickup", "pickup"), action(1, "pickup", "pickup")),
  visit(2, "drop", action(0, "delivery", "drop"), action(1, "delivery", "drop"))];
const boxed = (id, mission, size, count, pickup = "pickup", delivery = "drop", aboard = false) =>
  ({ ...lot(id, mission, id, size * count, pickup, delivery, aboard), boxes: [{ size, count }] });
const shipById = (id) => ships.find((entry) => entry.id === id);
const bayOf = (plan, id) => plan.assignments.get(id)?.map((space) => space.bay);

test("a pinned lot goes where the player says and the rest flow around it", () => {
  const ore = lot("ore", 0, "Ore", 6, "pickup", "drop");
  const gas = lot("gas", 1, "Gas", 8, "pickup", "drop");
  assert.deepEqual(bayOf(buildLoadingPlan(ship, [ore, gas], oneDrop), "ore"), ["aft"]);
  const plan = buildLoadingPlan(ship, [ore, gas], oneDrop, {}, { ore: [{ bay: "forward", amount: 6 }] });
  assert.deepEqual(plan.assignments.get("ore"), [{ bay: "forward", amount: 6 }]);
  assert.deepEqual(bayOf(plan, "gas"), ["aft"]);
  assert.deepEqual(plan.ignoredPins, []);
  assert.deepEqual(plan.unassigned, []);
});

test("cargo aboard moves out of a bay the player needs and otherwise stays put", () => {
  const ore = lot("ore", 0, "Ore", 6, "pickup", "drop", true);
  const gas = lot("gas", 1, "Gas", 6, "pickup", "drop", true);
  const previous = { ore: [{ bay: "forward", amount: 6 }], gas: [{ bay: "aft", amount: 6 }] };
  const plan = buildLoadingPlan(ship, [ore, gas], oneDrop, previous, { gas: [{ bay: "forward", amount: 6 }] });
  assert.deepEqual(bayOf(plan, "gas"), ["forward"]);
  assert.deepEqual(bayOf(plan, "ore"), ["aft"]);
});

test("unpinned cargo keeps clear of space a later pickup is pinned to, only while it must", () => {
  const early = lot("early", 0, "Ore", 8, "a", "b");
  const late = lot("late", 1, "Gas", 8, "c", "d");
  const pins = { late: [{ bay: "aft", amount: 8 }] };
  const overlap = [visit(1, "a", action(0, "pickup", "a")), visit(2, "c", action(1, "pickup", "c")),
    visit(3, "b", action(0, "delivery", "b")), visit(4, "d", action(1, "delivery", "d"))];
  assert.deepEqual(bayOf(buildLoadingPlan(ship, [early, late], overlap, {}, pins), "early"), ["forward"]);
  const apart = [visit(1, "a", action(0, "pickup", "a")), visit(2, "b", action(0, "delivery", "b")),
    visit(3, "c", action(1, "pickup", "c")), visit(4, "d", action(1, "delivery", "d"))];
  assert.deepEqual(bayOf(buildLoadingPlan(ship, [early, late], apart, {}, pins), "early"), ["aft"]);
});

test("a planned lot pinned to a full bay is reported, not moved", () => {
  const first = lot("first", 0, "Ore", 6, "pickup", "drop", true);
  const second = lot("second", 1, "Gas", 6, "pickup", "drop");
  const pins = { first: [{ bay: "forward", amount: 6 }], second: [{ bay: "forward", amount: 6 }] };
  const plan = buildLoadingPlan(ship, [first, second], oneDrop, {}, pins);
  assert.equal(plan.assignments.has("second"), false);
  assert.equal(plan.unassigned.length, 1);
  assert.equal(plan.unassigned[0].pinned, true);
  assert.match(plan.unassigned[0].reason, /no room left in Forward bay/);
});

test("pins that don't match their lot or the bay are ignored with a reason", () => {
  const ore = lot("ore", 0, "Ore", 9, "pickup", "drop");
  const box = boxed("box", 1, 8, 2);
  for (const [pins, expected] of [
    [{ ore: [{ bay: "aft", amount: 9 }] }, /only holds 8/],
    [{ ore: [{ bay: "aft", amount: 3 }] }, /covers 3 SCU/],
    [{ ore: [{ bay: "nose", amount: 9 }] }, /doesn't have that bay/],
    [{ ore: "aft" }, /can't be read/],
    [{ box: [{ bay: "forward", counts: { 8: 1 } }] }, /don't match/],
    [{ box: [{ bay: "forward", amount: 16 }] }, /box counts/],
  ]) {
    const plan = buildLoadingPlan(ship, [ore, box], oneDrop, {}, pins);
    assert.equal(plan.ignoredPins.length, 1, JSON.stringify(pins));
    assert.match(plan.ignoredPins[0].reason, expected);
    assert.deepEqual(plan.assignments, buildLoadingPlan(ship, [ore, box], oneDrop).assignments);
  }
});

test("pinned boxes are positioned in the named bays and survive replanning", () => {
  const cat = shipById("caterpillar");
  const cargo = boxed("boxes", 0, 16, 4);
  const pins = { boxes: [{ bay: cat.bays[2].id, counts: { 16: 3 } }, { bay: cat.bays[0].id, counts: { 16: 1 } }] };
  const plan = buildLoadingPlan(cat, [cargo], oneDrop, {}, pins);
  const spaces = plan.assignments.get("boxes");
  assert.deepEqual(spaces.map(({ bay, amount }) => [bay, amount]), [[cat.bays[2].id, 48], [cat.bays[0].id, 16]]);
  assert.equal(spaces.flatMap(({ placements }) => placements).length, 4);
  const again = buildLoadingPlan(cat, [{ ...cargo, aboard: true }], oneDrop.slice(1), { boxes: spaces }, pins);
  assert.deepEqual(again.assignments.get("boxes"), spaces);
});

test("pinOptions says which bays can take the whole lot given the other pins", () => {
  const ore = lot("ore", 0, "Ore", 6, "pickup", "drop");
  const gas = lot("gas", 1, "Gas", 9, "pickup", "drop");
  const pins = { gas: [{ bay: "forward", amount: 9 }] };
  const plan = buildLoadingPlan(ship, [ore, gas], oneDrop, {}, pins);
  assert.deepEqual(pinOptions(ship, ore, plan, pins).map(({ bay, fits }) => [bay, fits]),
    [["forward", false], ["aft", true]]);
  const big = pinOptions(ship, gas, plan, pins);
  assert.deepEqual(big.map(({ fits }) => fits), [true, false]);
  assert.match(big[1].reason, /only holds 8/);
  assert.deepEqual(pinOptions(ship, ore, null).map(({ fits }) => fits), [true, true]);
});

let seed = 11;
const random = (limit) => (seed = (seed * 48271) % 2147483647) % limit;

function randomCase(shipId) {
  const space = shipById(shipId);
  const lots = [];
  const visits = [];
  const count = 1 + random(5);
  for (let mission = 0; mission < count; mission++) {
    const aboard = random(3) === 0;
    lots.push(random(3) ? boxed("lot" + mission, mission, [1, 2, 4, 8, 16][random(5)], 1 + random(6), "p" + mission, "d" + mission, aboard) :
      lot("lot" + mission, mission, "Ore", 1 + random(40), "p" + mission, "d" + mission, aboard));
  }
  const pending = lots.map((entry) => ({ entry, collected: entry.aboard }));
  while (pending.length) {
    const next = pending[random(pending.length)];
    const type = next.collected ? "delivery" : "pickup";
    const location = next.collected ? next.entry.delivery : next.entry.pickup;
    // Sometimes the next action happens at the same stop, as when several lots are collected together.
    const step = action(next.entry.mission, type, location);
    if (visits.length && random(2)) visits.at(-1).actions.push(step);
    else visits.push(visit(visits.length + 1, location, step));
    if (next.collected) pending.splice(pending.indexOf(next), 1);
    else next.collected = true;
  }
  return { space, lots, visits };
}

const shipIds = ["caterpillar", "cutlass-black", "c2-herc", "freelancer-max", "avenger-titan", "hull-a", "moth"];

test("empty pins change nothing", () => {
  for (let round = 0; round < 100; round++) {
    const { space, lots, visits } = randomCase(shipIds[random(shipIds.length)]);
    const plain = buildLoadingPlan(space, lots, visits);
    const empty = buildLoadingPlan(space, lots, visits, {}, Object.fromEntries(lots.map(({ id }) => [id, []])));
    assert.deepEqual(empty, plain);
  }
});

test("random pins never overfill or overlap, and pinned lots stay in their bays", () => {
  for (let round = 0; round < 400; round++) {
    const { space, lots, visits } = randomCase(shipIds[random(shipIds.length)]);
    const pins = {};
    for (const entry of lots.filter(() => random(2))) {
      const bay = space.bays[random(space.bays.length)];
      const other = space.bays[random(space.bays.length)];
      const whole = entry.boxes ? entry.boxes[0].count : entry.amount;
      const moved = other.id === bay.id ? 0 : random(whole);
      const part = (id, share) => entry.boxes ? { bay: id, counts: { [entry.boxes[0].size]: share } } :
        { bay: id, amount: share };
      pins[entry.id] = [part(bay.id, whole - moved), ...(moved ? [part(other.id, moved)] : [])];
    }
    const earlier = Object.fromEntries(buildLoadingPlan(space, lots, visits).assignments);
    const previous = random(2) ? earlier : {};
    const plan = buildLoadingPlan(space, lots, visits, previous, pins);
    const ignored = new Set(plan.ignoredPins.map(({ lot }) => lot.id));
    for (const entry of lots) {
      const spaces = plan.assignments.get(entry.id);
      if (pins[entry.id] && !ignored.has(entry.id) && spaces) {
        assert.deepEqual(bayOf(plan, entry.id), pins[entry.id].map(({ bay }) => bay));
      }
      if (spaces) assert.equal(spaces.reduce((sum, item) => sum + item.amount, 0), entry.amount);
    }
    const carried = new Map(lots.filter((entry) => entry.aboard).map((entry) => [entry.id, plan.assignments.get(entry.id)]));
    const check = () => {
      for (const bay of space.bays) {
        const here = [...carried.values()].flatMap((spaces) => spaces ?? []).filter((item) => item.bay === bay.id);
        assert.ok(here.reduce((sum, item) => sum + item.amount, 0) <= bay.capacity, space.id + " overfilled");
        const boxes = here.flatMap((item) => item.placements ?? []);
        const crates = boxes.map((item) => ({ id: item.crateId,
          scu: item.dimensions.width * item.dimensions.height * item.dimensions.length }));
        assert.ok(validatePlacements(space, crates, boxes).valid, space.id + " boxes overlap");
      }
    };
    check();
    for (const step of visits.flatMap(({ actions }) => actions)) {
      const entry = lots[step.mission];
      if (step.action === "pickup") carried.set(entry.id, plan.assignments.get(entry.id));
      else carried.delete(entry.id);
      check();
    }
    for (const entry of lots) {
      for (const option of pinOptions(space, entry, plan, pins)) {
        if (!option.fits) continue;
        const whole = entry.boxes ? { bay: option.bay, counts: { [entry.boxes[0].size]: entry.boxes[0].count } } :
          { bay: option.bay, amount: entry.amount };
        const next = buildLoadingPlan(space, lots, visits, previous, { ...pins, [entry.id]: [whole] });
        assert.deepEqual(bayOf(next, entry.id), [option.bay], "pinOptions promised a bay");
      }
    }
  }
});

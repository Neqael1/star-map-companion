import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { buildLoadingPlan, loadingForAction, loadingLayoutForAction } from "../web/loading-plan.js";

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

import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const source = await readFile(new URL("../web/mission-objective.js", import.meta.url), "utf8");
const { normalizeLocation, parseCargoDetails, parseObjective, parsePickupLocations, parseDeliveryLocations } = await import(
  "data:text/javascript;base64," + Buffer.from(source).toString("base64")
);

const locations = [
  { id: "baijini", name: "Baijini Point" },
  { id: "tressler", name: "Port Tressler", aliases: ["Tressler"] },
  { id: "everus", name: "Everus Harbor" },
  { id: "area18", name: "Area18", aliases: ["Area 18"] },
  { id: "levski", name: "Levski" },
  { id: "lorville", name: "Lorville" },
];

const gatewayLocations = [
  { id: "stanton-pyro-gateway", name: "Pyro Gateway", aliases: ["Nyx Gateway", "Stanton Gateway"], system: "Stanton", gate_to: "Nyx" },
  { id: "nyx-pyro-gateway", name: "Pyro Gateway", aliases: ["Nyx Gateway"], system: "Nyx", gate_to: "Pyro" },
  { id: "pyro-nyx-gateway", name: "Nyx Gateway", aliases: ["Pyro Gateway"], system: "Pyro", gate_to: "Nyx" },
  { id: "ruin", name: "Ruin Station", system: "Pyro" },
];

const deliveryLocations = [
  { id: "ruin", name: "Ruin Station", system: "Pyro" },
  { id: "rods-fuel", name: "Rod’s Fuel", aliases: ["Rods Fuel", "Rod’s Fuel 'N Supplies"], system: "Pyro" },
  { id: "everus", name: "Everus Harbor", system: "Stanton" },
  { id: "tressler", name: "Port Tressler", aliases: ["Tressler"], system: "Stanton" },
  { id: "shared-stanton", name: "Shared Depot", system: "Stanton" },
  { id: "shared-pyro", name: "Shared Depot", system: "Pyro" },
];

test("normalizes punctuation, spacing, and accents in location names", () => {
  assert.equal(normalizeLocation("Área 18"), "area18");
});

test("reads pickup and delivery from a compact hauling objective", () => {
  assert.deepEqual(
    parseObjective("Deliver 11 SCU of cargo from Baijini Point to Area 18", locations),
    { pickup: "baijini", delivery: "area18" },
  );
});

test("extracts cargo details only when a per-stop objective states them", () => {
  assert.deepEqual(parseCargoDetails("Deliver 0/214 SCU of Carbon to Ruin Station above Pyro VI"), {
    amount: 214, unit: "SCU", commodity: "Carbon", progress: 0,
  });
  assert.deepEqual(parseCargoDetails("Collect 18/36 boxes of Medical Supplies from Port Tressler"), {
    amount: 36, unit: "boxes", commodity: "Medical Supplies", progress: 18,
  });
  assert.deepEqual(parseCargoDetails("Deliver 1/2 boxes to Area 18"), {
    amount: 2, unit: "boxes", commodity: null, progress: 1,
  });
  assert.equal(parseCargoDetails("Collect cargo from Lorville"), null);
  assert.equal(parseCargoDetails("unknown cargo objective"), null);
});

test("reads a collect-then-deliver objective with two aliases", () => {
  assert.deepEqual(
    parseObjective("Collect processed food from Tressler and deliver it to Everus Harbor", locations),
    { pickup: "tressler", delivery: "everus" },
  );
});

test("reads separate headed objectives and leading HUD bullets", () => {
  assert.deepEqual(
    parseObjective("• Primary Objectives\n- Collect supplies from Port Tressler\n- Deliver 0/3 SCU to Area18", locations),
    { pickup: "tressler", delivery: "area18" },
  );
});

test("supports pickup-only and delivery-only wording", () => {
  assert.deepEqual(parseObjective("Pickup at Lorville", locations), {
    pickup: "lorville", delivery: null,
  });
  assert.deepEqual(parseObjective("Retrieve medical supplies from Tressler", locations), {
    pickup: "tressler", delivery: null,
  });
  assert.deepEqual(parseObjective("Cargo pickup: Lorville", locations), {
    pickup: "lorville", delivery: null,
  });
  assert.deepEqual(parseObjective("Deliver boxes to Area 18", locations), {
    pickup: null, delivery: "area18",
  });
});

test("returns only the unambiguous endpoint when the other endpoint is absent", () => {
  assert.deepEqual(parseObjective("Collect cargo from Lorville for a later delivery", locations), {
    pickup: "lorville", delivery: null,
  });
  assert.deepEqual(parseObjective("Deliver packages to Area18 from an unknown outpost", locations), {
    pickup: null, delivery: "area18",
  });
});

test("does not match partial names, ambiguous endpoint lists, or combat text", () => {
  assert.deepEqual(parseObjective("Deliver cargo to Area18X", locations), {
    pickup: null, delivery: null,
  });
  assert.deepEqual(parseObjective("Deliver cargo to Area18 or Lorville", locations), {
    pickup: null, delivery: null,
  });
  assert.deepEqual(parseObjective("Eliminate hostiles near Lorville", locations), {
    pickup: null, delivery: null,
  });
});

test("does not treat a supported endpoint as certain when multiple pickup points exist", () => {
  assert.deepEqual(
    parseObjective("Collect cargo from Lorville and Baijini Point, then deliver to Area18", locations),
    { pickup: null, delivery: "area18" },
  );
});

test("collects all explicit pickup locations across a multi-stop itinerary", () => {
  assert.deepEqual(
    parsePickupLocations(
      "• Collect processed food from Port Tressler\n" +
      "• Deliver cargo to Area 18\n" +
      "• Collect medical supplies from Baijini Point and deliver to Lorville",
      locations,
    ),
    ["tressler", "baijini"],
  );
});

test("collects four confirmed deliveries across separate HUD objective lines", () => {
  assert.deepEqual(
    parseDeliveryLocations(
      "Deliver 0/214 SCU of Carbon to Ruin Station above Pyro VI\n" +
      "Deliver hydrogen to Rod's Fuel 'N Supplies\n" +
      "Deliver 0/20 SCU of cargo to Everus Harbor\n" +
      "Deliver packages to Port Tressler",
      deliveryLocations,
    ),
    ["ruin", "rods-fuel", "everus", "tressler"],
  );
});

test("skips an ambiguous shared delivery alias but keeps distinct confirmed endpoints", () => {
  assert.deepEqual(
    parseDeliveryLocations(
      "Deliver cargo to Shared Depot\nDeliver supplies to Ruin Station\nDeliver freight to Everus Harbor",
      deliveryLocations,
    ),
    ["ruin", "everus"],
  );
});

test("uses a role-tagged pickup title when the HUD supplies no objective line", () => {
  assert.deepEqual(
    parsePickupLocations("", deliveryLocations, {
      title: "Member | Stellar Small Haul | from Rod's Fuel 'N Supplies",
    }),
    ["rods-fuel"],
  );
});

test("resolves a shared gateway alias using the endpoint's system context", () => {
  assert.deepEqual(
    parseObjective("Deliver cargo to Pyro Gateway", gatewayLocations, { deliverySystem: "Nyx" }),
    { pickup: null, delivery: "nyx-pyro-gateway" },
  );
  assert.deepEqual(
    parsePickupLocations("Collect cargo from Pyro Gateway", gatewayLocations, { pickupSystem: "Stanton" }),
    ["stanton-pyro-gateway"],
  );
  assert.deepEqual(
    parseObjective("Collect cargo from Pyro Gateway in Stanton and deliver it to Nyx Gateway in Pyro", gatewayLocations),
    { pickup: "stanton-pyro-gateway", delivery: "pyro-nyx-gateway" },
  );
});

test("uses gateway phrase-local system cues and rejects conflicting hints", () => {
  assert.deepEqual(
    parseObjective("Deliver cargo to Nyx Gateway in Pyro", gatewayLocations),
    { pickup: null, delivery: "pyro-nyx-gateway" },
  );
  assert.deepEqual(
    parseObjective("Deliver cargo to Stanton Gateway (Nyx)", gatewayLocations),
    { pickup: null, delivery: "stanton-pyro-gateway" },
  );
  assert.deepEqual(
    parseObjective("Deliver cargo to Pyro Gateway", gatewayLocations, { deliverySystem: "Stanton" }),
    { pickup: null, delivery: "stanton-pyro-gateway" },
  );
  assert.deepEqual(
    parseObjective("Deliver cargo to Nyx Gateway in Pyro", gatewayLocations, { deliverySystem: "Stanton" }),
    { pickup: null, delivery: null },
  );
});

test("does not guess between shared gateway aliases without endpoint context", () => {
  assert.deepEqual(parseObjective("Deliver cargo to Pyro Gateway", gatewayLocations), {
    pickup: null, delivery: null,
  });
  assert.deepEqual(parseObjective("Deliver cargo to Pyro GatewayX", gatewayLocations, { deliverySystem: "Nyx" }), {
    pickup: null, delivery: null,
  });
});

test("uses role-tagged title endpoints only when the HUD omits that endpoint", () => {
  assert.deepEqual(
    parseObjective("Deliver 20 SCU of supplies", gatewayLocations, { title: "Interstellar | to Ruin Station" }),
    { pickup: null, delivery: "ruin" },
  );
  assert.deepEqual(
    parseObjective("Deliver cargo to Pyro Gateway", gatewayLocations, { title: "Interstellar | to Ruin Station" }),
    { pickup: null, delivery: null },
  );
  assert.deepEqual(
    parseObjective("Deliver cargo to Pyro Gateway", gatewayLocations, { title: "Interstellar | to Nyx" }),
    { pickup: null, delivery: "nyx-pyro-gateway" },
  );
  assert.deepEqual(
    parseObjective("Deliver to Stanton System", gatewayLocations, { title: "Interstellar | to Ruin Station" }),
    { pickup: null, delivery: null },
  );
  assert.deepEqual(
    parseObjective("Deliver to QV Breaker Station", gatewayLocations, { title: "Interstellar | to Ruin Station" }),
    { pickup: null, delivery: null },
  );
});

test("does not map a bare system mention to a cargo station", () => {
  assert.deepEqual(parseObjective("Deliver cargo to Pyro System", gatewayLocations), {
    pickup: null, delivery: null,
  });
});

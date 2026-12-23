import test from "node:test";
import assert from "node:assert/strict";

import { cargoWaypoints } from "../web/cargo-route.js";

const locations = new Map([
  ["origin", { system: "Stanton" }],
  ["station", { system: "Stanton" }],
  ["outpost", { system: "Stanton" }],
  ["stanton-gate", { system: "Stanton" }],
  ["pyro-gate", { system: "Pyro" }],
  ["pyro-station", { system: "Pyro" }],
  ["pyro-gate-2", { system: "Pyro" }],
  ["nyx-gate", { system: "Nyx" }],
  ["destination", { system: "Nyx" }],
]);

test("hides same-system navigation points that are not cargo stops", () => {
  assert.deepEqual(
    cargoWaypoints(["origin", "station", "outpost"], locations),
    ["origin", "outpost"],
  );
});

test("keeps both jump gates and removes same-system intermediates", () => {
  assert.deepEqual(
    cargoWaypoints(
      ["origin", "station", "stanton-gate", "pyro-gate", "pyro-station"],
      locations,
    ),
    ["origin", "stanton-gate", "pyro-gate", "pyro-station"],
  );
});

test("keeps each departure and arrival gate across multiple jumps", () => {
  assert.deepEqual(
    cargoWaypoints(
      ["origin", "stanton-gate", "pyro-gate", "pyro-gate-2", "nyx-gate", "destination"],
      locations,
    ),
    ["origin", "stanton-gate", "pyro-gate", "pyro-gate-2", "nyx-gate", "destination"],
  );
});

test("shows the destination body after the jump and skips unrelated transit nodes", () => {
  assert.deepEqual(
    cargoWaypoints(
      ["origin", "stanton-gate", "pyro-gate", "pyro-station", "pyro-gate-2", "nyx-gate", "delamar", "destination"],
      new Map([...locations, ["delamar", { system: "Nyx" }]]),
      "delamar",
    ),
    ["origin", "stanton-gate", "pyro-gate", "pyro-gate-2", "nyx-gate", "delamar", "destination"],
  );
});

test("handles co-located endpoints and empty paths", () => {
  assert.deepEqual(cargoWaypoints(["station", "station"], locations), ["station"]);
  assert.deepEqual(cargoWaypoints([], locations), []);
  assert.deepEqual(cargoWaypoints(null, locations), []);
});

test("keeps route endpoints without inventing a crossing when a segment is unknown", () => {
  assert.deepEqual(
    cargoWaypoints(["origin", "unknown", "destination"], locations),
    ["origin", "destination"],
  );
});

test("ignores empty IDs while preserving valid path endpoints", () => {
  assert.deepEqual(cargoWaypoints(["", "origin", "station", ""], locations), ["origin", "station"]);
});

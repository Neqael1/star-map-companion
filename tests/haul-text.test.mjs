import assert from "node:assert/strict";
import test from "node:test";
import { crewText, hasCrew, isCrew, openSeats, roleText, seatsText } from "../web/haul-text.js";

const stop = (done) => ({ place: { id: "a", name: "A" }, cargo: [], boxes: [], done });
const part = (more) => ({ id: "p", holder: { id: "ada", name: "Ada" }, claim: null, pickups: [stop(true)], deliveries: [stop(false)], seats: 3,
  crew: [{ id: "mira", name: "Mira", role: "escort" }, { id: "bo", name: "Bo", role: "loading" }], ...more });

test("a crew is told with its roles, oneself first", () => {
  assert.equal(crewText(part(), "bo"), "You (loading), Mira (escort)");
  assert.equal(crewText(part(), "ada"), "Mira (escort), Bo (loading)");
  assert.equal(crewText(part({ crew: [] }), "ada"), "");
  assert.equal(roleText("singing"), "Crew", "a role that only newer apps know");
});

test("only what is flown and not delivered has open seats", () => {
  assert.equal(openSeats(part()), 1);
  assert.equal(seatsText(1), "1 open seat");
  assert.equal(seatsText(2), "2 open seats");
  assert.equal(openSeats(part({ seats: 1 })), 0);
  assert.equal(openSeats(part({ holder: null })), 0);
  assert.equal(openSeats(part({ deliveries: [stop(true)] })), 0);
});

test("an older server says nothing about crews", () => {
  const old = part({ seats: undefined, crew: undefined });
  assert.equal(hasCrew(old), false);
  assert.equal(openSeats(old), 0);
  assert.equal(crewText(old, "ada"), "");
  assert.equal(isCrew(old, "ada"), false);
  assert.equal(isCrew(part(), "bo"), true);
});

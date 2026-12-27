import assert from "node:assert/strict";
import test from "node:test";
import {
  MAX_ENTRIES, formatAmount, parseAmount, recordCompleted, removeEntry, setAmount, summarize,
} from "../web/earnings.js";

const HOUR = 3_600_000;
const MINUTE = 60_000;
const now = new Date(2026, 5, 15, 18, 0).getTime();
const mission = (extra) => ({ id: "m", title: "Haul", ...extra });
const entry = (id, ago, amount) => ({ id, title: id, at: now - ago, amount, source: amount == null ? null : "game" });

test("records one entry per contract and improves it without losing anything", () => {
  const original = [];
  const first = recordCompleted(original, mission({ log: { id: "c1" } }), { at: now });
  assert.deepEqual(first, [{ id: "c1", title: "Haul", at: now, amount: null, source: null }]);
  assert.deepEqual(original, []);
  const paid = recordCompleted(first, mission({ log: { id: "c1" } }), { at: now + 5, earned: 120 });
  assert.deepEqual(paid, [{ ...first[0], amount: 120, source: "game" }]);
  assert.deepEqual(recordCompleted(paid, mission({ log: { id: "c1" } }), { at: now }), paid);
  const typed = setAmount(paid, "c1", 999);
  assert.equal(typed[0].source, "entered");
  assert.deepEqual(recordCompleted(typed, mission({ log: { id: "c1" } }), { earned: 1 }), typed);
});

test("a reward the player entered is not replaced by what the balance suggests", () => {
  const first = recordCompleted([], mission({ log: { id: "c1" }, reward: 100 }), { at: now, earned: 98 });
  assert.deepEqual(first, [{ id: "c1", title: "Haul", at: now, amount: 100, source: "entered" }]);
  assert.deepEqual(recordCompleted(first, mission({ log: { id: "c1" }, reward: 100 }), { at: now, earned: 98 }), first);
});
  assert.deepEqual(first, [{ id: "c1", title: "Haul", at: now, amount: 100, source: "game" }]);
  assert.deepEqual(original, []);
  const paid = recordCompleted(first, mission({ log: { id: "c1" } }), { at: now + 5, earned: 120 });
  assert.deepEqual(paid, [{ ...first[0], amount: 120 }]);
  assert.deepEqual(recordCompleted(paid, mission({ log: { id: "c1" }, reward: 100 }), { at: now }), paid);
  const typed = setAmount(paid, "c1", 999);
  assert.equal(typed[0].source, "entered");
  assert.deepEqual(recordCompleted(typed, mission({ log: { id: "c1" } }), { earned: 1 }), typed);
});

test("parts of one contract count once", () => {
  const part = (n) => mission({ id: "p" + n, title: "Haul (trip " + n + " of 2)", part: { of: "m" }, contract: "c" });
  let list = recordCompleted([], part(1), { at: now });
  list = recordCompleted(list, part(2), { at: now + 1 });
  assert.deepEqual(list, [{ id: "c", title: "Haul", at: now, amount: null, source: null }]);
  assert.equal(recordCompleted(list, mission({ log: { id: "c", ended: "complete" } }), {}).length, 1);
});

test("ignores contracts that didn't complete, and insists on a time", () => {
  assert.deepEqual(recordCompleted([], mission({ log: { id: "x", ended: "abandon" } }), { at: now }), []);
  assert.throws(() => recordCompleted([], mission(), {}), TypeError);
});

test("keeps newest first and at most the limit, and edits by id", () => {
  let list = [];
  for (let i = 0; i < MAX_ENTRIES + 5; i++) list = recordCompleted(list, mission({ id: "m" + i }), { at: i });
  assert.equal(list.length, MAX_ENTRIES);
  assert.equal(list[0].at, MAX_ENTRIES + 4);
  assert.equal(removeEntry(list, list[0].id).length, MAX_ENTRIES - 1);
  assert.deepEqual(setAmount(list, list[0].id, -1), list);
  assert.equal(setAmount(setAmount(list, list[0].id, 5), list[0].id, null)[0].source, null);
});

test("parses typed amounts and rejects nonsense", () => {
  for (const [text, value] of [["1,250,000", 1250000], ["125k", 125000], ["1.2m", 1200000], [" 90000 aUEC ", 90000],
    ["0", 0], ["1.005M", 1005000], ["2.5 K", 2500], ["1,250.5k", 1250500]]) {
    assert.equal(parseAmount(text), value, text);
  }
  for (const text of ["", "-5", "1.5", "1,25", "12,0000", "1.2345k", "k", "5 apples", "9999999999999", null, "1e6"]) {
    assert.equal(parseAmount(text), null, String(text));
  }
});

test("formatted amounts read back as the same number", () => {
  assert.equal(formatAmount(1250000), "1,250,000");
  assert.equal(formatAmount(null), "");
  for (let value = 1; value < 1e12; value = value * 7 + 3) assert.equal(parseAmount(formatAmount(value)), value);
});

test("sums the session, today and all time", () => {
  const list = [entry("a", 10 * MINUTE, 300), entry("b", 40 * MINUTE, null), entry("c", 70 * MINUTE, 500),
    entry("d", 5 * HOUR, 1000), entry("e", 50 * HOUR, 7)];
  assert.deepEqual(summarize(list, { now }), {
    session: { total: 800, count: 3 }, today: { total: 1800, count: 4 }, all: { total: 1807, count: 5 },
    missing: 1,
    // 300 was paid in the hour after the first completion of the session.
    perHour: 300,
  });
  assert.equal(summarize(list, { now: now + 3 * HOUR }).session.count, 0);
});

test("gives no hourly rate for too little time", () => {
  assert.equal(summarize([entry("a", 0, 5000)], { now }).perHour, null);
  assert.equal(summarize([entry("a", 0, 5000), entry("b", 9 * MINUTE, 5000)], { now }).perHour, null);
  assert.equal(summarize([entry("a", 0, 5000), entry("b", 10 * MINUTE, 1)], { now }).perHour, 30000);
  assert.equal(summarize([], { now }).perHour, null);
});

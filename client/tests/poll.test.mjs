import test from "node:test";
import assert from "node:assert/strict";
const p = await import(process.env.POLL_JS);

test("one choice moves, several add up to the limit, a press on a picked one takes it back", () => {
  assert.deepEqual(p.pick([], 1, 1), [1]);
  assert.deepEqual(p.pick([1], 0, 1), [0]);
  assert.deepEqual(p.pick([1], 1, 1), []);
  assert.deepEqual(p.pick([2], 0, 2), [0, 2]);
  assert.equal(p.pick([0, 2], 1, 2), null);
  assert.deepEqual(p.pick([0, 2], 2, 2), [0]);
});
test("names", () => {
  assert.equal(p.namesLine(["you"], 1), "you");
  assert.equal(p.namesLine(["Ann", "Bob"], 2), "Ann and Bob");
  assert.equal(p.namesLine(["Ann", "Bob", "Cem"], 3, 2), "Ann, Bob and 1 more");
  assert.equal(p.namesLine([], 0), "");
});
test("a vote that came in while the poll was being asked for is not lost", () => {
  const live = { n: 1 }, old = { n: 0 };
  assert.deepEqual(p.merged(p.UNKNOWN, { poll: live, ...p.UNKNOWN }, { poll: old, mine: [2], more: old }), { poll: live, mine: [2], more: old });
  const before = { poll: old, mine: [] }, mine = [1];
  assert.deepEqual(p.merged(before, { ...before, mine }, { poll: live, mine: [] }), { poll: live, mine });
  assert.deepEqual(p.merged(before, before, { poll: live, mine }), { poll: live, mine });
});

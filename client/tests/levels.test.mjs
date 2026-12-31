import test from "node:test";
import assert from "node:assert/strict";
const { towardsNext, untilNext } = await import(process.env.LEVELS_JS);

test("how far it is to the next level", () => {
  assert.equal(towardsNext({ points: 0, level: 0, next: 10 }), 0);
  assert.equal(towardsNext({ points: 20, level: 1, next: 30 }), 0.5);
  assert.equal(towardsNext({ points: 60, level: 3, next: 100 }), 0);
  assert.equal(untilNext({ points: 29, level: 1, next: 30 }), "1 minute to level 2");
  assert.equal(untilNext({ points: 30, level: 2, next: 60 }), "30 minutes to level 3");
});

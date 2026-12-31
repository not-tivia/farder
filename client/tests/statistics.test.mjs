import test from "node:test";
import assert from "node:assert/strict";
const { niceTop, compared, lastDays } = await import(process.env.STATISTICS_JS);

test("the scale of a chart ends at a round number with a whole one in the middle", () => {
  assert.deepEqual([[], [1], [3], [9], [10], [11], [37], [100], [101], [950]].map(niceTop), [2, 2, 4, 10, 10, 20, 40, 100, 200, 1000]);
});

test("more or fewer than before, and nothing when there was nothing", () => {
  assert.equal(compared(5, 0, 7), "");
  assert.equal(compared(5, 5, 7), "as many as in the 7 days before");
  assert.equal(compared(3, 5, 30), "2 fewer than in the 30 days before");
});

test("the days end today and cross a month", () => {
  assert.deepEqual(lastDays(3, new Date(2026, 2, 1, 23, 59)).map((d) => [d.getMonth(), d.getDate()]), [[1, 27], [1, 28], [2, 1]]);
});

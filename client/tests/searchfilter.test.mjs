// Run with: bash client/scripts/run-unit-tests.sh
import assert from "node:assert/strict";
import test from "node:test";
const s = await import(process.env.SEARCHFILTER_JS);

test("nothing chosen is no filter; the last day counts whole", () => {
  assert.equal(s.toFilter(s.NOTHING), null);
  const f = s.toFilter({ ...s.NOTHING, from: "2026-12-29", to: "2026-12-29" });
  assert.equal(f.since, new Date(2026, 11, 29).getTime() / 1000);
  assert.equal(f.until, new Date(2026, 11, 30).getTime() / 1000);
  assert.equal(s.toFilter({ ...s.NOTHING, to: "2026-12-31" }).until, new Date(2027, 0, 1).getTime() / 1000);
});

test("every part that is chosen has to fit", () => {
  const m = { author: "a", timestamp: 100, files: 0 };
  const f = { author: null, since: null, until: null, files: false };
  assert.ok(s.fits(null, m) && s.fits({ ...f, author: "a", since: 100, until: 101 }, m));
  for (const no of [{ author: "b" }, { since: 101 }, { until: 100 }, { files: true }]) assert.ok(!s.fits({ ...f, ...no }, m), JSON.stringify(no));
});

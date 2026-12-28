import test from "node:test";
import assert from "node:assert/strict";
const { describeCopy } = await import(process.env.SERVERCOPY_JS);
const v = (o) => ({ on: true, hosted_here: false, supported: true, allowed: true, asked: false, holders: [], copy: null, progress: null, error: null, ...o });
const copy = { name: "x", taken_at: 1000, size: 2_400_000, events: 5, files: 3, files_here: 2 };

test("waiting, refused, saving and saved are told apart", () => {
  assert.equal(describeCopy(v({ allowed: false, asked: true }), 0).text, "Waiting for the owner to say yes.");
  assert.match(describeCopy(v({ allowed: false }), 0).text, /does not allow/);
  assert.equal(describeCopy(v({ progress: 0.514 }), 0).text, "Saving a copy: 51%");
  assert.equal(describeCopy(v({ copy }), 1000 + 600).text, "Last copy: 10 minutes ago (messages 2.4 MB and 2 of 3 files).");
});
test("switched off: nothing to say without a copy, and an old copy is not passed off as fresh", () => {
  assert.equal(describeCopy(v({ on: false }), 0).text, "");
  assert.match(describeCopy(v({ on: false, copy }), 1000 + 7200).text, /2 hours ago.*not refreshed any more/);
});
test("a failure is said while the older copy still counts", () => {
  const d = describeCopy(v({ copy, error: "no space" }), 1000 + 7200);
  assert.match(d.text, /2 hours ago/);
  assert.equal(d.problem, "The last try did not work: no space");
});

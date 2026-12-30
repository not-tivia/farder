import test from "node:test";
import assert from "node:assert/strict";
const { withNames } = await import(process.env.KNOWNNAMES_JS);
test("somebody who left keeps the last name they had", () => {
  assert.deepEqual(withNames({ a: "Ann", b: "Bob" }, { a: "Anna" }), { b: "Bob", a: "Anna" });
});
test("nothing new is not written down again", () => {
  assert.equal(withNames({ a: "Ann", b: "Bob" }, { a: "Ann" }), null);
  assert.equal(withNames({ a: "Ann" }, { a: "", c: "" }), null);
});
test("too many: who is here stays, who left first goes", () => {
  const kept = Object.fromEntries(Array.from({ length: 2000 }, (_, i) => ["k" + i, "n"]));
  const next = withNames(kept, { fresh: "New" });
  assert.equal(Object.keys(next).length, 2000); assert.equal(next.fresh, "New"); assert.equal(next.k0, undefined); assert.equal(next.k1, "n");
});

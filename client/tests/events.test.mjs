import test from "node:test";
import assert from "node:assert/strict";
const { ended } = await import(process.env.EVENTS_JS);
test("a listener that is not written down yet is ended as soon as it is", async () => {
  let n = 0;
  assert.equal(await ended(async () => { if (++n < 3) throw new TypeError("reading 'handlerId'"); }, 5, 1), true);
  assert.equal(n, 3);
});
test("it does not try for ever", async () => {
  let n = 0;
  assert.equal(await ended(() => { n++; throw new Error("no"); }, 4, 1), false);
  assert.equal(n, 4);
});

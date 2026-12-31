import test from "node:test";
import assert from "node:assert/strict";
const { newToHear, nextMessage } = await import(process.env.ALOUD_JS);

const m = (...ids) => ids.map((id) => ({ id }));
const all = () => true, none = () => false;

test("what is there when a conversation opens is not read out, what comes later is, once", () => {
  let r = newToHear(null, m(1, 2, 3), all, none);
  assert.deepEqual(r, { upTo: 3, say: [], more: 0 });
  r = newToHear(r.upTo, m(1, 2, 3, 4), all, none);
  assert.deepEqual(r, { upTo: 4, say: m(4), more: 0 });
  assert.deepEqual(newToHear(r.upTo, m(1, 2, 3, 4), all, none).say, []);
  assert.deepEqual(newToHear(4, m(-1, 0, 1, 4), all, none).say, [], "older ones that were loaded");
  assert.deepEqual(newToHear(newToHear(null, [], all, none).upTo, m(1), all, none).say, m(1), "the first one in an empty channel");
});

test("not one's own; many at once are counted; one still being decrypted is waited for", () => {
  assert.deepEqual(newToHear(0, m(1, 2), all, (x) => x.id === 1), { upTo: 2, say: m(2), more: 0 });
  assert.deepEqual(newToHear(0, m(1, 2, 3, 4), all, none), { upTo: 4, say: [], more: 4 });
  const r = newToHear(0, m(1, 2, 3), (x) => x.id !== 2, none);
  assert.deepEqual(r, { upTo: 1, say: m(1), more: 0 });
  assert.deepEqual(newToHear(r.upTo, m(1, 2, 3), all, none).say, m(2, 3));
});

test("the arrows go from message to message and stop at the ends", () => {
  assert.equal(nextMessage("ArrowUp", -1, 5), 4);
  assert.equal(nextMessage("ArrowUp", 4, 5), 3);
  assert.equal(nextMessage("ArrowUp", 0, 5), 0);
  assert.equal(nextMessage("ArrowDown", 4, 5), 4);
  assert.equal(nextMessage("Home", 3, 5), 0);
  assert.equal(nextMessage("a", 3, 5), -1);
  assert.equal(nextMessage("ArrowUp", -1, 0), -1);
});

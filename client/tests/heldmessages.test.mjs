import test from "node:test";
import assert from "node:assert/strict";
const { HELD_IDS, fromAnotherPlace, withoutHeld } = await import(process.env.HELDMESSAGES_JS);

const at = (...ids) => ids.map((id) => ({ id }));
test("a page from another place replaces what is shown, a page from the same host does not", () => {
  assert.equal(fromAnotherPlace(at(1, 2, HELD_IDS + 1), at(1, 2, 3)), true, "back at the host");
  assert.equal(fromAnotherPlace(at(1, 2, 3), at(1, 2, HELD_IDS + 1)), true, "to a copy: it may lack message 3");
  assert.equal(fromAnotherPlace(at(1, 2), at(1, 2, 3)), false);
});
test("connected again: held rows go, and a read mark at one of them comes down to the newest real one", () => {
  const now = withoutHeld({ 1: at(5, 9, HELD_IDS + 4), 2: at(3), 3: at(HELD_IDS + 5) }, { 1: HELD_IDS + 4, 2: 2, 3: HELD_IDS + 5 });
  assert.deepEqual(now, { messages: { 1: at(5, 9), 2: at(3), 3: [] }, readState: { 1: 9, 2: 2, 3: 0 } });
  assert.ok(Number.isSafeInteger(HELD_IDS + 20000));
});

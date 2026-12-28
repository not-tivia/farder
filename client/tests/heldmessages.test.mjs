import test from "node:test";
import assert from "node:assert/strict";
const { HELD_IDS, fromAnotherPlace, realReadMark } = await import(process.env.HELDMESSAGES_JS);

const at = (...ids) => ids.map((id) => ({ id }));
test("a page from another place replaces what is shown, a page from the same host does not", () => {
  assert.equal(fromAnotherPlace(at(1, 2, HELD_IDS + 1), at(1, 2, 3)), true, "back at the host");
  assert.equal(fromAnotherPlace(at(1, 2, 3), at(1, 2, HELD_IDS + 1)), true, "to a copy: it may lack message 3");
  assert.equal(fromAnotherPlace(at(1, 2), at(1, 2, 3)), false);
});
test("a read mark at a held message comes down to the newest real one, once the host is back", () => {
  assert.equal(realReadMark(HELD_IDS + 4, at(5, 9, 7)), 9);
  assert.equal(realReadMark(HELD_IDS + 4, at(5, HELD_IDS + 5)), HELD_IDS + 4, "still at the copy");
  assert.equal(realReadMark(6, at(5, 9)), 6);
  assert.equal(realReadMark(undefined, at(5)), undefined);
  assert.ok(Number.isSafeInteger(HELD_IDS + 20000));
});

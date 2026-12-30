import test from "node:test";
import assert from "node:assert/strict";
const { nextItem, pressable } = await import(process.env.PRESSABLE_JS);
test("the arrows go through a menu and round its ends", () => {
  assert.equal(nextItem("ArrowDown", 0, 3), 1); assert.equal(nextItem("ArrowDown", 2, 3), 0);
  assert.equal(nextItem("ArrowUp", 0, 3), 2); assert.equal(nextItem("Home", 2, 3), 0); assert.equal(nextItem("End", 0, 3), 2);
  assert.equal(nextItem("a", 0, 3), -1); assert.equal(nextItem("ArrowDown", -1, 0), -1);
});
test("a row leaves the keys of a button inside it alone", () => {
  let stopped = 0; const row = {}, inside = {};
  pressable.onKeyDown({ key: "Enter", target: inside, currentTarget: row, preventDefault: () => stopped++ });
  pressable.onKeyDown({ key: "x", target: row, currentTarget: row, preventDefault: () => stopped++ });
  assert.equal(stopped, 0);
});

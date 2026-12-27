import test from "node:test";
import assert from "node:assert/strict";
const { keyName, chosenOnDown, chosenOnUp, chosenOnMouse } = await import(process.env.VOICEKEYS_JS);
const e = (code, o = {}) => ({ code, ctrlKey: false, shiftKey: false, altKey: false, ...o });

test("a key, a combination, a lone Ctrl and a side button can be chosen; the main mouse buttons cannot", () => {
  assert.equal(chosenOnDown(e("KeyV")), "KeyV");
  assert.equal(chosenOnDown(e("ControlLeft", { ctrlKey: true })), null);
  assert.equal(chosenOnDown(e("KeyM", { ctrlKey: true, shiftKey: true })), "Ctrl+Shift+KeyM");
  assert.equal(chosenOnUp(e("ControlLeft")), "ControlLeft");
  assert.equal(chosenOnUp(e("KeyV")), null);
  assert.equal(chosenOnMouse({ ...e(""), button: 3 }), "Mouse4");
  assert.equal(chosenOnMouse({ ...e(""), button: 0 }), null);
  assert.equal(chosenOnMouse({ ...e(""), button: 2 }), null);
});

test("keys are named as people say them", () => {
  assert.deepEqual(["Ctrl+Shift+KeyM", "Digit5", "F13", "Numpad4", "Mouse5", "KeyV", null].map(keyName), ["Ctrl+Shift+M", "5", "F13", "Numpad 4", "Mouse side button (forward)", "V", "None"]);
});

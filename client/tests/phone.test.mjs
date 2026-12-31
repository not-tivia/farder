import test from "node:test"; import assert from "node:assert/strict";
const { backStep } = await import(process.env.PHONE_JS), { systemOf } = await import(process.env.SYSTEM_JS);

const at = { menu: false, dialog: null, settingsPage: false, thread: false, view: "list" };
test("Back closes the top layer first, then goes back a pane, and leaves only from the list", () => {
  assert.equal(backStep({ ...at, menu: true, dialog: "closable", view: "chat" }), "press-escape");
  assert.equal(backStep({ ...at, dialog: "closable", settingsPage: true }), "settings-list");
  assert.equal(backStep({ ...at, dialog: "closable" }), "close-dialog");
  assert.equal(backStep({ ...at, dialog: "must-answer" }), "stay");
  assert.equal(backStep({ ...at, view: "members", thread: true }), "chat");
  assert.equal(backStep({ ...at, view: "chat", thread: true }), "thread");
  assert.equal(backStep({ ...at, view: "chat" }), "list");
  assert.equal(backStep(at), "leave");
  assert.equal(backStep({ ...at, view: undefined }), "leave");
});
test("an Android phone also says Linux", () => assert.equal(systemOf("Mozilla/5.0 (Linux; Android 16; Pixel 9) AppleWebKit/537.36"), "Android"));

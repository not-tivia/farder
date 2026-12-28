import test from "node:test";
import assert from "node:assert/strict";
const c = await import(process.env.CALLS_JS);
const call = (phase, x) => ({ server_id: "a", channel_id: 3, name: "Mara", phase, ...x });

test("a request from another window is checked", () => {
  assert.deepEqual(c.parseCallRequest({ action: "call", server_id: "a", channel_id: 3, name: "Mara" }), { action: "call", server_id: "a", channel_id: 3, name: "Mara" });
  assert.equal(c.parseCallRequest({ action: "call", server_id: "a", channel_id: 0, key: "vk_1", name: "" }).key, "vk_1");
  assert.deepEqual(c.parseCallRequest({ action: "watch", server_id: "a", channel_id: 3, name: "Mara", apart: true }), { action: "watch", server_id: "a", channel_id: 3, name: "Mara", apart: true });
  assert.ok(!("apart" in c.parseCallRequest({ action: "watch", server_id: "a", channel_id: 3, name: "Mara", apart: "yes" })));
  for (const bad of [null, {}, { action: "listen", server_id: "a", channel_id: 3 }, { action: "call", server_id: "", channel_id: 3 }, { action: "call", server_id: "a", channel_id: 0 }, { action: "call", server_id: "a", channel_id: 1.5 }]) assert.equal(c.parseCallRequest(bad), null);
});

test("busy while it rings and while talking, not when only the last word is left", () => {
  assert.deepEqual(["out", "in", "on", "over"].map((p) => c.isBusy(call(p))), [true, true, true, false]);
  assert.equal(c.isBusy(null), false);
  assert.ok(c.sameCall(call("on"), "a", 3) && !c.sameCall(call("on"), "b", 3) && !c.sameCall(null, "a", 3));
});

test("the reason and the length in plain words", () => {
  assert.equal(c.overWords(call("out")), "Mara did not pick up.");
  assert.equal(c.overWords(call("in")), "You missed a call from Mara.");
  assert.equal(c.overWords(call("on")), "The call has ended.");
  assert.deepEqual([0, 65_000, 3_725_000, -5].map(c.clock), ["0:00", "1:05", "1:02:05", "0:00"]);
});

test("one call at a time, and everybody who shows it hears of a change", () => {
  let n = 0; const off = c.onCall(() => n++);
  c.setCall(call("out")); assert.equal(c.getCall().phase, "out");
  off(); c.setCall(null); assert.equal(n, 1); assert.equal(c.getCall(), null);
});

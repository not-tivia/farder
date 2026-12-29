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

test("how loud a shared sound is to be is checked too", () => {
  const ask = (volume) => c.parseCallRequest({ action: "volume", server_id: "a", channel_id: 3, name: "Mara", volume });
  assert.equal(ask(0).volume, 0);
  assert.equal(ask(1.5).volume, 1.5);
  for (const bad of [undefined, -1, 2.1, "1", NaN]) assert.equal(ask(bad), null);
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

test("a group call: its own words, and who of the group is in it but you", () => {
  const g = (phase, x) => call(phase, { name: "Film night", group: true, ...x });
  assert.deepEqual([g("out"), g("in", { from: "Ann" }), g("on")].map(c.overWords), ["Nobody picked up.", "You missed a call from Ann in Film night.", "Everybody else has left the call."]);
  const key = (n) => ({ bytes: Array(32).fill(n) }), vk = (n) => "vk_" + n.toString(16).padStart(2, "0").repeat(32), who = (...n) => n.map((x) => ({ publicKey: vk(x) }));
  const dm = { group: { me: vk(1), members: [1, 2, 3].map((n) => ({ public_key: key(n) })) } };
  // Somebody who was taken out of the group (9) does not count.
  assert.deepEqual([who(), who(1), who(1, 2), who(2, 3, 9)].map((v) => c.inGroupCall(dm, v)), [0, 0, 1, 2]);
  assert.equal(c.inGroupCall({ group: null }, who(2)), 0);
  assert.equal(c.inGroupCall(dm, undefined), 0);
});

test("one call at a time, and everybody who shows it hears of a change", () => {
  let n = 0; const off = c.onCall(() => n++);
  c.setCall(call("out")); assert.equal(c.getCall().phase, "out");
  off(); c.setCall(null); assert.equal(n, 1); assert.equal(c.getCall(), null);
});

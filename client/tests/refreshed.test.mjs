import test from "node:test";
import assert from "node:assert/strict";
const { refreshed } = await import(process.env.REFRESHED_JS);
const m = (id, more = {}) => ({ id, content: "m" + id, edited_at: null, pinned: false, reactions: [], thread_id: null, thread_message_count: 0, attachments: [], ...more });
const up = [{ emoji: "x", count: 1, me: false }];

test("what happened to the messages meanwhile is taken over, and what is gone goes", () => {
  const out = refreshed([m(1), m(5), m(6), m(7), m(9)], [m(5, { reactions: up }), m(7, { content: "new", edited_at: 3, pinned: true })], [9]);
  assert.deepEqual(out.map((x) => x.id), [1, 5, 7, 9], "6 is gone; 1 is older than the page, 9 came while it was on its way");
  assert.deepEqual(out[1].reactions, up);
  assert.deepEqual([out[2].content, out[2].pinned], ["new", true]);
});
test("the newest message can be the one that is gone, or all of them", () => {
  assert.deepEqual(refreshed([m(1), m(2)], [m(1)]).map((x) => x.id), [1]);
  assert.deepEqual(refreshed([m(1), m(2)], [], [2]).map((x) => x.id), [2]);
});
test("nothing different: the same list, so nothing is drawn again", () => {
  const had = [m(1), m(2, { reactions: up })];
  assert.equal(refreshed(had, [m(2, { reactions: up })]), had);
  assert.equal(refreshed([], []).length, 0);
});

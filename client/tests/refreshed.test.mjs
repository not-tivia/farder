import test from "node:test";
import assert from "node:assert/strict";
const { refreshed } = await import(process.env.REFRESHED_JS);
const m = (id, more = {}) => ({ id, content: "m" + id, edited_at: null, pinned: false, reactions: [], thread_id: null, thread_message_count: 0, attachments: [], ...more });
const up = [{ emoji: "x", count: 1, me: false }];

test("what happened to the messages meanwhile is taken over, and what is gone goes", () => {
  const out = refreshed([m(1), m(5), m(6), m(7), m(9)], [m(5, { reactions: up }), m(7, { content: "new", edited_at: 3, pinned: true })]);
  assert.deepEqual(out.map((x) => x.id), [1, 5, 7, 9], "6 lies inside the page and is gone; 1 and 9 lie outside it");
  assert.deepEqual(out[1].reactions, up);
  assert.deepEqual([out[2].content, out[2].pinned], ["new", true]);
});
test("nothing different: the same list, so nothing is drawn again", () => {
  const had = [m(1), m(2, { reactions: up })];
  assert.equal(refreshed(had, [m(2, { reactions: up })]), had);
  assert.equal(refreshed(had, []), had);
});

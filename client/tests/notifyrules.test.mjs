// Run with: bash scripts/run-unit-tests.sh
import assert from "node:assert/strict";
import test from "node:test";
const { shouldNotify, isMuted, isPinned, withMark, splitPinned, markKey } = await import(process.env.NOTIFYRULES_JS ?? "./.build/notifyRules.js");

const base = { dmNotifications: "all", dmAllowedUsers: [], servers: {}, mentionNotifications: true, keywords: [], mutedUsers: [] };
const msg = (more) => ({ serverId: "s", channelId: 1, author: "bob", content: "hello", isDm: false, ...more });

test("a muted channel is quiet, also for a mention; the next one is not", () => {
  const p = withMark(base, "mute", markKey("s", 1), true);
  assert.equal(shouldNotify(msg(), p), false);
  assert.equal(shouldNotify(msg({ content: "@you" }), p), false);
  assert.equal(shouldNotify(msg({ channelId: 2 }), p), true);
  assert.equal(shouldNotify(msg({ serverId: "other" }), p), true);
  const again = withMark(p, "mute", markKey("s", 1), false);
  assert.ok(!isMuted(again, "s", 1) && shouldNotify(msg(), again));
});

test("the choice for private messages counts", () => {
  const dm = msg({ isDm: true });
  assert.equal(shouldNotify(dm, base), true);
  assert.equal(shouldNotify(dm, { ...base, dmNotifications: "none" }), false);
  assert.equal(shouldNotify(dm, { ...base, dmNotifications: "specific" }), false);
  assert.equal(shouldNotify(dm, { ...base, dmNotifications: "specific", dmAllowedUsers: ["bob"] }), true);
  assert.equal(shouldNotify(msg(), { ...base, dmNotifications: "none" }), true, "not about channels");
  assert.equal(shouldNotify(dm, { ...base, servers: { s: { mode: "mentions" } } }), true, "it is meant for you");
  assert.equal(shouldNotify(dm, { ...base, servers: { s: { mode: "none" } } }), false);
});

test("only mentions, and words to listen for", () => {
  const p = { ...base, servers: { s: { mode: "mentions" } }, keywords: ["Pizza"] };
  assert.equal(shouldNotify(msg(), p), false);
  assert.equal(shouldNotify(msg({ content: "@you" }), p), true);
  assert.equal(shouldNotify(msg({ content: "pizza?" }), p), true);
  assert.equal(shouldNotify(msg({ author: "eve" }), { ...base, mutedUsers: ["eve"] }), false);
});

test("pinned ones come first, in the order they were pinned, and once", () => {
  let p = base;
  for (const id of [3, 1, 3]) p = withMark(p, "pin", markKey("s", id), true);
  const r = splitPinned([1, 2, 3], (id) => markKey("s", id), p);
  assert.deepEqual(r, { pinned: [1, 3], rest: [2] });
  assert.ok(isPinned(p, "s", 1) && !isPinned(p, "s", 2) && !isPinned(null, "s", 1));
});

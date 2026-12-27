import test from "node:test";
import assert from "node:assert/strict";
const { PopupStack, SHOW_MS, LONGEST_MS } = await import(process.env.POPUPSTACK_JS);
const msg = (title, body = "x", o = {}) => ({ title, body, mediaUrl: null, reply: null, web: null, small: false, ...o });

test("a friend who writes every second is one card, off the screen after twelve seconds, and back once they were silent", () => {
  const s = new PopupStack();
  let gone = null, card;
  for (let t = 0; t < 60_000; t += 1000) {
    if (card && gone === null && s.left(card.id, t) <= 1000) { s.remove(card.id, t); gone = t; }
    const c = s.push(msg("Lily", "spam " + t), t, 3);
    if (gone === null) card = c; else assert.equal(c, null, "still writing at " + t);
    assert.ok(s.cards.length <= 1);
  }
  assert.ok(gone >= LONGEST_MS - 1000 && gone <= LONGEST_MS);
  assert.equal(s.push(msg("Ben"), 60_000, 3).title, "Ben", "somebody else still shows");
  assert.equal(s.push(msg("Lily", "sorry"), 80_000, 3).body, "sorry");
});

test("somebody who never stops shows again after two minutes, so nothing important is hidden for ever", () => {
  const s = new PopupStack(), c = s.push(msg("Lily"), 0, 3);
  s.remove(c.id, 0, true);
  let shown = null;
  for (let t = 1000; shown === null; t += 1000) if (s.push(msg("Lily"), t, 3)) shown = t;
  assert.equal(shown, 120_000);
});

test("an ordinary chat is never held back: a message now and then, each with its full time", () => {
  const s = new PopupStack();
  for (let t = 0; t < 200_000; t += 8000) {
    const c = s.push(msg("Ann", "line " + t), t, 3);
    assert.equal(c.count, 1); assert.equal(s.left(c.id, t), SHOW_MS);
    s.remove(c.id, t + SHOW_MS);
  }
});

test("a few messages close together are talking, not spamming: the next one still shows", () => {
  const s = new PopupStack();
  for (const at of [0, 4000, 8000]) s.push(msg("Ann", "at " + at), at, 2);
  s.remove(s.cards[0].id, 12_000);
  assert.equal(s.push(msg("Ann", "and?"), 14_000, 2).body, "and?");
  // Many, but over before the time was up: also fine.
  const t = new PopupStack();
  for (let at = 0; at < 6000; at += 1000) t.push(msg("Ann"), at, 2);
  t.remove(t.cards[0].id, 11_000);
  assert.ok(t.push(msg("Ann"), 12_000, 2));
});

test("never more cards than allowed; the oldest goes, but not the one being answered", () => {
  const s = new PopupStack(), a = s.push(msg("A"), 0, 2);
  s.push(msg("B"), 1, 2); s.push(msg("C"), 2, 2, a.id);
  assert.deepEqual(s.cards.map((c) => c.title), ["A", "C"]);
  s.push(msg("D", "x", { small: true }), 3, 2);
  assert.deepEqual(s.cards.map((c) => c.title), ["D"], "one in a game");
});

test("same name, other conversation: other card, so a reply cannot go to the wrong place", () => {
  const s = new PopupStack(), to = (n) => ({ reply: { server_id: "s", channel_id: n } });
  s.push(msg("Omar", "x", to(1)), 0, 3); s.push(msg("Omar", "x", to(2)), 1, 3); s.push(msg("Omar", "y", to(1)), 2, 3);
  assert.deepEqual(s.cards.map((c) => [c.reply.channel_id, c.count]), [[1, 2], [2, 1]]);
});

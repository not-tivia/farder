import test from "node:test";
import assert from "node:assert/strict";
const { Rejoin, noteOwnVoice, voiceWas } = await import(process.env.REJOIN_JS);
const MIN = 60_000, T = 1_800_000_000_000;
const awake = (r, from, to, step = 5000) => { for (let t = from; t <= to; t += step) r.tick(t); };

test("a short loss of the internet: back into the call; after two minutes not", () => {
  const r = new Rejoin(T); awake(r, T, T + 10 * MIN);
  const lost = T + 10 * MIN; awake(r, lost, lost + MIN);
  assert.equal(r.may(lost, lost + MIN), true);
  awake(r, lost + MIN, lost + 3 * MIN);
  assert.equal(r.may(lost, lost + 3 * MIN), false);
});
test("a computer that slept never switches a microphone on, whichever it notices first: the time or the loss", () => {
  const woke = T + 8 * 60 * MIN;
  const a = new Rejoin(T); awake(a, T, T + MIN); a.tick(woke);
  assert.equal(a.may(woke + 1000, woke + 5000), false);
  const b = new Rejoin(T); awake(b, T, T + MIN);
  assert.equal(b.may(woke, woke + 4000), false);
});
test("a hidden window, whose timers run once a minute, is not taken for a computer that slept", () => {
  const r = new Rejoin(T); awake(r, T, T + 20 * MIN, MIN);
  assert.equal(r.may(T + 20 * MIN + 1000, T + 20 * MIN + 30_000), true);
});

test("asked after the call had ended, the microphone is as it was in the call; not known: off", () => {
  const over = { channel_id: null, muted: false, deafened: false };
  assert.deepEqual(voiceWas(over), { muted: true, deafened: false }, "nothing known yet");
  noteOwnVoice({ channel_id: 5, muted: false, deafened: false }); noteOwnVoice(over);
  assert.deepEqual(voiceWas(over), { muted: false, deafened: false });
  noteOwnVoice({ channel_id: 5, muted: true, deafened: true }); noteOwnVoice(over);
  assert.deepEqual(voiceWas(null), { muted: true, deafened: true });
  assert.deepEqual(voiceWas({ channel_id: 5, muted: false, deafened: false }), { muted: false, deafened: false }, "still in the call: as it says");
});

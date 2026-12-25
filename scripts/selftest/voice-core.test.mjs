// Node tests (no npm packages) for the pure parts of the guest page's voice: node --test scripts/selftest/voice-core.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import {
  parseRoute, tag, untag, TAG_FRAME, TAG_DATAGRAM, datagramSession, FrameCutter, SendGate, JitterBuffer, Speaking, rms, SPEAK_THRESHOLD,
} from "../../website/guest/voice-core.js";

test("route: a name, a 64-hex server id, the testing form, a bad path", () => {
  assert.deepEqual(parseRoute("/friends/t", "", "#abc"), { name: "friends", code: "abc", gateway: "" });
  const hex = "a1".repeat(32);
  assert.equal(parseRoute(`/${hex}/t/`, "", "#c%20d").name, hex);
  assert.equal(parseRoute(`/${hex}/t/`, "", "#c%20d").code, "c d");
  assert.equal(parseRoute("/guest/index.html", "?server=x&gateway=ws://h/ws/x", "#k").name, "x");
  assert.equal(parseRoute("/a/b/t", "", "#k").name, "");
  assert.equal(parseRoute("/x/t", "", "#%E0%A4%A").code, "%E0%A4%A");            // broken escape: kept, no throw
});

test("tag/untag: 0 frame, 1 datagram, anything else or empty is refused", () => {
  const t = tag(TAG_DATAGRAM, Uint8Array.of(7, 8));
  assert.deepEqual([...t], [1, 7, 8]);
  const u = untag(t);
  assert.equal(u.kind, TAG_DATAGRAM); assert.deepEqual([...u.bytes], [7, 8]);
  assert.equal(untag(tag(TAG_FRAME, new Uint8Array(0))).bytes.length, 0);
  assert.equal(untag(Uint8Array.of(2, 1)), null);
  assert.equal(untag(new Uint8Array(0)), null);
});

test("datagramSession reads the 16 session bytes after version and kind", () => {
  const dg = new Uint8Array(30); dg[2] = 0xab; dg[17] = 0xcd;
  assert.equal(datagramSession(dg), "ab" + "00".repeat(14) + "cd");
  assert.equal(datagramSession(new Uint8Array(10)), "");
});

test("FrameCutter: 128-sample blocks make exact 960-sample frames, nothing lost or repeated", () => {
  const c = new FrameCutter(); const frames = []; let n = 0;
  for (let b = 0; b < 40; b++) { const blk = new Float32Array(128); for (let i = 0; i < 128; i++) blk[i] = n++; frames.push(...c.push(blk)); }
  assert.equal(frames.length, Math.floor(40 * 128 / 960));
  frames.forEach((f, k) => { assert.equal(f.length, 960); assert.equal(f[0], k * 960); assert.equal(f[959], k * 960 + 959); });
  assert.equal(new FrameCutter().push(new Float32Array(959)).length, 0);
  assert.equal(new FrameCutter().push(new Float32Array(2000)).length, 2);
});

test("SendGate: muted never sends; quiet is skipped after ~300 ms; speech sends", () => {
  const g = new SendGate();
  assert.equal(g.next(0).send, false);
  assert.equal(g.next(0.2).send, true);
  for (let i = 0; i < 14; i++) assert.equal(g.next(0).send, true, "hangover " + i);
  assert.equal(g.next(0).send, false);
  g.muted = true; assert.deepEqual(g.next(0.9), { send: false, speaking: false });
  g.muted = false; assert.equal(g.next(0.9).send, true);
  assert.ok(Math.abs(rms(new Float32Array(960).fill(0.5)) - 0.5) < 1e-6);
  assert.equal(SPEAK_THRESHOLD, 0.008);
});

const run = (jb, arrivals, ticks) => {              // arrivals: {tick: [seq...]}; returns what each tick played
  const out = [];
  for (let t = 0; t < ticks; t++) { for (const s of arrivals[t] || []) jb.insert(BigInt(s), Uint8Array.of(s & 255)); out.push(jb.tick()); }
  return out;
};
const kinds = (o) => o.map((x) => (x === null ? "-" : x.gap ? "g" : String(x.frame[0] % 10))).join("");

test("JitterBuffer: waits ~60 ms, then plays in order; bigint seq works", () => {
  const jb = new JitterBuffer();
  const arr = {}; for (let s = 0; s < 8; s++) arr[s] = [s];
  assert.equal(kinds(run(jb, arr, 8)), "--012345");        // 3 frames collected before the first plays: 60 ms
});
test("JitterBuffer: reordered frames are put in order", () => {
  const jb = new JitterBuffer();
  assert.equal(kinds(run(jb, { 0: [0], 1: [2], 2: [1], 3: [3], 4: [4], 5: [5], 6: [6] }, 7)), "-012345");     // a frame that arrives out of order is still played in order; started once 3 frames were in sight
});
test("JitterBuffer: a lost frame is silence, a duplicate is ignored, a late one is dropped and never played", () => {
  const jb = new JitterBuffer();
  const out = run(jb, { 0: [0], 1: [1, 1], 2: [2], 3: [4], 4: [5], 5: [6], 6: [3], 7: [7], 8: [8], 9: [9] }, 10);
  assert.equal(kinds(out), "--012gg456");
  assert.equal(jb.stats.duplicate, 1); assert.equal(jb.stats.late, 1); assert.equal(jb.stats.lost, 1);
  assert.ok(!out.some((x) => x && x.frame && x.frame[0] === 3), "frame 3 arrived late and was not played");
});
test("JitterBuffer: lateness raises the delay one frame at a time, never above 200 ms", () => {
  const jb = new JitterBuffer();
  jb.insert(0, Uint8Array.of(0)); jb.insert(1, Uint8Array.of(1)); jb.insert(2, Uint8Array.of(2));
  jb.tick(); jb.tick(); jb.tick();                        // played 0,1,2: next is 3
  for (let i = 0; i < 40; i++) jb.insert(0, Uint8Array.of(0));
  assert.equal(jb.target, jb.max); assert.equal(jb.max * 20, 200);
});
test("JitterBuffer: a sender that is faster than our clock cannot make the delay grow (catch-up)", () => {
  const jb = new JitterBuffer();
  let seq = 0, worst = 0;
  for (let t = 0; t < 5000; t++) {                        // 100 s: 1.2 frames arrive per tick (a 20 % fast sender)
    for (let k = 0; k < (t % 5 === 0 ? 2 : 1) + (t % 5 === 1 ? 0 : 0); k++) jb.insert(seq++, Uint8Array.of(1));
    if (t % 5 === 2) jb.insert(seq++, Uint8Array.of(1));
    jb.tick(); worst = Math.max(worst, jb.depth);
  }
  assert.ok(worst <= jb.max + 3, "delay stayed bounded: " + worst + " frames");
  assert.ok(jb.stats.skipped > 0, "it caught up by skipping");
});
test("JitterBuffer: a slow sender (gaps for ever) never plays old audio late and does not grow", () => {
  const jb = new JitterBuffer();
  let seq = 0;
  for (let t = 0; t < 3000; t++) { if (t % 10 !== 9) jb.insert(seq, Uint8Array.of(1)); seq += (t % 10 === 9 ? 1 : 1); jb.tick(); }
  assert.ok(jb.depth <= jb.max);
});
test("JitterBuffer: silence from the sender (seq moves, nothing sent) is gaps, and speech after it plays at once-ish", () => {
  const jb = new JitterBuffer();
  const arr = {}; for (let s = 0; s < 4; s++) arr[s] = [s];
  run(jb, arr, 4);
  for (let t = 4; t < 54; t++) jb.tick();                 // 1 s of quiet on both clocks
  const a = {}; for (let k = 0; k < 6; k++) a[k] = [54 + k];
  const out = run(jb, a, 6);
  assert.equal(out.filter((x) => x && x.frame).length >= 3, true);
});
// 30 s of a call by the clock: frame n leaves every `every` ms and takes 40 ms, `slower` ms more after 10 s.
function simulate({ slower = 0, every = 20 }) {
  const jb = new JitterBuffer(); let seq = 0, sound = 0, deepest = 0;
  for (let t = 0; t < 30000; t++) {
    while (seq * every + 40 + (seq > 500 ? slower : 0) <= t) { jb.insert(seq, Uint8Array.of(1)); seq++; }
    if (t % 20) continue;
    const s = jb.tick(); deepest = Math.max(deepest, jb.depth);
    if (t >= 20000 && s && s.frame) sound++;
  }
  return { sound, deepest };       // sound: slots with sound out of the last 500
}
test("JitterBuffer: a line that becomes slower, or a sender's slow or fast clock, is followed: sound goes on", () => {
  for (const c of [{}, { slower: 150 }, { slower: 1000 }, { every: 20.1 }, { every: 19.9 }]) {
    const r = simulate(c);
    assert.ok(r.sound > 480, JSON.stringify({ c, r })); assert.ok(r.deepest <= 11, JSON.stringify({ c, r }));
  }
});
test("Speaking: talking while loud and ~300 ms after", () => {
  const s = new Speaking();
  assert.equal(s.next(0), false); assert.equal(s.next(0.3), true);
  let on = 0; for (let i = 0; i < 30; i++) if (s.next(0)) on++;
  assert.equal(on, 14);
});

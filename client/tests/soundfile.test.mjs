import test from "node:test";
import assert from "node:assert/strict";
const s = await import(process.env.SOUNDFILE_JS);

test("a sound is called like its file", () => {
  assert.equal(s.soundName("my_air-horn.mp3"), "my air horn");
  assert.equal(s.soundName(".mp3"), "Sound");
  assert.equal(s.soundName("x".repeat(50) + ".wav").length, 30);
});

test("two channels become one, nothing is louder than possible", () => {
  assert.deepEqual([...s.toMono([Float32Array.of(1, 0.5, 3), Float32Array.of(0, 0.5, 3)], false)], [16384, 16384, 32767]);
});

test("a long one is cut at ten seconds and fades out", () => {
  const out = s.toMono([new Float32Array(500000).fill(0.5)], true);
  assert.equal(out.length, 480000);
  assert.ok(out[0] > 16000 && out.at(-1) < 10);
});

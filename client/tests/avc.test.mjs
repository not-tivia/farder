import assert from "node:assert/strict";
import test from "node:test";
const a = await import(process.env.AVC_JS);
const SPS = [0x67, 0x42, 0xc0, 0x1f, 9, 9], PPS = [0x68, 1, 2], IDR = [0x65, 5, 0, 0, 3, 1, 7];

test("a whole picture: the settings apart, a length before the rest, both kinds of start code", () => {
  const w = a.withLengths(new Uint8Array([0, 0, 0, 1, ...SPS, 0, 0, 0, 1, ...PPS, 0, 0, 1, ...IDR]));
  assert.equal(w.codec, "avc1.42c01f");
  assert.deepEqual([...w.data], [0, 0, 0, IDR.length, ...IDR]);
  assert.deepEqual([...w.head], [1, 0x42, 0xc0, 0x1f, 0xff, 0xe1, 0, SPS.length, ...SPS, 1, 0, PPS.length, ...PPS]);
});
test("a picture in several slices, without settings", () => {
  const w = a.withLengths(new Uint8Array([0, 0, 0, 1, 0x61, 1, 2, 0, 0, 1, 0x61, 3]));
  assert.equal(w.head, null);
  assert.deepEqual([...w.data], [0, 0, 0, 3, 0x61, 1, 2, 0, 0, 0, 2, 0x61, 3]);
  assert.equal(a.parts(new Uint8Array([1, 2, 3])).length, 0);
});

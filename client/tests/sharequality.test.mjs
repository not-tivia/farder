import { test } from "node:test";
import assert from "node:assert/strict";
const store = new Map();
globalThis.localStorage = { getItem: (k) => store.get(k) ?? null, setItem: (k, v) => store.set(k, v) };
const { savedQuality, saveQuality, largest } = await import(process.env.SHAREQUALITY_JS);

test("1080p until something else is chosen, and that is kept", () => {
  assert.deepEqual(savedQuality(), { res: "1080", fps: 30 });
  saveQuality({ res: "source", fps: 60 });
  assert.deepEqual(savedQuality(), { res: "source", fps: 60 });
});
test("what cannot be right is not used", () => {
  for (const bad of ["{", "null", '{"res":"9","fps":7}']) { store.set("farder.shareQuality", bad); assert.deepEqual(savedQuality(), { res: "1080", fps: 30 }); }
});
test("the quality is the shorter side, so a very wide screen keeps its height", () => {
  assert.deepEqual(largest("720"), [4096, 720]);
  assert.deepEqual(largest("1080"), [4096, 1080]);
});

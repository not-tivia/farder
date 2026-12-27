import test from "node:test";
import assert from "node:assert/strict";
const { noteChange, loadFresh } = await import(process.env.FRESHINFO_JS);

test("a channel made while the list is loading is in the list", async () => {
  const server = ["general"]; let loads = 0;
  const load = async () => { loads++; const seen = [...server]; await null; if (loads === 1) { server.push("Couch"); noteChange("s"); } return seen; };
  assert.deepEqual(await loadFresh("s", load), ["general", "Couch"]);
  assert.equal(loads, 2);
});

test("changes elsewhere or before do not load twice, and constant change does not load for ever", async () => {
  let loads = 0;
  noteChange("s");
  await loadFresh("s", async () => { loads++; noteChange("other"); });
  assert.equal(loads, 1);
  loads = 0;
  await loadFresh("s", async () => { loads++; noteChange("s"); });
  assert.equal(loads, 5);
});

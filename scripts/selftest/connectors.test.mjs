// Outside chats without any window: node --test scripts/selftest/connectors.test.mjs   (needs `npm ci` in client/)
import test from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const CLIENT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../client");
const { buildSync } = createRequire(path.join(CLIENT, "package.json"))("esbuild");
async function load(file) {
  const out = buildSync({ entryPoints: [path.join(CLIENT, "src/lib/connectors", file)], bundle: true, format: "esm", write: false });
  return import("data:text/javascript;base64," + Buffer.from(out.outputFiles[0].contents).toString("base64"));
}
const { createHub, isExternal } = await load("hub.ts");
const { createTestConnector } = await load("testConnector.ts");
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

function fake(id, chats) { let on = () => {}; return { id, name: id.toUpperCase(), chats: () => chats, sent: [], async send(c, t) { this.sent.push([c, t]); }, start(f) { on = f; return () => { on = () => {}; }; }, poke: () => on() }; }
const msg = (id, time, mine = false) => ({ id, author: "x", mine, time, text: "m" + id });

test("a message sent to the echo chat is answered, and counts as unread until read", async () => {
  const hub = createHub(); hub.add(createTestConnector(10));
  const row = () => hub.buddyEntries()[0];
  assert.equal(row().server_id, "ext:test"); assert.equal(row().unread, 1); assert.equal(row().encrypted, false);
  const s = row().server_id, c = row().channel_id;
  hub.markRead(s, c, hub.chatState(s, c).last_id);
  assert.equal(row().unread, 0);
  await hub.send(s, c, "hello"); await wait(40);
  assert.deepEqual(hub.chatState(s, c).lines.map((l) => l.text).slice(-2), ["hello", "You said: hello"]);
  assert.equal(row().unread, 1, "my own line is not unread");
  assert.match(hub.chatState(s, c).notice, /not protected by Farder/);
});

test("switched off it is gone; switched on again its new messages are unread again", async () => {
  const hub = createHub(); hub.add(createTestConnector(10));
  const { server_id: s, channel_id: c } = hub.buddyEntries()[0];
  hub.markRead(s, c, 99);
  hub.remove("test");
  assert.equal(hub.buddyEntries().length, 0); assert.equal(hub.chatState(s, c), null);
  await assert.rejects(hub.send(s, c, "x"), /not available/);
  hub.add(createTestConnector(10));
  assert.equal(hub.buddyEntries()[0].channel_id, c, "the same chat keeps its number, so an open window keeps working");
  assert.equal(hub.buddyEntries()[0].unread, 1);
});

test("two services stay apart: a send reaches only its own, newest chat on top", async () => {
  const a = fake("a", [{ id: "1", title: "Ann", messages: [msg(1, 10)] }]), b = fake("b", [{ id: "1", title: "Bea", messages: [msg(1, 20)] }]);
  const hub = createHub(); hub.add(a); hub.add(b);
  const rows = hub.buddyEntries();
  assert.deepEqual(rows.map((r) => r.label), ["Bea (B)", "Ann (A)"]);
  await hub.send(rows[0].server_id, rows[0].channel_id, "to bea");
  assert.deepEqual([a.sent, b.sent], [[], [["1", "to bea"]]]);
  await assert.rejects(hub.send("ext:a", rows[0].channel_id, "wrong pair"), /not available/);
  for (const bad of ["", "   ", 5, "x".repeat(100000)]) await assert.rejects(hub.send(rows[0].server_id, rows[0].channel_id, bad));
});

test("a Farder server is never taken for an outside chat", () => {
  for (const s of ["farder://relayd/ab/cd", "1.2.3.4:4435", "", undefined, 7, null]) assert.equal(isExternal(s), false);
  assert.equal(isExternal("ext:test"), true);
});

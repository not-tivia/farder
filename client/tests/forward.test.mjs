import test from "node:test";
import assert from "node:assert/strict";

const calls = [];
globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, a) => {
  calls.push([cmd, a]);
  if (cmd === "forward_file") return { file_id: 90, content_hash: "h", size: 4, key_hex: a.seal ? "k2" : null, file_name: "cat.png", mime_type: "image/png" };
  if (cmd === "open_dm") return { channel: { id: 55 }, participant: {} };
  if (cmd === "dm_encrypt") return `dm|${a.plaintext}`;
  if (cmd === "group_encrypt") return `g1|${a.plaintext}`;
  if (cmd === "send_sealed_message") return { event_hash: "e1", epoch: 1 };
  if (cmd === "send_message") return { id: 1, timestamp: 1 };
} } };
const f = await import(process.env.FORWARD_JS);

const key = (n) => ({ bytes: Array.from({ length: 32 }, () => n) });
const vk = (n) => "vk_" + Array.from({ length: 32 }, () => n.toString(16).padStart(2, "0")).join("");
const msg = (o) => ({ id: 1, channel_id: 4, author: key(2), content: "hello", attachments: [], reactions: [], ...o });
const pic = { file_id: 9, name: "cat.png", redacted_by_moderator: null };
const names = () => calls.map(([c]) => c);
const place = { logServerId: "log", dms: [] };

test("what goes along: what the reader sees, and only when they can see it", () => {
  assert.deepEqual(f.forwardOf("s", msg(), false, undefined, false), { server_id: "s", text: "hello", files: [], locked: false });
  assert.equal(f.forwardOf("s", msg({ author: key(0) }), false, undefined, false), null, "deleted");
  assert.equal(f.forwardOf("s", msg({ widget: '{"type":"poll","id":1}' }), false, undefined, false), null, "a poll");
  const locked = msg({ is_e2ee: true, sealed: "00", content: "" });
  assert.equal(f.forwardOf("s", locked, false, undefined, false), null, "not opened");
  assert.equal(f.forwardOf("s", locked, false, { kind: "undecryptable", reason: "" }, false), null);
  assert.deepEqual(f.forwardOf("s", { ...locked, attachments: [{ file_id: 9, name: "attachment.bin" }] }, false, { kind: "decrypted", content: "psst", attachments: [{ keyHex: "k", fileName: "cat.png", mimeType: "image/png" }] }, false),
    { server_id: "s", text: "psst", files: [{ file_id: 9, name: "cat.png", key: { keyHex: "k", fileName: "cat.png", mimeType: "image/png" } }], locked: true });
});

test("a picture goes along once, one that was taken down does not", () => {
  assert.equal(f.forwardOf("s", msg({ content: "look https://x.org/cat.png", attachments: [pic] }), false, undefined, true).text, "look");
  assert.equal(f.forwardOf("s", msg({ content: "", attachments: [{ ...pic, redacted_by_moderator: true }] }), false, undefined, true), null);
});

test("a file of a private conversation goes along with its key", () => {
  const k = { keyHex: "k", fileName: "cat.png", mimeType: "image/png" };
  assert.deepEqual(f.forwardOf("s", msg({ attachments: [{ ...pic, key: k }] }), false, undefined, true).files, [{ file_id: 9, name: "cat.png", key: k }]);
});

test("words drawn garbled for the reader are forwarded garbled", () => {
  const m = msg({ garble: { mode: "moo", phrase: null, moderation: true } });
  assert.notEqual(f.forwardOf("s", m, false, undefined, false).text, "hello");
  assert.equal(f.forwardOf("s", m, true, undefined, false).text, "hello");
});

test("the mark is put on once and taken off for showing", () => {
  assert.equal(f.unmark(f.withMark("a\nb")), "a\nb");
  assert.equal(f.unmark(f.withMark("")), "");
  assert.equal(f.unmark("Forwarded"), null);
  assert.equal(f.forwardOf("s", msg({ content: f.withMark("hello") }), false, undefined, false).text, "hello");
});

test("to a channel, a person, somebody new, a group and a locked channel", async () => {
  const what = { server_id: "s", text: "hello", files: [{ file_id: 9, name: "cat.png" }], locked: false }, own = [];
  const to = (o) => ({ server_id: "t", channel_id: 7, label: "x", kind: "channel", server_name: "T", unread: 0, encrypted: false, ...o });
  const go = async (o, p = place, note = "") => { calls.length = 0; await f.deliver(what, to(o), p, note, (x) => own.push(x)); };
  await go({}, place, " mine ");
  assert.deepEqual(names(), ["forward_file", "submit_event", "submit_event"]);
  assert.equal(calls[1][1].content, f.withMark("hello"));
  assert.deepEqual(calls[1][1].attachments, [{ contentHash: "h", declaredType: "image/png", size: 4 }]);
  assert.equal(calls[2][1].content, "mine");
  await go({}, { logServerId: null, dms: [] });
  assert.deepEqual(names(), ["forward_file", "send_message"]);
  await go({ kind: "person", who: { key: vk(3) } });
  assert.equal(calls[0][1].seal, true, "locked before it is uploaded");
  assert.ok(calls.at(-1)[1].content.startsWith(`dm|${f.withMark("hello")}\n`) && calls.at(-1)[1].content.endsWith('[["k2","cat.png","image/png"]]'));
  assert.deepEqual(calls.at(-1)[1].attachmentIds, [90]);
  await go({ kind: "person", channel_id: 0, fresh: true, who: { key: vk(3) } });
  assert.deepEqual(names(), ["open_dm", "forward_file", "dm_encrypt", "send_message"]);
  assert.equal(calls.at(-1)[1].channelId, 55);
  const dms = [{ channel: { id: 7 }, participant: null, last_message: null, group: { name: "", owner: vk(1), me: vk(1), members: [{ public_key: key(1) }, { public_key: key(2) }] } }];
  await go({ kind: "person", group: 2 }, { ...place, dms });
  assert.equal(calls[0][1].seal, true);
  assert.ok(calls.at(-1)[1].content.startsWith(`g1|${f.withMark("hello")}\n`));
  await go({ encrypted: true });
  assert.deepEqual(names(), ["forward_file", "send_sealed_message"]);
  assert.equal(calls[0][1].seal, true);
  assert.deepEqual(own, [{ eventHash: "e1", content: f.withMark("hello"), attachments: [{ keyHex: "k2", fileName: "cat.png", mimeType: "image/png" }] }]);
});

test("in a chat window a forwarded picture without words still shows as forwarded", async () => {
  const b = await import(process.env.BUDDY_JS);
  assert.equal(f.unmark(b.lineText(msg({ content: f.withMark(""), attachments: [pic] }), false, undefined)), "[file: cat.png]");
});

test("a group that is gone gets nothing, and nothing goes there unlocked", async () => {
  calls.length = 0;
  await assert.rejects(f.deliver({ server_id: "s", text: "hello", files: [], locked: true }, { server_id: "t", channel_id: 7, kind: "person", group: 2, label: "x", encrypted: false }, place, "", () => {}));
  assert.deepEqual(calls, []);
});

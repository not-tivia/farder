import test from "node:test";
import assert from "node:assert/strict";

// The Rust side, as far as these need it: "locked" text is the text with who may read it in front.
const calls = [];
globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, a) => {
  calls.push([cmd, a]);
  if (cmd === "group_encrypt") return `g1.${a.members.length}|${a.plaintext}`;
  if (cmd === "group_decrypt") { if (!a.sealed.startsWith("g1.")) throw "not written for us"; return a.sealed.split("|")[1]; }
  if (cmd === "list_dms") return [dm];
  if (cmd === "list_groups") return [{ ...group(""), group: { ...group("").group, members: [person(1, "chris"), person(2, "Mara"), person(3, "Ben"), person(4, "Eva")] } }];
  if (cmd === "dm_encrypt") return `dm|${a.plaintext}`;
  if (cmd === "dm_decrypt") { if (!a.ciphertextHex.startsWith("dm|")) throw "no"; return a.ciphertextHex.slice(3); }
} } };
const p = await import(process.env.PRIVATECHAT_JS);
const lock = (peer, text, files = []) => p.sendLocked("s", peer, text, files, async (locked) => locked);

const key = (n) => ({ bytes: Array.from({ length: 32 }, () => n) });
const vk = (n) => "vk_" + Array.from({ length: 32 }, () => n.toString(16).padStart(2, "0")).join("");
const person = (n, display_name) => ({ public_key: key(n), display_name });
const dm = { channel: { id: 3 }, participant: person(2, "Mara"), last_message: null };
const group = (name) => ({ channel: { id: 7 }, participant: null, last_message: null, group: { name, owner: vk(1), me: vk(1), members: [person(1, "chris"), person(2, "Mara"), person(3, "Ben")] } });

test("a group is called by its name, or by its people but you", () => {
  assert.equal(p.chatName(dm), "Mara");
  assert.equal(p.chatName(group("Film")), "Film");
  assert.equal(p.chatName(group("")), "Mara, Ben");
});

test("text for a group is locked for its people, a direct message for the other one", async () => {
  assert.equal(await lock(p.peerOf(dm), "hi"), "dm|hi");
  assert.equal(await lock(p.peerOf(group("")), "hi"), "g1.3|hi");
  assert.deepEqual(calls.at(-1), ["group_encrypt", { channelId: 7, members: [vk(1), vk(2), vk(3)], plaintext: "hi" }]);
});

test("a group message is opened as the one who wrote it; what cannot be opened is never shown as it came", async () => {
  const peer = p.peerOf(group(""));
  assert.equal((await p.readMessage(peer, { author: key(3), content: "g1.3|yo" })).content, "yo");
  assert.equal(calls.at(-1)[1].author, vk(3));
  assert.equal(await p.readText(peer, vk(3), "rubbish"), p.NOT_FOR_YOU);
  assert.equal(await p.readText(peer, vk(3), ""), ""); // only a file
  assert.equal(await p.readText(p.peerOf(dm), vk(2), "from before they were locked"), "from before they were locked");
});

test("files of a private message: key and name come out of the locked text, and the text shows none of it", async () => {
  const ref = { keyHex: "ab".repeat(32), fileName: "cat.png", mimeType: "image/png" }, stored = { file_id: 5, name: "attachment.bin", mime_type: "application/octet-stream" };
  for (const d of [dm, group("")]) {
    const peer = p.peerOf(d), content = await lock(peer, "look", [ref]);
    const m = await p.readMessage(peer, { author: key(2), content, attachments: [stored] });
    assert.deepEqual([m.content, m.attachments], ["look", [{ file_id: 5, name: "cat.png", mime_type: "image/png", key: ref }]]);
    assert.equal(await p.readText(peer, vk(2), content), "look");
  }
  // From before files were locked, and one that was not written for you.
  assert.deepEqual((await p.readMessage(p.peerOf(dm), { author: key(2), content: "dm|old", attachments: [stored] })).attachments, [stored]);
  assert.deepEqual((await p.readMessage(p.peerOf(group("")), { author: key(2), content: "x", attachments: [stored] })).attachments, []);
});

test("of what was written before you came, one note stays", async () => {
  const page = ["g1.3|new", "x", "y", "z"].map((content, i) => ({ id: 9 - i, author: key(2), content }));
  assert.deepEqual((await p.readPage(p.peerOf(group("")), page)).map((m) => [m.id, m.content]), [[9, "new"], [8, p.NOT_FOR_YOU]]);
  assert.equal((await p.readPage(p.peerOf(dm), page)).length, 4);
});

test("somebody was added a moment ago: the line is locked again, for them too; any other refusal is the answer", async () => {
  const sent = [];
  const send = (no) => async (locked) => { sent.push(locked); if (locked !== "g1.4|hi") throw no; return 12; };
  assert.equal(await p.sendLocked("s", p.peerOf(group("")), "hi", [], send("the people in this group have changed. Send it again.")), 12);
  assert.deepEqual(sent, ["g1.3|hi", "g1.4|hi"]);
  await assert.rejects(p.sendLocked("s", p.peerOf(group("")), "hi", [], send("you are timed out")), /timed out/);
  assert.equal(sent.length, 3);
});

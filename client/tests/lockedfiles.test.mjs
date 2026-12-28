import test from "node:test";
import assert from "node:assert/strict";
const l = await import(process.env.LOCKEDFILES_JS);

const ref = (n) => ({ keyHex: String(n).repeat(64), fileName: `p${n}.png`, mimeType: "image/png" });
const att = (id) => ({ id, file_id: id, name: "attachment.bin", size: 9, mime_type: "application/octet-stream", width: null, height: null, duration_secs: null });

test("the keys go along and come back, also without words", () => {
  for (const text of ["", "look\nat this"]) assert.deepEqual(l.splitKeys(l.withKeys(text, [ref(1), ref(2)])), { text, files: [ref(1), ref(2)] });
  assert.equal(l.withKeys("only words", []), "only words");
});

test("what somebody else made of it stays text", () => {
  const good = l.withKeys("a", [ref(1)]);
  for (const bad of [good.slice(0, -1), good.replace("1111", "zzzz"), good.replace(',"image/png"', ""), "plain"]) assert.deepEqual(l.splitKeys(bad), { text: bad, files: [] });
});

test("files get their real names and keys in order; with another number of files none is offered", () => {
  const got = l.keyed([att(7), att(8)], [ref(1), ref(2)]);
  assert.deepEqual(got.map((a) => [a.file_id, a.name, a.mime_type, a.key]), [[7, "p1.png", "image/png", ref(1)], [8, "p2.png", "image/png", ref(2)]]);
  assert.deepEqual(l.keyed([att(7)], [ref(1), ref(2)]), []);
  assert.deepEqual(l.keyed([att(7)], []), [att(7)]);
});

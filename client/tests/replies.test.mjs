import test from "node:test";
import assert from "node:assert/strict";
const { withReplies, splitReplies, wordsOf, togglePicked, MOST_ALSO } = await import(process.env.REPLIES_JS);

test("what is written comes back, and the words stay what they were", () => {
  const text = "yes\n\u21aa Forwarded\nto both", sent = withReplies([{ id: 12, name: "Bob" }, { id: 7, name: "Ann (#1)" }], text);
  assert.deepEqual(splitReplies(sent), { also: [12, 7], head: sent.slice(0, -text.length), text });
  assert.equal(withReplies([], text), text);
  assert.deepEqual(splitReplies(withReplies([{ id: 3, name: "x" }], "")), { also: [3], head: "\u21aa x (#3)\n", text: "" });
  assert.equal(wordsOf("\u21aa x (#3)"), "", "a server that trims the end");
});

test("ordinary words are never taken for it, and a name cannot make lines, call people or cover anything", () => {
  for (const s of ["", "\u21aa Forwarded\nhello", "see \u21aa Bob (#12)", "hello\n\u21aa Bob (#12)", "\u21aa Bob (#x)\nhi", "(#12)"]) assert.deepEqual(splitReplies(s), { also: [], head: "", text: s });
  const odd = withReplies([{ id: 1, name: "a\n@everyone||\u202e" }, { id: 2, name: "\n" }], "t");
  assert.equal(odd, "\u21aa aeveryone (#1)\n\u21aa somebody (#2)\nt"); assert.deepEqual(splitReplies(odd).also, [1, 2]);
  const many = Array.from({ length: 9 }, (_, i) => ({ id: i, name: "n" }));
  assert.equal(splitReplies(withReplies(many, "t")).also.length, MOST_ALSO);
});

test("choosing: add, take out, and no more than fit", () => {
  const m = (id) => ({ id });
  let all = []; for (let i = 0; i < 9; i++) all = togglePicked(all, m(i));
  assert.equal(all.length, MOST_ALSO + 1);
  assert.deepEqual(togglePicked([m(1), m(2)], m(1)).map((x) => x.id), [2]);
});

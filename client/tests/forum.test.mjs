import test from "node:test";
import assert from "node:assert/strict";
const f = await import(process.env.FORUM_JS);
const post = (content, attachments = []) => ({ content, attachments });

test("the first line is the title, and covered words stay covered in the list", () => {
  assert.deepEqual(f.postParts(post("\n How do I start? \n\nI tried\nboth")), { title: "How do I start?", rest: "I tried both" });
  assert.deepEqual(f.postParts(post("It was ||the butler||")), { title: "It was (spoiler)", rest: "" });
  assert.equal(f.postParts(post("", [{ name: "cat.png" }])).title, "cat.png");
  assert.equal(f.postParts(post("")).title, "Post");
  assert.equal(f.postParts(post("x".repeat(300))).title.length, 100);
});

test("a new post is its title on a line of its own, then the text", () => {
  assert.equal(f.postText(" a\n b ", "text\nmore"), "a b\ntext\nmore");
  assert.equal(f.postText("a", ""), "a");
  assert.equal(f.postText("", ""), "");
});

test("answers and times in words", () => {
  assert.deepEqual([0, null, 1, 2].map(f.answersText), ["no answers yet", "no answers yet", "1 answer", "2 answers"]);
  assert.deepEqual([-5, 59, 60, 7200, 86_400 * 3].map((s) => f.sinceText(1_800_000_000 - s, 1_800_000_000)), ["just now", "just now", "1 minute ago", "2 hours ago", "3 days ago"]);
});

test("what was there at the first look is not new; an answer after the last look is", () => {
  const p = (thread_id, last_at) => ({ last_at, message: { thread_id } });
  let seen = { since: 100, posts: {} };
  assert.equal(f.isNewSince(seen, p(1, 90)), false);
  assert.equal(f.isNewSince(seen, p(1, 120)), true);
  seen = f.withSeen(seen, 1, 120);
  assert.equal(f.isNewSince(seen, p(1, 120)), false);
  assert.equal(f.isNewSince(seen, p(1, 121)), true);
  assert.equal(f.withSeen(seen, 1, 50).posts[1], 120, "never backwards");
});

test("a long list forgets the oldest, and nothing old turns new again", () => {
  let seen = { since: 0, posts: {} };
  for (let i = 1; i <= 6; i++) seen = f.withSeen(seen, i, i * 10, 3);
  assert.deepEqual(Object.keys(seen.posts), ["4", "5", "6"]);
  assert.equal(f.isNewSince(seen, { last_at: 10, message: { thread_id: 1 } }), false);
  assert.equal(f.isNewSince(seen, { last_at: 31, message: { thread_id: 3 } }), true);
});

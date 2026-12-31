import test from "node:test";
import assert from "node:assert/strict";
const r = await import(process.env.RULES_JS);
const words = (rule) => r.ruleWords(rule, (id) => `#c${id}`, (id) => `"R${id}"`);

test("a rule reads as one sentence", () => {
  assert.equal(words(r.EXAMPLES[1][1]), 'When somebody writes "free nitro": stop the message, do not let them write for 10 minutes and send them a private message.');
  assert.equal(words({ name: "x", when: r.part("says", { words: ["a", "b", "c", "d", "e"], channels: [1, 2] }), steps: [r.part("say", { channels: [3] })] }), 'When somebody writes "a", "b", "c" or 2 more in #c1 and #c2: write in #c3.');
  assert.equal(words({ name: "x", when: r.part("gets_role", { role: 4 }), steps: [r.part("take_role", { role: 5 })] }), 'When somebody gets the role "R4": take the role "R5" away.');
  assert.match(words({ name: "x", when: r.part("moon"), steps: [r.part("dance")] }), /does not know: do something/);
});

test("what a newer app made is not opened in the form", () => {
  for (const [, rule] of r.EXAMPLES) assert.equal(r.isKnown(rule), true);
  assert.equal(r.isKnown({ name: "x", when: r.part("joins"), steps: [r.part("dance")] }), false);
});

test("another beginning drops what cannot be done then", () => {
  const rule = r.EXAMPLES[1][1];
  assert.deepEqual(r.withWhen(rule, "joins").steps.map((s) => s.kind), ["tell"]);
  assert.deepEqual(r.withWhen(rule, "leaves").steps.map((s) => s.kind), ["say"]);
});

test("it says what is missing", () => {
  assert.equal(r.missing(r.EXAMPLES[0][1]), null);
  assert.match(r.missing(r.EXAMPLES[2][1]), /role it waits/);
  assert.match(r.missing(r.EXAMPLES[3][1]), /channel/);
  assert.match(r.missing(r.EXAMPLES[4][1]), /name/);
  assert.deepEqual(r.wordsOf(" a, b c ,,\nd"), ["a", "b c", "d"]);
  assert.equal(r.timeWords(120), "2 hours");
});

// Run with: bash client/scripts/run-unit-tests.sh
import assert from "node:assert/strict";
import test from "node:test";
const s = await import(process.env.SPOILER_JS);
const LINK = /https?:\/\/[^\s]+\.(?:png|jpg|jpeg|gif|webp)(?:\?[^\s]*)?/gi;

test("words between bars are covered, also over two lines; lonely bars are just bars", () => {
  assert.deepEqual(s.spoilerParts("he ||dies\nthen|| ok"), [{ text: "he ", covered: false }, { text: "dies\nthen", covered: true }, { text: " ok", covered: false }]);
  for (const t of ["a || b", "||||", "|| ||", "x|y|z", ""]) assert.equal(s.spoilerParts(t).map((p) => p.text).join(""), t);
  assert.ok(!s.spoilerParts("|| ||").some((p) => p.covered));
});

test("nothing covered is left where it cannot be opened", () => {
  assert.equal(s.hideSpoilers("he ||dies|| and ||she|| lives"), "he (spoiler) and (spoiler) lives");
  assert.equal(s.hideSpoilers("look\n||picture||"), "look");
  assert.equal(s.hideSpoilers("||https://a.example/x||"), "(spoiler)");
});

test("a picture is covered when it was ticked, and when its link is in a spoiler", () => {
  assert.equal(s.markFiles("", true, LINK), "||picture||");
  assert.equal(s.markFiles("episode 5", true, LINK), "episode 5\n||picture||");
  assert.equal(s.markFiles(s.markFiles("x", true, LINK), true, LINK), "x\n||picture||");
  for (let i = 0; i < 3; i++) assert.ok(s.coversFiles(s.markFiles("||https://a.example/x.png||", false, LINK)));
  assert.equal(s.markFiles("https://a.example/x.png ||no link||", false, LINK), "https://a.example/x.png ||no link||");
  assert.equal(s.withoutFilesMark("episode 5\n||picture||"), "episode 5");
  assert.ok(!s.coversFiles("the ||picture|| is nice") && !s.coversFiles("the ||picture||"));
  assert.equal(s.withoutFilesMark("the ||picture|| is nice"), "the ||picture|| is nice");
  assert.equal(s.withoutFilesMark("see ||||\n||picture||"), "see");
  assert.equal(s.withoutFilesMark("||a|| ||b||\n||picture||"), "||a|| ||b||");
});

test("what is selected becomes a spoiler, and back", () => {
  assert.equal(s.toggleSpoiler("he dies", 3, 7), "he ||dies||");
  assert.equal(s.toggleSpoiler("he ||dies||", 5, 9), "he dies");
  assert.equal(s.toggleSpoiler("he ||dies||", 3, 11), "he dies");
});

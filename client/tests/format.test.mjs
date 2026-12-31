// Run with: bash client/scripts/run-unit-tests.sh
import assert from "node:assert/strict";
import test from "node:test";
const { format, plainWords, toggleAround } = await import(process.env.FORMAT_JS);

/** Short: b(...) and so on. */
const say = (nodes) => nodes.map((n) => ("inside" in n ? `${n.kind}${n.level ?? ""}(${say(n.inside)})` : n.kind === "text" ? n.text : n.kind === "block" ? `block[${n.lang}](${n.text})` : `${n.kind}(${n.text})`)).join("");
const is = (text, want) => assert.equal(say(format(text)), want, text);

test("signs around words", () => {
  is("a **b** c", "a bold(b) c");
  is("*a* _b_ __c__ ~~d~~", "slanted(a) slanted(b) under(c) struck(d)");
  is("***both***", "bold(slanted(both))");
  is("**a *b* c**", "bold(a slanted(b) c)");
  is("~~**x** and _y_~~", "struck(bold(x) and slanted(y))");
  is("**two\nlines**", "bold(two\nlines)");
});

test("what only looks like a sign stays as it is typed", () => {
  for (const t of ["2*3*4", "a * b * c", "snake_case_name", "** no **", "****", "**", "5 ~ 6", "_", "__", "C:\\new_file_name", "a_b @some_one_x", "* ", "-", "->", "#general", "#1", ">", ":smile_cat:", "¯\\_(ツ)_/¯"]) is(t, t);
  is("\\*not\\* so", "*not* so");
});

test("code: nothing inside counts", () => {
  is("use `**x** ||y||` now", "use code(**x** ||y||) now");
  is("see\n```js\nlet a = 1 || 2 || 3;\n**no**\n```\ndone", "seeblock[js](let a = 1 || 2 || 3;\n**no**)done");
  is("```one line```", "block[](one line)");
  is("```\n  kept\n    in\n```", "block[](  kept\n    in)");
  is("**`x`**", "bold(code(x))");
});

test("covered words stay covered, whatever is in them", () => {
  is("||**x**||", "covered(bold(x))");
  is("**a ||b|| c**", "bold(a covered(b) c)");
  is("||> one\ntwo||", "covered(quote(one)two)");
  is("||```x```||", "covered(block[](x))");
  is("|| ||", "|| ||");
  assert.equal(plainWords("**he** ||*wins*||"), "he (spoiler)");
});

test("lines", () => {
  is("# Big **x**\ntext", "head1(Big bold(x))text");
  is("### small", "head3(small)");
  is("> one\n> two\nthree", "quote(one\ntwo)three");
  is("- a\n* b\nc", "item(a)item(b)c");
});

test("addresses: what one sees is where one goes, without the end of the sentence, and signs in them are none", () => {
  is("see https://a.org/x_y_z*1*, ok", "see link(https://a.org/x_y_z*1), ok".replace("*1)", "*1)*"));
  is("(https://a.org/b_(c))", "(link(https://a.org/b_(c)))");
  is("**https://a.org/x**", "bold(link(https://a.org/x))");
  is("[bank](https://evil.example)", "[bank](link(https://evil.example))");
  is("farder://channel/12 x", "farder://channel/12 x");
  is("javascript://x file:///etc", "javascript://x file:///etc");
});

test("only the words", () => {
  assert.equal(plainWords("# Hi\n> **you**\n`x` https://a.org"), "Hi\nyou\nx https://a.org");
  assert.equal(plainWords("look\n||picture||"), "look");
});

test("a text made to take long does not", () => {
  const t = performance.now();
  for (const s of ["*a", "**a ", "_a ", "~~a", "__a ", "||a", "`", "> ", "***", "https://a(", "**a*b "]) format(s.repeat(8000 / s.length | 0));
  format("**".repeat(4000)); format("*".repeat(8000)); format("x".repeat(100000));
  assert.ok(performance.now() - t < 3000, `${performance.now() - t} ms`);
});

test("the buttons put a sign around the words and take it away", () => {
  const go = (t, a, b, s) => { const r = toggleAround(t, a, b, s); return [r.text, r.text.slice(...r.at)]; };
  assert.deepEqual(go("say hello now", 4, 10, "**"), ["say **hello** now", "hello"]);
  assert.deepEqual(go("say **hello** now", 6, 11, "**"), ["say hello now", "hello"]);
  assert.deepEqual(go("say **hello** now", 4, 13, "**"), ["say hello now", "hello"]);
  assert.deepEqual(go("**hello**", 2, 7, "*"), ["***hello***", "hello"]);
  assert.deepEqual(go("***hello***", 3, 8, "*"), ["**hello**", "hello"]);
  assert.deepEqual(go("x ||y|| z", 4, 5, "||"), ["x y z", "y"]);
});

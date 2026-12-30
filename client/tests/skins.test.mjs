import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";

// A part of a skin replaces the WHOLE part of that name in base.css (docs/modules/skins.md). One that only wanted another colour once took the
// box and the place of the "Connection lost" notice with it.
const parts = (file) => new Map(fs.readFileSync(new URL(`../src/themes/${file}`, import.meta.url), "utf8").split(/(?=\/\*@ )/).flatMap((x) => { const h = x.match(/^\/\*@ (.*?) \*\//); return h ? [[h[1], x.replace(/\/\*[^]*?\*\//g, "")]] : []; }));
const has = (css, what) => new RegExp(`[{;]\\s*${what}\\s*:`).test(css);

test("a skin that changes a part keeps how it is laid out", () => {
  const base = parts("base.css"), lost = [];
  for (const id of fs.readdirSync(new URL("../src/themes", import.meta.url), { withFileTypes: true }).filter((d) => d.isDirectory()).map((d) => d.name))
    for (const [name, css] of parts(`${id}/theme.css`)) for (const what of ["display", "position", "padding", "flex", "max-width", "overflow"])
      if (base.has(name) && has(base.get(name), what) && !has(css, what)) lost.push(`${id}: ${name} lost its ${what}`);
  assert.deepEqual(lost, []);
});

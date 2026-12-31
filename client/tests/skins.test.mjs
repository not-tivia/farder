import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";

// Every skin's text colours on its own two backgrounds. finish.css mixes some of them from the skin's own; the shares are read from there.
const THEMES = new URL("../src/themes/", import.meta.url), LEAST = 4.5;
const read = (p) => readFileSync(new URL(p, THEMES), "utf8");
const root = (css) => Object.fromEntries([...(css.match(/:root\s*\{([^}]*)\}/)?.[1] ?? "").matchAll(/(--[\w-]+):\s*(#[0-9a-f]{6})\b/gi)].map((m) => [m[1], m[2]]));
const rgb = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16)), mix = (a, b, t) => a.map((x, i) => x * t + b[i] * (1 - t));
const light = (c) => c.map((v) => v / 255).map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)).reduce((n, v, i) => n + v * [0.2126, 0.7152, 0.0722][i], 0);
const contrast = (a, b) => { const [x, y] = [light(a), light(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
const finish = read("finish.css"), share = (name) => { const m = finish.match(new RegExp(`--f-${name}: color-mix\\(in srgb, ([^ ]+(?: ?[^ ]+)?) (\\d+)%`)); assert.ok(m, name); return Number(m[2]) / 100; };

for (const skin of readdirSync(THEMES).filter((d) => existsSync(new URL(`${d}/theme.css`, THEMES)))) {
  test(`${skin}: text can be read`, () => {
    const own = root(read(`${skin}/theme.css`)), v = own["--xp-window-bg"] ? own : root(read("base.css")); // no colours of its own: base.css is that skin
    const ink = rgb(v["--xp-text-normal"] ?? "#1b1b1b"), low = [];
    for (const on of ["--xp-window-bg", "--xp-panel-bg"]) {
      const bg = rgb(v[on]);
      const words = { normal: ink, muted: rgb(v["--xp-text-muted"]), secondary: rgb(v["--xp-text-secondary"]), dim: mix(ink, bg, share("dim")),
        danger: mix(rgb("#e02222"), ink, share("danger")), good: mix(rgb("#1f9d45"), ink, share("good")), head: mix(rgb(v["--xp-blue"]), ink, share("head")), link: mix(rgb(v["--xp-blue"]), ink, share("link")) };
      for (const [name, c] of Object.entries(words)) if (contrast(c, bg) < LEAST) low.push(`${name} on ${on}: ${contrast(c, bg).toFixed(2)}`);
    }
    assert.deepEqual(low, []);
  });
}

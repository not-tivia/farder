// node --test scripts/web-chat-look/pages.test.mjs   (Google Chrome, invisible)
// The scripts Farder runs in the chat services' pages (web_chats/*.js), on the stand-in pages. SHOTS=<folder> keeps pictures.
import test from "node:test"; import assert from "node:assert"; import fs from "node:fs"; import { createRequire } from "node:module";
import { standIn, PORTS, IDS, NAMES, PATHS } from "../selftest/stand-ins.mjs";
const { chromium } = createRequire(import.meta.url)(process.env.PLAYWRIGHT || "../selftest/node_modules/playwright-core");
const D = new URL("../../client/src-tauri/src/web_chats/", import.meta.url), f = (n) => fs.readFileSync(new URL(n, D), "utf8");
const look = { paper: "#2e1a45", ink: "#f0e6ff", name: "#d6a8ff", frame: "#3b2456", box: "#24123a", line: "#6b4a94", hover: "#3b2456", font: "Tahoma, sans-serif" };
const browser = await chromium.launch({ executablePath: process.env.CHROME || "/usr/bin/google-chrome" });
test.after(() => browser.close());

for (const s of ["messenger", "telegram", "twitter", "snapchat", "google_messages", "tiktok"]) test(s, async () => {
  const stop = await standIn(s), page = await browser.newPage({ viewport: { width: 1100, height: 760 } }), base = `http://127.0.0.1:${PORTS[s]}`;
  const read = () => page.evaluate(f("read.js") + f(`${s}/read.js`));
  const code = (a) => (f("small.js") + f(`${s}/small.js`)).replace("(ARGS)", `(${JSON.stringify({ on: true, to: null, id: null, go: false, look, ...a })})`);
  const small = (a) => page.evaluate(code(a)).catch(() => null);
  const go = async (id) => { let ok, first = true; for (let i = 0; i < 40; i++) { const a = await small({ to: PATHS[s](id), id, go: first }); if (a) first = false; ok = a; if (a === "ok") break; await page.waitForTimeout(100); } return ok; };
  try {
    await page.goto(base + PATHS[s]());
    assert.deepEqual((await read()).map((l) => [l[0], l[1], l[3]]), IDS[s].map((id, i) => [id, NAMES[i], i + 1]), "who is there, in the order shown");
    assert.deepEqual((await read()).map((l) => l[2]), [0, 0, 0], "nothing new, and nothing from a muted one");
    await page.evaluate(() => window.wrote(1));
    assert.ok((await read())[1][2] > 0 && (await read())[0][2] === 0, "who wrote");
    assert.ok(!JSON.stringify(await read()).includes("secret"), "no words of a message");

    for (const id of [IDS[s][0], IDS[s][1]]) {
      await page.setViewportSize({ width: 420, height: 520 });
      assert.equal(await go(id), "ok", `the small chat of ${id}`);
    }
    // While the next chat loads, nothing can be typed into the one before; then it can.
    assert.deepEqual(await page.evaluate(`[${code({ to: PATHS[s](IDS[s][0]), id: IDS[s][0], go: true }).replace(/^\s*\/\/.*$/gm, "")}, document.documentElement.inert]`), ["wait", true], "locked on the way");
    assert.equal(await go(IDS[s][0]), "ok"); assert.equal(await page.evaluate(() => document.documentElement.inert), false, "open again");
    assert.equal(await go(IDS[s][1]), "ok");
    if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/${s}.png` });
    const seen = await page.evaluate(() => {
      const all = []; const walk = (r) => r.querySelectorAll("*").forEach((e) => { all.push(e); if (e.shadowRoot) walk(e.shadowRoot); }); walk(document);
      const b = all.filter((e) => e.matches('[data-farder-bubble]:not(header)')).map((e) => ({ own: e.dataset.farderBubble === "own", mid: e.getBoundingClientRect().left + e.getBoundingClientRect().width / 2, bg: getComputedStyle(e).backgroundColor, ink: getComputedStyle(e).color }));
      const at = (x, y) => { let e = document.elementFromPoint(x, y); while (e && e.shadowRoot) e = e.shadowRoot.elementFromPoint(x, y); return e; };
      const white = []; for (let x = 5; x < innerWidth; x += 20) for (let y = 5; y < innerHeight; y += 20) { let e = at(x, y), c = ""; while (e) { c = getComputedStyle(e).backgroundColor; if (!/, 0\)$/.test(c)) break; e = e.parentElement || e.getRootNode().host; } if (/25[0-5], 25[0-5], 25[0-5]/.test(c) || !e) white.push([x, y, c]); }
      return { b, white, inner: innerWidth };
    });
    assert.ok(seen.b.length >= 2 && seen.b.some((b) => b.own) && seen.b.some((b) => !b.own), "both sides found: " + JSON.stringify(seen.b));
    for (const b of seen.b) { assert.ok(b.own ? b.mid > seen.inner / 2 : b.mid < seen.inner / 2 + 40, "own right, theirs left: " + JSON.stringify(b)); assert.equal(b.ink, "rgb(240, 230, 255)"); }
    assert.notEqual(seen.b.find((b) => b.own).bg, seen.b.find((b) => !b.own).bg);
    assert.deepEqual(seen.white, [], "no white anywhere");
    assert.equal((await read()).length, 3, "the list can still be read");
    assert.equal(await small({ id: IDS[s][0] }), "away", "somebody else's chat");
    // A message that comes in later gets its side too, and rows drawn again do not bring the list back.
    assert.equal(await small({ on: false }), "off");
    assert.equal(await page.evaluate(() => { let n = 0; const walk = (r) => { n += r.adoptedStyleSheets.length; r.querySelectorAll("*").forEach((e) => { for (const a of e.attributes) if (a.name.startsWith("data-farder")) n++; if (e.shadowRoot) walk(e.shadowRoot); }); }; walk(document); return n; }), 0, "nothing left behind");
    await small({ on: false, to: PATHS[s](), go: true }); await page.waitForTimeout(600);
    assert.equal(new URL(page.url()).pathname + new URL(page.url()).hash, PATHS[s](), "back at its start page");
    await page.goto(base + "/changed"); assert.equal(await read(), null); assert.equal(await small({ id: IDS[s][0] }), "wait", "an unknown page is never called a small chat");
    if (s === "google_messages") {
      const [a] = IDS[s];
      await page.goto(base + PATHS[s](a)); assert.equal(await small({ id: a, name: NAMES[0] }), "ok", "the right person");
      await page.goto(base + PATHS[s](a) + "?moved"); assert.equal(await small({ to: PATHS[s](a), id: a, name: NAMES[0] }), "wait", "the same number, somebody else: never this person's small chat");
      assert.equal(await small({ id: a, name: NAMES[0] }), "away");
      await page.goto(base + PATHS[s]()); await page.evaluate(() => window.pushed()); assert.equal(await read(), "elsewhere", "in use in another browser");
    }
    if (s === "tiktok") {
      const [a, b] = IDS[s];
      for (const kind of ["", "&november"]) {
      await page.goto(base + PATHS[s](a) + kind); assert.equal(await small({ id: a, name: NAMES[0] }), "ok", "the right person" + kind);
      assert.deepEqual((await read()).map((l) => l[0]), IDS[s], "the people" + kind);
      await page.evaluate(() => window.late(1)); assert.equal(await small({ id: b, name: NAMES[1] }), "away", "the next person's row is marked, the chat is still the one before");
      assert.equal(await small({ id: a, name: NAMES[0] }), "away", "and no longer the one before either");
      }
      await page.goto(base + "/messages?nobody"); assert.deepEqual((await read()).map((l) => l[0]), IDS[s], "who oneself is: the one in every chat");
    }
  } finally { stop(); await page.close(); }
});

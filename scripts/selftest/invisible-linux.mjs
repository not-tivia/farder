// The chat services in the real app on an INVISIBLE Linux screen (Xvfb), for when no test monitor is on. Not a substitute for the
// Windows self-test (`web-chat` in driver.mjs): another browser engine, no page notifications.
//   XV=<empty folder> FARDER_BIN=<debug farder-client built with --features tauri/custom-protocol> node invisible-linux.mjs [telegram,...]
// Needs Xvfb and WebKitWebDriver (packages xvfb, webkit2gtk-driver; or their paths in XVFB and WEBDRIVER). Pictures: XV/shots/*.xwd.
import { spawn, execFileSync } from "node:child_process"; import fs from "node:fs"; import http from "node:http";
const R = import.meta.dirname + "/", { html, PORTS, IDS, NAMES, PATHS } = await import("./stand-ins.mjs");
const X = process.env.XV, D = X + "/data"; fs.rmSync(D, { recursive: true, force: true }); fs.mkdirSync(D + "/home", { recursive: true }); for (const d of ["shots", "fb"]) fs.mkdirSync(`${X}/${d}`, { recursive: true });
const kids = []; const bye = () => { for (const k of kids) try { process.kill(-k.pid); } catch {} }; process.on("exit", bye); process.on("SIGTERM", () => process.exit(3));
const go = (c, a, env, log) => { const k = spawn(c, a, { env: { ...process.env, ...env }, detached: true, stdio: ["ignore", fs.openSync(X + "/" + log, "w"), fs.openSync(X + "/" + log, "a")] }); kids.push(k); return k; };
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f, what, ms = 20000) => { const e = Date.now() + ms; let v, err; while (Date.now() < e) { try { v = await f(); if (v) return v; } catch (x) { err = x; } await wait(250); } throw new Error("timed out: " + what + (err ? " / " + err.message : "") + " / last " + JSON.stringify(v)); };
// stand-in sites that can be asked things
const jobs = {}, answers = {}, changed = {}; let n = 0;
for (const s of Object.keys(IDS)) { jobs[s] = [];
  http.createServer((q, r) => {
    if (q.url.startsWith("/job")) { r.end(JSON.stringify(jobs[s].splice(0))); return; }
    if (q.url.startsWith("/answer")) { let b = ""; q.on("data", (d) => (b += d)).on("end", () => { const a = JSON.parse(b); answers[a.id]?.(a); r.end(); }); return; }
    r.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
    r.end(html(s, changed[s] ? "changed" : q.url) + `<script>setInterval(async () => { for (const j of await (await fetch("/job")).json()) { let v; try { v = await (0, eval)(j.js); } catch (e) { v = "ERR " + e; } fetch("/answer", { method: "POST", body: JSON.stringify({ id: j.id, v }) }); } }, 150);</script>`);
  }).listen(PORTS[s], "127.0.0.1"); }
const site = (s, js) => new Promise((ok, no) => { const id = ++n; answers[id] = (a) => ok(a.v); jobs[s].push({ id, js }); setTimeout(() => no(new Error(s + " page does not answer")), 5000); });
go(process.env.XVFB || "Xvfb", [":97", "-screen", "0", "1600x1000x24", "-nolisten", "tcp", "-fbdir", X + "/fb"], {}, "xvfb.out"); await wait(1500);
const env = { DISPLAY: ":97", WAYLAND_DISPLAY: "", GDK_BACKEND: "x11", FARDER_DATA: D, HOME: D + "/home", XDG_RUNTIME_DIR: D + "/home", XDG_DATA_HOME: D + "/home/s", TAURI_WEBVIEW_AUTOMATION: "true", TAURI_AUTOMATION: "true", FARDER_TEST_MONITOR: "only", FARDER_AUDIO_BACKEND: "mock", LIBGL_ALWAYS_SOFTWARE: "1", WEBKIT_DISABLE_DMABUF_RENDERER: "1", PULSE_SERVER: "none", FARDER_TEST_SIGNAL: R + "signal-stand-in.mjs", PATH: process.env.PATH };
for (const s of Object.keys(PORTS)) env["FARDER_TEST_WEB_" + s.toUpperCase()] = `http://127.0.0.1:${PORTS[s]}/`;
go("dbus-run-session", ["--", process.env.WEBDRIVER || "WebKitWebDriver", "--port=4477"], env, "app.out"); await wait(1000);
const wd = async (m, p, b) => { const r = await fetch("http://127.0.0.1:4477" + p, { method: m, body: b ? JSON.stringify(b) : undefined }); const j = await r.json(); if (!r.ok) throw new Error(JSON.stringify(j.value).slice(0, 300)); return j.value; };
const ses = "/session/" + (await wd("POST", "/session", { capabilities: { alwaysMatch: { "webkitgtk:browserOptions": { binary: process.env.FARDER_BIN, args: [] } } } })).sessionId;
await wd("POST", ses + "/timeouts", { script: 90000 });
const shot = (name) => fs.copyFileSync(X + "/fb/Xvfb_screen0", `${X}/shots/${name}.xwd`);
let bad = 0; const check = async (t, f) => { try { const v = await f(); console.log("PASS", t, v ?? ""); } catch (e) { bad++; console.log("FAIL", t, "--", e.message.slice(0, 500)); shot("fail-" + bad); } };
const call = async (c, a = {}) => { const r = await wd("POST", ses + "/execute/async", { script: "const done = arguments[2]; window.__TAURI_INTERNALS__.invoke(arguments[0], arguments[1]).then((v) => done({ v }), (e) => done({ e: String(e) }));", args: [c, a] }); if (r.e) throw new Error(r.e); return r.v ?? null; };
const of = async (s) => (await call("get_web_chats")).find((w) => w.service === s);
await until(() => call("get_web_chats"), "the app", 60000); shot("start");
await call("open_buddy_list").catch((e) => console.log("buddy", e.message));
for (const s of process.argv[2] ? process.argv[2].split(",") : Object.keys(IDS)) {
  const at = () => site(s, "location.pathname + location.hash");
  await check(s + ": off by default; on, it opens hidden; looking gives the people in order, no scrolling", async () => {
    const w = await of(s); if (w.enabled || w.read || w.small || w.scrolls || !w.can_read || !w.can_small) throw new Error(JSON.stringify(w));
    await call("set_web_chats_enabled", { service: s, enabled: true }); await until(at, "page");
    await wait(4000); if ((await of(s)).people.length) throw new Error("people without looking");
    await call("set_web_chats_read", { service: s, on: true });
    await until(async () => (await of(s)).people.length === 3, "people");
    const p = (await of(s)).people; if (p.map((x) => x.id).join() !== IDS[s].join() || p.map((x) => x.name).join() !== NAMES.join()) throw new Error(JSON.stringify(p));
    if ((await of(s)).news.length) throw new Error("news at once");
  });
  await check(s + ": who writes is new", async () => { await wait(3500); await site(s, "window.wrote(1)"); await until(async () => (await of(s)).news.join() === IDS[s][1], "news"); await wait(2500); shot(s + "-popup"); });
  await check(s + ": small chats, one after the other", async () => {
    await call("set_web_chats_small", { service: s, on: true });
    for (const i of [0, 1, 0]) {
      const t = Date.now(); await call("open_web_chat", { service: s, id: IDS[s][i] });
      const v = await site(s, `(() => { let p = null, own = 0; const walk = (r) => r.querySelectorAll("*").forEach((e) => { if (e.hasAttribute("data-farder-pane")) p = e; if (e.getAttribute("data-farder-bubble") === "own") own++; if (e.shadowRoot) walk(e.shadowRoot); }); walk(document); return { pane: !!p, bg: p && getComputedStyle(p).backgroundColor, own, w: innerWidth, h: innerHeight, vis: document.visibilityState }; })()`);
      if (!v.pane || !v.own || v.w > 700) throw new Error(i + JSON.stringify(v)); if (i === 1) { await wait(600); shot(s + "-small"); }
      console.log("   ", NAMES[i], Date.now() - t, "ms", JSON.stringify(v), await at());
    }
    if ((await of(s)).news.length) throw new Error("still new: " + JSON.stringify((await of(s)).news));
    await wait(5000); const v = await site(s, "innerWidth"); if (v > 700) throw new Error("did not stay small");
  });
  await check(s + ": an unknown page shows the whole site; off again it goes", async () => {
    changed[s] = true; await site(s, "location.reload()").catch(() => {}); await wait(1500);
    const t = Date.now(); await call("open_web_chat", { service: s, id: IDS[s][1] }); const at0 = await site(s, "innerWidth"), t2 = Date.now(); await until(async () => (await site(s, "innerWidth")) >= 800, "the whole size (at once: " + at0 + ")", 10000); if (at0 < 800) console.log("    resized after", Date.now() - t2, "ms"); console.log("    gave up after", Date.now() - t, "ms");
    await call("set_web_chats_enabled", { service: s, enabled: false }); await wait(1500); if (await at().then(() => true, () => false)) throw new Error("still there");
  });
}
await check("signal: linking, people, a message, an answer, unlinking", async () => {
  if ((await call("signal_state")).phase !== "off") throw new Error("not off");
  await call("signal_set_enabled", { enabled: true }); await until(async () => (await call("signal_state")).phase === "unlinked", "unlinked");
  await call("signal_link"); const l = await call("signal_state"); if (l.phase !== "linking" || !l.qr?.length) throw new Error(JSON.stringify(l).slice(0, 300));
  await until(async () => (await call("signal_state")).phase === "ready", "ready", 30000);
  const chats = await until(async () => { const c = await call("signal_chats"); return c[0]?.messages.length && c; }, "a message");
  if (chats[0].title !== "Ann Signal" || chats[0].quiet || chats.length !== 4 || !chats.find((c) => c.title === "Lily Quiet").quiet) throw new Error(JSON.stringify(chats));
  await wait(3000); shot("signal-popup");
  await call("signal_send", { chat: chats[0].id, message: "grüße 👋" });
  await until(async () => (await call("signal_chats"))[0].messages.at(-1).text === "you said grüße 👋", "an answer");
  const no = await call("signal_send", { chat: chats[0].id, message: "refuse" }).catch((e) => e.message); if (!/safety number/.test(no)) throw new Error("refused: " + no);
  await call("signal_read", { chat: chats[0].id, line: 99 }); await call("chat_open", { serverId: "ext:signal", channelId: 1, title: "Ann Signal (Signal)" }); await wait(2000); await call("signal_send", { chat: chats[0].id, message: "a second line, a bit longer than the first" }); await wait(3000); shot("signal-chat");
  await call("signal_unlink"); await until(async () => (await call("signal_state")).phase === "off" && !fs.existsSync(D + "/signal/account"), "gone");
  if ((await call("signal_chats")).length) throw new Error("chats stay");
});


// Somebody without any server: the way to the settings, and every service switched on by hand, as a person does.
await check("no server yet: the settings open, each service switches on, Signal links", async () => {
  const ex = (code) => wd("POST", ses + "/execute/sync", { script: code, args: [] }), els = (sel) => wd("POST", ses + "/elements", { using: "css selector", value: sel }).then((l) => l.map((o) => Object.values(o)[0]));
  const type = async (sel, i, t) => wd("POST", `${ses}/element/${await until(async () => (await els(sel))[i], sel, 60000)}/value`, { text: t });
  const press = (t) => until(() => ex(`const b = [...document.querySelectorAll("button")].find((e) => e.getClientRects().length && !e.disabled && e.innerText.includes(${JSON.stringify(t)})); if (b) b.click(); return !!b;`), t, 60000);
  const picture = async (n) => fs.writeFileSync(`${X}/shots/${n}.png`, Buffer.from(await wd("GET", ses + "/screenshot"), "base64"));
  const tick = (n) => ex(`[...document.querySelectorAll("label")].find((l) => l.innerText.includes("Show ${n} in the buddy")).querySelector("input").click()`);
  await type('input[aria-label="PIN entry"]', 0, "1234"); await type('input[aria-label="PIN entry"]', 1, "1234"); await press("saved it");
  await type('input[placeholder="Display name"]', 0, "Al"); await press("Continue"); await until(() => ex(`return document.body.innerText.includes("Create a Server")`), "welcome", 30000); await picture("welcome");
  await press("Your settings and chat services"); await press("Buddy list"); await wait(800);
  for (const n of ["Messenger", "Telegram", "Twitter", "Snapchat", "Google Messages", "TikTok"]) { await tick(n); await until(() => ex(`return [...document.querySelectorAll("button")].some((b) => b.innerText === "Open ${n}")`), n + " on", 15000); }
  await picture("settings"); await tick("Signal"); await press("Link your phone");
  await until(() => ex(`const c = document.querySelector('[aria-label^="Square code for Signal"]'); if (c) c.scrollIntoView(); return !!c;`), "the code", 15000); await picture("signal-code");
  await until(() => ex(`return document.body.innerText.includes("Linked (+15550009)")`), "linked", 30000);
});
console.log("bad", bad); bye(); process.exit(bad ? 1 : 0);

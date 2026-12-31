// The two test clients of driver.mjs on INVISIBLE Linux screens (Xvfb), for when no test monitor is on.
//   XV=<empty folder> FARDER_BIN=<debug farder-client built with --features tauri/custom-protocol> DIST=<client/dist> node invisible-pair.mjs
//   then, when it says READY:  node driver.mjs core forum ...
// Each client is the real app: its Rust half with its own data, server and connections. The interface it shows is the same `dist`, but in an
// invisible Chromium, which driver.mjs can steer; its commands and events go to the real app through WebKitWebDriver. NOT covered, so still for
// the Windows self-test: small windows (buddy list, chats, pop-ups), sound, pictures from the screen, and how WebView2 draws.
// MIC=<path>: what the pretend microphones say, in <path>-a.wav and <path>-b.wav (48 kHz, one channel); without it they are silent.
// Needs Xvfb and WebKitWebDriver (or their paths in XVFB and WEBDRIVER). `dist/bridge.html` must be in the app: see `invisible-pair.sh`.
import { spawn } from "node:child_process"; import fs from "node:fs"; import http from "node:http"; import path from "node:path"; import { chromium } from "playwright-core";
const X = process.env.XV, DIST = process.env.DIST, HERE = import.meta.dirname;
const wait = (ms) => new Promise((r) => setTimeout(r, ms)), kids = [];
const bye = () => { for (const k of kids) try { process.kill(-k.pid); } catch { /* gone */ } };
process.on("exit", bye); for (const s of ["SIGTERM", "SIGINT"]) process.on(s, () => process.exit(3));
const go = (dir, c, a, env, log) => { const o = fs.openSync(`${dir}/${log}`, "w"), k = spawn(c, a, { env: { ...process.env, ...env }, detached: true, stdio: ["ignore", o, o] }); kids.push(k); return k; };

/** In the real app's page: starts the commands it is given, and hands over what came of them and of the events. */
const PUMP = `const b = window.__bridge ??= { out: [], ids: {} }, T = window.__TAURI_INTERNALS__;
  const pack = (v) => v instanceof ArrayBuffer || ArrayBuffer.isView(v) ? { raw: btoa(Array.from(new Uint8Array(v.buffer ?? v), (c) => String.fromCharCode(c)).join("")) } : { v };
  for (const [id, cmd, args] of arguments[0]) {
    const a = { ...args };
    if (cmd === "plugin:event|listen") { const h = a.handler; a.handler = T.transformCallback((e) => b.out.push({ cb: h, v: e })); }
    T.invoke(cmd, a).then((v) => b.out.push({ id, ...pack(v) }), (e) => b.out.push({ id, e }));
  }
  return JSON.stringify(b.out.splice(0));`;

/** In Chromium, before the interface loads. */
const SHIM = `(() => { const cbs = new Map(), waits = new Map(); let n = 1;
  const plain = (k, v) => v instanceof Map ? Object.fromEntries(v) : v instanceof ArrayBuffer ? Array.from(new Uint8Array(v)) : ArrayBuffer.isView(v) ? Array.from(v) : v;
  // One request for each, with the command at the end as in the real app: tests hold single ones back.
  const send = (x) => window.fetch("/__do/" + x[1], { method: "POST", body: JSON.stringify(x, plain) });
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } }, plugins: {},
    transformCallback: (f, once) => { const id = n++; cbs.set(id, (v) => { if (once) cbs.delete(id); f?.(v); }); return id; },
    unregisterCallback: (id) => cbs.delete(id), runCallback: (id, v) => cbs.get(id)?.(v), callbacks: cbs,
    convertFileSrc: (p) => "/__file?p=" + encodeURIComponent(p),
    invoke: (cmd, args = {}) => new Promise((ok, no) => { const id = n++; waits.set(id, [ok, no]); void send([id, cmd, args]); }),
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
  new EventSource("/__news").onmessage = (m) => { for (const x of JSON.parse(m.data)) {
    if (x.cb) { cbs.get(x.cb)?.(x.v); continue; }
    const w = waits.get(x.id); if (!w) continue; waits.delete(x.id);
    if ("e" in x) w[1](x.e); else w[0](x.raw !== undefined ? Uint8Array.from(atob(x.raw), (c) => c.charCodeAt(0)).buffer : x.v ?? null); } };
})();`;
const KIND = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".wasm": "application/wasm", ".json": "application/json", ".png": "image/png", ".woff2": "font/woff2" };

async function client(name, i) {
  const dir = `${X}/${name}`, port = 9222 + i, wdp = 4481 + i, web = 4491 + i, display = `:${91 + i}`;
  fs.mkdirSync(`${dir}/home`, { recursive: true });
  go(dir, process.env.XVFB || "Xvfb", [display, "-screen", "0", "1600x1000x24", "-nolisten", "tcp"], {}, "xvfb.out"); await wait(1500);
  const env = { DISPLAY: display, WAYLAND_DISPLAY: "", GDK_BACKEND: "x11", FARDER_DATA: dir, HOME: `${dir}/home`, XDG_RUNTIME_DIR: `${dir}/home`, XDG_DATA_HOME: `${dir}/home/s`, TAURI_WEBVIEW_AUTOMATION: "true", TAURI_AUTOMATION: "true",
    FARDER_TEST_MONITOR: "only", FARDER_AUDIO_BACKEND: "mock", FARDER_MOCK_AUDIO_FILE: process.env.MIC ? `${process.env.MIC}-${name}.wav` : "", LIBGL_ALWAYS_SOFTWARE: "1", WEBKIT_DISABLE_DMABUF_RENDERER: "1", PULSE_SERVER: "none", FARDER_TEST_SERVICES: "http://127.0.0.1:47991" };
  go(dir, "dbus-run-session", ["--", process.env.WEBDRIVER || "WebKitWebDriver", `--port=${wdp}`], env, "app.out"); await wait(1000);
  const wd = async (m, p, b) => { const r = await fetch(`http://127.0.0.1:${wdp}${p}`, { method: m, body: b && JSON.stringify(b) }), j = await r.json(); if (!r.ok) throw new Error(`${name}: ${JSON.stringify(j.value).slice(0, 300)}`); return j.value; };
  const ses = "/session/" + (await wd("POST", "/session", { capabilities: { alwaysMatch: { "webkitgtk:browserOptions": { binary: process.env.FARDER_BIN, args: [] } } } })).sessionId;
  const js = (script, ...args) => wd("POST", `${ses}/execute/sync`, { script, args });
  // Its own interface goes away, or there would be two at once. Again for every new page in Chromium: the app forgets a page's listeners then.
  let ready = Promise.resolve(), n = 0;
  const empty = () => (ready = ready.then(async () => {
    const want = `bridge.html?${++n}`; await js(`location.href = "/${want}"`);
    for (let t = 0; !(await js(`return !!window.__TAURI_INTERNALS__ && document.title === "bridge" && location.search === "?${n}"`).catch(() => false)); t++) { if (t > 60) throw new Error(`${name}: no bridge page in the app`); await wait(100); }
  }));

  let todo = [], news = null, held = [];
  http.createServer(async (q, r) => {
    const u = new URL(q.url, "http://x");
    if (u.pathname.startsWith("/__do/")) { let b = ""; q.on("data", (d) => (b += d)).on("end", () => { todo.push(JSON.parse(b)); r.end(); }); return; }
    if (u.pathname === "/__news") { r.writeHead(200, { "Content-Type": "text/event-stream" }); news = r; for (const h of held.splice(0)) r.write(h); return; }
    // Only what the app itself may show, its own data.
    const want = u.pathname === "/__file" ? path.resolve(u.searchParams.get("p")) : path.join(DIST, path.normalize(u.pathname));
    const ok = u.pathname !== "/__file" || want.startsWith(dir + "/"), file = ok && fs.existsSync(want) && fs.statSync(want).isFile() ? want : u.pathname === "/" ? `${DIST}/index.html` : null;
    if (!file) { r.writeHead(404); r.end(); return; }
    if (file.endsWith("index.html")) { todo = []; held = []; news = null; await empty(); }
    r.writeHead(200, { "Content-Type": KIND[path.extname(file)] ?? "application/octet-stream", "Cache-Control": "no-store" });
    r.end(file.endsWith("index.html") ? fs.readFileSync(file, "utf8").replace("<head>", `<head><script>${SHIM}</script>`) : fs.readFileSync(file));
  }).listen(web, "127.0.0.1");
  void (async () => { for (;;) { try { await ready; const out = await js(PUMP, todo.splice(0)); if (out !== "[]") { const m = `data: ${out}\n\n`; if (news) news.write(m); else held.push(m); } } catch (e) { console.log("LOST", e.message); process.exit(1); } await wait(todo.length ? 0 : 25); } })();
  const br = await chromium.launchPersistentContext(`${dir}/chromium`, { viewport: { width: 1280, height: 800 }, executablePath: process.env.CHROMIUM, args: [`--remote-debugging-port=${port}`, "--use-fake-device-for-media-stream"] });
  await br.pages()[0].goto(`http://127.0.0.1:${web}/`);
}
await client("a", 0); await client("b", 1); console.log("READY");

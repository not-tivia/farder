// What linux-app.mjs and linux-wayland.mjs share: the real app on an invisible desktop, steered through WebKitWebDriver.
import { spawn, execFileSync, execSync } from "node:child_process"; import fs from "node:fs";
export const { APP, OUT } = process.env, wait = (ms) => new Promise((r) => setTimeout(r, ms)), kids = [];
process.on("exit", () => { for (const k of kids) try { process.kill(-k.pid); } catch { /* gone */ } });
export const go = (log, c, a, env = {}) => { const o = fs.openSync(`${OUT}/${log}`, "w"), k = spawn(c, a, { env: { ...process.env, ...env }, detached: true, stdio: ["ignore", o, o] }); kids.push(k); return k; };
export const stop = (k) => { try { process.kill(-k.pid); } catch { /* gone */ } };
let failed = 0, passed = 0;
export const count = () => ({ failed, passed });
export const check = async (name, f) => { try { const r = await f(); passed++; console.log("PASS", name, r ? ` -- ${r}` : ""); return true; } catch (e) { failed++; console.log("FAIL", name, " --", String(e.message ?? e).slice(0, 400)); return false; } };
export const must = (ok, say) => { if (!ok) throw new Error(typeof say === "string" ? say : JSON.stringify(say)); };

// ---- a sound system for each, with a loudspeaker and a microphone -------------------------------------------------------------------------
fs.mkdirSync("/tmp/run", { recursive: true, mode: 0o700 }); process.env.XDG_RUNTIME_DIR = "/tmp/run";
export const soundOf = (name) => ({ PULSE_SERVER: `unix:/tmp/run/pulse-${name.slice(-1)}`, XDG_RUNTIME_DIR: `/tmp/run/${name.slice(-1)}` });
export async function sound(...names) {
  for (const n of names) {
    fs.mkdirSync(`/tmp/run/${n}`, { recursive: true, mode: 0o700 }); fs.rmSync(`/tmp/run/pulse-${n}`, { force: true });
    go(`pulse-${n}.out`, "pulseaudio", ["-n", "--exit-idle-time=-1", "--disallow-exit", "-L", `module-native-protocol-unix socket=/tmp/run/pulse-${n} auth-anonymous=1`, ...["speak", "mic"].flatMap((x) => ["-L", `module-null-sink sink_name=${x}${n} rate=48000`])], { ...soundOf(n), PULSE_SERVER: "" });
  }
  await wait(2000);
}
export const tone = (hz, sink, name = "tone") => { const f = `/tmp/${name}${hz}.wav`; if (!fs.existsSync(f)) execFileSync("sox", ["-n", "-r", "48000", "-c", "2", f, "synth", "120", "sine", String(hz), "vol", "0.3"]); return go(`play-${hz}.out`, "paplay", [`--device=${sink}`, f], soundOf(sink)); };
/** How strong each of these tones is on a loudspeaker now. */
export const ears = (sink, ...hz) => {
  try { execSync(`timeout 2 parec --device=${sink}.monitor --rate=48000 --channels=1 --format=s16le > /tmp/ear.raw`, { env: { ...process.env, ...soundOf(sink) } }); } catch { /* the time is up */ }
  const b = fs.readFileSync("/tmp/ear.raw"), n = Math.min(b.length >> 1, 48000), from = (b.length >> 1) - n;
  return hz.map((f) => { let s = 0, c = 0; for (let i = 0; i < n; i++) { const v = b.readInt16LE((from + i) * 2) / 32768, a = 2 * Math.PI * f * i / 48000; s += v * Math.sin(a); c += v * Math.cos(a); } return Math.round(Math.hypot(s, c) * 2 / n * 1000); });
};

// ---- the two apps ----------------------------------------------------------------------------------------------------------------------
export class App {
  constructor(name, i) { this.name = name; this.i = i; this.display = `:${71 + i}`; this.dir = `${OUT}/${name}`; }
  async start(size = "1600x1000") {
    fs.mkdirSync(`${this.dir}/home`, { recursive: true });
    go(`${this.name}-x.out`, "Xvfb", [this.display, "-screen", "0", `${size}x24`, "-nolisten", "tcp"]); await wait(1000);
    go(`${this.name}-wm.out`, "openbox", [], { DISPLAY: this.display }); await wait(500);
    this.env = { ...soundOf(this.name), DISPLAY: this.display, HOME: `${this.dir}/home`, PULSE_SINK: `speak${this.name}`, PULSE_SOURCE: `mic${this.name}.monitor`, LIBGL_ALWAYS_SOFTWARE: "1" };
    const env = { ...this.env, FARDER_DATA: `${this.dir}/data`, TAURI_WEBVIEW_AUTOMATION: "true", TAURI_AUTOMATION: "true", ...this.more, ...JSON.parse(process.env.EXTRA || "{}") };
    this.port = 4471 + this.i;
    go(`${this.name}-app.out`, "dbus-run-session", ["--", "sh", "-c", `echo $DBUS_SESSION_BUS_ADDRESS > ${this.dir}/bus; exec WebKitWebDriver --port=${this.port}`], env); await wait(1000);
    this.env.DBUS_SESSION_BUS_ADDRESS = fs.readFileSync(`${this.dir}/bus`, "utf8").trim();
    this.ses = "/session/" + (await this.wd("POST", "/session", { capabilities: { alwaysMatch: { "webkitgtk:browserOptions": { binary: APP, args: [] } } } })).sessionId;
    await this.wd("POST", `${this.ses}/timeouts`, { script: 60000 });
  }
  async wd(m, p, b) { const r = await fetch(`http://127.0.0.1:${this.port}${p}`, { method: m, body: b && JSON.stringify(b) }), j = await r.json(); if (!r.ok) throw new Error(`${this.name}: ${JSON.stringify(j.value).slice(0, 300)}`); return j.value; }
  js(script, ...args) { return this.wd("POST", `${this.ses}/execute/sync`, { script, args }); }
  async call(cmd, args = {}) {
    const r = await this.wd("POST", `${this.ses}/execute/async`, { script: "const d = arguments[2]; window.__TAURI_INTERNALS__.invoke(arguments[0], arguments[1]).then((v) => d({ v }), (e) => d({ e: String(e) }));", args: [cmd, args] });
    if ("e" in r) throw new Error(`${cmd}: ${r.e}`); return r.v;
  }
  /** `x`: an XPath. The mouse of the browser clicks it, so it has to be really there. */
  async find(x, ms = 20000) { for (const end = Date.now() + ms; ;) { const all = await this.wd("POST", `${this.ses}/elements`, { using: "xpath", value: x }); for (const e of all) { const id = Object.values(e)[0]; if (await this.wd("GET", `${this.ses}/element/${id}/displayed`).catch(() => false)) return id; } if (Date.now() > end) throw new Error(`${this.name} does not show ${x}`); await wait(200); } }
  async click(x, ms) { for (let t = 0; ; t++) { try { return await this.wd("POST", `${this.ses}/element/${await this.find(x, ms)}/click`, {}); } catch (e) {
    // The driver of Ubuntu 22.04 (its WebKit is in the AppImage too) cannot find the middle of something on an enlarged page. The thing was there and visible.
    if (t > 1 && /not interactable/.test(e.message)) return this.js("document.evaluate(arguments[0], document, null, 7, null).snapshotItem(0).click()", x);
    if (t > 3) throw e; await wait(500); } } }
  async type(x, text, ms) { return this.wd("POST", `${this.ses}/element/${await this.find(x, ms)}/value`, { text }); }
  async keys(text) { await this.wd("POST", `${this.ses}/actions`, { actions: [{ type: "key", id: "k", actions: [...text].flatMap((value) => [{ type: "keyDown", value }, { type: "keyUp", value }]) }] }); }
  async sees(text, ms) { await this.find(`//*[contains(text(), "${text}")]`, ms); }
  async shot(n) { fs.writeFileSync(`${OUT}/${this.name}-${n}.png`, Buffer.from(await this.wd("GET", `${this.ses}/screenshot`), "base64")); }
  /** The whole desktop, with whatever windows are on it. */
  desktop(n) { execSync(`import -window root ${OUT}/${this.name}-${n}.png`, { env: { ...process.env, ...this.env } }); }
  x(c, ...a) { return execFileSync(c, a, { env: { ...process.env, ...this.env } }).toString().trim(); }
  run(log, c, a) { return go(log, c, a, this.env); }
}
export const text = (t) => `//*[normalize-space(text())="${t}"]`, button = (t) => `//button[contains(normalize-space(.), "${t}")]`;
export const person = async (c, name) => {
  await c.sees("Create identity", 60000);
  for (const n of [0, 1]) { await c.js(`document.querySelectorAll('input[aria-label="PIN entry"]')[${n}].focus()`); await c.keys("1234"); }
  await c.click(button("saved it"), 120000); await c.type('//input[@placeholder="Display name"]', name); await c.click(button("Continue")); await c.sees("Create a Server", 60000);
};
export const skip = async (c) => { await c.click(button("Skip"), 5000).catch(() => {}); };

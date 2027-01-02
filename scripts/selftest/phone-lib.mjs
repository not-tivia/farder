// The real Android app in an emulator, touched like a phone: the page is only read (Chrome's debugging line, debug builds only); fingers and
// keys go through `adb`. PHONE_CDP: http address of that line. ADB: the words before an adb command (e.g. "ssh host docker exec box adb").
import { execFileSync } from "node:child_process"; import fs from "node:fs";
const CDP = process.env.PHONE_CDP || "http://127.0.0.1:9333", ADB = (process.env.ADB || "adb").split(" "), OUT = process.env.OUT || ".";
export const wait = (ms) => new Promise((r) => setTimeout(r, ms));
export const adb = (...a) => execFileSync(ADB[0], [...ADB.slice(1), ...a.map(String)], { maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "pipe"] });
let ws, n = 0, top = 0; const open = new Map();
export async function connect() {
  const page = (await (await fetch(`${CDP}/json/list`)).json()).find((x) => x.type === "page"); top = JSON.parse(page.description || "{}").screenY ?? 0;
  ws = new WebSocket(page.webSocketDebuggerUrl); await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = no; });
  ws.onmessage = (m) => { const d = JSON.parse(m.data); open.get(d.id)?.(d); open.delete(d.id); };
}
const send = (method, params = {}) => new Promise((ok) => { const id = ++n; open.set(id, ok); ws.send(JSON.stringify({ id, method, params })); });
/** Runs JS in the page; may be the body of an async function. */
export async function js(body, ...args) {
  const r = await send("Runtime.evaluate", { expression: `(async (...a) => { ${body} })(...${JSON.stringify(args)})`, awaitPromise: true, returnByValue: true });
  const x = r.result?.exceptionDetails; if (x) throw new Error(x.exception?.description ?? x.exception?.value ?? x.text); return r.result?.result?.value;
}
export const call = (cmd, args = {}) => js("return window.__TAURI_INTERNALS__.invoke(a[0], a[1]);", cmd, args);
// `s`: CSS, or an XPath when it starts with "/" or "(". What can be seen, and whose middle a finger would really hit, or it is not found.
const FIND = `const all = /^[(\\/]/.test(a[0]) ? (() => { const r = document.evaluate(a[0], document, null, 7, null); return Array.from({ length: r.snapshotLength }, (_, i) => r.snapshotItem(i)); })() : [...document.querySelectorAll(a[0])];
  const seen = all.filter((e) => e.getClientRects().length && getComputedStyle(e).visibility !== "hidden"); `;
export async function find(s, ms = 15000) {
  for (const end = Date.now() + ms; ;) {
    const r = await js(FIND + `const e = seen[0]; if (!e) return null; e.scrollIntoView({ block: "nearest", inline: "nearest" }); const q = e.getBoundingClientRect(), x = q.x + q.width / 2, y = q.y + q.height / 2, h = document.elementFromPoint(x, y);
      return { x: x * devicePixelRatio, y: y * devicePixelRatio, w: q.width, h: q.height, hit: !!h && (e.contains(h) || h.contains(e)), over: h?.className?.toString().slice(0, 80) };`, s);
    if (r?.hit) return { ...r, x: Math.round(r.x), y: Math.round(r.y + top) };
    if (Date.now() > end) throw new Error(r ? `${s} lies under ${r.over}` : `the phone does not show ${s}`); await wait(250);
  }
}
export const has = (s) => js(FIND + "return seen.length;", s);
export const tap = async (s, ms) => { const q = await find(s, ms); adb("shell", "input", "tap", q.x, q.y); await wait(500); return q; };
export const hold = async (s, ms = 900) => { const q = await find(s); adb("shell", "input", "swipe", q.x, q.y, q.x, q.y, ms); await wait(500); };
export const swipe = async (x1, y1, x2, y2, ms = 250) => { adb("shell", "input", "swipe", x1, y1, x2, y2, ms); await wait(600); };
export const type = async (t) => { adb("shell", "input", "text", `'${t.replace(/ /g, "%s")}'`); await wait(500); };
export const press = async (k) => { adb("shell", "input", "keyevent", k); await wait(600); };
export const shot = (name) => fs.writeFileSync(`${OUT}/${name}.png`, adb("exec-out", "screencap", "-p"));
export const sees = (t, ms) => find(`//*[text()[contains(., "${t}")]]`, ms);
export const button = (t) => `//button[contains(normalize-space(.), "${t}")]`;
/** Puts the keyboard away, if there is one: without it Back would do something else. */
// Not at once: it may be on its way out by itself, and then Back would leave the app.
export const keysAway = async () => { await wait(1200); if (/mInputShown=true/.test(String(adb("shell", "dumpsys", "input_method")))) await press("KEYCODE_BACK"); };
/** Something of the phone itself, not of the page: its questions and its notifications. By the words on it, or a part of its description. */
export async function phoneFind(words, ms = 15000) {
  for (const end = Date.now() + ms; ;) {
    let xml = ""; try { adb("shell", "uiautomator", "dump", "/sdcard/u.xml"); xml = String(adb("shell", "cat", "/sdcard/u.xml")); } catch { /* it moves: again */ }
    const node = (xml.match(/<node [^>]*>/g) ?? []).find((x) => { const of = (k) => x.match(new RegExp(` ${k}="([^"]*)"`))?.[1] ?? ""; return words instanceof RegExp ? words.test(of("text")) || words.test(of("content-desc")) || words.test(of("resource-id")) : of("text") === words; });
    const b = node?.match(/bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"/)?.slice(1).map(Number); if (b) return { x: (b[0] + b[2]) >> 1, y: (b[1] + b[3]) >> 1 };
    if (Date.now() > end) throw new Error(`the phone itself does not show ${words}`); await wait(500);
  }
}
export const phoneTap = async (words, ms) => { const q = await phoneFind(words, ms); adb("shell", "input", "tap", q.x, q.y); await wait(800); };

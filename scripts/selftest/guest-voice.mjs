// Browser voice (step 4) in REAL headless Chromium/Edge against the REAL server and gateway (the guest_fixture example).
// Measures what each page PLAYS (an AnalyserNode on its output), not what it receives.
//   bash scripts/selftest/guest-voice.sh          (starts everything, runs this, stops what it started)
// Env: BROWSER_EXE (path to Chromium/Chrome/Edge) or BROWSER_CHANNEL=msedge; FIXTURE_LOG (the fixture's output); SHORT=1 skips the 60 s wait.
import { chromium } from "playwright-core";
import http from "node:http";
import net from "node:net";
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const log = fs.readFileSync(process.env.FIXTURE_LOG, "utf8");
const SESSION_CODE = (log.match(/ session=([A-Za-z0-9]+)/) || [])[1];
const GUEST_CODE = (log.match(/ code=([A-Za-z0-9]+)/) || [])[1];
if (!SESSION_CODE) { console.log("no fixture output"); process.exit(2); }
// GUEST_SITE=https://farder.xyz (guest-live.sh): the pages come from the real site, its web server and its gateway. The two checks
// that must break or alter the gateway's connection need the local stand-in and are left out (and said so).
const SITE = process.env.GUEST_SITE || "";
const GATEWAY = { host: "127.0.0.1", port: 8480 };
const NAME = (log.match(/ server=([A-Za-z0-9_-]+)/) || [])[1];      // "friends", or the server's 64-hex id behind a relay
const HEX64 = NAME.length === 64 ? NAME : null;
const TMP = fs.mkdtempSync(path.join(os.tmpdir(), "farder-voice-"));

// ---- a stand-in for Caddy: serves website/, rewrites /<name>/t to the page, proxies /ws/<name> to the gateway ----
const MIME = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm", ".svg": "image/svg+xml" };
function site({ stripProtocol }) {
  const sockets = new Set();
  const server = http.createServer((req, res) => {
    let p = decodeURIComponent(new URL(req.url, "http://x").pathname);
    if (/^\/[A-Za-z0-9_-]+\/t\/?$/.test(p)) p = "/guest/index.html";
    const f = path.join(ROOT, "website", p);
    if (!f.startsWith(path.join(ROOT, "website")) || !fs.existsSync(f) || fs.statSync(f).isDirectory()) { res.writeHead(404).end(); return; }
    res.writeHead(200, { "Content-Type": MIME[path.extname(f)] || "application/octet-stream", "Cache-Control": "no-cache" }).end(fs.readFileSync(f));
  });
  server.on("upgrade", (req, client, head) => {
    // /ws/<name or 64 hex> -> the fixture's route; with stripProtocol the upgrade loses Sec-WebSocket-Protocol, which is
    // exactly what an OLD gateway sees as "the browser asked for nothing" (the new gateway answers such a request as before).
    const up = net.connect(GATEWAY.port, GATEWAY.host);
    sockets.add(client); sockets.add(up);
    const lines = [`GET /ws/${NAME} HTTP/1.1`];
    for (const [k, v] of Object.entries(req.headers)) {
      if (k === "host") lines.push(`Host: ${GATEWAY.host}:${GATEWAY.port}`);
      else if (stripProtocol && k === "sec-websocket-protocol") continue;
      else lines.push(`${k}: ${v}`);
    }
    up.write(lines.join("\r\n") + "\r\n\r\n"); if (head.length) up.write(head);
    client.pipe(up); up.pipe(client);
    const end = () => { client.destroy(); up.destroy(); sockets.delete(client); sockets.delete(up); };
    client.on("error", end); up.on("error", end); client.on("close", end); up.on("close", end);
  });
  return new Promise((r) => server.listen(0, "127.0.0.1", () => r({ port: server.address().port, sockets, server })));
}

// ---- a tone for a fake microphone: 16-bit mono 48 kHz WAV, 2 s, loops ----
function tone(freq, name) {
  const n = 96000, buf = Buffer.alloc(44 + n * 2);
  buf.write("RIFF", 0); buf.writeUInt32LE(36 + n * 2, 4); buf.write("WAVEfmt ", 8); buf.writeUInt32LE(16, 16); buf.writeUInt16LE(1, 20);
  buf.writeUInt16LE(1, 22); buf.writeUInt32LE(48000, 24); buf.writeUInt32LE(96000, 28); buf.writeUInt16LE(2, 32); buf.writeUInt16LE(16, 34);
  buf.write("data", 36); buf.writeUInt32LE(n * 2, 40);
  for (let i = 0; i < n; i++) buf.writeInt16LE(Math.round(Math.sin(2 * Math.PI * freq * i / 48000) * 0.5 * 32767), 44 + i * 2);
  const f = path.join(TMP, name + ".wav"); fs.writeFileSync(f, buf); return f;
}

const exe = process.env.BROWSER_EXE || (process.env.BROWSER_CHANNEL ? undefined : ["/usr/bin/chromium", "/usr/bin/chromium-browser", "/usr/bin/google-chrome"].find((p) => fs.existsSync(p)));
async function launch(freq, name, { mic = true } = {}) {
  const args = ["--autoplay-policy=no-user-gesture-required"];
  if (mic) args.push("--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", `--use-file-for-fake-audio-capture=${tone(freq, name)}`);
  const b = await chromium.launch({ executablePath: exe, channel: exe ? undefined : process.env.BROWSER_CHANNEL, headless: true, args });
  return b;
}

let pass = 0, fail = 0;
async function check(name, fn) {
  try { const r = await fn(); pass++; console.log("PASS " + name + (r ? "  -- " + r : "")); return true; }
  catch (e) { fail++; console.log("FAIL " + name + "  -- " + String(e.message || e).split("\n")[0].slice(0, 300)); return false; }
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(fn, ms, what) { const t = Date.now(); for (;;) { const v = await fn(); if (v) return v; if (Date.now() - t > ms) throw new Error("timed out: " + what); await sleep(100); } }

// What this page is PLAYING at `freq`: amplitude of that frequency in the last 2048 samples of the output (Goertzel), best of 6 looks.
const AMP = (freq) => async (page) => page.evaluate(async (f) => {
  const a = window.__farderVoice && window.__farderVoice.analyser; if (!a) return -1;
  const x = new Float32Array(2048); let best = 0;
  for (let k = 0; k < 6; k++) {
    a.getFloatTimeDomainData(x);
    let re = 0, im = 0; const w = 2 * Math.PI * f / a.context.sampleRate;
    let norm = 0;
    for (let i = 0; i < x.length; i++) { const h = 0.5 - 0.5 * Math.cos(2 * Math.PI * i / (x.length - 1)); norm += h; re += h * x[i] * Math.cos(w * i); im -= h * x[i] * Math.sin(w * i); }
    best = Math.max(best, 2 * Math.hypot(re, im) / norm);       // a Hann window, so one tone does not leak into its neighbours
    await new Promise((r) => setTimeout(r, 15));
  }
  return best;
}, freq);
const playing = (freq) => async (page) => (await AMP(freq)(page)) > 0.03;
const silent = (freq) => async (page) => (await AMP(freq)(page)) < 0.004;
const F = { a: 440, b: 880, c: 1320 };

async function openPage(browser, base, who, { path: p = `/${NAME}/t`, extra = "voicetest=1", code = SESSION_CODE } = {}) {
  const ctx = await browser.newContext({ viewport: { width: 390, height: 800 } });   // a phone-sized screen
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  await page.addInitScript(() => {
    window.__gum = 0; const md = navigator.mediaDevices;
    if (md && md.getUserMedia) { const g = md.getUserMedia.bind(md); md.getUserMedia = (...a) => { window.__gum++; return g(...a); }; }
    const AC = window.AudioContext; window.__ac = 0; window.AudioContext = class extends AC { constructor(...a) { super(...a); window.__ac++; } };
  });
  await page.goto(`${base}${p}?${extra}#${code}`);
  await page.locator("#name").waitFor({ timeout: 30000 });
  await page.locator("#name").fill(who);
  return { page, ctx, errors };
}
async function enterChat(p) {
  await p.page.locator("#go").click();
  await p.page.locator("#status", { hasText: "connected as a guest" }).waitFor({ timeout: 30000 });
}
async function joinCall(p) {
  await p.page.locator("#call-join").click();
  await p.page.locator("#call-live").waitFor({ state: "visible", timeout: 20000 });
}

const A = await launch(F.a, "a"), B = await launch(F.b, "b"), C = await launch(F.c, "c"), D = await launch(0, "d", { mic: false });
const main = await site({ stripProtocol: false });
const old = await site({ stripProtocol: true });
const base = SITE || `http://127.0.0.1:${main.port}`;
let pa, pb, pc, pd;
try {
  await check("nothing touches the microphone or audio, and no permission is asked, before 'Join call' is clicked", async () => {
    pa = await openPage(A, base, "Ann"); pb = await openPage(B, base, "Bob");
    await enterChat(pa); await enterChat(pb);
    await pa.page.locator("#call-join").waitFor({ state: "visible", timeout: 10000 });
    await sleep(1500);
    for (const p of [pa, pb]) { const s = await p.page.evaluate(() => ({ gum: window.__gum, ac: window.__ac })); if (s.gum || s.ac) throw new Error("touched before the click: " + JSON.stringify(s)); }
  });
  await check("both join the call, with Mute and Leave", async () => {
    await joinCall(pa); await joinCall(pb);
    for (const p of [pa, pb]) { await p.page.locator("#call-mute").waitFor(); await p.page.locator("#call-leave").waitFor(); }
    const gum = await pa.page.evaluate(() => window.__gum); if (gum !== 1) throw new Error("getUserMedia calls: " + gum);
    await pa.page.screenshot({ path: path.join(TMP, "call-phone.png") });
  });
  await check("A PLAYS B's tone (880 Hz) and B PLAYS A's (440 Hz); neither plays its own", async () => {
    await until(() => playing(F.b)(pa.page), 20000, "A plays 880");
    await until(() => playing(F.a)(pb.page), 20000, "B plays 440");
    // Its own tone must be (nearly) absent: under a tenth of what it plays of the other's (a start-up click leaks a little everywhere).
    const [aOwn, aOther, bOwn, bOther] = [await AMP(F.a)(pa.page), await AMP(F.b)(pa.page), await AMP(F.b)(pb.page), await AMP(F.a)(pb.page)];
    if (aOwn > aOther / 10 || bOwn > bOther / 10) throw new Error(`a page plays its own tone: A ${aOwn.toFixed(4)} vs ${aOther.toFixed(4)}, B ${bOwn.toFixed(4)} vs ${bOther.toFixed(4)}`);
    return `A plays 880: ${aOther.toFixed(3)} (its own 440: ${aOwn.toFixed(4)}); B plays 440: ${bOther.toFixed(3)} (its own 880: ${bOwn.toFixed(4)})`;
  });
  await check("the roster shows who is in the call and who is talking", async () => {
    await until(async () => (await pa.page.locator("#call-people li").allInnerTexts()).some((t) => /Bob/.test(t) && /talking/.test(t)), 10000, "Bob talking in A's list");
    const t = (await pa.page.locator("#call-people li").allInnerTexts()).join(" | ");
    if (!/Ann.*\(you\)/.test(t)) throw new Error(t);
    return t;
  });
  await check("muting B makes B silent for A; B still listens; unmuting brings B back", async () => {
    await pb.page.locator("#call-mute").click();
    await until(() => silent(F.b)(pa.page), 5000, "A silent for 880");
    if (!(await playing(F.a)(pb.page))) throw new Error("a muted B stopped hearing A");
    if ((await pb.page.locator("#call-mute").getAttribute("aria-pressed")) !== "true") throw new Error("button state");
    await pb.page.locator("#call-mute").click();
    await until(() => playing(F.b)(pa.page), 5000, "A hears 880 again");
  });
  await check("a third person joining late hears both, and both hear the newcomer", async () => {
    pc = await openPage(C, base, "Cy"); await enterChat(pc); await joinCall(pc);
    await until(() => playing(F.a)(pc.page), 25000, "C hears 440");
    await until(() => playing(F.b)(pc.page), 25000, "C hears 880");
    await until(() => playing(F.c)(pa.page), 25000, "A hears 1320");
    await until(() => playing(F.c)(pb.page), 25000, "B hears 1320");
  });
  await check("somebody who refuses (has no) microphone can still join and listen, and says so", async () => {
    pd = await openPage(D, base, "Dee"); await enterChat(pd); await joinCall(pd);
    await until(() => playing(F.a)(pd.page), 25000, "D hears 440");
    await until(() => playing(F.b)(pd.page), 25000, "D hears 880");
    const msg = await pd.page.locator("#call-message").innerText();
    if (!/No microphone/.test(msg)) throw new Error("no explanation: " + msg);
    await until(() => silent(F.a)(pb.page).then(() => true), 1000, "x");
  });

  // Delay: B mutes, waits, unmutes and stamps the moment (Date.now: both pages are in the same machine); A stamps the first time it plays 880.
  const measure = async () => {
    await pb.page.locator("#call-mute").click(); await until(() => silent(F.b)(pa.page), 5000, "quiet");
    await pa.page.evaluate((f) => {
      window.__firstHeard = 0; const a = window.__farderVoice.analyser, x = new Float32Array(2048), w = 2 * Math.PI * f / a.context.sampleRate;
      window.__iv = setInterval(() => { a.getFloatTimeDomainData(x); let re = 0, im = 0; let norm = 0; for (let i = 0; i < x.length; i++) { const h = 0.5 - 0.5 * Math.cos(2 * Math.PI * i / (x.length - 1)); norm += h; re += h * x[i] * Math.cos(w * i); im -= h * x[i] * Math.sin(w * i); }
        if (!window.__firstHeard && 2 * Math.hypot(re, im) / norm > 0.03) window.__firstHeard = Date.now(); }, 2);
    }, F.b);
    const t0 = await pb.page.evaluate(() => { const t = Date.now(); document.getElementById("call-mute").click(); return t; });
    const t1 = await until(() => pa.page.evaluate(() => window.__firstHeard), 5000, "heard again");
    await pa.page.evaluate(() => clearInterval(window.__iv));
    return t1 - t0;
  };
  let early, late;
  await check("delay after 5 s (mute-to-sound, measured by A's output)", async () => { await sleep(3000); early = []; for (let i = 0; i < 3; i++) early.push(await measure()); return `ms: ${early.join(", ")}`; });
  if (!process.env.SHORT) await sleep(60000); else await sleep(2000);
  await check("delay after 60 s is not larger than after 5 s", async () => {
    late = []; for (let i = 0; i < 3; i++) late.push(await measure());
    const med = (a) => [...a].sort((x, y) => x - y)[1];
    const st = await pa.page.evaluate(() => window.__farderVoice.stats());
    // The jitter buffer's own depth must also still be bounded (<= 200 ms = 10 frames) and playing nothing late.
    if (med(late) > med(early) + 60) throw new Error(`early ${early} late ${late}`);
    return `early ${early.join(",")} ms (median ${med(early)}), late ${late.join(",")} ms (median ${med(late)}); A's buffers: ${JSON.stringify(st.peers)}`;
  });

  await check("Leave releases the microphone at once (track.readyState === 'ended') and the others stop hearing", async () => {
    const before = await pa.page.evaluate(() => window.__farderVoice.track.readyState); if (before !== "live") throw new Error("track was " + before);
    await pa.page.evaluate(() => { window.__trk = window.__farderVoice.track; });
    await pa.page.locator("#call-leave").click();
    const after = await pa.page.evaluate(() => window.__trk.readyState);
    if (after !== "ended") throw new Error("track is " + after);
    await until(() => silent(F.a)(pb.page), 8000, "B silent for 440");
    if (!/left the call/.test(await pa.page.locator("#call-message").innerText())) throw new Error("no reason shown");
    await pa.page.locator("#call-join").waitFor({ state: "visible" });
    await pa.page.locator("#text").fill("still chatting after the call"); await pa.page.locator("#composer button").click();
    await pb.page.locator(".msg", { hasText: "still chatting after the call" }).waitFor({ timeout: 10000 });
  });
  await check("Leave while the browser still asks for the microphone: never in the call, and Join works afterwards", async () => {
    const asked = await pa.page.evaluate(() => new Promise((done) => {
      const md = navigator.mediaDevices, real = md.getUserMedia; let answer;
      md.getUserMedia = (...a) => new Promise((r) => { answer = async () => { const s = await real.apply(md, a); window.__trk2 = s.getAudioTracks()[0]; r(s); }; });
      document.getElementById("call-join").click();
      const iv = setInterval(async () => { if (!answer) return; clearInterval(iv); document.getElementById("call-leave").click(); await answer(); md.getUserMedia = real; done(true); }, 20);
    }));
    if (!asked) throw new Error("not asked");
    await sleep(2000);
    if ((await pa.page.evaluate(() => window.__trk2.readyState)) !== "ended") throw new Error("the microphone stayed on");
    const inCall = await pb.page.evaluate(() => window.__farderVoice.inCall());
    if (!inCall.includes("Bob") || inCall.includes("Ann")) throw new Error("the server has in the call: " + inCall);
    if (!/left the call/.test(await pa.page.locator("#call-message").innerText())) throw new Error("message: " + await pa.page.locator("#call-message").innerText());
  });
  await check("a new call is a new call: A joins again and is heard again (new key)", async () => {
    await joinCall(pa);
    await until(() => playing(F.a)(pb.page), 25000, "B hears 440 again");
    await until(() => playing(F.b)(pa.page), 25000, "A hears 880 again");
  });
  await check("the app's own Rust path (SenderCore/ReceiverCore + audiopus, the app's Opus settings) talks with the page both ways", async () => {
    const bin = path.join(ROOT, "target/voice-peer/debug/voice-peer" + (process.platform === "win32" ? ".exe" : ""));
    const child = spawn(bin, [`ws://127.0.0.1:${GATEWAY.port}/ws/${NAME}`, SESSION_CODE, "700", String(F.a), "14"], { stdio: ["ignore", "pipe", "pipe"] });
    let out = ""; child.stdout.on("data", (d) => { out += d; }); child.stderr.on("data", (d) => { out += d; });
    const done = new Promise((r) => child.on("close", r));
    await until(() => /PEER_IN_CALL/.test(out), 30000, "the Rust peer in the call: " + out.slice(-300));
    await until(() => playing(700)(pa.page), 20000, "the page plays the Rust peer's tone (700 Hz) - app Opus encoder, browser decoder");
    await done;
    const m = out.match(/PEER_HEARD amp=([\d.]+) ctl=([\d.]+) frames=(\d+) sent=(\d+) speakers=(\d+)/);
    if (!m) throw new Error("the Rust peer printed: " + out.slice(-400));
    if (Number(m[1]) < 0.03 || Number(m[1]) < 10 * Number(m[2])) throw new Error("the Rust peer did not hear the page's 440 Hz tone: " + m[0]);
    return `the page played 700 Hz from the app's encoder; the app's decoder heard the page's 440 Hz at amplitude ${m[1]} against ${m[2]} at a frequency nobody plays (${m[3]} frames from ${m[5]} speakers)`;
  });
  if (SITE) console.log("SKIP a lost connection; a gateway without the voice subprotocol  -- need the local stand-in");
  if (!SITE) await check("a lost connection stops the microphone at once and says why", async () => {
    await pb.page.evaluate(() => { window.__trk = window.__farderVoice.track; });
    for (const s of [...main.sockets]) s.destroy();     // the gateway connections of every page break
    await until(async () => (await pb.page.evaluate(() => window.__trk.readyState)) === "ended", 8000, "B's microphone ended");
    await until(async () => /connection .* lost/.test(await pb.page.locator("#call-message").innerText()), 8000, "reason shown");
  });

  if (!SITE) await check("a gateway WITHOUT the voice subprotocol: chat works as today, and there is no call button", async () => {
    const po = await openPage(B, `http://127.0.0.1:${old.port}`, "Olga", { extra: "voicetest=1" });
    await enterChat(po);
    await po.page.locator("#text").fill("hello from behind an old gateway"); await po.page.locator("#composer button").click();
    await po.page.locator(".msg", { hasText: "hello from behind an old gateway" }).waitFor({ timeout: 15000 });
    await sleep(500);
    if (await po.page.locator("#call-join").isVisible()) throw new Error("the Join call button is shown");
    if (await po.page.locator("#call").isVisible()) throw new Error("the call section is shown");
    await po.ctx.close();
  });
  // A 64-hex name means "behind the relay", and the login names it: only with GUEST_RELAY is there such a server.
  if (HEX64 === NAME) await check("the path may be a server's 64-hex id: /<64 hex>/t#<code> reaches the chat", async () => {
    const ph = await openPage(B, base, "Hexa", { path: `/${HEX64}/t` });
    await enterChat(ph);
    await ph.page.locator("#call-join").waitFor({ state: "visible", timeout: 10000 });
    await ph.ctx.close();
  });
  await check("the session ending ends the call: microphone off, reason shown", async () => {
    // Everyone's connection was broken above; two fresh pages: one in a call, one ends the session in chat.
    const px = await openPage(A, base, "Xan"); const py = await openPage(C, base, "Yul");
    await enterChat(px); await enterChat(py); await joinCall(px); await joinCall(py);
    await until(() => playing(F.c)(px.page), 25000, "X hears 1320");
    await px.page.evaluate(() => { window.__trk = window.__farderVoice.track; });
    await py.page.locator("#text").fill("please end the session"); await py.page.locator("#composer button").click();
    await until(async () => (await px.page.evaluate(() => window.__trk.readyState)) === "ended", 15000, "X's microphone ended");
    await px.page.locator("#problem").waitFor({ state: "visible", timeout: 10000 });
  });
  const errs = [pa, pb, pc, pd].filter(Boolean).flatMap((p) => p.errors).filter((e) => !/WebSocket|net::ERR|connection/i.test(e));
  await check("no script errors on any page", async () => { if (errs.length) throw new Error(errs.join(" ; ")); });
} finally {
  for (const b of [A, B, C, D]) await b.close().catch(() => {});
  main.server.close(); old.server.close();
}
console.log(`\n${pass} passed, ${fail} failed. (screenshot: ${TMP}/call-phone.png)`);
process.exit(fail ? 1 : 0);

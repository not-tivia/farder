// Calls in the Android app, on an emulator (it WIPES Farder there). Started like phone-app.mjs, with a fresh phone-other.mjs. See docs/modules/phone.md.
// Frames are counted, not heard: the emulator's microphone is silent, so both sides send "always".
import { execSync } from "node:child_process"; import * as P from "./phone-lib.mjs";
const APP = "com.farder.app", PIN = 'input[aria-label="PIN entry"]', { wait } = P; let failed = 0, passed = 0;
const other = async (s) => { const r = await fetch(process.env.OTHER, { method: "POST", body: s }), v = await r.text(); if (!r.ok) throw new Error(`the other one: ${v}`); return JSON.parse(v); };
const must = (ok, say) => { if (!ok) throw new Error(typeof say === "string" ? say : JSON.stringify(say)); };
const check = async (name, f) => { try { const r = await f(); passed++; console.log("PASS", name, r ? ` -- ${r}` : ""); } catch (e) { failed++; console.log("FAIL", name, " --", String(e.message ?? e).slice(0, 400)); try { P.shot(`call-fail-${failed}`); } catch { /* no picture then */ } } };
const front = () => P.adb("shell", "am", "start", "-n", `${APP}/.MainActivity`);
const until = async (f, what, ms = 20000) => { for (const end = Date.now() + ms; ;) { const r = await f(); if (r) return r; must(Date.now() < end, what); await wait(400); } };
const mine = () => P.call("voice_get_state"), theirs = () => other(`return await c.call("voice_get_state")`);
const heard = (s) => s.peers.reduce((n, p) => n + (p.frames_heard || 0) + (p.frames_repaired || 0), 0);
/** Pieces of sound (50 a second) that arrive here and there. */
const both = async (ms = 4000) => { const a = heard(await mine()), b = heard(await theirs()); await wait(ms); return { phone: heard(await mine()) - a, other: heard(await theirs()) - b }; };
const flows = async (what) => { const n = await both(); must(n.phone > 120 && n.other > 120, `${what}: ${JSON.stringify(n)}`); return `${what}: ${n.phone} here, ${n.other} there in 4 s`; };
const running = () => { const s = String(P.adb("shell", "dumpsys", "activity", "services", APP)); return /\.InCall/.test(s); };
const locked = () => /farder:call/.test(String(P.adb("shell", "dumpsys", "power")).split("Wake Locks:")[1]?.split("Suspend Blockers:")[0] ?? ""); // not the history below it
const room = '//*[contains(@class,"compact-list")]//*[contains(@class,"voice-channel")][contains(.,"Talk")]', bar = ".call-bar";
const always = `const v = await c.call("get_sound_cleaning"); await c.call("set_sound_cleaning", { cleaning: { ...v, send_when: "always" } }); return 1`;
const toList = async () => { for (let i = 0; i < 4 && (await P.js("return document.documentElement.dataset.phoneView")) === "chat"; i++) await P.press("KEYCODE_BACK"); };
const sid = `(await c.call("get_saved_servers"))[0].id`;

P.adb("shell", "input", "keyevent", "KEYCODE_WAKEUP"); P.adb("shell", "wm", "dismiss-keyguard"); P.adb("shell", "cmd", "connectivity", "airplane-mode", "disable");
P.adb("shell", "pm", "clear", APP); front(); await wait(9000); execSync(process.env.LINE, { stdio: "ignore" }); await P.connect();
await P.tap(PIN); await P.type("1234"); await P.type("1234"); await P.keysAway(); if (await P.has(P.button("Create identity"))) await P.tap(P.button("Create identity"));
await P.tap(P.button("saved it"), 60000); await P.tap('//input[@placeholder="Display name"]', 30000); await P.type("Pia"); await P.keysAway(); await P.tap(P.button("Continue")); await P.sees("Join a Server");
const l = await other("return link"), link = l.startsWith("farder://") ? l : Buffer.from(l.split("/join/")[1], "base64url").toString();
P.adb("shell", "am", "start", "-a", "android.intent.action.VIEW", "-d", `'${link}'`); await P.tap('//button[normalize-space(.)="Join"]', 20000); await P.tap(P.button("Skip"), 30000); await wait(2000);
await P.js(`const i = window.__TAURI_INTERNALS__.invoke, v = await i("get_sound_cleaning"); await i("set_sound_cleaning", { cleaning: { ...v, send_when: "always" } })`); await other(always);
await other(`await c.call("create_channel", { serverId: ${sid}, name: "Talk", channelType: "Voice", categoryId: null }); return 1`);
const ch = await until(async () => JSON.parse(await other(`return JSON.stringify((await c.call("get_server_info_v2", { serverId: ${sid} })).channels.find((x) => x.base.name === "Talk")?.base.id ?? 0)`)), "no channel");
await other(`await c.call("join_voice", { serverId: ${sid}, channelId: ${ch} }); await c.call("voice_join", { serverId: ${sid}, channelId: ${ch} }); return 1`);

await check("the microphone is refused: it says so, and one is not in the channel", async () => {
  await P.find(room, 30000); await P.tap(room); await P.phoneTap(/^Don.t allow$/i); await P.sees("may not use the microphone", 10000); P.shot("call-refused");
  const there = await other(`return (await c.call("get_voice_state", { serverId: ${sid}, channelId: ${ch} })).length`); must(there === 1, `${there} in the channel`); must(!running(), "the phone believes in a call");
});
await check("a tap on the voice channel: the phone asks, then both hear each other", async () => {
  await wait(6000); await P.tap(room); await P.phoneTap(/^While using the app$/i); await P.phoneTap(/^Allow$/i); await P.find(bar, 20000); await wait(2500); P.shot("call-room"); must(running() && locked(), "the phone may put it to sleep"); return flows("in front");
});
await check("the screen off for a minute: the call goes on", async () => {
  P.adb("shell", "input", "keyevent", "KEYCODE_SLEEP"); await wait(60000); const r = await flows("screen off"); P.adb("shell", "input", "keyevent", "KEYCODE_WAKEUP"); P.adb("shell", "wm", "dismiss-keyguard"); front(); await wait(1500); return r;
});
await check("another app in front: the call goes on", async () => { await P.press("KEYCODE_HOME"); await wait(20000); const r = await flows("in the background"); front(); await wait(1500); return r; });
await check("mute from the bar in a chat: nobody hears the phone; unmuted again", async () => {
  await P.tap('//*[contains(@class,"compact-list")]//*[contains(@class,"channel-item")][contains(.,"general")]'); await P.find("textarea"); P.shot("call-in-chat");
  await P.tap(".call-bar [aria-label=Mute]"); await wait(800); const n = await both(); must(n.other === 0 && n.phone > 120, n); await P.tap(".call-bar [aria-label=Unmute]"); await wait(800); return flows("unmuted");
});
await check("the network goes away for 15 seconds: back in the channel by itself, not muted", async () => {
  P.adb("shell", "cmd", "connectivity", "airplane-mode", "enable"); await wait(15000); P.adb("shell", "cmd", "connectivity", "airplane-mode", "disable"); const from = Date.now();
  await until(async () => (await mine()).channel_id !== null && (await both(1500)).phone > 40, "not back after 90 s", 90000); const took = Math.round((Date.now() - from) / 1000); must(took < 30, `only after ${took} s`); must(!(await mine()).muted, "muted"); must(running(), "the phone does not know of the call"); return `${took} s; ${await flows("after it")}`;
});
await check("Hang up in the notification: out of the channel, and the phone may sleep", async () => {
  P.adb("shell", "cmd", "statusbar", "expand-notifications"); await wait(1000); P.shot("call-note"); await P.phoneTap(/^Hang up$/i); await until(async () => (await mine()).channel_id === null, "still in it"); await until(() => !running() && !locked(), "the phone still believes in a call"); P.adb("shell", "cmd", "statusbar", "collapse");
  await until(async () => (await other(`return (await c.call("get_voice_state", { serverId: ${sid}, channelId: ${ch} })).length`)) === 1, "the other one still sees the phone in it");
});
await other(`await c.call("voice_leave"); await c.call("leave_voice", { serverId: ${sid}, channelId: ${ch} }); return 1`);
const pia = await other(`const m = await c.call("get_members", { serverId: ${sid} }); const p = m.find((x) => x.display_name.startsWith("Pia")).public_key; return typeof p === "string" ? p : p.bytes.map((b) => b.toString(16).padStart(2, "0")).join("")`);
const dm = await other(`return (await c.call("open_dm", { serverId: ${sid}, targetKey: ${JSON.stringify(pia)} })).channel.id`);
await check("somebody calls: it rings on the phone, answered with a tap, both hear each other; they hang up and it is over", async () => {
  await toList(); await other(`await c.call("join_voice", { serverId: ${sid}, channelId: ${dm} }); return 1`); await P.find(P.button("Answer"), 15000); P.shot("call-rings"); await P.tap(P.button("Answer"));
  await other(`await c.call("voice_join", { serverId: ${sid}, channelId: ${dm} }); return 1`); await wait(2500); P.shot("call-on"); const r = await flows("private call");
  await other(`await c.call("voice_leave"); await c.call("leave_voice", { serverId: ${sid}, channelId: ${dm} }); return 1`); await P.sees("ended", 10000); await until(() => !running(), "the phone still believes in a call"); return r;
});
await check("the phone calls, and hangs up before anybody answers", async () => {
  await wait(7000); await toList(); await P.tap('//*[contains(@class,"compact-list")]//*[contains(@class,"dm-item")]'); await P.tap(".channel-header [aria-label=Call]"); await P.sees("Calling", 10000); must(running(), "the phone does not know of the call"); P.shot("call-out");
  await P.tap(P.button("Hang up")); await until(() => !running(), "the phone still believes in a call"); await until(async () => !(await P.has(bar)), "the bar stays");
});
await check("the microphone is taken away during a call, or Farder swiped away: nothing runs on", async () => {
  await toList(); await P.tap(room); await until(running, "not in the call"); await wait(2000); await P.press("KEYCODE_HOME");
  const task = String(P.adb("shell", "am", "stack", "list")).match(new RegExp(`taskId=(\\d+): ${APP}`))?.[1]; must(task, "no task"); P.adb("shell", "am", "stack", "remove", task); await wait(4000);
  let pid = ""; try { pid = String(P.adb("shell", "pidof", APP)).trim(); } catch { /* it is gone */ } must(!pid && !running(), `still there: ${pid}`);
  await until(async () => (await other(`return (await c.call("get_voice_state", { serverId: ${sid}, channelId: ${ch} })).length`)) === 0, "still in the channel for the others", 60000);
});
console.log(`${passed} passed, ${failed} failed`); process.exit(failed ? 1 : 0);

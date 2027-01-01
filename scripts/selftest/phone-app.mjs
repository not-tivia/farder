// The Android app from its first start to leaving a server, on an emulator (never a phone somebody uses: it WIPES Farder there). See docs/modules/phone.md.
//   ADB="ssh box docker exec phone adb" PHONE_CDP=http://127.0.0.1:9333 OTHER=http://127.0.0.1:4499 LINE="<command>" node scripts/selftest/phone-app.mjs
// OTHER: phone-other.mjs. LINE: connects PHONE_CDP to the app that runs now (`adb forward` to webview_devtools_remote_<pid>); run after every start.
import { execSync } from "node:child_process"; import * as P from "./phone-lib.mjs";
const APP = "com.farder.app", PIN = 'input[aria-label="PIN entry"]', { wait } = P; let failed = 0, passed = 0;
const other = async (s) => { const r = await fetch(process.env.OTHER, { method: "POST", body: s }), v = await r.text(); if (!r.ok) throw new Error(`the other one: ${v}`); return JSON.parse(v); };
const must = (ok, say) => { if (!ok) throw new Error(typeof say === "string" ? say : JSON.stringify(say)); };
const check = async (name, f) => { try { const r = await f(); passed++; console.log("PASS", name, r ? ` -- ${r}` : ""); } catch (e) { failed++; console.log("FAIL", name, " --", String(e.message ?? e).slice(0, 300)); try { P.shot(`fail-${failed}`); } catch { /* no picture then */ } } };
const start = async () => { P.adb("shell", "am", "start", "-n", `${APP}/.MainActivity`); await wait(9000); execSync(process.env.LINE, { stdio: "ignore" }); await P.connect(); };
const stop = () => P.adb("shell", "am", "force-stop", APP);
const view = () => P.js("return document.documentElement.dataset.phoneView"), body = () => P.js("return document.body.innerText");
const shows = async (t, ms = 20000) => { for (const end = Date.now() + ms; !(await body()).includes(t);) { must(Date.now() < end, `the phone does not show "${t}"`); await wait(400); } };
const theySee = async (t, ms = 20000) => { for (const end = Date.now() + ms; !(await other(`return c.js("return document.body.innerText")`)).includes(t);) { must(Date.now() < end, `the other one does not see "${t}"`); await wait(400); } };
const theyWrite = (t) => other(`await c.type("//textarea", ${JSON.stringify(t)}); await c.keys("\\uE007"); return 1`);
const write = async (t) => { await P.tap("textarea"); await P.type(t); await P.tap(".composer-send"); };
const channel = (n) => `//*[contains(@class,"compact-list")]//*[contains(@class,"channel-item")][contains(.,"${n}")]`;
const invite = async () => { const l = await other("return link"); return l.startsWith("farder://") ? l : Buffer.from(l.split("/join/")[1], "base64url").toString(); };
/** As a browser or another app opens it. */
const open = (link) => P.adb("shell", "am", "start", "-a", "android.intent.action.VIEW", "-d", `'${link}'`);

P.adb("shell", "pm", "clear", APP);
await check("first start: a PIN, the words, a name", async () => {
  await start(); await P.tap(PIN); await P.type("1234"); await P.type("1234"); await P.keysAway();
  if (await P.has(P.button("Create identity"))) await P.tap(P.button("Create identity"));
  const words = await P.find(P.button("saved it"), 60000); must(words, "no words"); must(!(await P.has(P.button("Save as image"))), "offers to save the words as a picture");
  await P.tap(P.button("saved it")); await P.tap('//input[@placeholder="Display name"]', 30000); await P.type("Pia"); await P.keysAway(); await P.tap(P.button("Continue")); await P.sees("Join a Server");
});
await check("an invitation tapped in another app: Farder asks first, then joins", async () => {
  const there = () => other(`const s = (await c.call("get_saved_servers"))[0].id; return (await c.call("get_members", { serverId: s })).length`), before = await there();
  open(await invite()); await P.sees("Tea room", 20000); must((await there()) === before, "it joined without asking");
  await P.tap('//button[normalize-space(.)="Join"]'); await P.tap(P.button("Skip"), 30000); await P.find(channel("general"), 30000);
});
await check("messages both ways", async () => { await P.tap(channel("general")); await write("Hello from the phone"); await theySee("Hello from the phone"); await theyWrite("hello phone"); await shows("hello phone"); });
await check("a tapped link opens in the phone's browser, and Farder is still there afterwards", async () => {
  await wait(1500); await theyWrite("**cake**: https://example.org/cake"); await P.tap("a.message-link");
  const front = () => String(P.adb("shell", "dumpsys activity activities | grep -m1 topResumedActivity"));
  for (const end = Date.now() + 15000; front().includes(APP);) { must(Date.now() < end, "Farder is still the app in front"); await wait(500); }
  const by = front().match(/u0 ([\w.]+)/)?.[1]; P.adb("shell", "am", "start", "-n", `${APP}/.MainActivity`); await shows("cake"); return by;
});
await check("asleep for a minute and back: what was missed is there, and new ones come", async () => {
  await P.press("KEYCODE_HOME"); await theyWrite("while you slept"); await wait(60000); P.adb("shell", "am", "start", "-n", `${APP}/.MainActivity`); const from = Date.now(); await shows("while you slept", 40000); const took = Date.now() - from;
  await theyWrite("and now"); await shows("and now"); return `${(took / 1000).toFixed(1)} s`;
});
/** The notifications that are there, without the history that comes after them. */
const notes = () => String(P.adb("shell", "dumpsys", "notification", "--noredact")).split("Notification attention state")[0], stays = () => /Awake/.test(String(P.adb("shell", "dumpsys", "activity", "services", APP)));
const setting = async (on) => {
  for (let i = 0; i < 4 && (await view()) !== "list"; i++) await P.press("KEYCODE_BACK");
  await P.tap(".server-invite-btn"); await P.tap('//button[contains(@class,"settings-nav-item")][.="Notifications"]'); await P.tap('//label[contains(.,"Stay connected and tell me")]');
  if (on) await P.phoneTap("Allow", 6000).catch(() => {}); // the phone asks once
  await wait(1500); must((await P.js(`return document.querySelector(".settings-content input[type=checkbox]").checked`)) === on, "the switch does not say so"); if (on) P.shot("stay-connected");
  await P.press("KEYCODE_BACK"); await P.press("KEYCODE_BACK"); await P.tap(channel("general"));
};
await check("staying connected: in the background for 90 seconds a message is told at once, and an answer written in the notification arrives", async () => {
  await setting(true); must(stays(), "nothing keeps Farder running"); must(/farder:connected/.test(String(P.adb("shell", "dumpsys", "power")).split("Wake Locks:")[1]?.split("Suspend Blockers:")[0] ?? ""), "the processor may sleep"); await theyWrite("in front"); await shows("in front"); must(!notes().includes("in front"), "a notification while it is looked at");
  await P.press("KEYCODE_HOME"); await wait(90000); const from = Date.now(); await theyWrite("tea is ready"); while (!notes().includes("tea is ready")) { must(Date.now() - from < 15000, "no notification"); await wait(300); } const took = Date.now() - from;
  P.adb("shell", "cmd", "statusbar", "expand-notifications"); await P.phoneFind(/tea is ready/); P.shot("note"); await P.phoneTap(/^Reply$/i); await P.type("On my way"); P.shot("note-reply"); await P.phoneTap(/remote_input_send/); await theySee("On my way"); await theyWrite("with cake"); await wait(7000); must(notes().includes("with cake"), "an answer that comes quickly is taken away with \"Sent\"");
  for (const end = Date.now() + 20000; notes().includes("tea is ready") || notes().includes("On my way");) { must(Date.now() < end, "the notification stays"); await wait(400); }
  return `${(took / 1000).toFixed(1)} s`;
});
// LONG=1: Android stops the timers of a page in the background only after some minutes.
await check(`the network goes away and comes back while another app is in front${process.env.LONG ? " for 8 minutes" : ""}: messages are told again`, async () => {
  const net = (on) => { for (const k of ["wifi", "data"]) P.adb("shell", "svc", k, on ? "enable" : "disable"); };
  if (process.env.LONG) await wait(480000);
  try { net(false); await wait(45000); } finally { net(true); }
  await wait(45000); const from = Date.now(); await theyWrite("back again"); while (!notes().includes("back again")) { must(Date.now() - from < 20000, "no notification"); await wait(300); } return `${((Date.now() - from) / 1000).toFixed(1)} s`;
});
await check("a tapped notification opens its chat; switched off, Farder says nothing in the background", async () => {
  P.adb("shell", "cmd", "statusbar", "collapse"); P.adb("shell", "am", "start", "-n", `${APP}/.MainActivity`); await wait(2500); await P.press("KEYCODE_BACK"); must((await view()) === "list", await view()); await P.press("KEYCODE_HOME"); await wait(3000); await theyWrite("cake too");
  P.adb("shell", "cmd", "statusbar", "expand-notifications"); await P.phoneTap(/cake too/); await wait(2500); must((await view()) === "chat", `it opens ${await view()}`); await shows("cake too"); must(!notes().includes("cake too"), "the notification stays");
  await setting(false); must(!stays(), "it goes on running"); await P.press("KEYCODE_HOME"); await wait(3000); await theyWrite("quiet now"); await wait(8000); must(!notes().includes("quiet now"), "a notification although it is off"); P.adb("shell", "am", "start", "-n", `${APP}/.MainActivity`); await shows("quiet now", 40000);
});
await check("Back: menu, chat, settings page, settings, and only then out of the app", async () => {
  await wait(2000); // the phone is still sliding Farder in, and takes a finger away that is down meanwhile
  await P.hold('//*[contains(@class,"message")]//*[text()="hello phone"]'); must(await P.has(".context-menu, .message-menu"), "holding a message opens no menu"); await P.press("KEYCODE_BACK"); must(!(await P.has(".context-menu, .message-menu")) && (await view()) === "chat", "the menu stays, or more than it closed");
  await P.press("KEYCODE_BACK"); must((await view()) === "list", `after the chat: ${await view()}`);
  await P.tap(".server-invite-btn"); await P.tap('//button[contains(@class,"settings-nav-item")][.="Appearance"]'); await P.press("KEYCODE_BACK"); must(await P.has(".settings-nav-item"), "the list of settings is gone"); await P.press("KEYCODE_BACK"); must(!(await P.has(".modal-overlay")), "settings stay open");
  await P.press("KEYCODE_BACK"); await wait(1000); must(!String(P.adb("shell", "dumpsys", "activity", "activities")).split("\n").some((l) => /ResumedActivity/.test(l) && l.includes(APP)), "Farder is still in front");
});
await check("nothing is offered that a phone cannot do", async () => {
  P.adb("shell", "am", "start", "-n", `${APP}/.MainActivity`); await wait(3000); await P.tap(".server-invite-btn"); const all = await P.js(`return [...document.querySelectorAll(".settings-nav-item")].map((e) => e.textContent.trim())`);
  const wrong = []; for (const p of all) { await P.tap(`//button[contains(@class,"settings-nav-item")][normalize-space(.)=${JSON.stringify(p)}]`); const t = await P.js(`return document.querySelector(".settings-content").innerText`); if (/this computer|right-click|Ctrl\+|system tray|pop-up window/i.test(t)) wrong.push(p); await P.press("KEYCODE_BACK"); }
  await P.press("KEYCODE_BACK"); must(!wrong.length, `speaks of a computer: ${wrong}`); must(!all.some((p) => /Hosted|Startup|Updates|Buddy/.test(p)), all); return `${all.length} pages`;
});
await check("closed for good and opened again: the PIN, and everything is still there", async () => { stop(); await start(); await P.tap(PIN); await P.type("1234"); await P.tap(channel("general"), 30000); await shows("while you slept"); });
await check("a forum: a post written on the phone, an answer from the other one", async () => {
  const name = `tips${Date.now() % 1e6}`; await other(`const s = (await c.call("get_saved_servers"))[0].id; await c.call("create_forum", { serverId: s, name: ${JSON.stringify(name)}, categoryId: null }); return 1`);
  await P.press("KEYCODE_BACK"); await P.tap(channel(name), 20000); await P.tap(P.button("New post")); await P.tap('[aria-label="Title"]'); await P.type("Best tea"); await P.tap(".forum-new textarea"); await P.type("Which one is it"); await P.tap(".forum-new .composer-send");
  await P.sees("Best tea", 15000); await other(`await c.click('//*[contains(@class,"channel-item")][contains(.,"${name}")]'); await c.click('//*[contains(@class,"post-row")][contains(.,"Best tea")]'); await L.wait(1500); return 1`); await theySee("Which one is it");
  if (await P.has(".post-row")) await P.tap('//*[contains(@class,"post-row")][contains(.,"Best tea")]'); await theyWrite("Green tea"); await shows("Green tea"); await other(`await c.click('//*[contains(@class,"channel-item")][contains(.,"general")]'); return 1`);
  for (let i = 0; i < 4 && (await view()) !== "list"; i++) await P.press("KEYCODE_BACK"); await P.tap(channel("general")); await shows("while you slept");
});
await check("out of the server and in again within a minute: still with a name, also later", async () => {
  await P.press("KEYCODE_BACK"); await P.tap(".compact-list .server-name"); await P.hold(channel("Tea room")); await P.tap('//*[contains(@class,"context-menu-item")][contains(.,"Leave server")]'); await P.tap('//*[contains(@class,"modal-dialog")]//button[normalize-space(.)="Leave"]'); await wait(3000);
  open(await invite()); await P.tap('//button[normalize-space(.)="Join"]', 20000); await P.tap(channel("general"), 30000); await shows("Hello from the phone");
  const names = () => P.js(`return [...new Set([...document.querySelectorAll(".message-author")].map((e) => e.textContent))].join()`), now = await names(); await wait(65000); const later = await names(); must(now === later && !/vk_/.test(later) && later.includes("Pia"), `${now} / ${later}`); return later;
});
console.log(`${passed} passed, ${failed} failed`); process.exit(failed ? 1 : 0);

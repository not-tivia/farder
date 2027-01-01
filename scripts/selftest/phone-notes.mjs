// Other apps' notifications on a phone, shown on the computer of the same account (docs/modules/phone-notes.md). Started like phone-calls.mjs,
// with a fresh phone-other.mjs of this version; it WIPES Farder on the emulator. The phone's own test program ("com.android.shell") is the other app, and for answers the
// practice messenger: `practice-messenger/build.sh <out.apk>`, installed on the emulator first.
import { execSync } from "node:child_process"; import * as P from "./phone-lib.mjs";
const APP = "com.farder.app", PIN = 'input[aria-label="PIN entry"]', SHELL = "com.android.shell", { wait } = P; let failed = 0, passed = 0;
const other = async (s) => { const r = await fetch(process.env.OTHER, { method: "POST", body: s }), v = await r.text(); if (!r.ok) throw new Error(`the other one: ${v}`); return JSON.parse(v); };
const must = (ok, say) => { if (!ok) throw new Error(typeof say === "string" ? say : JSON.stringify(say)); };
const check = async (name, f) => { try { const r = await f(); passed++; console.log("PASS", name, r ? ` -- ${r}` : ""); } catch (e) { failed++; console.log("FAIL", name, " --", String(e.message ?? e).slice(0, 400)); try { P.shot(`notes-fail-${failed}`); } catch { /* no picture */ } } };
const until = async (f, what, ms = 12000) => { for (const end = Date.now() + ms; ;) { const r = await f(); if (r) return r; must(Date.now() < end, what); await wait(300); } };
const front = () => P.adb("shell", "am", "start", "-n", `${APP}/.MainActivity`);
/** The pop-ups the computer was told to show since the last question. */
const cards = async () => JSON.parse(await other(`return await c.js("const v = JSON.stringify(window.__cards ?? []); window.__cards = []; return v")`));
// Without spaces: the quotes do not survive every way to `adb`.
const post = (tag, title, text) => P.adb("shell", `cmd notification post -S bigtext -t '${title}' ${tag} '${text}'`);
const chats = (tag, chat, who, text) => P.adb("shell", `cmd notification post -S messaging --conversation '${chat}' --message '${who}:${text}' ${tag} '${text}'`);
/** One arrives and looks like this. */
const comes = async (title, body) => { let got = []; await until(async () => { got.push(...(await cards())); return got.some((n) => n.title === title && n.body === body); }, "").catch(() => must(false, `instead of "${title}": ${JSON.stringify(got)}`)); };
const none = async (why, ms = 6000) => { await wait(ms); const got = await cards(); must(!got.length, `${why}: ${JSON.stringify(got)}`); };
const choose = (apps) => P.js(`const v = { on: true, apps: a[0] }; localStorage.setItem("farder.phoneApps", JSON.stringify(v)); window.farderPhone.postMessage(JSON.stringify({ hear: { id: 9999, ...v } }));`, apps);
const pc = (on, more = {}) => other(`const p = await c.call("get_notification_prefs"); await c.call("save_notification_prefs", { prefs: { ...p, popupStyle: "skinned", popupContent: "full", ...${JSON.stringify(more)}, phoneNotes: ${on} } }); return 1`);

P.adb("shell", "input", "keyevent", "KEYCODE_WAKEUP"); P.adb("shell", "wm", "dismiss-keyguard");
P.adb("shell", "pm", "clear", APP); P.adb("shell", "cmd", "notification", "disallow_listener", `${APP}/${APP}.Hearing`); front(); await wait(9000); execSync(process.env.LINE, { stdio: "ignore" }); await P.connect();
await other(`await c.js("window.__cards = []; const i = window.__TAURI_INTERNALS__; i.invoke('plugin:event|listen', { event: 'notify:push', target: { kind: 'Any' }, handler: i.transformCallback((e) => window.__cards.push(e.payload)) })"); return 1`);

await check("the phone takes the computer's account with its 24 words, and joins the same server", async () => {
  const words = await other(`for (const pin of ["1234", "0000", "1111"]) { try { return await c.call("show_recovery_phrase", { pin }); } catch { /* another */ } } throw new Error("no words")`);
  await P.tap(P.button("Restore from recovery phrase")); await P.tap("textarea"); await P.type(words); await P.keysAway(); await P.tap(PIN); await P.type("1234"); await P.keysAway(); if (await P.has(P.button("Restore"))) await P.tap(P.button("Restore"));
  await P.tap('//input[@placeholder="Display name"]', 60000); await P.type("Dora"); await P.keysAway(); await P.tap(P.button("Continue")); await P.sees("Join a Server", 30000);
  const l = await other("return link"), link = l.startsWith("farder://") ? l : Buffer.from(l.split("/join/")[1], "base64url").toString();
  P.adb("shell", "am", "start", "-a", "android.intent.action.VIEW", "-d", `'${link}'`); await P.tap('//button[normalize-space(.)="Join"]', 20000); await P.tap(P.button("Skip"), 20000).catch(() => {});
  await P.find('//*[contains(@class,"compact-list")]//*[contains(@class,"channel-item")][contains(.,"general")]', 30000);
});
if (failed) process.exit(1); // nothing below would mean anything
await check("off at first: nothing of other apps leaves the phone, allowed or not", async () => {
  await pc(true); await cards(); P.adb("shell", "cmd", "notification", "allow_listener", `${APP}/${APP}.Hearing`); await wait(1500); post("t0", "Too-early", "nobody-asked"); await none("it was off"); P.adb("shell", "cmd", "notification", "disallow_listener", `${APP}/${APP}.Hearing`);
});
await check("switched on in the settings: it says that the phone has to allow it, lists the apps, none chosen", async () => {
  await P.tap('[title="Settings"], [aria-label="Settings"]'); await P.tap('//*[contains(@class,"settings-nav-item")][contains(.,"Notifications")]'); await P.tap('//label[contains(.,"Show notifications of this phone")]');
  await P.sees("has to allow it first"); P.shot("notes-ask"); const n = await until(() => P.js(`return document.querySelectorAll(".phone-apps label").length`), "no apps listed"); must((await P.js(`return document.querySelectorAll(".phone-apps input:checked").length`)) === 0, "some are chosen already");
  await P.tap(P.button("Open the phone")); await wait(2500); P.shot("notes-phone-settings"); const at = String(P.adb("shell", "dumpsys activity activities | grep -m1 topResumedActivity")); must(/settings/i.test(at), at);
  P.adb("shell", "cmd", "notification", "allow_listener", `${APP}/${APP}.Hearing`); front(); await until(async () => !(await P.has('//*[contains(text(),"has to allow it first")]')), "it still asks"); P.shot("notes-on"); return `${n} apps`;
});
await check("an app that was not chosen: nothing", async () => { post("t1", "Not-chosen", "secret-one"); await none("not chosen"); });
await check("a chosen one: it pops up on the computer, with who and what", async () => { await choose([SHELL]); await wait(500); post("t2", "Parcel", "At-the-door"); await comes("Parcel (Shell, phone)", "At-the-door"); });
await check("the same again: nothing; changed: again", async () => { post("t2", "Parcel", "At-the-door"); await none("the same"); post("t2", "Parcel", "It-is-inside"); await comes("Parcel (Shell, phone)", "It-is-inside"); });
await check("a message in a group: who and where", async () => { chats("t3", "Tea-friends", "Ann", "hello-you"); await comes("Ann in Tea-friends (Shell, phone)", "hello-you"); });
await check("Farder's own notifications do not come back around", async () => { P.adb("shell", "pm", "grant", APP, "android.permission.POST_NOTIFICATIONS"); await choose([SHELL, APP]); await P.press("KEYCODE_HOME"); await P.js(`window.farderPhone.postMessage(JSON.stringify({ note: { title: "Own", text: "own words", chat: "" } }))`).catch(() => {}); await none("its own"); front(); await wait(1500); });
await check("the computer shows only as much as its pop-ups may say, and nothing when it is off there", async () => {
  await pc(true, { popupContent: "sender" }); post("t4", "Bank", "one-two-three"); await comes("Shell on your phone", "Bank"); await pc(true, { popupContent: "hidden" }); post("t5", "Bank", "four-five"); await comes("Your phone", "New notification");
  await pc(false); post("t6", "Bank", "six"); await none("switched off on the computer"); await pc(true);
});
await check("in the background with the screen off, with \"Stay connected\"", async () => {
  await P.js(`localStorage.setItem("farder.phoneStayConnected", "1"); window.farderPhone.postMessage(JSON.stringify({ stay: { id: 9998, on: true } }));`); await wait(1500); await P.press("KEYCODE_HOME"); P.adb("shell", "input", "keyevent", "KEYCODE_SLEEP"); await wait(60000);
  post("t7", "Late", "still-here"); await comes("Late (Shell, phone)", "still-here"); P.adb("shell", "input", "keyevent", "KEYCODE_WAKEUP"); P.adb("shell", "wm", "dismiss-keyguard");
});
// ---- answering: the practice messenger (practice-messenger/, installed before) writes down whom an answer went to
const PRACTICE = "practice.messenger", says = (who, text, slot = 1, more = "") => P.adb("shell", `am broadcast -n ${PRACTICE}/.Said --es who ${who} --es text ${text} --ei slot ${slot} ${more}`);
const went = () => String(P.adb("logcat", "-d", "-s", "practice:I")).split("\n").filter((l) => l.includes("practice: ")).map((l) => l.split("practice: ")[1].trim());
const may = (answers) => P.js(`const v = { on: true, apps: a[0], answers: a[1] }; localStorage.setItem("farder.phoneApps", JSON.stringify(v)); window.farderPhone.postMessage(JSON.stringify({ hear: { id: 9997, ...v } }));`, [PRACTICE], answers);
const card = (body) => until(async () => (await cards()).find((n) => n.body === body), `no pop-up with ${body}`, 15000);
/** As the pop-up asks for it, and what it is told. */
const answer = async (to, words) => {
  const id = "t" + Date.now(); await other(`await c.js("window.__said = []; const i = window.__TAURI_INTERNALS__; if (!window.__hears) { window.__hears = 1; i.invoke('plugin:event|listen', { event: 'notify:reply-result', target: { kind: 'Any' }, handler: i.transformCallback((e) => window.__said.push(e.payload)) }); }"); await new Promise((r) => setTimeout(r, 500));
    await c.call("plugin:event|emit", { event: "notify:reply", payload: ${JSON.stringify({ id, serverId: to.server_id, channelId: to.channel_id, text: words })} }); return 1`);
  return until(async () => JSON.parse(await other(`return await c.js("return JSON.stringify(window.__said)")`)).find((r) => r.id === id), "no word about the answer", 15000);
};
const refused = async (to, words, why) => { const r = await answer(to, words); must(!r.ok && why.test(r.error), r); await wait(1000); must(!went().some((l) => l.includes(words)), `sent all the same: ${went()}`); return r.error; };
P.adb("shell", "pm", "grant", PRACTICE, "android.permission.POST_NOTIFICATIONS"); P.adb("shell", "am", "start", "-n", `${PRACTICE}/.Main`); await wait(1500); P.adb("logcat", "-c");
P.adb("shell", "input", "keyevent", "KEYCODE_WAKEUP"); P.adb("shell", "wm", "dismiss-keyguard"); front(); await wait(2500); await pc(true); await cards();
await check("answers not allowed on the phone: it comes without a way to answer", async () => { await may(false); await wait(500); says("Ann", "no-answers-yet"); const n = await card("no-answers-yet"); must(n.title === "Ann (Practice, phone)" && n.reply === null, n); });
let ann;
await check("allowed: two people write, and an answer to the first goes to the first, in the app there, as typed", async () => {
  await may(true); await wait(500); says("Ann", "first-here"); ann = (await card("first-here")).reply; must(ann, "no way to answer"); says("Bob", "second-here", 2); const bob = (await card("second-here")).reply; must(bob && bob.server_id !== ann.server_id, "both have one name");
  const words = "see you at six, ok? \u00e9 \"$HOME\" & 'co'"; const r = await answer(ann, words); must(r.ok, r); await until(() => went().length, "the app got nothing"); must(went().join("|") === `to Ann: ${words}`, went());
});
await check("one's own answer, which the app then shows, does not come back as a pop-up", async () => { await none("one's own"); });
await check("by hand in the pop-up itself: Reply, typed, Enter: it says Sent and goes; one that the phone refuses says why", async () => {
  // The mouse and keys of the hidden screen: the first reply goes through, the second is for a notification that went away meanwhile.
  const byHand = (words, name) => other(`const all = c.x("xdotool", "search", "--name", "Farder notification").split("\\n"), g = Object.fromEntries(c.x("xdotool", "getwindowgeometry", "--shell", all[0]).split("\\n").map((l) => l.split("="))), x = +g.X, y = +g.Y, h = +g.HEIGHT;
    c.x("xdotool", "mousemove", String(x + 50), String(y + h - 30)); await L.wait(300); c.x("xdotool", "click", "1"); await L.wait(1000); c.x("xdotool", "type", "--delay", "40", ${JSON.stringify(words)}); await L.wait(300); c.desktop("${name}-typed"); c.x("xdotool", "key", "Return"); await L.wait(700); c.desktop("${name}-after"); return h`);
  await wait(13000); says("Ann", "by-hand"); await card("by-hand"); await wait(1200); await byHand("on my way", "hand"); await until(() => went().includes("to Ann: on my way"), `went: ${went()}`);
  await wait(9000); says("Ann", "and-gone", 3); await card("and-gone"); await wait(800); says("Ann", "x", 3, "--ez gone true"); await wait(600); await byHand("nobody reads it", "refused"); await wait(1500); must(!went().some((l) => l.includes("nobody reads")), went());
});
await check("in the background with the screen off: answered too", async () => { await P.press("KEYCODE_HOME"); await P.press("KEYCODE_SLEEP"); await wait(8000); says("Bob", "are-you-there", 2); const r = await answer((await card("are-you-there")).reply, "I am"); must(r.ok, r); await until(() => went().includes("to Bob: I am"), `went: ${went()}`); P.adb("shell", "input", "keyevent", "KEYCODE_WAKEUP"); P.adb("shell", "wm", "dismiss-keyguard"); front(); await wait(2000); });
await check("the app used the same notification for somebody else, without a sound: the answer goes to nobody", async () => { says("Ann", "once-more"); ann = (await card("once-more")).reply; says("Cleo", "quietly", 1, "--ez quiet true"); await none("a quiet one", 2500); return refused(ann, "only for Ann", /somebody else/); });
await check("one that is gone from the phone: refused", async () => { says("Ann", "going"); ann = (await card("going")).reply; says("Ann", "x", 1, "--ez gone true"); await wait(1500); return refused(ann, "too late", /gone/); });
await check("a name that no phone gave out: nothing is sent, and it says so before the pop-up gives up", (began = Date.now()) => refused({ server_id: "phone:12345678-nobody", channel_id: 0 }, "to nobody", /did not say/).then((r) => { const s = (Date.now() - began) / 1000; must(s < 11, `after ${s} s: the pop-up gives up after 10`); return r; }));
await check("switched off on the phone meanwhile: refused", async () => { says("Bob", "one-more", 2); const to = (await card("one-more")).reply; await may(false); await wait(500); const r = await refused(to, "not allowed", /switched off/); await may(true); return r; });
await check("its app switched off on the phone meanwhile: refused", async () => { says("Bob", "one-last", 2); const to = (await card("one-last")).reply; await P.js(`window.farderPhone.postMessage(JSON.stringify({ hear: { id: 9996, on: true, apps: [], answers: true } }));`); await wait(500); const r = await refused(to, "app is off", /app is switched off/); await may(true); await wait(500); return r; });
await check("the computer's pop-ups take no answers, or do not say who it is: none offered", async () => { await pc(true, { popupReply: false }); says("Ann", "without-reply"); must((await card("without-reply")).reply === null, "offered"); await pc(true, { popupReply: true, popupContent: "hidden" }); says("Ann", "hidden-one"); must((await card("New notification")).reply === null, "offered"); await pc(true); });
await choose([SHELL]); await wait(500);

await check("Farder closed on the phone: nothing, and nothing later either", async () => { P.adb("shell", "am", "force-stop", APP); post("t8", "Closed", "nobody-home"); await none("closed"); });
console.log(`${passed} passed, ${failed} failed`); process.exit(failed ? 1 : 0);

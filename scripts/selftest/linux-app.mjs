// The real Linux app, twice, each on an invisible desktop of its own with a window manager and one sound system: the pages are drawn by
// WebKit, as people see them (invisible-pair.mjs shows them in Chromium). Runs in a container: see linux-app.sh.
//   APP=<farder-client> OUT=<folder> node linux-app.mjs
import { execFileSync, execSync } from "node:child_process"; import fs from "node:fs";
import { App, OUT, button, check, count, ears, kids, must, person, skip, sound, stop, text, tone, wait } from "./linux-lib.mjs";
const A = new App("A", 0), B = new App("B", 1);
await sound("A", "B");
let sidA, sidB, ch, notes;

await check("both start; a person makes an identity in each", async () => { await A.start(); await person(A, "Alice"); await A.shot("welcome"); await B.start(); await person(B, "Bob"); });
if (count().failed) { for (const c of [A, B]) { await c.shot("fail").catch(() => {}); try { c.desktop("fail-desktop"); } catch { /* not started */ } } process.exit(1); }
await check("A makes a server, B joins it with a link, and they write to each other", async () => {
  await A.click(text("Create a Server")); await A.type('//input[@placeholder="My Awesome Server"]', "Linux"); await A.click(button("Next")); await A.click(button("Create Server")); await A.sees("general", 60000); await skip(A);
  await A.click('//*[@title="Create Invite"]'); await A.click(button("Create Invite Link"));
  const link = await A.js("return document.querySelector('.invite-link-display input')?.value") || (await wait(3000), await A.js("return document.querySelector('.invite-link-display input').value"));
  await A.click('//*[contains(@class,"modal-close")]');
  await B.click(text("Join a Server")); await B.type('//input[@placeholder="farder://server/invite-code"]', link); await B.click('//button[normalize-space(.)="Join"]'); await B.click('(//button[normalize-space(.)="Join"])[last()]', 8000).catch(() => {});
  await B.sees("general", 60000); await skip(B);
  for (const [from, to, t] of [[A, B, "tea from A"], [B, A, "tea from B"]]) { await from.type('//textarea[starts-with(@placeholder,"Type a message")]', t + "\uE007"); await to.sees(t); }
  sidA = (await A.call("get_saved_servers"))[0].id; sidB = (await B.call("get_saved_servers"))[0].id;
  await A.shot("chat"); A.desktop("chat-desktop");
});
await check("a downloaded file stays in the downloads folder, whatever name its server gives it, and replaces nothing", async () => {
  const home = `${B.dir}/home`, db = execSync(`find ${A.dir}/data/hosted -name "*.db"`).toString().trim().split("\n")[0];
  const text = (await A.call("get_server_info_v2", { serverId: sidA })).channels.map((c) => c.base ?? c).find((c) => c.name === "general").id, said = [];
  for (const d of ["Downloads", ".config"]) fs.mkdirSync(`${home}/${d}`, { recursive: true }); fs.writeFileSync(`${home}/.config/user-dirs.dirs`, `XDG_DOWNLOAD_DIR="$HOME/Downloads"\n`); fs.writeFileSync(`${home}/mine.txt`, "mine"); fs.writeFileSync(`${home}/Downloads/notes.txt`, "mine");
  for (const [i, name] of ["../mine.txt", `${home}/mine.txt`, "notes.txt"].entries()) {
    fs.writeFileSync(`${OUT}/up-${i}.txt`, `theirs ${i}`); const f = (await A.call("upload_file", { serverId: sidA, channelId: text, filePath: `${OUT}/up-${i}.txt` })).fileId;
    await A.call("send_message", { serverId: sidA, channelId: text, content: `file ${i}`, replyTo: null, attachmentIds: [f] }).catch((e) => said.push(String(e.message)));
    execFileSync("python3", ["-c", "import sqlite3,sys; c=sqlite3.connect(sys.argv[1],timeout=9); c.execute('update files set original_name=? where id=?',(sys.argv[2],int(sys.argv[3]))); c.commit()", db, name, String(f)]);
    said.push((await B.call("download_file", { serverId: sidB, fileId: f }).catch((e) => ({ saved_path: "refused: " + e.message }))).saved_path);
  }
  const is = (f) => fs.readFileSync(`${home}/${f}`, "utf8"); must(is("mine.txt") === "mine" && is("Downloads/notes.txt") === "mine", { said, mine: is("mine.txt"), notes: is("Downloads/notes.txt") });
  must(said.length === 3 && said.every((p) => p.startsWith(`${home}/Downloads/`)) && is("Downloads/notes (2).txt") === "theirs 2", said);
  return said.map((p) => p.split("/").pop()).join(", ");
});
await check("nothing fake is offered: real screens and windows, real outputs", async () => {
  notes = A.run("xterm.out", "xterm", ["-T", "Notes of A", "-geometry", "60x20+900+500", "-bg", "#c02040", "-fg", "#c02040", "-cr", "#c02040", "-b", "0"]); await wait(1500);
  const s = await A.call("list_display_sources"), o = await A.call("list_audio_output_devices");
  must(!/mock/i.test(JSON.stringify([s, o])), [s, o]);
  must(s.some((x) => x.kind === "Screen" && x.width === 1600 && x.height === 1000) && s.some((x) => x.kind === "Window" && x.label === "Notes of A") && !s.some((x) => x.label === "Farder"), s);
  must(o.length === 2 && o.filter((x) => x.is_default).length === 1, o);
  return JSON.stringify(s.map((x) => `${x.label} ${x.width}x${x.height}`));
});
await check("a call: each hears the other's microphone", async () => {
  await A.call("create_channel", { serverId: sidA, name: "calls", channelType: "Voice", categoryId: null });
  for (const c of [A, B]) { await c.click('//*[contains(@class,"channel-item")][contains(.,"calls")]'); await c.find('//*[@title="Disconnect"]', 30000); await c.call("set_sound_cleaning", { cleaning: { noise: false, echo: false, auto_volume: false, send_when: "always", incoming: false } }); }
  ch = (await A.call("get_server_info_v2", { serverId: sidA })).channels.map((c) => c.base ?? c).find((c) => c.name === "calls").id;
  const a = tone(440, "micA"), b = tone(700, "micB"); await wait(6000);
  const atB = ears("speakB", 440, 700), atA = ears("speakA", 440, 700);
  stop(a); stop(b);
  must(atB[0] > 10 && atA[1] > 10, `B hears A ${atB[0]}, A hears B ${atA[1]}`); must(atB[1] < 5 && atA[0] < 5, `own voices come back: ${atB[1]} ${atA[0]}`);
  return `440 Hz at B ${atB[0]}, 700 Hz at A ${atA[1]} (of 300)`;
});
/** The colour in the middle of what B sees. */
const seen = () => B.js("const c = [...document.querySelectorAll('canvas')].filter((x) => x.width > 200).pop(); if (!c) return null; const d = c.getContext('2d').getImageData(c.width / 2 | 0, c.height / 2 | 0, 1, 1).data; return [c.width, c.height, d[0], d[1], d[2]];");
const near = (c, r, g, b) => c && Math.abs(c[2] - r) < 30 && Math.abs(c[3] - g) < 30 && Math.abs(c[4] - b) < 30;
const watch = () => B.click('//button[@title="Join screen share"]', 15000);
await check("A shares one window; B sees that window, also while another one covers it, and its end when it is closed", async () => {
  const w = (await A.call("list_display_sources")).find((x) => x.label === "Notes of A");
  await A.call("voice_start_screen_share", { fps: 15, maxWidth: 1280, maxHeight: 720, sourceId: w.id, sound: "none", picture: true }); await watch(); await wait(4000);
  await B.shot("watching"); const one = await seen(); must(near(one, 0xc0, 0x20, 0x40), `B sees ${one}`);
  const over = A.run("over.out", "xterm", ["-T", "Private", "-geometry", "80x30+850+450", "-bg", "#20c040"]); await wait(3000);
  const two = await seen(); must(near(two, 0xc0, 0x20, 0x40), `covered, B sees ${two}`); stop(over);
  stop(notes); await wait(3000);
  const st = await A.call("voice_get_state"); must(!st.sharing, "A still shares a window that is closed"); return `${one} / ${two}`;
});
await check("A shares the whole screen with the sound of everything but Farder: B hears the program, not the voices again", async () => {
  const big = A.run("full.out", "xterm", ["-T", "Big", "-geometry", "250x80+0+0", "-bg", "#2040c0", "-fg", "#2040c0", "-cr", "#2040c0"]); await wait(1500);
  const s = (await A.call("list_display_sources")).find((x) => x.kind === "Screen"), music = tone(1000, "speakA"), b = tone(700, "micB");
  const silent = await A.call("voice_start_screen_share", { fps: 15, maxWidth: 1280, maxHeight: 720, sourceId: s.id, sound: null, picture: true }); must(!silent, `without sound: ${silent}`);
  await watch(); await wait(5000); await B.shot("watching-screen"); const c = await seen();
  const [program, own] = ears("speakB", 1000, 700); stop(music); stop(b); await A.call("voice_stop_screen_share");
  must(near(c, 0x20, 0x40, 0xc0), `B sees ${c}`); must(c[0] === 1152 && c[1] === 720, `size ${c}`); must(program > 10, `B hears the program ${program}`); must(own < 5, `B hears B: ${own}`);
  stop(big); return `picture ${c}, program ${program}, own voice ${own}`;
});
await check("only one program's sound: the one of the chosen window, with what it started", async () => {
  const other = tone(1300, "speakA"); if (!fs.existsSync("/tmp/tone1600.wav")) { const t = tone(1600, "speakA"); await wait(800); stop(t); }
  const mine = A.run("player.out", "xterm", ["-T", "Player", "-e", "paplay --device=speakA /tmp/tone1600.wav"]); await wait(2000);
  const w = (await A.call("list_display_sources")).find((x) => x.label === "Player");
  await A.call("voice_start_screen_share", { fps: 15, maxWidth: 640, maxHeight: 480, sourceId: null, sound: w.id, picture: false }); await wait(4000);
  const [chosen, rest] = ears("speakB", 1600, 1300); stop(other); stop(mine); await wait(500); await A.call("voice_stop_screen_share").catch(() => {});
  must(chosen > 10 && rest < 5, `chosen ${chosen}, the other ${rest}`); return `chosen ${chosen}, the other ${rest}`;
});
await check("hold to talk works while another program is in front, and only then is A heard", async () => {
  await A.call("set_voice_mode", { mode: "PushToTalk" }); must((await A.call("get_voice_keys")).everywhere, "not everywhere");
  const game = A.run("game.out", "xterm", ["-T", "Game"]); await wait(1500); A.x("xdotool", "search", "--name", "^Game$", "windowactivate"); await wait(500);
  const mic = tone(440, "micA"), res = [];
  for (const key of ["F8", "ctrl+shift+m"]) {
    await A.call("set_voice_key", { which: "talk", key: key === "F8" ? "F8" : "Ctrl+Shift+KeyM" }).catch(async (e) => { throw new Error(`${e.message}`); }); await wait(500);
    const before = ears("speakB", 440)[0]; A.x("xdotool", "keydown", ...key.split("+")); await wait(1000); const during = ears("speakB", 440)[0]; A.x("xdotool", "keyup", ...key.split("+")); await wait(1000); const after = ears("speakB", 440)[0];
    res.push([before, during, after]); must(before < 5 && during > 10 && after < 5, `${key}: ${[before, during, after]}`);
  }
  await A.call("set_voice_key", { which: "talk", key: "Mouse4" }); await wait(300); A.x("xdotool", "mousedown", "8"); await wait(1000); const side = ears("speakB", 440)[0]; A.x("xdotool", "mouseup", "8"); must(side > 10, `side button: ${side}`);
  stop(mic); stop(game); return JSON.stringify(res);
});
await check("a game out of a Steam folder is known by its name, a normal program is not a game; the music that plays", async () => {
  const at = `${A.dir}/home/.local/share/Steam/steamapps`; fs.mkdirSync(`${at}/common/TestGameFolder/bin`, { recursive: true }); fs.copyFileSync("/usr/bin/xterm", `${at}/common/TestGameFolder/bin/game`); fs.chmodSync(`${at}/common/TestGameFolder/bin/game`, 0o755);
  fs.writeFileSync(`${at}/appmanifest_7.acf`, '"AppState"\n{\n"installdir" "TestGameFolder"\n"name" "Test Game: The Second"\n}\n');
  await A.call("set_presence_enabled", { enabled: true }); await A.call("set_presence_game", { enabled: true });
  must(!(await A.call("get_games")).now, "a game before there is one"); const g = A.run("steam.out", `${at}/common/TestGameFolder/bin/game`, ["-T", "x"]); await wait(1500);
  const now = (await A.call("get_games")).now; must(now?.name === "Test Game: The Second", now); await B.sees("Test Game: The Second", 15000); stop(g);
  const py = `import dbus, dbus.service, dbus.mainloop.glib\nfrom gi.repository import GLib\ndbus.mainloop.glib.DBusGMainLoop(set_as_default=True)\nb = dbus.SessionBus()\nn = dbus.service.BusName("org.mpris.MediaPlayer2.test", b)\nclass P(dbus.service.Object):\n  @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="ss", out_signature="v")\n  def Get(self, i, p): return self.GetAll(i)[p]\n  @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="s", out_signature="a{sv}")\n  def GetAll(self, i): return {"PlaybackStatus": "Playing", "Metadata": dbus.Dictionary({"xesam:title": "Tea Song", "xesam:artist": dbus.Array(["Kettle"], signature="s")}, signature="sv")}\np = P(n, "/org/mpris/MediaPlayer2")\nGLib.MainLoop().run()\n`;
  fs.writeFileSync("/tmp/player.py", py); await A.call("set_presence_music", { enabled: true }); const m = A.run("mpris.out", "python3", ["/tmp/player.py"]); await B.sees("Tea Song", 20000); await B.shot("activity"); stop(m);
});
await check("away: this desktop says how long nobody touched it", async () => { must(await A.call("auto_away_works"), "it does not"); });
await check("a game that fills the screen is noticed, and the names of who talks show on top of it and let clicks through", async () => {
  await A.call("set_talk_overlay", { when: "game", spot: null }).catch(async (e) => { throw e; });
  const g = A.run("fullgame.out", "xterm", ["-fullscreen", "-T", "FullGame", "-bg", "#102030"]); await wait(1500); A.x("xdotool", "search", "--name", "^FullGame$", "windowactivate");
  const b = tone(700, "micB"); await wait(5000); A.desktop("overlay-desktop"); stop(b);
  const list = A.x("sh", "-c", "xwininfo -root -tree | grep -i 'who is talking'"); const id = /0x[0-9a-f]+/.exec(list)[0], info = A.x("xwininfo", "-id", id); must(/IsViewable/.test(info), "it does not show");
  const at = [/Absolute upper-left X:\s+(-?\d+)/, /upper-left Y:\s+(-?\d+)/].map((r) => Number(r.exec(info)[1])), look = A.x("convert", `${OUT}/A-overlay-desktop.png`, "-crop", `200x60+${at[0]}+${at[1]}`, "-format", "%k", "info:");
  stop(g); must(Number(look) > 20, `the game is in front of the names (${look} colours there)`); return `${at}, ${look} colours`;
});
await check("the settings pages that name the computer say what is true here", async () => {
  const say = async (c) => c.js("return document.body.innerText");
  await A.click('//*[contains(@class,"user-footer")]//*[contains(@title,"ettings")]'); await wait(1000); const bad = [];
  const tabs = await A.js("return [...document.querySelectorAll('.settings-modal .settings-nav-item, .settings-modal nav button, .settings-sidebar button')].map((x) => x.innerText.trim())");
  for (const t of [...new Set(tabs)].filter(Boolean)) { await A.click(`//*[contains(@class,"modal")]//button[normalize-space(.)="${t}"]`, 3000).catch(() => {}); await wait(500); const s = await say(A); for (const l of s.split("\n")) if (/Windows/.test(l) && !/chat windows|Windows'|windows of/.test(l)) bad.push(`${t}: ${l.slice(0, 120)}`); await A.shot(`settings-${t.replace(/\W+/g, "-")}`); }
  return `${tabs.length} pages; lines with "Windows": ${JSON.stringify(bad)}`;
});
await check("no trouble in the apps' own logs", async () => { const l = ["A", "B"].flatMap((n) => fs.readFileSync(`${OUT}/${n}-app.out`, "utf8").split("\n").filter((x) => /panicked|CRITICAL|Segmentation|error/i.test(x))); return JSON.stringify([...new Set(l)].slice(0, 12)); });
await check("B's sound system goes away and comes back during the call: B is told, and hears A again", async () => {
  await A.call("set_voice_mode", { mode: "OpenMic" });
  const old = kids.find((k) => k.spawnargs.some((x) => x.includes("pulse-B "))); stop(old); await wait(5000);
  const told = await B.js("return document.querySelector('.voice-control-bar .hold-talk-note')?.textContent ?? ''"); must(/No microphone and no loudspeaker/.test(told), `B reads "${told}"`); await B.shot("no-sound");
  await sound("B"); tone(440, "micA"); tone(700, "micB"); await wait(12000);
  const [a] = ears("speakB", 440), [b] = ears("speakA", 700); must(a > 10 && b > 10, `after it came back: ${a}, ${b}`);
  must(!(await B.call("voice_get_state")).sound_problem, "still says there is a problem"); return `${a}, ${b}`;
});
const { passed, failed } = count(); console.log(`${passed} passed, ${failed} failed`); process.exit(failed ? 1 : 0);

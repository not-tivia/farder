// Sharing the screen under Wayland, with the real app: sway without a screen, PipeWire, and the desktop's own "which screen?" service (set to
// choose by itself). B is on an ordinary invisible X11 desktop and watches. Runs in a container: see linux-app.sh.
import { execSync } from "node:child_process"; import fs from "node:fs";
import { App, OUT, button, check, count, go, must, person, skip, sound, stop, text, wait } from "./linux-lib.mjs";
const run = "/tmp/run/A", env = { XDG_RUNTIME_DIR: run, WLR_BACKENDS: "headless", WLR_LIBINPUT_NO_DEVICES: "1", WLR_RENDERER: "pixman", XDG_CURRENT_DESKTOP: "sway", XDG_SESSION_TYPE: "wayland", LIBGL_ALWAYS_SOFTWARE: "1" };
class Way extends App {
  async start() {
    fs.mkdirSync(run, { recursive: true, mode: 0o700 }); fs.mkdirSync(`${this.dir}/home/.config/xdg-desktop-portal-wlr`, { recursive: true });
    fs.writeFileSync(`${this.dir}/home/.config/xdg-desktop-portal-wlr/config`, "[screencast]\noutput_name=HEADLESS-1\nchooser_type=none\nmax_fps=30\n");
    fs.writeFileSync("/tmp/sway.conf", "output HEADLESS-1 resolution 1600x1000 bg #2040c0 solid_color\nfor_window [title=\"Farder\"] floating enable, border none, move position 380 190\nxwayland enable\n");
    fs.writeFileSync("/tmp/session.sh", `echo "$DBUS_SESSION_BUS_ADDRESS" > ${this.dir}/bus\nsway -c /tmp/sway.conf > ${OUT}/sway.out 2>&1 &\nsleep 2\nexport WAYLAND_DISPLAY=wayland-1 DISPLAY=:0\npipewire > ${OUT}/pw.out 2>&1 & sleep 1\nwireplumber > ${OUT}/wp.out 2>&1 &\npipewire-pulse > ${OUT}/pwp.out 2>&1 &\nsleep 1\n/usr/libexec/xdg-desktop-portal-wlr -l DEBUG > ${OUT}/wlr.out 2>&1 &\nsleep 1\n/usr/libexec/xdg-desktop-portal -v > ${OUT}/portal.out 2>&1 &\nsleep 1\nexec WebKitWebDriver --port=4471\n`);
    this.port = 4471; this.env = { ...env, HOME: `${this.dir}/home`, WAYLAND_DISPLAY: "wayland-1", DISPLAY: ":0", PULSE_SERVER: "" };
    go("A-app.out", "dbus-run-session", ["--", "bash", "/tmp/session.sh"], { ...env, HOME: `${this.dir}/home`, FARDER_DATA: `${this.dir}/data`, TAURI_WEBVIEW_AUTOMATION: "true", TAURI_AUTOMATION: "true", ...JSON.parse(process.env.EXTRA || "{}") }); await wait(9000);
    this.ses = "/session/" + (await this.wd("POST", "/session", { capabilities: { alwaysMatch: { "webkitgtk:browserOptions": { binary: process.env.APP, args: [] } } } })).sessionId;
    await this.wd("POST", `${this.ses}/timeouts`, { script: 60000 });
  }
  desktop(n) { execSync(`grim ${OUT}/A-${n}.png`, { env: { ...process.env, ...this.env } }); }
}
const A = new Way("A", 0), B = new App("B", 1); if (fs.existsSync("/usr/bin/pulseaudio")) await sound("B"); else fs.mkdirSync("/tmp/run/B", { recursive: true, mode: 0o700 });
await check("Farder starts under Wayland", async () => { await A.start(); await person(A, "Alice"); A.desktop("wayland"); await B.start(); await person(B, "Bob"); });
await check("what cannot work here says so: keys only in Farder's own window, no away by itself", async () => {
  must(!(await A.call("get_voice_keys")).everywhere, "keys claim to work everywhere"); must(!(await A.call("auto_away_works")), "sway tells nobody how long it was idle");
  const s = await A.call("list_display_sources"); must(s.length === 1 && s[0].id === "wayland:ask", s);
});
let sid;
await check("A shares the screen the desktop chose; B sees it", async () => {
  await A.click(text("Create a Server")); await A.type('//input[@placeholder="My Awesome Server"]', "Way"); await A.click(button("Next")); await A.click(button("Create Server")); await A.sees("general", 60000); await skip(A);
  await A.click('//*[@title="Create Invite"]'); await A.click(button("Create Invite Link")); await wait(4000); const link = await A.js("return document.querySelector('.invite-link-display input').value"); await A.click('//*[contains(@class,"modal-close")]');
  await B.click(text("Join a Server")); await B.type('//input[@placeholder="farder://server/invite-code"]', link); await B.click('//button[normalize-space(.)="Join"]'); await B.click('(//button[normalize-space(.)="Join"])[last()]', 8000).catch(() => {}); await B.sees("general", 60000); await skip(B);
  sid = (await A.call("get_saved_servers"))[0].id; await A.call("create_channel", { serverId: sid, name: "calls", channelType: "Voice", categoryId: null });
  for (const c of [A, B]) { await c.click('//*[contains(@class,"channel-item")][contains(.,"calls")]'); await c.find('//*[@title="Disconnect"]', 30000); }
  await A.call("voice_start_screen_share", { fps: 15, maxWidth: 1280, maxHeight: 720, sourceId: "wayland:ask", sound: "none", picture: true });
  await B.click('//button[@title="Join screen share"]', 15000); await wait(5000); await B.shot("watching-wayland");
  if (process.env.NO_DECODER) { const say = await B.js("return document.querySelector('.screen-stage-canvas')?.getAttribute('aria-label') ?? ''"); must(/openh264/.test(say), `without a decoder B reads "${say}"`); await A.call("voice_stop_screen_share"); return say; }
  const c = await B.js("const c = [...document.querySelectorAll('canvas')].filter((x) => x.width > 200).pop(); if (!c) return null; const d = c.getContext('2d').getImageData(40, 40, 1, 1).data; return [c.width, c.height, d[0], d[1], d[2]];");
  must(c && Math.abs(c[2] - 0x20) < 30 && Math.abs(c[3] - 0x40) < 30 && Math.abs(c[4] - 0xc0) < 30, `B sees ${c}`);
  await A.call("voice_stop_screen_share"); await wait(1000); must(!(await A.call("voice_get_state")).sharing, "still sharing"); return String(c);
});
await check("a second time; it ends when the screen goes away; without the desktop's part for it a plain sentence", async () => {
  await A.call("voice_start_screen_share", { fps: 15, maxWidth: 1280, maxHeight: 720, sourceId: "wayland:ask", sound: "none", picture: true }); await wait(1500);
  const sway = (c) => execSync(`swaymsg -s $(ls ${run}/sway-ipc.*) '${c}'`, { env: { ...process.env, ...env } });
  sway("create_output"); await wait(500); sway("output HEADLESS-1 disable"); await wait(3000); must(!(await A.call("voice_get_state")).sharing, "the shared screen is gone, and Farder still shares");
  execSync("pkill -f [x]dg-desktop-portal-wlr || true"); await wait(500);
  const e = await A.call("voice_start_screen_share", { fps: 15, maxWidth: 1280, maxHeight: 720, sourceId: "wayland:ask", sound: "none", picture: true }).then(() => "", String); must(e.length > 10, "no error"); return e;
});
const { passed, failed } = count(); console.log(`${passed} passed, ${failed} failed`); process.exit(failed ? 1 : 0);

// Pictures to look at, not a test by itself: every theme in WebKit, at the usual and at the smallest size, with the buddy list, a chat window
// and a pop-up. Then: a reply typed into the pop-up, moving and resizing the window by hand, the tray, a second start. See linux-app.sh.
import { execSync } from "node:child_process"; import fs from "node:fs"; import http from "node:http";
import { App, OUT, button, check, count, go, must, person, skip, sound, stop, text, wait } from "./linux-lib.mjs";
const A = new App("A", 0), B = new App("B", 1); await sound("A", "B");
const win = (name) => { for (let i = 0; ; i++) try { return find(name); } catch (e) { if (i > 5) return []; } };
const find = (name) => A.x("xdotool", "search", "--onlyvisible", "--name", name).split("\n").filter(Boolean);
const box = (id) => { const t = A.x("xdotool", "getwindowgeometry", "--shell", id); return Object.fromEntries([...t.matchAll(/(\w+)=(-?\d+)/g)].map((m) => [m[1], Number(m[2])])); };
const main = () => win("^Farder$").find((w) => box(w).WIDTH > 700);
const size = (w, h) => A.x("xdotool", "windowsize", "--sync", main(), String(w), String(h)), place = (x, y) => A.x("xdotool", "windowmove", "--sync", main(), String(x), String(y));
// WEB=1: only the chat service, with the marks of the self-test, under which no window of Farder takes the keyboard.
const { WEB } = process.env; let pkB, ch, mainId;
await check("two people who talk", async () => {
  A.more = { FARDER_ONE_COPY: "1" }; if (WEB) A.more = { FARDER_TEST_MONITOR: "only", FARDER_TEST_WEB_DISCORD: "http://127.0.0.1:8391/" }; await A.start("2000x1100"); await person(A, "Alice"); await B.start(); await person(B, "Bob");
  await A.click(text("Create a Server")); await A.type('//input[@placeholder="My Awesome Server"]', "Tea"); await A.click(button("Next")); await A.click(button("Create Server")); await A.sees("general", 60000); await skip(A);
  await A.click('//*[@title="Create Invite"]'); await A.click(button("Create Invite Link")); await wait(4000); const link = await A.js("return document.querySelector('.invite-link-display input').value"); await A.click('//*[contains(@class,"modal-close")]');
  await B.click(text("Join a Server")); await B.type('//input[@placeholder="farder://server/invite-code"]', link); await B.click('//button[normalize-space(.)="Join"]'); await B.click('(//button[normalize-space(.)="Join"])[last()]', 8000).catch(() => {}); await B.sees("general", 60000); await skip(B);
  for (const [c, w] of [[A, "Shall we have tea? \u{1F375}"], [B, "Yes! `kettle on`"], [A, "**Lovely**, at four. https://farder.xyz"]]) { /* the driver cannot type an emoji */ await c.click('//textarea[contains(@placeholder,"message")]'); await c.js("document.execCommand('insertText', false, arguments[0])", w); await c.keys("\uE007"); await wait(800); }
  await A.call("create_channel", { serverId: (await A.call("get_saved_servers"))[0].id, name: "calls", channelType: "Voice", categoryId: null });
  must(await A.js("return [...document.querySelectorAll('.message-content')].some((m) => /tea\\?/.test(m.textContent) && (m.querySelector('img') || /\\u{1F375}/u.test(m.textContent)))"), await A.js("return document.querySelector('.message-content').outerHTML"));
  pkB = await B.call("get_public_key"); await wait(1000);
});
if (!WEB) await check("every theme, two sizes, with the buddy list next to it", async () => {
  mainId = main(); await A.call("open_buddy_list"); await wait(4000);
  const list = await A.call("list_themes"); must(list.length === 9, `${list.length} themes`);
  for (const t of list) {
    await A.call("set_active_theme", { id: t.id }); await A.js("return new Promise((r) => window.__TAURI_INTERNALS__.invoke('load_theme_css', { id: arguments[0] }).then((c) => { document.getElementById('active-theme').textContent = c; document.documentElement.dataset.theme = arguments[0]; r(); }))", t.id).catch(() => {});
    await place(20, 20); await size(1200, 800); await wait(1500); A.desktop(`theme-${t.id}`);
    await size(900, 560); await wait(900); A.desktop(`small-${t.id}`);
    const wide = await A.js("return document.documentElement.scrollWidth - innerWidth"); must(wide <= 0, `${t.id}: ${wide} px too wide at 900x560`);
  }
});
if (!WEB) await check("the window is moved by its title bar and made larger at its corner, by the mouse", async () => {
  await place(100, 100); await size(1000, 700); await wait(800); const id = main(), a = box(id);
  const drag = (x, y, dx, dy) => { A.x("xdotool", "mousemove", String(x), String(y), "mousedown", "1"); for (let i = 1; i <= 10; i++) { A.x("xdotool", "mousemove", String(x + dx * i / 10), String(y + dy * i / 10)); execSync("sleep 0.05"); } A.x("xdotool", "mouseup", "1"); };
  drag(a.X + 300, a.Y + 12, 200, 80); await wait(600); const b = box(id); must(Math.abs(b.X - a.X - 200) < 30 && Math.abs(b.Y - a.Y - 80) < 30, `moved ${b.X - a.X}, ${b.Y - a.Y}`);
  drag(b.X + b.WIDTH - 3, b.Y + b.HEIGHT - 3, 120, 60); await wait(600); const c = box(id); must(Math.abs(c.WIDTH - b.WIDTH - 120) < 30 && Math.abs(c.HEIGHT - b.HEIGHT - 60) < 30, `grew ${c.WIDTH - b.WIDTH}, ${c.HEIGHT - b.HEIGHT}`);
  return `${b.X - a.X},${b.Y - a.Y} and ${c.WIDTH - b.WIDTH},${c.HEIGHT - b.HEIGHT}`;
});
if (!WEB) await check("a chat window: written in it by hand, B reads it", async () => {
  const srv = (await A.call("get_saved_servers"))[0].id, info = await A.call("get_server_info_v2", { serverId: srv }).catch(() => null);
  ch = info ? JSON.stringify(info).match(/"id":(\d+),"name":"general"/)?.[1] : null;
  await A.call("chat_open", { serverId: srv, channelId: Number(ch ?? 1), title: "Tea" }); await wait(4000);
  const id = win("Tea")[0]; must(id, "no chat window"); const b = box(id); A.x("xdotool", "windowactivate", "--sync", id); A.x("xdotool", "mousemove", String(b.X + b.WIDTH / 2 | 0), String(b.Y + b.HEIGHT - 45), "click", "1"); await wait(400);
  A.x("xdotool", "type", "--delay", "30", "typed in the small window"); A.x("xdotool", "key", "Return"); await wait(1500); A.desktop("chat-window"); await B.sees("typed in the small window", 5000); A.x("wmctrl", "-i", "-c", id);
});
if (!WEB) await check("a pop-up shows over other programs without taking the keyboard, and a reply can be typed into it", async () => {
  const other = A.run("other.out", "xterm", ["-T", "Work", "-geometry", "100x40+300+200"]); await wait(1500); A.x("xdotool", "search", "--name", "^Work$", "windowactivate", "--sync"); await wait(500);
  A.x("xdotool", "windowminimize", main() ?? win("^Farder$")[0]); await wait(1500);
  await B.click('//textarea[contains(@placeholder,"message")]'); await B.js("document.execCommand('insertText', false, '@Alice the tea is ready')"); await wait(500); await B.keys("\uE007"); await wait(500); await B.keys("\uE007").catch(() => {}); await wait(3000);
  A.desktop("popup"); must(A.x("xdotool", "getactivewindow", "getwindowname") === "Work", `the keyboard is at ${A.x("xdotool", "getactivewindow", "getwindowname")}`);
  const pop = box(win("Farder notification")[0]); must(pop.HEIGHT < 140, `the pop-up is ${pop.HEIGHT} high`);
  const spot = (y) => { A.x("xdotool", "mousemove", String(pop.X + 50), String(pop.Y + y)); execSync("sleep 0.3"); A.x("xdotool", "click", "1"); };
  spot(pop.HEIGHT - 30); await wait(1000); A.x("xdotool", "type", "--delay", "40", "coming"); await wait(300); A.desktop("popup-reply"); A.x("xdotool", "key", "Return"); await B.sees("coming", 8000); stop(other); return `${pop.WIDTH}x${pop.HEIGHT}`;
});
if (WEB) await check("a chat service's window: the message its page announces comes as Farder's own pop-up (a page of ours)", async () => {
  let asked = "", clicked = 0;
  const site = http.createServer((q, r) => { if (q.url.startsWith("/said")) { asked = decodeURIComponent(q.url.slice(6)); return r.end(); } if (q.url === "/clicked") { clicked++; return r.end(); }
    r.writeHead(200, { "Content-Type": "text/html" }); r.end(`<title>Discord</title><h1>Pretend Discord</h1><script>fetch("/said?" + Notification.permission); setTimeout(() => { const n = new Notification("ann", { body: "kettle is on" }); n.onclick = () => fetch("/clicked"); }, 9000);</script>`); });
  await new Promise((ok) => site.listen(8391, "127.0.0.1", ok));
  await A.call("set_web_chats_enabled", { service: "discord", enabled: true }); await wait(13000); A.desktop("web-popup");
  must(asked === "granted", `the page was told "${asked}"`); const pop = win("Farder notification")[0]; must(pop, "no pop-up"); const b = box(pop);
  A.x("xdotool", "mousemove", String(b.X + 100), String(b.Y + 35)); execSync("sleep 0.3"); A.x("xdotool", "click", "1"); await wait(3000); A.desktop("web-window"); site.close(); site.closeAllConnections?.();
  await A.call("set_web_chats_enabled", { service: "discord", enabled: false }); await wait(1000); must(clicked === 1, `the page heard ${clicked} clicks`);
});
if (!WEB) await check("closing puts Farder in the tray; a second start brings it back", async () => {
  const tray = A.run("tray.out", "python3", ["/kit/linux-tray.py"]); await wait(1500);
  A.x("wmctrl", "-i", "-a", mainId); await wait(1000); must(main(), "the window does not come back up"); A.x("wmctrl", "-i", "-c", mainId); await wait(1500);
  must(!main(), "still on screen"); must(await A.call("get_public_key"), "it ended");
  execSync(`timeout 20 ${process.env.APP}`, { env: { ...process.env, ...A.env, FARDER_DATA: `${A.dir}/data`, FARDER_ONE_COPY: "1" } }); await wait(1500); return main() ? "hidden, and back" : must(false, "a second start does not bring it back");
});
if (!WEB) await check("a new account: Farder closes and opens again, empty", async () => {
  const owner = () => A.x("xdotool", "getwindowpid", main()), before = owner();
  await A.call("switch_account", { id: null }).catch(() => {}); await wait(9000); must(main(), "no window");
  const after = owner(); must(after !== before, "the same program still runs"); A.desktop("new-account"); return `${before} -> ${after}`;
});
const { passed, failed } = count(); console.log(`${passed} passed, ${failed} failed`); process.exit(failed ? 1 : 0);

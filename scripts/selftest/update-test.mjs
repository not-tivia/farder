// The updater, for real: installs a TEST build of Farder, offers it updates from a small web server on this PC, and
// looks at what it does. Run WITH WINDOWS NODE, after update-test.ps1 made the two installers:
//
//   node scripts\selftest\update-test.mjs <folder with the installers>
//
// The test build has its own name ("Farder Update Test"), its own signing key, its own data folder and its own
// install folder, all under <folder>. The person's Farder and ~\.farder are never touched (checked at the end).
import { chromium } from "playwright-core";
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { spawn, spawnSync } from "node:child_process";

const ROOT = path.resolve(process.argv[2]);
const APP = path.join(ROOT, "app"), DATA = path.join(ROOT, "data"), EXE = path.join(APP, "farder-client.exe");
const PORT = 8977, CDP = 9233, NAME = "Farder Update Test";
const OLD = "0.1.0", NEW = "0.2.0";
const exeOf = (v) => path.join(ROOT, `${NAME}_${v}_x64-setup.exe`);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failed = 0;

/** Force the app closed, its icon next to the clock included. */
function end() {
  const ids = running().map((p) => p.split(" ")[0]); if (!ids.length) return;
  const drop = path.join(import.meta.dirname, "drop-tray-icon.ps1");
  spawnSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", `. '${drop}'; ${ids.map((i) => `$null = Remove-TrayIcon ${i}; Stop-Process -Id ${i} -Force`).join("; ")}`], { windowsHide: true });
}
async function check(name, fn) {
  try { const d = await fn(); console.log(`PASS ${name}${d ? "  -- " + d : ""}`); }
  catch (e) {
    failed++; console.log(`FAIL ${name}  -- ${String(e.message || e).split("\n")[0]}`);
    const open = browser?.contexts()[0]?.pages().find((p) => /tauri/.test(p.url()));
    await open?.screenshot({ path: path.join(ROOT, `fail-${failed}.png`), timeout: 5000 }).catch(() => {});
    // An app left open would make the next checks fail too: they would look at the old one.
    end();
    await browser?.close().catch(() => {});
  }
}
function expect(ok, what) { if (!ok) throw new Error(what); }
async function until(what, ms, fn) {
  for (const end = Date.now() + ms; Date.now() < end; await sleep(300)) if (await fn()) return;
  throw new Error("waited in vain: " + what);
}
const ps = (cmd) => spawnSync("powershell.exe", ["-NoProfile", "-Command", cmd], { encoding: "utf8", windowsHide: true }).stdout.trim();
const running = () => ps(`Get-Process | ? { $_.Path -like '${APP}\\*' } | % { "$($_.Id) $($_.ProcessName)" }`).split(/\r?\n/).filter(Boolean);
const installed = () => ps(`(Get-Item '${EXE}').VersionInfo.ProductVersion`);
const traces = () => ps(`@(Get-ItemProperty HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\* | ? DisplayName -eq '${NAME}').Count; @(Get-ChildItem -Recurse "$env:APPDATA\\Microsoft\\Windows\\Start Menu","$env:USERPROFILE\\Desktop" -Filter '${NAME}*' -ErrorAction SilentlyContinue).Count`).split(/\r?\n/).join(",");
const LINK = "farder-update-test";
/** What Windows opens for a link of this app: the program, and what it is handed. */
const opens = () => ps(`(Get-ItemProperty 'HKCU:\\Software\\Classes\\${LINK}\\shell\\open\\command' -ErrorAction SilentlyContinue).'(default)'`);
const realData = () => ps(`if (Test-Path "$env:USERPROFILE\\.farder") { (Get-ChildItem -Recurse -Force "$env:USERPROFILE\\.farder" | sort LastWriteTime | select -Last 1).LastWriteTime.Ticks } else { 'none' }`);

// ---- the update site ----
const files = {}; // name -> string | Buffer
const asked = [];
const site = http.createServer((q, r) => {
  const name = decodeURIComponent(q.url.slice(1));
  asked.push(name);
  if (!(name in files)) { r.writeHead(404).end(); return; }
  r.writeHead(200).end(files[name]);
});
await new Promise((ok) => site.listen(PORT, "127.0.0.1", ok));
const sig = (v) => fs.readFileSync(exeOf(v) + ".sig", "utf8").trim();
function offer(list, { version = NEW, body = fs.readFileSync(exeOf(NEW)), signature = sig(NEW) } = {}) {
  const file = `setup-${list}.exe`;
  files[file] = body;
  files[`${list}.json`] = JSON.stringify({ version, notes: "What is new", platforms: { "windows-x86_64": { url: `http://127.0.0.1:${PORT}/${file}`, signature } } });
}
function clear() { for (const k of Object.keys(files)) delete files[k]; asked.length = 0; }

// ---- the app ----
function install(v) {
  const r = spawnSync(`"${exeOf(v)}" /S /D=${APP}`, { shell: true, windowsHide: true });
  expect(r.status === 0, `installer ended with ${r.status}`);
  expect(installed().startsWith(v), `installed ${installed()}, wanted ${v}`);
}
let browser;
async function start(mode, args = []) {
  expect(screenFree(), "no screen is free for tests any more");
  if (mode) {
    fs.mkdirSync(DATA, { recursive: true });
    const f = path.join(DATA, "settings.json");
    const s = fs.existsSync(f) ? JSON.parse(fs.readFileSync(f, "utf8")) : {};
    fs.writeFileSync(f, JSON.stringify({ ...s, update_mode: mode, close_to_tray: false, notification_popup_style: "off" }));
  }
  spawn(EXE, args, { detached: true, stdio: "ignore", env: { ...process.env, FARDER_ONE_COPY: "1", FARDER_AUDIO_BACKEND: "mock", WEBVIEW2_USER_DATA_FOLDER: path.join(ROOT, "webview"), WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${CDP}` } }).unref();
  let page;
  await until("the app's window", 40000, async () => {
    browser = await chromium.connectOverCDP(`http://127.0.0.1:${CDP}`).catch(() => null);
    page = browser?.contexts()[0].pages().find((p) => /tauri/.test(p.url()) && !/[?&](buddy|chat|notify|strip)=/.test(p.url()));
    return page && page.evaluate(() => !!window.__TAURI_INTERNALS__).catch(() => false);
  });
  page.setDefaultTimeout(15000);
  return page;
}
const call = (page, cmd, args = {}) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
async function quit(page) {
  await call(page, "plugin:window|close", { label: "main" }).catch(() => {});
  await until("the app to end", 30000, () => running().length === 0);
  await browser?.close().catch(() => {});
}
/** The installer of an update runs after the app is gone. */
const settle = (v) => until(`version ${v} on disk`, 90000, () => installed().startsWith(v));

// ---- the checks ----
expect(!fs.existsSync(APP), `${APP} exists already; remove it first`);
// The test build puts its windows on the second monitor (test_window.rs). test-screen.ps1 says whether that is possible.
const screenFree = () => /^(second|only)$/.test(ps(`& '${path.join(import.meta.dirname, "test-screen.ps1")}'`));
expect(screenFree(), "no screen is free for tests: this test never opens a window on the main one");
// The installer closes every running Farder first, by its program name, also ones that are not this test's.
expect(ps("@(Get-Process farder-client -ErrorAction SilentlyContinue).Count") === "0", "another Farder is running: the installer would close it");
const before = realData();
let page;
await check("the installer installs without a window, and the app starts", async () => { install(OLD); page = await start("off"); const s = await call(page, "get_update_status"); expect(s.current === OLD && s.unavailable === null, JSON.stringify(s)); });
await check("off: no request at all; Check now does ask", async () => {
  offer("latest"); await sleep(9000);
  expect(asked.length === 0, "asked for " + asked);
  const s = await call(page, "check_for_updates");
  expect(s.offers.length === 1 && !s.offers[0].ready && !asked.includes("setup-latest.exe"), JSON.stringify(s));
  await quit(page); expect(installed().startsWith(OLD), "it updated by itself");
});
await check("ask me: finds it by itself, downloads nothing, quitting installs nothing", async () => {
  clear(); offer("latest"); page = await start("ask");
  await until("the offer", 20000, async () => (await call(page, "get_update_status")).offers.length === 1);
  await sleep(2000); expect(asked.join() === "latest.json", "asked for " + asked);
  await quit(page); await sleep(4000); expect(installed().startsWith(OLD), "it updated by itself");
});
await check("automatic leaves an optional release alone; Check now shows it as optional", async () => {
  clear(); offer("optional"); page = await start("auto"); await sleep(9000);
  expect(asked.join() === "latest.json", "asked for " + asked);
  const s = await call(page, "check_for_updates");
  expect(s.offers.length === 1 && s.offers[0].optional && !s.offers[0].ready && !asked.includes("setup-optional.exe"), JSON.stringify(s));
  await quit(page); await sleep(4000); expect(installed().startsWith(OLD), "it installed an optional release by itself");
});
async function refused(name, o, reason) {
  await check(`automatic refuses ${name}, and so does a click`, async () => {
    clear(); offer("latest", o); page = await start("auto");
    await until("the download", 30000, () => asked.includes("setup-latest.exe")); await sleep(4000);
    const s = await call(page, "get_update_status"); expect(!s.offers.some((x) => x.ready), "it was accepted");
    const err = await call(page, "install_update", { version: s.offers[0].version }).then(() => "installed!", String);
    expect(reason.test(err), err);
    await quit(page); await sleep(4000); expect(installed().startsWith(OLD), "it was installed");
    return err.slice(0, 140);
  });
}
const flipped = Buffer.from(fs.readFileSync(exeOf(NEW))); flipped[flipped.length >> 1] ^= 1;
await refused("an installer with one changed bit", { body: flipped }, /signature/i);
await refused("an installer signed with another key", { signature: fs.readFileSync(path.join(ROOT, "wrong-key.sig"), "utf8").trim() }, /key|signature/i);
await refused("the old version dressed up as a new one", { version: "0.3.0", body: fs.readFileSync(exeOf(OLD)), signature: sig(OLD) }, /signed|version/i);
await refused("an old version whose signature names no version", { version: "0.3.0", body: fs.readFileSync(exeOf(OLD)), signature: fs.readFileSync(path.join(ROOT, "no-version.sig"), "utf8").trim() }, /does not specify the version/i);
await check("an older version is not offered", async () => {
  clear(); offer("latest", { version: "0.0.9" }); page = await start("ask"); await sleep(6000);
  const s = await call(page, "check_for_updates"); expect(s.offers.length === 0, JSON.stringify(s)); await quit(page);
});

await check("the Updates page and the notice, on screen", async () => {
  clear(); offer("latest"); offer("optional"); page = await start("ask");
  const pins = page.locator('input[aria-label="PIN entry"]');
  await page.getByText("Create identity").first().waitFor({ timeout: 30000 });
  await pins.nth(0).fill("1234"); await pins.nth(1).fill("1234");
  await page.getByRole("button", { name: /saved it/ }).click({ timeout: 60000 });
  await page.getByPlaceholder("Display name").fill("Una"); await page.getByRole("button", { name: "Continue" }).click();
  await page.getByText("Create a Server").click(); await page.getByPlaceholder("My Awesome Server").fill("Update test");
  await page.getByRole("button", { name: "Next" }).click(); await page.getByRole("button", { name: "Create Server" }).click();
  await page.getByText("general").first().waitFor({ timeout: 60000 });
  const skip = page.getByRole("button", { name: /Skip/ }); if (await skip.waitFor({ timeout: 6000 }).then(() => 1, () => 0)) await skip.click();
  await page.locator(".channel-item", { hasText: "general" }).first().click();
  await page.locator(".update-banner", { hasText: `Farder ${NEW} is out.` }).waitFor();
  await page.screenshot({ path: path.join(ROOT, "banner.png") });
  await page.getByRole("button", { name: "Your settings" }).click(); await page.getByRole("button", { name: "Updates", exact: true }).click();
  await page.getByRole("button", { name: "Check now" }).click();
  await page.getByText(`Farder ${NEW} (optional)`).waitFor();
  await page.screenshot({ path: path.join(ROOT, "settings.png") });
  await page.getByRole("button", { name: "About Farder", exact: true }).click(); await page.getByText(`Farder ${OLD}`, { exact: true }).waitFor();
  await page.getByRole("button", { name: "Everybody else's work in it" }).click(); await page.locator(".about-text", { hasText: "openh264" }).waitFor();
  await page.screenshot({ path: path.join(ROOT, "about.png") });
  await page.getByRole("button", { name: "Updates", exact: true }).click();
  await page.getByRole("button", { name: /^Automatic/ }).click();
  await until("the setting", 5000, async () => (await call(page, "get_update_status")).mode === "auto");
});
await check("automatic, hosting a server: downloads quietly, installs at quit, does not start again", async () => {
  await quit(page); clear(); offer("latest");
  // Both versions carry the same server program: a few bytes at its end make the old one recognisable.
  const server = path.join(APP, "farder-server.exe"), size = fs.statSync(server).size;
  fs.appendFileSync(server, "old one");
  page = await start("auto");
  await page.locator('input[aria-label="PIN entry"]').first().fill("1234");
  await until("the hosted server", 40000, () => running().some((p) => /farder-server/.test(p)));
  const pid = running().find((p) => /farder-client/.test(p));
  await until("the download", 30000, async () => (await call(page, "get_update_status")).offers.some((o) => o.ready));
  await sleep(3000); expect(running().includes(pid) && installed().startsWith(OLD), "it restarted by itself");
  await quit(page); await settle(NEW); await sleep(6000);
  expect(running().length === 0, "it started again: " + running());
  expect(fs.statSync(server).size === size, "the server program was not replaced");
});
await check("the new version opens the same identity and server, and is up to date", async () => {
  page = await start(); const s = await call(page, "get_update_status"); expect(s.current === NEW, s.current);
  await page.locator('input[aria-label="PIN entry"]').first().fill("1234");
  await page.getByText("general").first().waitFor({ timeout: 60000 });
  expect((await call(page, "check_for_updates")).offers.length === 0, "offered itself"); await quit(page);
});
await check("Restart now: closes, updates and opens again by itself, with the same data", async () => {
  clear(); offer("latest"); install(OLD); page = await start("ask");
  await until("the offer", 20000, async () => (await call(page, "get_update_status")).offers.length === 1);
  const mark = Date.now(); void call(page, "install_update", { version: NEW }).catch(() => {});
  await settle(NEW); await until("the app to come back", 40000, () => running().some((p) => /farder-client/.test(p)));
  await sleep(5000); await browser?.close().catch(() => {});
  return `back after ${Math.round((Date.now() - mark) / 1000 - 5)} s`;
});

await check("Windows opens links of this app with it, and it has its own icon, name and maker", async () => {
  const o = opens(); expect(o.toLowerCase().includes(EXE.toLowerCase()) && o.includes("%1"), "links open: " + (o || "nothing"));
  const [maker, version] = ps(`$u = Get-ItemProperty HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\* | ? DisplayName -eq '${NAME}'; $u.Publisher; $u.DisplayVersion`).split(/\r?\n/);
  expect(maker === "Farder" && version === NEW, `${maker} ${version}`);
  return o;
});
/** The copy the installer opened again: without the port this test looks through. */
async function closeAll() {
  end();
  await until("the app to end", 15000, () => running().length === 0);
}
await closeAll();
await check("an invite link given to the app asks before joining: when it was closed, and when it runs already", async () => {
  const link = (n) => `farder://127.0.0.1:9/testlink${n}`, asks = () => page.getByRole("button", { name: "Join", exact: true });
  page = await start(undefined, [link(1)]);
  await page.locator('input[aria-label="PIN entry"]').first().fill("1234");
  await asks().waitFor({ timeout: 60000 }); await page.screenshot({ path: path.join(ROOT, "link.png") });
  await page.getByRole("button", { name: "Cancel", exact: true }).click(); await asks().waitFor({ state: "detached" });
  const before = running().filter((p) => /farder-client/.test(p)).join();
  spawn(EXE, [link(2)], { detached: true, stdio: "ignore", env: { ...process.env, FARDER_ONE_COPY: "1" } }).unref();
  await asks().waitFor({ timeout: 20000 }); await sleep(2000);
  expect(running().filter((p) => /farder-client/.test(p)).join() === before, "a second copy stayed open");
  await page.getByRole("button", { name: "Cancel", exact: true }).click(); await quit(page);
});
await check("the licences are in the installed app", async () => {
  page = await start(); const sizes = await page.evaluate(() => Promise.all(["farder.txt", "third-party.txt"].map(async (f) => { const t = await (await fetch("/licenses/" + f)).text(); return [t.length, /AFFERO|Made from:/.test(t)]; })));
  expect(sizes[0][0] > 30000 && sizes[1][0] > 500000 && sizes.every((x) => x[1]), JSON.stringify(sizes)); await quit(page);
});

// ---- leave nothing ----
await check("uninstalling leaves no entry, shortcut or program", async () => {
  await closeAll();
  spawnSync(`"${path.join(APP, "uninstall.exe")}" /S`, { shell: true, windowsHide: true });
  await until("no trace", 40000, () => traces() === "0,0" && !fs.existsSync(EXE) && !opens());
});
await check("the person's own Farder data was not touched", async () => { expect(realData() === before, `${before} -> ${realData()}`); });
site.close();
console.log(failed ? `UPDATE TEST FAILED (${failed})` : "UPDATE TEST PASSED");
process.exit(failed ? 1 : 0);

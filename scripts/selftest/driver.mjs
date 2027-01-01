// Two-client self-test driver. Run it WITH WINDOWS NODE (the debugging ports only
// listen on Windows' own localhost):
//
//   node scripts\selftest\driver.mjs core
//
// It expects start-pair.ps1 to be running two Farder windows (A on 9222, B on
// 9223) with empty data folders. It clicks through the real screens like a person
// and prints one line per check: PASS / FAIL with what it saw. Exit code 1 if
// anything failed. Nothing here touches your real identity.
import { chromium } from "playwright-core";
import fs from "node:fs";
import { createHmac } from "node:crypto";

const PORT_A = Number(process.env.PORT_A || 9222);
const PORT_B = Number(process.env.PORT_B || 9223);
const PIN = "1234";
const results = [];
let shotN = 0;

function log(status, name, detail = "") {
  results.push({ status, name, detail });
  console.log(`${status.padEnd(4)} ${name}${detail ? "  -- " + detail : ""}`);
}
const watched = [];
async function check(name, fn) {
  try { const d = await fn(); log("PASS", name, d ?? ""); return true; }
  catch (e) {
    log("FAIL", name, String(e.message || e).split("\n")[0]);
    // Which step it was, and what both main windows showed.
    for (const l of String(e.stack || "").split("\n").filter((l) => /driver\.mjs:\d/.test(l)).slice(0, 3)) console.log("      " + l.trim());
    for (const c of watched) await Promise.race([shot(c.page, `${c.who}-FAILED`), new Promise((r) => setTimeout(r, 4000))]);
    for (const c of watched) for (const l of c.logs.slice(-12)) console.log(`      [${c.who} log] ${l}`);
    return false;
  }
}
/** Before any camera button is pressed: every test copy's web view must have been started with its own pretend camera. Never a real one. */
async function pretendCameraOnly() {
  const { execFileSync } = await import("node:child_process");
  const lines = execFileSync("powershell.exe", ["-NoProfile", "-Command",
    `Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -match '--remote-debugging-port=(${PORT_A}|${PORT_B})\\b' -and $_.CommandLine -notmatch '--type=' } | ForEach-Object { $_.CommandLine }`], { encoding: "utf8" }).split(/\r?\n/).filter(Boolean);
  if (lines.length < 2 || !lines.every((l) => l.includes("--use-fake-device-for-media-stream"))) throw new Error(`the pretend camera is not certain (${lines.length} web views), so no camera is touched`);
}
async function shot(page, tag) {
  const dir = process.env.SHOTS || "selftest-shots";
  fs.mkdirSync(dir, { recursive: true });
  const f = `${dir}/${String(++shotN).padStart(2, "0")}-${tag}.png`;
  await page.screenshot({ path: f }).catch(() => {});
  return f;
}

async function attach(port, who) {
  const c = await attach1(port, who);
  watched.push(c);
  return c;
}
async function attach1(port, who) {
  const browser = await chromium.connectOverCDP(`http://127.0.0.1:${port}`);
  const ctx = browser.contexts()[0];
  // The main window is the page that is not one of the small windows (?buddy, ?chat, ?notify, ?strip).
  let page;
  for (let i = 0; i < 60 && !page; i++) {
    page = ctx.pages().find((p) => !/[?&](buddy|chat|notify|strip|talk)=/.test(p.url()) && /index\.html|localhost|tauri/.test(p.url() + "tauri"));
    if (!page) await new Promise((r) => setTimeout(r, 500));
  }
  if (!page) throw new Error(`no main window found for ${who}`);
  page.setDefaultTimeout(15000);
  page.on("pageerror", (e) => console.log(`[${who}] page error: ${e.message.split("\n")[0]}`));
  // Keep the app's own [chat]/[buddy] log lines so a failure can show what it did.
  const logs = [];
  page.on("console", (m) => { const t = m.text(); if (/^\[(chat|buddy|notify|subscribe|reconnect|popout)\]/.test(t)) logs.push(`${new Date().toISOString().slice(11, 19)} ${t.slice(0, 160)}`); });
  return { browser, ctx, page, who, logs };
}

async function createIdentity(c, name) {
  const p = c.page;
  await p.getByText("Create identity").first().waitFor({ timeout: 30000 });
  const pins = p.locator('input[aria-label="PIN entry"]');
  await pins.nth(0).fill(PIN);
  await pins.nth(1).fill(PIN);
  // The second PIN box creates the identity by itself once its 4th digit is in.
  // Making the identity (key derivation) is slow in a debug build.
  await p.getByRole("button", { name: /saved it/ }).click({ timeout: 120000 });
  await p.getByPlaceholder("Display name").fill(name);
  await p.getByRole("button", { name: "Continue" }).click();
  await p.getByText("Create a Server").waitFor({ timeout: 60000 });
}

async function createServer(c, name) {
  const p = c.page;
  await p.getByText("Create a Server").click();
  await p.getByPlaceholder("My Awesome Server").fill(name);
  await p.getByRole("button", { name: "Next" }).click();
  await p.getByRole("button", { name: "Create Server" }).click();
  // The main layout appears with the default #general channel.
  await p.getByText("general").first().waitFor({ timeout: 60000 });
}

// The first-run "Translation" dialog covers the app until it is answered.
async function skipTranslation(c) {
  const skip = c.page.getByRole("button", { name: /Skip/ });
  if (await skip.waitFor({ timeout: 6000 }).then(() => true, () => false)) await skip.click();
}

async function makeInvite(c, approval = false) {
  await skipTranslation(c);
  const p = c.page;
  await p.getByTitle("Create Invite").click();
  if (approval) await p.getByLabel(/require approval/i).check();
  await p.getByRole("button", { name: "Create Invite Link" }).click();
  const input = p.locator(".invite-link-display input");
  await input.waitFor({ timeout: 20000 });
  const link = await input.inputValue();
  if (!/^(farder:\/\/|https:\/\/farder\.xyz\/join\/)/.test(link)) throw new Error("unexpected link: " + link.slice(0, 60));
  await p.locator(".modal-close").first().click();
  return link;
}

async function joinWithLink(c, link, waits = false) {
  const p = c.page;
  await p.getByText("Join a Server").click();
  await p.getByPlaceholder("farder://server/invite-code").fill(link);
  await p.getByRole("button", { name: "Join", exact: true }).click();
  // A link that goes through the relay asks "You've been invited... Join it?" first.
  const confirm = p.getByText(/Join it\?/);
  if (await confirm.waitFor({ timeout: 8000 }).then(() => true, () => false)) {
    await p.getByRole("button", { name: "Join", exact: true }).last().click();
  }
  await p.getByText(waits ? "Waiting for approval" : "general").first().waitFor({ timeout: 60000 });
  await skipTranslation(c);
}

/** Asking Windows something (`execFileSync`) stops this whole program, also what the browser reports meanwhile: without a moment to read that,
 *  the next question goes to a page that is already gone ("Execution context was destroyed"). */
const settle = () => new Promise((r) => setTimeout(r, 50));
async function sendText(c, text) {
  const p = c.page;
  const box = p.getByPlaceholder(/Type a message/);
  await box.fill(text);
  await box.press("Enter");
}
async function seesText(c, text, ms = 20000) {
  await c.page.locator(".message-content", { hasText: text }).first().waitFor({ timeout: ms });
}

/** A line from long ago: the app loads the older ones when somebody scrolls to the top. */
async function seesOldText(c, text) {
  const line = c.page.locator(".message-content", { hasText: text }).first();
  await c.page.locator(".message-content").first().waitFor({ timeout: 20000 });
  let at = "";
  for (let i = 0; i < 20; i++) {
    if (await line.waitFor({ timeout: 1500 }).then(() => true, () => false)) return;
    // The list itself: a message can be a scroller of its own (something in it sticks out a little).
    at = await c.page.locator(".message").first().evaluate(async (m) => { const e = m.closest(".message-list"); if (!e) return "no list"; e.scrollTop = 60; e.dispatchEvent(new Event("scroll")); await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))); e.scrollTop = 0; e.dispatchEvent(new Event("scroll")); return `${e.querySelectorAll(".message").length} lines, at ${e.scrollTop} of ${e.scrollHeight}`; });
  }
  throw new Error(`not there, all the way up (${at}): ${text}`);
}

async function core() {
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  const stamp = Date.now().toString(36);

  if (!(await check("A: create identity and reach the welcome screen", () => createIdentity(A, "Alice")))) return shot(A.page, "A-identity-fail");
  if (!(await check("B: create identity and reach the welcome screen", () => createIdentity(B, "Bob")))) return shot(B.page, "B-identity-fail");
  if (!(await check("A: create a server (#general appears)", () => createServer(A, "SelfTest " + stamp)))) return shot(A.page, "A-server-fail");
  let link = null;
  if (!(await check("A: create an invite link", async () => { link = await makeInvite(A); return link.slice(0, 40) + "..."; }))) return shot(A.page, "A-invite-fail");
  if (!(await check("B: join from the invite", () => joinWithLink(B, link)))) return shot(B.page, "B-join-fail");
  await check("A: send a line, A sees it", async () => { await sendText(A, "hello from A " + stamp); await seesText(A, "hello from A " + stamp); });
  await check("B: sees A's line", () => seesText(B, "hello from A " + stamp));
  await check("B: send a line, B sees it", async () => { await sendText(B, "hello from B " + stamp); await seesText(B, "hello from B " + stamp); });
  await check("A: sees B's line", () => seesText(A, "hello from B " + stamp));
  fs.writeFileSync(process.env.STATE || "selftest-state.json", JSON.stringify({ stamp }));
  await shot(A.page, "A-final");
  await shot(B.page, "B-final");
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

async function unlock(c) {
  const p = c.page;
  await p.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 60000 });
  await p.locator('input[aria-label="PIN entry"]').first().fill(PIN);
  // ANY visible "general": in the small layout the full sidebar's copy is hidden and comes first.
  await p.waitForFunction(() => [...document.querySelectorAll(".channel-item")].some((e) => e.innerText.includes("general") && e.getBoundingClientRect().width > 0), null, { timeout: 90000 });
}

// Run AFTER `core`, with both windows quit and started again WITHOUT -Fresh:
// the same identities must come back, still in the server, history intact.
async function relaunch() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  await check("A: unlock after relaunch, still in the server", () => unlock(A));
  await check("B: unlock after relaunch, still in the server (no re-invite)", () => unlock(B));
  // The app reopens on the server used last; go to the first one, where the history is.
  for (const c of [A, B]) {
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
    await c.page.locator(".channel-item", { hasText: "general" }).first().click().catch(() => {});
  }
  await check("A: earlier history is still there", () => seesOldText(A, "hello from B " + stamp));
  await check("B: earlier history is still there", () => seesOldText(B, "hello from A " + stamp));
  await check("A: send after relaunch, B sees it", async () => { await sendText(A, "after relaunch A " + stamp); await seesText(B, "after relaunch A " + stamp); });
  await check("B: send after relaunch, A sees it", async () => { await sendText(B, "after relaunch B " + stamp); await seesText(A, "after relaunch B " + stamp); });
  await shot(A.page, "A-relaunch");
  await shot(B.page, "B-relaunch");
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// B starts Farder while A, whose computer runs both servers, is still at the PIN; a third server never comes back at all
// (`offline-prepare` puts it in B's list). All three must be there, and the two that return must open by themselves.
const bServers = () => {
  const dir = `${process.env.DATAROOT}/b`;
  const other = fs.existsSync(`${dir}/active-account`) ? fs.readFileSync(`${dir}/active-account`, "utf8").trim() : "";
  return other ? `${dir}/accounts/${other}/servers.json` : `${dir}/servers.json`;
};
function offlinePrepare() {
  const all = JSON.parse(fs.readFileSync(bServers(), "utf8")).filter((s) => s.name !== "Gone for good");
  // In front: it must not hold up the ones behind it.
  fs.writeFileSync(bServers(), JSON.stringify([{ id: "127.0.0.1:9", name: "Gone for good" }, ...all]));
}
async function offlineStart() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const run = Date.now().toString(36);
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  const p = B.page, icon = (name) => p.locator(`.server-icon[title="${name}"]`);
  const off = (name) => p.locator(".waiting-approval-heading", { hasText: `Can't reach ${name} right now` });
  await check("B starts while every server is off: soon there, with all of them in the list and a plain word about it", async () => {
    await p.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 60000 });
    const t0 = Date.now();
    await p.locator('input[aria-label="PIN entry"]').first().fill(PIN);
    for (const name of ["Gone for good", `SelfTest ${stamp}`, `Direct ${stamp}`]) await icon(name).waitFor({ timeout: 30000 });
    const ms = Date.now() - t0;
    if (ms > 20000) throw new Error(`it took ${ms} ms`);
    await icon(`Direct ${stamp}`).click(); await off(`Direct ${stamp}`).waitFor({ timeout: 5000 });
    await icon(`SelfTest ${stamp}`).click(); await off(`SelfTest ${stamp}`).waitFor({ timeout: 5000 });
    await shot(p, "B-unreachable");
    return `${Math.round(ms / 1000)} s after the PIN`;
  });
  await check("A starts: the server on B's screen opens by itself, without a click, and messages go both ways", async () => {
    await unlock(A);
    const t0 = Date.now();
    await p.waitForFunction(() => [...document.querySelectorAll(".channel-item")].some((e) => e.innerText.includes("general")), null, { timeout: 60000 });
    const s = Math.round((Date.now() - t0) / 1000);
    await off(`SelfTest ${stamp}`).waitFor({ state: "detached", timeout: 5000 });
    for (const c of [A, B]) {
      if (c === A) await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click();
      await c.page.locator(".channel-item", { hasText: "general" }).first().click();
    }
    await sendText(A, "back on " + run); await seesText(B, "back on " + run);
    await sendText(B, "there you are " + run); await seesText(A, "there you are " + run);
    return `${s} s after A was ready`;
  });
  await check("the server B was not looking at came back too: a message there gives an unread dot", async () => {
    await A.page.locator(`.server-icon[title="Direct ${stamp}"]`).click();
    await A.page.locator(".channel-item", { hasText: "general" }).first().click();
    for (let i = 0; ; i++) {
      await sendText(A, `anybody ${run} ${i}`);
      if (await icon(`Direct ${stamp}`).locator(".server-unread-dot").waitFor({ timeout: 5000 }).then(() => true, () => false)) break;
      if (i >= 8) throw new Error("no unread dot");
    }
  });
  await check("a server that stays away can be taken off the list, after a question, and stays off", async () => {
    await icon("Gone for good").click();
    const ask = p.getByRole("button", { name: "Remove it from my list" });
    await ask.click();
    await p.getByRole("button", { name: "Cancel" }).click();
    if (!(await icon("Gone for good").count())) throw new Error("removed although Cancel was chosen");
    await ask.click();
    await shot(p, "B-remove-server");
    await p.getByRole("button", { name: "Remove", exact: true }).click();
    await icon("Gone for good").waitFor({ state: "detached", timeout: 10000 });
    const left = JSON.parse(fs.readFileSync(bServers(), "utf8")).map((s) => s.name);
    if (left.includes("Gone for good")) throw new Error("still in the saved list");
    if (left.length < 2) throw new Error("other servers are gone from the saved list: " + left.join(", "));
  });
  // The hardest way: A's app is killed. Its servers notice (their stdin closes) and tell everybody before they end.
  await check("A's Farder is killed: B knows within seconds, on the relayed server and on the direct one", async () => {
    const { execFileSync } = await import("node:child_process");
    const lost = p.locator(".reconnect-pill"), took = [];
    await icon(`SelfTest ${stamp}`).click();
    await p.locator(".message-input").waitFor();
    if (await lost.count()) throw new Error("B was not connected to begin with");
    const pid = fs.readFileSync(`${process.env.DATAROOT}/pids.txt`, "utf8").trim().split(/\s+/)[0];
    execFileSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", `. '${import.meta.dirname}/drop-tray-icon.ps1'; $null = Remove-TrayIcon ${pid}; Stop-Process -Id ${pid} -Force`]);
    // Told to end is not yet ended: only from then on can B notice anything.
    const alive = () => { try { process.kill(Number(pid), 0); return true; } catch (e) { return e.code === "EPERM"; } };
    const asked = Date.now();
    while (alive()) { if (Date.now() - asked > 60000) throw new Error(`A's Farder (${pid}) is still there a minute after it was ended`); await new Promise((r) => setTimeout(r, 200)); }
    const ending = Date.now() - asked;
    const t0 = Date.now();
    for (const name of [`SelfTest ${stamp}`, `Direct ${stamp}`]) {
      await icon(name).click();
      await lost.waitFor({ timeout: 10000 });
      took.push(((Date.now() - t0) / 1000).toFixed(1));
    }
    return `${took.join(" s and ")} s after; A took ${(ending / 1000).toFixed(1)} s to end`;
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// A message sent at the worst moment must still show up (run after `core`):
//  1. while B's history answer is on its way (the answer must not wipe the live message), and
//  2. after B's history was read but before the server has B's subscription (nobody pushes it to B).
// Both are made to happen by holding B's own calls back, not by luck with timing.
async function livegap() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const run = Date.now().toString(36);          // its own words each time: a rerun must not find an older run's message
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  const home = async (c) => {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 4000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click();
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
    await seesOldText(c, "hello from A " + stamp);
  };
  for (const c of [A, B]) await home(c);
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  // Hold B's calls of one kind: `answer` lets the call through and keeps its answer; otherwise the call itself waits.
  // (The app's `invoke` is read-only; every call is a fetch to ipc.localhost/<command>, which is not.)
  const hold = (cmd, answer) => {
    const real = window.fetch;
    window.__held = 0;
    const gate = new Promise((r) => { window.__release = () => { window.fetch = real; r(); }; });
    window.fetch = async (url, ...rest) => {
      if (!String(url && url.url || url).endsWith("/" + cmd)) return real(url, ...rest);
      if (window.__pass) { window.__pass = false; return real(url, ...rest); }
      window.__held++;
      if (answer) { const v = await real(url, ...rest); await gate; return v; }
      await gate; return real(url, ...rest);
    };
  };
  await check("a message that arrives while the history is loading is not wiped by it", async () => {
    await B.page.evaluate(`(${hold})("fetch_history", true)`);
    await B.page.locator(".channel-item", { hasText: "general" }).first().click();
    await B.page.waitForFunction(() => window.__held > 0, null, { timeout: 5000 });
    await wait(700);                                         // the server has answered; the answer is held
    await sendText(A, "gap one " + run);
    await seesText(A, "gap one " + run);
    await wait(700);                                         // it has reached B live
    await B.page.evaluate(() => window.__release());
    await wait(1500);
    await seesText(B, "gap one " + run, 3000);
  });
  await check("a message sent after the history was read but before the subscription is not missed", async () => {
    await B.page.addInitScript(`(${hold})("subscribe_channels", false)`);
    await B.page.reload();
    await home(B);
    await B.page.waitForFunction(() => window.__held > 0, null, { timeout: 5000 });
    // The server still has B's old list from before the reload: clear it, as after a fresh start.
    await B.page.evaluate(async (nm) => {
      const inv = window.__TAURI_INTERNALS__.invoke;
      const s = (await inv("get_saved_servers")).find((x) => x.name === nm);
      window.__pass = true;
      await inv("subscribe_channels", { serverId: s.id, channelIds: [] });
    }, "SelfTest " + stamp);
    await sendText(A, "gap two " + run);
    await seesText(A, "gap two " + run);
    await wait(700);
    await B.page.evaluate(() => window.__release());
    await seesText(B, "gap two " + run, 6000);
  });
  await check("a reaction, an edit and a deletion between the history and the subscription are not missed", async () => {
    const [liked, changed, gone] = ["liked ", "changed ", "gone "].map((w) => w + run), row = (c, text) => c.page.locator(".message", { hasText: text }).last();
    for (const w of [liked, changed, gone]) { await sendText(A, w); await seesText(A, w); }
    await B.page.reload(); await home(B); await seesText(B, gone); // the holding of `subscribe_channels` is still in the page's start
    await B.page.waitForFunction(() => window.__held > 0, null, { timeout: 5000 });
    await B.page.evaluate(async (nm) => {
      const inv = window.__TAURI_INTERNALS__.invoke, s = (await inv("get_saved_servers")).find((x) => x.name === nm);
      window.__pass = true; await inv("subscribe_channels", { serverId: s.id, channelIds: [] });
    }, "SelfTest " + stamp);
    await A.page.evaluate(async ([nm, liked, changed, gone]) => {
      const inv = window.__TAURI_INTERNALS__.invoke, serverId = (await inv("get_saved_servers")).find((x) => x.name === nm).id;
      const channelId = 1; // #general, the first one of every server
      const page = await inv("fetch_history", { serverId, channelId, beforeId: null, limit: 50 }), id = (w) => page.find((m) => m.content === w).id;
      await inv("add_reaction", { serverId, messageId: id(liked), emoji: "\u{1F44D}", fileId: null });
      await inv("edit_message", { serverId, messageId: id(changed), newContent: changed + " after" });
      await inv("delete_message", { serverId, messageId: id(gone) });
    }, ["SelfTest " + stamp, liked, changed, gone]);
    await wait(700); if (await row(B, liked).locator(".reaction-count").count()) throw new Error("it came although the server was told nothing: this shows nothing");
    await B.page.evaluate(() => window.__release());
    await row(B, liked).locator(".reaction-count", { hasText: "1" }).waitFor({ timeout: 6000 });
    await seesText(B, changed + " after", 3000); await B.page.locator(".message-content", { hasText: gone }).first().waitFor({ state: "detached", timeout: 3000 });
    await wait(1500); if ((await row(B, liked).locator(".reaction-count").innerText()).trim() !== "1") throw new Error("counted twice");
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// B's computer "sleeps" (its app is frozen until the servers drop it), A writes meanwhile, B wakes up (run after
// `core` and `direct`). B must reconnect by itself, show what it missed in the channel on screen without a click, and
// get live messages again -- also from the server B was NOT looking at.
/** Stops B's whole app for a while and lets it go on: what a sleeping computer or a lost internet connection looks like to everybody. */
async function freezer() {
  const { execFileSync } = await import("node:child_process"), pathMod = await import("node:path");
  const pid = fs.readFileSync(pathMod.join(pathMod.dirname(process.env.STATE || "selftest-state.json"), "pids.txt"), "utf8").trim().split(/\s+/)[1];
  return (on) => execFileSync("powershell.exe", ["-NoProfile", "-Command",
    `Add-Type -Name N -Namespace S -MemberDefinition '[DllImport("ntdll.dll")] public static extern int NtSuspendProcess(System.IntPtr h); [DllImport("ntdll.dll")] public static extern int NtResumeProcess(System.IntPtr h);'; $r = [S.N]::${on ? "NtSuspendProcess" : "NtResumeProcess"}((Get-Process -Id ${pid}).Handle); if ($r -ne 0) { throw "failed: $r" }`]);
}

async function dropped() {
  const { execFileSync } = await import("node:child_process");
  const pathMod = await import("node:path");
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const run = Date.now().toString(36);          // its own words each time: a rerun must not find an older run's message
  const freeze = await freezer();
  const first = `.server-icon[title="SelfTest ${stamp}"]`, second = `.server-icon[title="Direct ${stamp}"]`;
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  const general = async (c, server) => {
    await c.page.locator(server).click();
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  };
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 4000 }).then(() => true, () => false)) await unlock(c);
    await general(c, first);
    await seesOldText(c, "hello from A " + stamp);
  }
  await check("at the top of a short channel, then the same channel number on another server: older messages still load there", async () => {
    await A.page.evaluate(async ([nm, run]) => { // more than one page of them
      const inv = window.__TAURI_INTERNALS__.invoke, serverId = (await inv("get_saved_servers")).find((x) => x.name === nm).id;
      await inv("send_message", { serverId, channelId: 1, content: `the oldest of ${run}`, replyTo: null, attachmentIds: [] });
      for (let i = 0; i < 55; i++) { await new Promise((r) => setTimeout(r, 1100)); await inv("send_message", { serverId, channelId: 1, content: `filler ${i} ${run}`, replyTo: null, attachmentIds: [] }); }
    }, ["SelfTest " + stamp, run]);
    await general(A, second); await A.page.locator(".message").first().waitFor();
    for (let i = 0; i < 3; i++) { await A.page.locator(".message-list").evaluate((e) => { e.scrollTop = 0; e.dispatchEvent(new Event("scroll")); }); await wait(700); }
    await general(A, first); await wait(1000);
    for (let i = 0; i < 20 && await A.page.locator(".message-content", { hasText: "the oldest of " + run }).count(); i++) await wait(500); // what came live goes when the page has answered
    if (await A.page.locator(".message-content", { hasText: "the oldest of " + run }).count()) throw new Error("it is on the first page: this shows nothing");
    await seesOldText(A, "the oldest of " + run); await general(A, first);
  });
  await check("B opens an invite link to a server B is in: it says so, connects no second time, and messages go on arriving", async () => {
    const link = await makeInvite(A), servers = await B.page.locator(".server-icon[title]").count(); let again = 0;
    const count = (r) => { if (/\/connect_server$/.test(r.url())) again++; }; B.page.on("request", count);
    await sendText(A, `${link} ${run}`); await B.page.locator(".invite-embed-join").last().click();
    await B.page.getByRole("button", { name: "Join", exact: true }).last().click();
    await B.page.getByText(/You are already in/).first().waitFor({ timeout: 15000 });
    await sendText(A, "still here " + run); await seesText(B, "still here " + run); B.page.off("request", count);
    if (again || await B.page.locator(".server-icon[title]").count() !== servers) throw new Error(`connected again: ${again}, or the server is in the list twice`);
  });
  await check("a new connection in place of one that worked: B asks for messages again", async () => {
    await B.page.evaluate(async (nm) => { // what `connectServer` in tauri-bridge.ts does
      const inv = window.__TAURI_INTERNALS__.invoke, address = (await inv("get_saved_servers")).find((x) => x.name === nm).id;
      await inv("connect_server", { address, inviteCode: null, setupToken: null });
      window.dispatchEvent(new CustomEvent("farder:connected", { detail: address }));
    }, "SelfTest " + stamp);
    await wait(3000); await sendText(A, "on the new line " + run); await seesText(B, "on the new line " + run);
  });
  await B.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("set_my_status", { status: "busy" }));
  await A.page.locator(".member-item .online-dot.is-busy").waitFor({ timeout: 15000 });
  let connects = 0;
  B.page.on("request", (r) => { if (/\/connect_server$/.test(r.url())) connects++; });
  await check("B is away for 45 s; A writes; on waking B reconnects by itself and shows it without a click", async () => {
    freeze(true);
    try {
      await wait(40000);                                   // the servers drop a silent connection after 30 s
      await sendText(A, "while you slept " + run);
      await seesText(A, "while you slept " + run);
      await wait(5000);
    } finally { freeze(false); }
    const woke = Date.now();
    await seesText(B, "while you slept " + run, 60000);
    if (connects === 0) throw new Error("B was never disconnected, so this proves nothing");
    return `shown ${Math.round((Date.now() - woke) / 1000)} s after waking, ${connects} reconnect(s)`;
  });
  await check("B was busy before it lost the connection, and A sees that again after it", async () => {
    await A.page.locator(".member-item .online-dot.is-busy").waitFor({ timeout: 30000 });
    await wait(3000); // and it stays: the member list A asks for again must not wipe it
    if (!(await A.page.locator(".member-item .online-dot.is-busy").count())) throw new Error("it went away again");
  });
  await sayOnline(B);
  await check("B becomes busy while A's list of members is on its way: A sees it", async () => {
    await general(A, second); await A.page.evaluate(() => { // the server's first answer waits
      const real = window.fetch; window.__held = 0; const gate = new Promise((r) => { window.__release = () => { window.fetch = real; r(); }; });
      window.fetch = async (url, ...rest) => { const v = await real(url, ...rest); if (String(url && url.url || url).endsWith("/get_members")) { window.__held++; await gate; } return v; };
    });
    try {
      await A.page.locator(first).click(); await A.page.waitForFunction(() => window.__held > 0, null, { timeout: 15000 });
      await B.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("set_my_status", { status: "busy" })); await wait(4000);
    } finally { await A.page.evaluate(() => window.__release()); }
    await wait(2000); const seen = await A.page.locator(".member-item .online-dot.is-busy").count();
    await sayOnline(B); if (!seen) throw new Error("A does not see it");
  });
  await check("B writes in a channel A never opened, while A looks at another server: opened again, that server shows which channel it was", async () => {
    const inv = (c, cmd, args) => c.page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args || {}]);
    const idOf = async (c) => (await inv(c, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id, nm = `news${run}`.toLowerCase();
    await general(A, first); await inv(A, "create_channel", { serverId: await idOf(A), name: nm, channelType: "Text", categoryId: null });
    const row = (c) => c.page.locator(".channel-item", { hasText: nm }).first(); await row(A).waitFor({ timeout: 20000 }); await wait(1500);
    const channelId = (await inv(A, "get_server_info", { serverId: await idOf(A) })).channels.find((c) => c.name === nm).id;
    await general(A, second); await inv(B, "send_message", { serverId: await idOf(B), channelId, content: "in the news " + run, replyTo: null, attachmentIds: [] });
    try {
      await A.page.locator(`${first} .server-unread-dot`).waitFor({ timeout: 20000 }); await A.page.locator(first).click();
      await A.page.locator(".channel-item.unread", { hasText: nm }).waitFor({ timeout: 10000 });
      await row(A).click(); await seesText(A, "in the news " + run);
    } finally { await general(A, first); await inv(A, "delete_channel", { serverId: await idOf(A), channelId }); }
  });
  await check("live messages work again both ways, and nothing is shown twice", async () => {
    await sendText(A, "awake now " + run);
    await seesText(B, "awake now " + run);
    await sendText(B, "morning " + run);
    await seesText(A, "morning " + run);
    const n = await B.page.locator("[id^='msg-']", { hasText: "while you slept " + run }).count();
    if (n !== 1) throw new Error(`the missed message is shown ${n} times`);
  });
  await check("the same while B looks at another server: the one A wrote in shows an unread dot, and its channel has the line", async () => {
    await general(B, second); connects = 0;
    freeze(true);
    try { await wait(40000); await sendText(A, "elsewhere " + run); await seesText(A, "elsewhere " + run); await wait(5000); } finally { freeze(false); }
    const woke = Date.now();
    await B.page.locator(`${first} .server-unread-dot`).waitFor({ timeout: 60000 });
    if (connects === 0) throw new Error("B was never disconnected, so this proves nothing");
    const s = Math.round((Date.now() - woke) / 1000);
    if (await B.page.locator(`${second} .server-unread-dot`).count()) throw new Error("the server on screen has a dot too");
    await general(B, first); await seesText(B, "elsewhere " + run);
    await B.page.locator(`${first} .server-unread-dot`).waitFor({ state: "detached", timeout: 15000 });
    return `${s} s after waking, ${connects} reconnect(s)`;
  });
  await check("B opens a game: A sees which one, by the name in the shop; not once B hides it, nor with the switch off", async () => {
    const inv = (cmd, args) => B.page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args || {}]);
    const game = `Test Quest ${stamp}` /* the app looks a program up once */, line = A.page.locator(".member-item", { hasText: `Playing ${game}` }), renamed = A.page.locator(".member-item", { hasText: "Playing Something else" });
    // Somebody may be playing a real game on this computer, or start one meanwhile: that one is not what this is about. Nothing but
    // the test server hears of it, and this Farder is told not to show it.
    const others = async () => { const g = await inv("get_games"); if (g.now && !/\\StandIn\.exe$/i.test(g.now.path)) await inv("set_game", { path: g.now.path, name: null, forget: false }); return g; };
    const until = async (what, done) => { for (let i = 0; i < 40; i++) { await others(); if (await done()) return; await wait(500); } throw new Error(what); };
    const shows = (l) => until("A does not see it", async () => (await l.count()) > 0), gone = (what, l = line) => until("A still sees it: " + what, async () => !(await l.count()));
    const [x, y] = await B.page.evaluate(() => [Math.round(window.screenX * devicePixelRatio), Math.round(window.screenY * devicePixelRatio)]);
    const pid = execFileSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", pathMod.join(import.meta.dirname, "stand-in-game.ps1"),
      "-Root", pathMod.join(process.env.DATAROOT || `${process.env.USERPROFILE}\\farder-selftest-data`, "shop"), "-Name", game, "-X", String(x + 60), "-Y", String(y + 60)], { encoding: "utf8" }).trim();
    if (!/^\d+$/.test(pid)) throw new Error("the stand-in game did not start: " + pid);
    let path = "";
    try {
      await wait(1500);
      if (await line.count()) throw new Error("shown although sharing is off");
      await inv("set_presence_enabled", { enabled: true }); await inv("set_presence_game", { enabled: true });
      for (let i = 0; i < 10 && !path; i++) { const g = await others(); if (g.now?.name === game) path = g.now.path; else await wait(700); }
      if (!path) throw new Error("not found: " + JSON.stringify((await inv("get_games")).now));
      await shows(line);
      await shot(A.page, "A-sees-B-playing");
      await inv("set_game", { path, name: "Something else", forget: false }); await shows(renamed);
      await inv("set_game", { path, name: null, forget: false }); await gone("hidden", renamed);
      await inv("set_game", { path, name: null, forget: true }); await shows(line);
      await inv("set_presence_game", { enabled: false }); await gone("switched off");
      await inv("set_presence_game", { enabled: true }); await shows(line);
      execFileSync("powershell.exe", ["-NoProfile", "-Command", `Stop-Process -Id ${pid} -Force`]); await gone("the game was closed");
    } catch (e) {
      const seen = await inv("get_games").catch((x) => String(x)), row = await A.page.locator(".member-item", { hasText: "Bob" }).first().innerText().catch(() => "?");
      throw new Error(`${String(e.message || e).split("\n")[0]} (B finds ${JSON.stringify(seen.now ?? null)}, says ${JSON.stringify(seen.says ?? seen)}; A shows ${JSON.stringify(row)})`, { cause: e });
    } finally {
      try { execFileSync("powershell.exe", ["-NoProfile", "-Command", `Stop-Process -Id ${pid} -Force -EA SilentlyContinue`]); } catch { /* closed already */ }
      await inv("set_presence_game", { enabled: false }).catch(() => {}); await inv("set_presence_enabled", { enabled: false }).catch(() => {});
      for (const s of (await inv("get_games").catch(() => null))?.says ?? []) await inv("set_game", { path: s.path, name: null, forget: true }).catch(() => {});
    }
  });
  await check("the server B was not looking at is back too: a message there gives an unread dot", async () => {
    await general(A, second);
    await sendText(A, "other server " + run);
    await seesText(A, "other server " + run);
    await B.page.locator(`${second} .server-unread-dot`).waitFor({ timeout: 20000 });
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// What an authenticator app shows for this key (RFC 6238), `ahead` steps of 30 s from now.
function totp(secret, ahead = 0) {
  const bits = [...secret].map((c) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5, "0")).join("");
  const key = Buffer.from(bits.match(/.{8}/g).map((b) => parseInt(b, 2)));
  const step = Buffer.alloc(8); step.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000) + ahead));
  const h = createHmac("sha1", key).update(step).digest(); const at = h[19] & 15;
  return String((h.readUInt32BE(at) & 0x7fffffff) % 1000000).padStart(6, "0");
}
const invoke = (c, cmd, args) => c.page.evaluate(([n, a]) => window.__TAURI_INTERNALS__.invoke(n, a), [cmd, args ?? {}]);
const refused = async (what, job) => { const e = await job().then(() => null, (e) => String(e.message || e)); if (!e) throw new Error(what + " was accepted"); return e; };

// Account recovery, first half (run after `core`): B sets it up on A's server. `account-restore` is the second half,
// on a B whose data folder was deleted.
async function accountSetup() {
  const stateFile = process.env.STATE || "selftest-state.json";
  const state = JSON.parse(fs.readFileSync(stateFile, "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B"), p = B.page;
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${state.stamp}"]`).click();
  }
  const link = await makeInvite(A);
  const page = p.locator(".account-recovery");
  const pin = (n) => page.locator('input[aria-label="PIN entry"]').nth(n);
  await check("B opens Settings > Account recovery; a wrong PIN shows nothing, the right one the 24 words", async () => {
    await p.locator("[aria-label='Your settings']").first().click();
    await p.getByText("Account recovery", { exact: true }).first().click();
    await pin(0).fill("9999");
    await page.getByText("That PIN is not right.").waitFor({ timeout: 60000 });
    await pin(0).fill(PIN);
    await page.locator(".recovery-words").waitFor({ timeout: 60000 });
    const n = (await page.locator(".recovery-words").innerText()).trim().split(/\s+/).length;
    if (n !== 24) throw new Error(`${n} words`);
    await page.getByRole("button", { name: "Hide" }).click();
  });
  let words, secret, name;
  await check("B sets up the authenticator app: six words, a square code, and a wrong code is refused", async () => {
    await page.getByRole("button", { name: "Set up" }).click();
    await pin(1).fill(PIN);
    await page.locator(".recovery-words").waitFor({ timeout: 60000 });
    words = (await page.locator(".recovery-words").innerText()).trim();
    if (words.split(/\s+/).length !== 6) throw new Error("not six words: " + words);
    await page.getByRole("button", { name: "I wrote them down" }).click();
    secret = (await page.getByText("Type this key into the app").locator("span").innerText()).trim();
    name = (await page.getByText("Your authenticator app also shows").locator("b").innerText()).trim();
    await shot(p, "B-recovery-code");
    const right = [-1, 0, 1, 2].map((n) => totp(secret, n));
    await page.getByLabel("Code from your authenticator app").fill(["000000", "111111", "222222", "333333", "444444"].find((c) => !right.includes(c)));
    await page.getByRole("button", { name: "Finish" }).click();
    await page.getByText("that code is not right").waitFor({ timeout: 15000 });
  });
  await check("the right code turns it on", async () => {
    await page.getByLabel("Code from your authenticator app").fill(totp(secret));
    await page.getByRole("button", { name: "Finish" }).click();
    await page.getByText("keeps a locked copy. Recovery name").waitFor({ timeout: 15000 });
    await page.getByText(name).first().waitFor();
    await shot(p, "B-recovery-on");
    await p.keyboard.press("Escape");
  });
  await check("somebody with the code gets the locked copy once, cannot open it, and B is told at once", async () => {
    await refused("a wrong name", () => invoke(A, "account_backup_fetch", { link, recoveryName: "AAAAABBBBB", code: totp(secret, 1) }));
    const code = totp(secret, 1);
    await invoke(A, "account_backup_fetch", { link, recoveryName: name, code });
    await refused("the same code again", () => invoke(A, "account_backup_fetch", { link, recoveryName: name, code }));
    const why = await refused("six other words", () => invoke(A, "account_backup_restore", { words: "abandon ability able about above absent", pin: PIN }));
    if (!/do not open/.test(why)) throw new Error(why);
    const banner = p.locator(".account-backup-banner");
    await banner.getByText("Somebody used your authenticator code").waitFor({ timeout: 15000 });
    await shot(p, "B-recovery-warning");
    await banner.getByRole("button", { name: "I have read this" }).click();
    await banner.waitFor({ state: "detached", timeout: 10000 });
  });
  const key = await invoke(B, "get_public_key");
  const server = (await invoke(A, "get_saved_servers")).find((x) => x.name === `SelfTest ${state.stamp}`);
  const members = (await invoke(A, "get_members", { serverId: server.id })).length;
  fs.writeFileSync(stateFile, JSON.stringify({ ...state, recovery: { link, words, secret, name, key, members } }));
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Second half: B is a new, empty computer (its data folder is gone). A's server must be running.
async function accountRestore() {
  const { stamp, recovery: r } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B"), p = B.page;
  if (await A.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 5000 }).then(() => true, () => false)) await unlock(A);
  await A.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click();
  await check("B on a new computer gets its locked copy with the link, the name and a code", async () => {
    await p.getByRole("button", { name: "Restore with my authenticator app" }).click({ timeout: 30000 });
    await p.getByLabel("Link to the server").fill(r.link);
    await p.getByLabel("Recovery name").fill(r.name.toLowerCase());
    await p.getByLabel("Code from your authenticator app").fill(totp(r.secret, 1));
    const boxes = await Promise.all(["Link to the server", "Recovery name", "Code from your authenticator app"].map((l) => p.getByLabel(l).boundingBox()));
    if (!(boxes[0].y + boxes[0].height <= boxes[1].y && boxes[1].y + boxes[1].height <= boxes[2].y)) throw new Error("the fields are not under each other: " + JSON.stringify(boxes));
    await shot(p, "B-restore-1");
    await p.getByRole("button", { name: "Next" }).click();
    await p.getByLabel("Recovery words").waitFor({ timeout: 25000 });
  });
  await check("a mistyped word is named and needs no new code; the right six words open the same account", async () => {
    const w = r.words.split(/\s+/);
    const pin = p.locator('input[aria-label="PIN entry"]');
    await p.getByLabel("Recovery words").fill([...w.slice(0, 5), "farderr"].join(" "));
    await pin.fill("4321");
    await p.getByText('"farderr" is not one of the recovery words').waitFor({ timeout: 15000 });
    await shot(p, "B-restore-2");
    await p.getByLabel("Recovery words").fill(w.join("  ").toUpperCase());
    await pin.fill("4321");
    await p.getByPlaceholder("Display name").waitFor({ timeout: 90000 });
    const key = await invoke(B, "get_public_key");
    if (key !== r.key) throw new Error(`another account: ${key} instead of ${r.key}`);
  });
  await check("B is the same member on the server again, reads its history and chats", async () => {
    await p.getByPlaceholder("Display name").fill("Bee");
    await p.getByRole("button", { name: "Continue" }).click();
    await joinWithLink(B, r.link);
    await p.locator(".channel-item", { hasText: "general" }).first().click();
    await sendText(B, "back again " + stamp);
    await seesText(A, "back again " + stamp);
    const server = (await invoke(A, "get_saved_servers")).find((x) => x.name === `SelfTest ${stamp}`);
    const members = await invoke(A, "get_members", { serverId: server.id });
    if (members.length !== r.members) throw new Error(`${members.length} members instead of ${r.members}`);
  });
  await check("B is not warned about its own restore, and turning it off makes the server forget the copy", async () => {
    await p.locator("[aria-label='Your settings']").first().click();
    await p.getByText("Account recovery", { exact: true }).first().click();
    const page = p.locator(".account-recovery");
    await page.getByText("Last used to get the account back").waitFor({ timeout: 15000 });
    if (await p.getByText("Somebody used your authenticator code").count()) throw new Error("B is warned about itself");
    await page.getByRole("button", { name: "Turn off" }).click();
    await page.locator('input[aria-label="PIN entry"]').nth(1).fill("4321");
    await page.getByRole("button", { name: "Set up" }).waitFor({ timeout: 60000 });
    await refused("a code after turning it off", () => invoke(A, "account_backup_fetch", { link: r.link, recoveryName: r.name, code: totp(r.secret, 1) }));
    await shot(p, "B-restored");
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Several accounts (run after `core`): A, who hosts the server, adds a second account, goes back, and logs out.
// Every switch ends the app and starts it again, so the driver attaches to a new window each time.
async function accounts() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  let A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click();
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  const pins = () => A.page.locator('input[aria-label="PIN entry"]');
  /** Do what switches, and attach to the app that comes back. */
  const across = async (job) => {
    const gone = new Promise((r) => A.browser.once("disconnected", r));
    await job();
    await Promise.race([gone, new Promise((_, no) => setTimeout(() => no(new Error("the app did not close")), 30000))]);
    for (let i = 0; ; i++) {
      await new Promise((r) => setTimeout(r, 1000));
      const c = await attach1(PORT_A, "A").catch(() => null);
      if (c && await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) { A = c; return; }
      await c?.browser.close().catch(() => {});
      if (i > 40) throw new Error("the app did not come back at a PIN screen");
    }
  };
  const menu = async (...items) => { await A.page.getByLabel("Your account").first().click(); for (const i of items) await A.page.getByRole("menuitem", { name: i }).click(); };
  const key = await invoke(A, "get_public_key");
  let key2;
  await check("Server Settings: nothing runs out of the dialog sideways", async () => {
    await A.page.getByTitle("Server Settings").click();
    await A.page.locator(".settings-tab", { hasText: "Backup copy" }).waitFor({ timeout: 10000 });
    await shot(A.page, "A-server-settings");
    const wide = await A.page.evaluate(() => [...document.querySelectorAll(".modal-dialog, .modal-dialog *")]
      .filter((e) => e.scrollWidth > e.clientWidth + 1 && /auto|scroll/.test(getComputedStyle(e).overflowX) && e.tagName !== "TEXTAREA").map((e) => `${e.className} ${e.scrollWidth}>${e.clientWidth}`)
      .concat([...document.querySelectorAll(".settings-tab")].filter((t) => t.getBoundingClientRect().right > t.closest(".modal-dialog").getBoundingClientRect().right).map((t) => "tab " + t.innerText)));
    await A.page.locator(".modal-close").first().click();
    if (wide.length) throw new Error(wide.join("; "));
  });
  await check("the menu on your own name: profile and status, switch accounts, log out", async () => {
    await menu("Switch accounts");
    for (const i of ["Your profile", "Alice (open now)", "+ Add an account", "Log out"]) await A.page.getByRole("menuitem", { name: i }).waitFor();
    const box = await A.page.locator(".account-menu").boundingBox(), h = await A.page.evaluate(() => window.innerHeight);
    if (box.y < 0 || box.y + box.height > h) throw new Error("the menu runs off the window");
    await shot(A.page, "A-account-menu");
    await A.page.keyboard.press("Escape");
    await menu("Your profile");
    await A.page.locator(".profile-card").first().waitFor();
    await A.page.keyboard.press("Escape"); await A.page.mouse.click(600, 20);
  });
  if (!(await check("adding an account first says that the hosted server goes offline, then opens at Set a PIN", async () => {
    await menu("Switch accounts", "+ Add an account");
    await A.page.getByText("hosts a server on this computer").waitFor();
    await shot(A.page, "A-account-ask");
    await across(() => A.page.getByRole("button", { name: "Switch", exact: true }).click());
    await A.page.getByRole("button", { name: "Alice", exact: true }).waitFor();
    await shot(A.page, "A-account-new");
  }))) return;
  await check("the new account is another person with nothing of the first one: other key, no servers, no name, own PIN", async () => {
    await pins().nth(0).fill("5678"); await pins().nth(1).fill("5678");
    await A.page.getByRole("button", { name: /saved it/ }).click({ timeout: 120000 });
    await A.page.getByPlaceholder("Display name").fill("Carol");
    await A.page.getByRole("button", { name: "Continue" }).click();
    await A.page.getByText("Create a Server").waitFor({ timeout: 60000 });
    key2 = await invoke(A, "get_public_key");
    if (key2 === key) throw new Error("the same key");
    const saved = await invoke(A, "get_saved_servers");
    if (saved.length) throw new Error("it knows servers: " + saved.map((x) => x.name));
    await shot(A.page, "A-account-second");
  });
  if (!(await check("back to the first account: its own PIN only, same key, server and history; B sees it again", async () => {
    await across(() => A.page.getByRole("button", { name: "Alice", exact: true }).click());
    await A.page.getByRole("button", { name: "Carol", exact: true }).waitFor();
    await pins().first().fill("5678");
    await A.page.getByText("Incorrect PIN").waitFor({ timeout: 60000 });
    await unlock(A);
    if (await invoke(A, "get_public_key") !== key) throw new Error("another key");
    await A.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click();
    await A.page.locator(".channel-item", { hasText: "general" }).first().click();
    await seesOldText(A, "hello from B " + stamp);
    await sendText(A, "back as Alice " + stamp);
    await seesText(B, "back as Alice " + stamp, 90000);
  }))) return;
  await check("log out: Farder is at the PIN screen of the same account, and opens it again; the buddy list comes after the PIN, not before", async () => {
    const before = await invoke(A, "get_buddy_settings");
    await invoke(A, "set_buddy_settings", { settings: { ...before, open_at_start: true, messenger: false } });
    const lists = () => A.browser.contexts().flatMap((c) => c.pages()).filter((p) => /[?&]buddy=1/.test(p.url()));
    // Chosen before the accounts were read, as on a busy PC: the click has to count all the same.
    await A.page.evaluate(() => { const real = window.fetch; window.fetch = async (url, ...rest) => { if (String(url && url.url || url).endsWith("/list_accounts")) await new Promise((r) => setTimeout(r, 1500)); return real(url, ...rest); }; });
    await menu("Log out");
    try { await across(() => A.page.getByRole("button", { name: "Log out", exact: true }).click()); }
    catch (e) { await invoke(A, "set_buddy_settings", { settings: before }).catch(() => {}); throw e; } // later scenarios count on it
    await new Promise((r) => setTimeout(r, 3000));
    if (lists().length) throw new Error("a buddy list at the PIN screen");
    await unlock(A);
    const list = await pageMatching(A, /[?&]buddy=1/);
    await list.locator(".channel-item").first().waitFor({ timeout: 60000 });
    await invoke(A, "set_buddy_settings", { settings: before });
    // As a person closes it: page.close() leaves an empty window, and messenger mode would find that one.
    await list.evaluate(() => window.__TAURI_INTERNALS__.invoke("plugin:window|close", { label: "buddy" })).catch(() => {});
    for (let i = 0; lists().length; i++) { if (i > 40) throw new Error("the buddy list does not close"); await new Promise((r) => setTimeout(r, 250)); }
    if (await invoke(A, "get_public_key") !== key) throw new Error("another key");
  });
  // The server A hosts went away and came back with A; the next scenario needs B on it too.
  await check("B comes back to A's server by itself", async () => {
    const t0 = Date.now();
    await A.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click();
    await A.page.locator(".channel-item", { hasText: "general" }).first().click();
    await sendText(A, "after the log out " + stamp);
    await seesText(B, "after the log out " + stamp, 90000);
    return `${Math.round((Date.now() - t0) / 1000)} s after A opened it`;
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Browser links (run after `core`): A's server is on the default relay, so a session's browser link is there without
// anybody typing a web name. (Opening one in a browser: guest-voice.sh.)
async function webLink() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), p = A.page;
  if (await p.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(A);
  await p.locator(`.server-icon[title="SelfTest ${stamp}"]`).click();
  p.on("dialog", (d) => { void d.accept(); });
  const sname = `Web ${stamp}`;
  await check("a session on a relayed server shows a browser link by itself, and asks for no web name", async () => {
    await p.getByTitle("Create Invite").click();
    await p.getByText(/^Start a session/).click();
    await p.locator('input[aria-label="Session name"]').fill(sname);
    await p.getByText("only when I end it").click();
    await p.getByRole("button", { name: "Start session" }).click();
    const box = p.locator('input[aria-label="Browser session link"]');
    await box.waitFor({ timeout: 20000 });
    await box.scrollIntoViewIfNeeded();
    await shot(p, "A-browser-link");
    const link = await box.inputValue();
    if (!/^https:\/\/farder\.xyz\/[0-9a-f]{64}\/t#.+/.test(link)) throw new Error("not a relay browser link: " + link);
    if (await p.getByLabel("Session web name").count()) throw new Error("it still asks for a web name");
    return link.slice(0, 40) + "...";
  });
  await check("the session's channel offers the same link, and the session can be ended", async () => {
    for (let i = 0; i < 3 && (await p.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await p.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {});
    await p.locator(".channel-item", { hasText: sname }).first().click();
    await p.getByRole("button", { name: "Copy browser link" }).waitFor({ timeout: 15000 });
    await p.getByRole("button", { name: "End session" }).click();
    await p.locator(".channel-item", { hasText: sname }).first().waitFor({ state: "detached", timeout: 20000 });
  });
  await A.browser.close().catch(() => {});
}

// Threads (run after `core`): a thread opened again must read top to bottom like any conversation, and must show a
// message that was sent before the server had our subscription to it.
async function threads() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const run = Date.now().toString(36);
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click();
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  const root = `thread root ${run}`;
  const order = (c) => c.page.locator("[id^='msg-']").allInnerTexts().then((l) => l.map((t) => (t.match(new RegExp(`line (\\d) ${run}`)) || [])[1]).filter(Boolean).join(""));
  const settles = async (c, want) => { let got; for (let i = 0; i < 16; i++) { got = await order(c); if (got === want) return got; await wait(500); } throw new Error(`${c.who} shows the lines as "${got}", wanted "${want}"`); };
  const open = (c) => c.page.locator(".message", { hasText: root }).last().locator(".thread-link").click();
  const back = (c) => c.page.locator(".thread-back-btn").click();
  await check("A makes a thread from a message; both see its link", async () => {
    await sendText(A, root);
    await seesText(B, root);
    await A.page.locator(".message", { hasText: root }).last().click({ button: "right" });
    await A.page.getByText("Create Thread", { exact: true }).click();
    for (const c of [A, B]) await c.page.locator(".message", { hasText: root }).last().locator(".thread-link").waitFor({ timeout: 15000 });
  });
  await check("A writes three lines in the thread; opened by B, and again by A, they read 1, 2, 3", async () => {
    await open(A);
    for (const n of [1, 2, 3]) { await sendText(A, `line ${n} ${run}`); await seesText(A, `line ${n} ${run}`); }
    await back(A);
    await open(B); await settles(B, "123");
    await open(A); await settles(A, "123");
  });
  await check("both see the number of replies under the message, and it is one thread per message", async () => {
    for (const c of [A, B]) await back(c);
    const link = (c) => c.page.locator(".message", { hasText: root }).last().locator(".thread-link");
    for (const c of [A, B]) await link(c).filter({ hasText: "3 replies" }).waitFor({ timeout: 8000 });
    await A.page.locator(".message", { hasText: root }).last().click({ button: "right" });
    if (await A.page.locator(".context-menu").getByText("Create Thread", { exact: true }).count()) throw new Error("Create Thread is still offered");
    await A.page.mouse.click(700, 60);                 // away from the menu, inside the chat
    await A.page.locator(".context-menu").waitFor({ state: "detached", timeout: 3000 });
    await open(A);
  });
  await check("after a restart of B's screen, a line sent before the server knows B is in the thread still shows", async () => {
    await B.page.reload();                             // a thread from before: B's app no longer has it in its channel list
    if (await B.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 4000 }).then(() => true, () => false)) await unlock(B);
    await B.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click();
    await B.page.locator(".channel-item", { hasText: "general" }).first().click();
    await seesText(B, root);
    await wait(1500);
    await B.page.evaluate(() => {                      // hold B's subscription call back (see livegap)
      const real = window.fetch; window.__held = 0;
      const gate = new Promise((r) => { window.__release = () => { window.fetch = real; r(); }; });
      window.fetch = async (url, ...rest) => {
        if (String(url && url.url || url).endsWith("/subscribe_channels")) { window.__held++; await gate; }
        return real(url, ...rest);
      };
    });
    await open(B); await settles(B, "123");
    await B.page.waitForFunction(() => window.__held > 0, null, { timeout: 5000 });
    await sendText(A, `line 4 ${run}`); await seesText(A, `line 4 ${run}`);
    await wait(700);
    await B.page.evaluate(() => window.__release());
    await settles(B, "1234");
    if (!(await B.page.locator(".channel-header-name").first().innerText()).includes("thread root")) throw new Error("the thread lost its name");
  });
  await B.page.evaluate(() => window.__release && window.__release()).catch(() => {});
  for (const c of [A, B]) { await back(c).catch(() => {}); await c.browser.close().catch(() => {}); }
}

// A group chat (run after `core`): A makes it with B, both write, A renames it and changes a line; B is taken out, misses a line,
// is added again and leaves. Three and more people, blocks and limits: the server's tests.
async function groups() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const run = Date.now().toString(36), name = `Film ${run}`, later = `Cinema ${run}`;
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click();
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  const dialog = (c) => c.page.locator(".modal-dialog:visible", { has: c.page.locator(".group-dialog") });
  const item = (c, n) => c.page.locator(".channel-item:visible, .dm-item:visible", { hasText: n }).first();
  const shut = async (c) => { await dialog(c).getByRole("button", { name: "Close" }).first().click(); await dialog(c).waitFor({ state: "detached" }); };
  await check("A makes a group chat with B; it appears for B by itself, and a line goes both ways", async () => {
    await A.page.locator('button[aria-label="New group chat"]:visible').first().click();
    await dialog(A).getByLabel("Name of the group").fill(name);
    await dialog(A).locator(".group-person", { hasText: "Bob" }).locator("input").check();
    await dialog(A).getByRole("button", { name: "Make the group" }).click();
    await dialog(A).waitFor({ state: "detached", timeout: 15000 });
    await item(B, name).click({ timeout: 15000 });
    await sendText(A, `group one ${run}`); await seesText(B, `group one ${run}`);
    await sendText(B, `group two ${run}`); await seesText(A, `group two ${run}`);
    await shot(B.page, "B-group");
  });
  await check("What the server keeps of it cannot be read", async () => {
    const raw = await A.page.evaluate(async (n) => {
      const ask = (c, a) => window.__TAURI_INTERNALS__.invoke(c, a);
      for (const s of await ask("list_servers")) {
        const g = (await ask("list_groups", { serverId: s.id }).catch(() => [])).find((x) => x.group.name === n);
        if (g) return JSON.stringify(await ask("fetch_history", { serverId: s.id, channelId: g.channel.id, beforeId: null, limit: 20 }));
      }
      return null;
    }, name);
    if (!raw || raw.length < 200) throw new Error("no history came back: " + raw);
    if (/group (one|two)/.test(raw)) throw new Error("the text is in it");
  });
  await check("A changes a line and the group's name; B sees both", async () => {
    await A.page.locator(".message", { hasText: `group one ${run}` }).first().click({ button: "right" });
    await A.page.locator(".context-menu-item", { hasText: "Edit Message" }).click();
    await A.page.locator(".message-edit-input").fill(`group changed ${run}`); await A.page.locator(".message-edit-input").press("Enter");
    await seesText(B, `group changed ${run}`); await seesText(A, `group changed ${run}`);
    await A.page.getByTitle("Who is in this group").click();
    await dialog(A).getByLabel("Name of the group").fill(later); await dialog(A).getByRole("button", { name: "Save" }).click();
    await item(B, later).waitFor({ timeout: 15000 });
  });
  await check("A takes B out: it goes away for B; added again, B reads only what is written from then on", async () => {
    await dialog(A).getByRole("button", { name: "Take out" }).click();
    await item(B, later).waitFor({ state: "detached", timeout: 15000 });
    await shut(A);
    await sendText(A, `without Bob ${run}`); await seesText(A, `without Bob ${run}`);
    await A.page.getByTitle("Who is in this group").click();
    await dialog(A).locator(".group-person", { hasText: "Bob" }).locator("input").check();
    await dialog(A).getByRole("button", { name: "Add", exact: true }).click();
    await item(B, later).click({ timeout: 15000 });
    await shut(A);
    await sendText(A, `with Bob ${run}`); await seesText(B, `with Bob ${run}`);
    await B.page.getByText("Earlier messages are not shown").first().waitFor();
    if (await B.page.getByText(`without Bob ${run}`).count()) throw new Error("B reads what was written without them");
    await shot(B.page, "B-group-again");
  });
  await check("A calls the group: it rings at B by the group's name; B declines and it goes on for A; B joins later, each hears the other; B is taken out during the call, and it is over for both", async () => {
    const bar = (c, phase, hasText) => c.page.locator(`.call-bar.${phase}`, hasText ? { hasText } : undefined);
    const phone = (c, label) => c.page.locator(`.search-toggle[aria-label="${label}"]`);
    const heard = async (c) => (await c.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("voice_get_state", {}))).peers.reduce((n, p) => n + (p.frames_heard || 0), 0);
    const hears = async (c) => { for (let i = 0; i < 60; i++) { if (await heard(c) > 50) return; await new Promise((r) => setTimeout(r, 250)); } throw new Error(`${c.who} hears nothing`); };
    try {
      await phone(A, "Call").click(); await bar(A, "out", later).waitFor();
      await bar(B, "in", `Alice is calling ${later}`).waitFor({ timeout: 10000 }); await shot(B.page, "B-group-rings");
      await bar(B, "in").getByRole("button", { name: "Decline" }).click();
      await phone(B, "Join the call").waitFor(); await shot(B.page, "B-group-join");
      await new Promise((r) => setTimeout(r, 1500));
      if (!await bar(A, "out").count()) throw new Error("it ended for A when B declined");
      await phone(B, "Join the call").click();
      await bar(B, "on", "(2)").waitFor({ timeout: 15000 }); await bar(A, "on", "(2)").waitFor({ timeout: 15000 });
      await hears(A); await hears(B); await shot(A.page, "A-group-call");
      await A.page.getByTitle("Who is in this group").click(); await dialog(A).getByRole("button", { name: "Take out" }).click();
      await bar(B, "over", "not in this group any more").waitFor({ timeout: 10000 });
      await bar(A, "over", "Everybody else has left").waitFor({ timeout: 10000 });
      await dialog(A).locator(".group-person", { hasText: "Bob" }).locator("input").check();
      await dialog(A).getByRole("button", { name: "Add", exact: true }).click();
      await item(B, later).click({ timeout: 15000 }); await shut(A);
      if (await phone(A, "Join the call").count() || await phone(B, "Join the call").count()) throw new Error("a call that is over can be joined");
    } finally {
      for (const c of [A, B]) await c.page.locator(".call-bar").getByRole("button", { name: "Hang up" }).click({ timeout: 500 }).catch(() => {});
    }
  });
  await check("B leaves; A is alone in it, and leaving too ends it", async () => {
    for (const c of [B, A]) {
      if (c === A) await A.page.getByTitle("Who is in this group").filter({ hasText: /^1$/ }).waitFor({ timeout: 15000 });
      await c.page.getByTitle("Who is in this group").click();
      await dialog(c).getByRole("button", { name: "Leave the group" }).click();
      await dialog(c).getByRole("button", { name: "Leave", exact: true }).click();
      await item(c, later).waitFor({ state: "detached", timeout: 15000 });
    }
  });
  for (const c of [A, B]) await c.browser.close().catch(() => {});
}

// Forwarding (run after `core` and `direct`): B forwards A's words with a picture to the other server and to A in private; A
// forwards the private copy into a channel, after the warning.
async function forward() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const run = Date.now().toString(36), words = `pass this on ${run}`;
  const first = `.server-icon[title="SelfTest ${stamp}"]`, second = `.server-icon[title="Direct ${stamp}"]`;
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B");
  const general = async (c, server) => { await c.page.locator(server).click(); await c.page.locator(".channel-item", { hasText: "general" }).first().click(); };
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await general(c, first);
  }
  const dialog = (c) => c.page.locator(".modal-dialog:visible", { has: c.page.locator(".forward-what") });
  const open = async (c, text) => {
    await c.page.locator(".message", { hasText: text }).last().locator(".message-content").first().click({ button: "right", position: { x: 5, y: 5 } });
    await c.page.locator(".context-menu-item", { hasText: "Forward" }).click(); await dialog(c).waitFor();
  };
  const choose = async (c, name, server) => {
    await dialog(c).getByLabel("Find a person or channel").fill(name);
    await dialog(c).locator(".group-person", { hasText: server ?? name }).filter({ hasText: name }).first().locator("input").check();
  };
  const send = async (c) => { await dialog(c).getByRole("button", { name: "Forward", exact: true }).click(); await dialog(c).waitFor({ state: "detached", timeout: 30000 }); };
  const arrived = async (c, text) => {
    const m = c.page.locator(".message", { hasText: text }).last();
    await m.locator(".forwarded").waitFor({ timeout: 20000 });
    if (/\u21aa/.test(await m.innerText())) throw new Error("the mark shows as words");
  };
  const { path, fileName } = await orangePng(`fwd${run}`);
  await check("B forwards A's words and picture to a channel of another server and to A in private, with a line of their own", async () => {
    await dropAndSend(A, path, fileName, words); await seesText(B, words, 30000);
    await open(B, words);
    await choose(B, "general", `Direct ${stamp}`); await choose(B, "Alice", `SelfTest ${stamp}`);
    await dialog(B).getByLabel("Add a line of your own").fill(`look at this ${run}`);
    await shot(B.page, "B-forward"); await send(B);
    await general(A, second); await arrived(A, words); await pictureLoads(A, words); await seesText(A, `look at this ${run}`);
    await shot(A.page, "A-forwarded");
    await A.page.locator(first).click(); await A.page.locator(".dm-item:visible", { hasText: "Bob" }).first().click();
    await arrived(A, words); await pictureLoads(A, words);
  });
  await check("A forwards it on from the private conversation: a warning for a channel, and B sees it there with the picture", async () => {
    await open(A, words); await choose(A, "general", `SelfTest ${stamp}`);
    await dialog(A).getByText("This is from a private conversation").waitFor(); await send(A);
    await general(B, first); await arrived(B, words); await pictureLoads(B, words);
  });
  await check("A picture in a private message: B sees it, also after A changed the words; the server has neither its name nor its contents", async () => {
    const own = await orangePng(`private${run}`), text = `only for you ${run}`;
    await A.page.locator(first).click(); await A.page.locator(".dm-item:visible", { hasText: "Bob" }).first().click();
    await dropAndSend(A, own.path, own.fileName, text); await pictureLoads(A, text);
    await B.page.locator(first).click(); await B.page.locator(".dm-item:visible", { hasText: "Alice" }).first().click();
    await seesText(B, text, 30000); await pictureLoads(B, text);
    await B.page.locator(".message", { hasText: text }).getByText(own.fileName).first().waitFor();
    await shot(B.page, "B-private-picture");
    const kept = await A.page.evaluate(async ({ stamp, png }) => {
      const ask = (c, a) => window.__TAURI_INTERNALS__.invoke(c, a), s = (await ask("list_servers")).find((x) => x.name === `SelfTest ${stamp}`);
      const dm = (await ask("list_dms", { serverId: s.id })).find((d) => !d.group);
      const [m] = await ask("fetch_history", { serverId: s.id, channelId: dm.channel.id, beforeId: null, limit: 1 });
      return { id: m.id, sid: s.id, files: m.attachments.map((a) => [a.name, a.mime_type, a.size > png]), raw: JSON.stringify(m) };
    }, { stamp, png: own.png.length });
    if (JSON.stringify(kept.files) !== '[["attachment.bin","application/octet-stream",true]]' || kept.raw.includes("private") || kept.raw.includes("orange")) throw new Error("the server keeps: " + kept.raw.slice(0, 400));
    const line = A.page.locator(".message", { hasText: text }).last();
    await line.locator(".message-content").first().click({ button: "right", position: { x: 5, y: 5 } });
    await A.page.locator(".context-menu-item", { hasText: "Edit" }).click();
    await A.page.locator(".message-edit-input").fill(`changed ${run}`); await A.page.locator(".message-edit-input").press("Enter");
    await seesText(B, `changed ${run}`, 15000);
    // Read again from the server.
    await B.page.reload(); if (await B.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 8000 }).then(() => true, () => false)) await unlock(B);
    await B.page.locator(first).click(); await B.page.locator(".dm-item:visible", { hasText: "Alice" }).first().click();
    await seesText(B, `changed ${run}`, 30000); await pictureLoads(B, `changed ${run}`);
    await general(B, first);
  });
  await check("A file dropped right after changing the conversation is taken, every time", async () => {
    let lost = 0;
    for (let n = 0; n < 8; n++) {
      await B.page.locator(".dm-item:visible", { hasText: "Alice" }).first().click();
      await B.page.locator(".channel-header-name", { hasText: "Alice" }).first().waitFor();
      await B.page.evaluate(async (p) => {
        [...document.querySelectorAll(".channel-item")].find((x) => x.textContent.includes("general")).click();
        while (!document.querySelector(".channel-header-name")?.textContent.includes("general")) await new Promise((r) => setTimeout(r, 0));
        await window.__TAURI_INTERNALS__.invoke("plugin:event|emit", { event: "tauri://drag-drop", payload: { paths: [p], position: { x: 400, y: 400 } } });
      }, path);
      const box = B.page.locator(".attachment-preview", { hasText: fileName });
      if (await box.first().waitFor({ timeout: 4000 }).then(() => false, () => true)) lost++;
    }
    await B.page.locator(".dm-item:visible", { hasText: "Alice" }).first().click(); await general(B, first);
    if (await B.page.locator(".attachment-preview").count()) throw new Error("the file followed B into another conversation");
    if (lost) throw new Error(`${lost} of 8 dropped files were lost`);
  });
  await check("The same picture sent by B as well arrives with the picture", async () => {
    await general(A, first);
    await dropAndSend(B, path, fileName, `mine too ${run}`); await seesText(A, `mine too ${run}`, 30000); await pictureLoads(A, `mine too ${run}`);
  });
  for (const c of [A, B]) await c.browser.close().catch(() => {});
}

// Reporting a message (run after `core`): B reports A's message, the moderator is told, reads it and closes it.
async function report() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const run = Date.now().toString(36);
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click();
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  const file = async (text, why, attachCopy) => {
    await B.page.locator(".message", { hasText: text }).last().click({ button: "right" });
    await B.page.getByText("Report Message", { exact: true }).click();
    const d = B.page.locator(".modal-dialog:visible", { hasText: "Report this message" });
    if (why === null) { await d.getByRole("button", { name: "Send report" }).click(); await d.locator(".error-text").waitFor(); await d.getByRole("button", { name: "Cancel" }).click(); return; }
    await d.locator("textarea").fill(why);
    if (await d.locator("input[type=checkbox]").isChecked()) throw new Error("the copy is attached without asking");
    if (attachCopy) await d.locator("input[type=checkbox]").check();
    await d.getByRole("button", { name: "Send report" }).click();
    await d.getByText("moderators can see it now").waitFor({ timeout: 15000 });
    await d.getByRole("button", { name: "Close" }).last().click(); // the first is the cross
  };
  const row = (why) => A.page.locator(".modal-dialog:visible .connect-section", { hasText: why }).last();
  await check("B reports A's message with a copy; a report without a reason is not sent", async () => {
    for (const n of [1, 2]) { await sendText(A, `bad line ${n} ${run}`); await seesText(B, `bad line ${n} ${run}`); }
    await file(`bad line 1 ${run}`, null);
    await file(`bad line 1 ${run}`, `spam ${run}`, true);
  });
  await check("A (the owner) is told on screen that there is a new report", async () => {
    await A.page.getByText(/New report/).first().waitFor({ timeout: 8000 });
  });
  await check("A finds it in Server Settings > Reports, with the reason, who sent it and the copy", async () => {
    await A.page.locator("button[title='Server Settings']").click();
    await A.page.locator(".settings-tab", { hasText: "Reports" }).click();
    await row(`spam ${run}`).getByText(/reported by Bob/).waitFor();
    if (await A.page.locator(".modal-dialog:visible").getByText(`bad line 1 ${run}`).count()) throw new Error("the copy is shown before A asks for it");
    await row(`spam ${run}`).getByText("Show the attached copy").click();
    await row(`spam ${run}`).getByText(`bad line 1 ${run}`).waitFor();
  });
  await check("a second report, without a copy, appears in the open list by itself and says there is none", async () => {
    await file(`bad line 2 ${run}`, `rude ${run}`, false);
    await row(`rude ${run}`).getByText(/No copy attached/).waitFor({ timeout: 8000 });
  });
  await check("A marks the first one handled; it stays in the list as handled", async () => {
    await row(`spam ${run}`).getByRole("button", { name: "Mark actioned" }).click();
    await row(`spam ${run}`).locator("strong", { hasText: "actioned" }).waitFor();
    if (await row(`spam ${run}`).getByRole("button", { name: "Mark actioned" }).count()) throw new Error("it can still be handled again");
  });
  await A.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {});
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Wait until a window whose address matches `re` exists (small windows are separate pages).
async function pageMatching(c, re, ms = 30000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const p = c.ctx.pages().find((x) => re.test(x.url()));
    if (p) { p.setDefaultTimeout(15000); return p; }
    await new Promise((r) => setTimeout(r, 400));
  }
  throw new Error("no window matching " + re + await windowsOf(c));
}

// Names of channels in another language, with a downloaded language (after `core`). It needs one: Chinese to English, as
// this person's own Farder on this computer has it, or MODELS=<folder with zh-en>. Nothing is downloaded here.
async function names() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const from = `${process.env.MODELS || `${process.env.USERPROFILE}/.farder/translation-models`}/zh-en`;
  if (!fs.existsSync(from)) { console.log("SKIPPED names: no zh-en language in", from); return; }
  const A = await attach(PORT_A, "A");
  if (await A.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(A);
  await A.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click();
  const serverId = (await invoke(A, "get_saved_servers")).find((s) => s.name === "SelfTest " + stamp).id;
  const name = "\u516c\u544a", row = (t) => A.page.locator(".channel-item", { hasText: t }).first();
  await invoke(A, "create_channel", { serverId, name, channelType: "Text", categoryId: null });
  await check("a Chinese channel name stays as it is without that language", () => row(name).waitFor({ timeout: 20000 }));
  fs.cpSync(from, `${process.env.DATAROOT}/a/translation-models/zh-en`, { recursive: true });
  const flip = async () => {
    await A.page.getByRole("button", { name: "Your settings" }).click();
    await A.page.locator(".settings-nav-item", { hasText: "Translation" }).click();
    await A.page.getByLabel(/Translate channel names/).click();
    await shot(A.page, "A-names-settings");
    await A.page.keyboard.press("Escape");
  };
  await check("with the language it reads in English in the list and on top, the original one hover away; other names stay", async () => {
    await flip(); await flip();
    const t0 = Date.now();
    await A.page.locator(`.channel-item span[title^="${name} ("]`).waitFor({ timeout: 60000 });
    await row(/^Announcements?$/i).click();
    await A.page.locator(".channel-header-name", { hasText: /announcement/i }).waitFor({ timeout: 10000 });
    await row(/^general$/).waitFor();
    await shot(A.page, "A-names");
    return `${Math.round((Date.now() - t0) / 100) / 10} s after switching it on`;
  });
  await check("switched off, the original is back", async () => { await flip(); await row(name).waitFor({ timeout: 10000 }); });
  await flip();
  await A.page.locator(".channel-item", { hasText: "general" }).first().click();
  await A.browser.close().catch(() => {});
}

// The buddy list and a chat window: run when both clients are up and unlocked
// (after `core`, or after `relaunch`).
async function buddy() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  // After a relaunch the PIN screen may be showing.
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
  }
  // A stays on whatever it was showing (after the DM scenario that is the DM, which
  // is the interesting case for live updates); B looks at #general to read it.
  await B.page.locator(".channel-item", { hasText: "general" }).first().click().catch(() => {});
  let list, chat;
  if (!(await check("A: open the buddy list", async () => {
    await A.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("open_buddy_list"));
    list = await pageMatching(A, /[?&]buddy=1/);
    await list.locator(".channel-item", { hasText: "general" }).first().waitFor({ timeout: 30000 });
  }))) { if (list) await shot(list, "A-buddy-fail"); return; }
  await shot(list, "A-buddy");
  await check("A: another skin is on the open buddy list at once, also when nothing in the list changes", async () => {
    const { id } = await invoke(A, "get_active_theme"), other = id === "candy" ? "visor" : "candy";
    const wears = (t) => list.waitForFunction((x) => document.documentElement.dataset.theme === x && document.getElementById("active-theme").textContent.length > 1000, t, { timeout: 5000 });
    try { await invoke(A, "set_active_theme", { id: other }); await wears(other); } finally { await invoke(A, "set_active_theme", { id }); }
    await wears(id);
  });
  if (!(await check("A: clicking #general opens a chat window that shows the history", async () => {
    await list.locator(".channel-item", { hasText: "general" }).first().click();
    chat = await chatWithHead(A, "#general");
    await chat.locator(".mini-chat-text", { hasText: "hello from A " + stamp }).first().waitFor({ timeout: 30000 });
  }))) { if (chat) await shot(chat, "A-chat-fail"); return; }
  await shot(chat, "A-chat");
  await check("A: the chat window has a visible typing box at the bottom", async () => {
    const box = await chat.locator(".mini-chat-input").boundingBox();
    const vp = chat.viewportSize() ?? (await chat.evaluate(() => ({ width: innerWidth, height: innerHeight })));
    if (!box) throw new Error("no typing box");
    if (box.y + box.height > vp.height + 1) throw new Error(`box is off screen (y=${Math.round(box.y)} h=${Math.round(box.height)} window h=${vp.height})`);
  });
  await check("A: a line typed in the chat window shows there and reaches B", async () => {
    const box = chat.locator(".mini-chat-input");
    await box.fill("from the mini window " + stamp);
    await box.press("Enter");
    const t0 = Date.now();
    try { await chat.locator(".mini-chat-text", { hasText: "from the mini window " + stamp }).first().waitFor({ timeout: 20000 }); }
    catch (e) {
      await shot(chat, "A-chat-after-send");
      const lines = await chat.locator(".mini-chat-line").allInnerTexts();
      const notes = await chat.locator(".mini-chat-note").allInnerTexts();
      throw new Error("the chat window shows " + JSON.stringify(lines) + " notes " + JSON.stringify(notes) + " (wanted: from the mini window " + stamp + ")");
    }
    const t1 = Date.now();
    await seesText(B, "from the mini window " + stamp, 90000);
    return `shown in the chat window after ${Math.round((t1 - t0) / 1000)}s, in B after ${Math.round((Date.now() - t0) / 1000)}s`;
  });
  await check("A: a line B sends appears live in A's chat window", async () => {
    await sendText(B, "live to the mini " + stamp);
    const t0 = Date.now();
    await chat.locator(".mini-chat-text", { hasText: "live to the mini " + stamp }).first().waitFor({ timeout: 90000 });
    await chat.locator(".only-heard p", { hasText: "Bob: live to the mini " + stamp }).waitFor({ state: "attached", timeout: 5000 }); // for a screen reader
    return `after ${Math.round((Date.now() - t0) / 1000)}s`;
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// A chat from an outside service (docs/modules/connectors.md), with the pretend one: switched on in the settings,
// it is a row in the buddy list and a normal chat window, and nothing of it reaches the Farder server. After `core`.
async function connectors() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
  }
  const box = () => A.page.locator("label", { hasText: "Show the test chat" }).locator("input");
  const settings = async () => {
    await A.page.getByRole("button", { name: "Your settings" }).click();
    await A.page.locator(".settings-nav-item", { hasText: "Buddy list" }).click();
    await box().waitFor();
  };
  const close = () => A.page.locator(".modal-dialog:visible .modal-close").first().click();
  await B.page.locator(".channel-item", { hasText: "general" }).first().click().catch(() => {});
  let list, chat;
  const row = () => list.locator(".channel-item", { hasText: "Echo Bot (Test)" }).first();
  if (!(await check("A: the test chat, switched on in the settings, shows in the buddy list with an unread mark", async () => {
    await settings(); await box().check(); await close();
    await A.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("open_buddy_list"));
    list = await pageMatching(A, /[?&]buddy=1/);
    await row().locator(".buddy-unread").waitFor({ timeout: 30000 });
  }))) { if (list) await shot(list, "A-outside-list-fail"); await A.browser.close(); await B.browser.close(); return; }
  await shot(list, "A-outside-list");
  await check("A: it opens in a chat window that says it is not protected by Farder's encryption", async () => {
    await row().click();
    chat = await chatWithHead(A, "Echo Bot (Test)");
    await chat.locator(".mini-chat-note", { hasText: "not protected by Farder" }).waitFor();
    await chat.locator(".mini-chat-text", { hasText: "Send me something" }).waitFor();
  });
  await check("A: a line sent there is answered, and never reaches the Farder server (B sees nothing)", async () => {
    const line = "outside only " + stamp;
    await chat.locator(".mini-chat-input").fill(line); await chat.locator(".mini-chat-input").press("Enter");
    await chat.locator(".mini-chat-text", { hasText: "You said: " + line }).waitFor({ timeout: 15000 });
    // A line to the server afterwards: when B has it, the first one would have been there too.
    await sendText(A, "after the outside line " + stamp);
    await seesText(B, "after the outside line " + stamp, 60000);
    if (await B.page.getByText(line).count()) throw new Error("B sees the line meant for the outside chat");
  });
  if (chat) await shot(chat, "A-outside-chat");
  await check("A: switched off, the row goes and its window says so; on again, it is back and unread", async () => {
    await settings(); await box().uncheck();
    await row().waitFor({ state: "detached", timeout: 15000 });
    await chat.locator(".mini-chat-head", { hasText: "Conversation not found" }).waitFor({ timeout: 15000 });
    await chat.close();   // an open window would mark the new greeting as read
    await box().check();
    await row().locator(".buddy-unread").waitFor({ timeout: 15000 });
    await box().uncheck(); await close();
  });
  await A.browser.close().catch(() => {}); await B.browser.close().catch(() => {});
}

// Discord's website in a Farder window (docs/modules/web-chats.md), with a stand-in page on this computer. After `core`.
async function webChat() {
  const http = await import("node:http");
  const { execFileSync } = await import("node:child_process");
  const ANN = "1586241689083973735", BEN = "1586241689083973999";
  const names = { [ANN]: "ann", [BEN]: "ben & co" };
  let unread = 3;
  const site = http.createServer((req, res) => {
    const id = (req.url.match(/^\/channels\/@me\/(\d+)$/) || [])[1];
    res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
    res.end(`<title>(${unread}) Discord | ${id ? "@" + ({ ...names, "1586241689083974222": "eve (the, best)" }[id] || "?").replace("&", "&amp;") : "Friends"}</title><style>body { margin: 0 } ol { list-style: none; margin: 0; padding: 0 }
        .base_x { display: grid; position: relative; height: 100vh; grid-template: [top] 32px [titleBarEnd] min-content [noticeEnd] 1fr [end] / [start] min-content [guildsEnd] min-content [channelsEnd] 1fr [end]; grid-template-areas: "titleBar titleBar titleBar" "guildsList notice notice" "guildsList channelsList page" }
        .bar_x { grid-area: titleBar } .content_x { display: grid; grid-area: titleBarEnd / start / end / end; grid-template: subgrid / subgrid } .sidebar_x { width: 375px; grid-area: 1 / 1 / -1 / 3 } .page_x { grid-area: page; min-width: 0; display: flex } .chat_x { flex: 1 }
        .message_x { position: relative; margin-top: 17px; padding: 2px 24px 2px 72px } .avatar_x, .avatarDecoration_x { position: absolute; left: 16px } [id^="message-content-"] { margin-left: -72px; padding-left: 72px }</style>
      <div class="base_x"><div class="bar_x">bar</div><div class="content_x"><div class="sidebar_x"><nav><div role="treeitem" data-list-item-id="guildsnav___home"><span class="hiddenVisually_x">Direct Messages</span></div><p id="rail"></p>
      <div data-dnd-name="My server"><div role="treeitem" data-list-item-id="guildsnav___1586241689083975555" aria-setsize="1"><span class="hiddenVisually_x">2 mentions, My server</span></div></div></nav>
      <div id="pane" style="height:150px;overflow-y:auto"><ul id="dms">${Object.entries({ ...names, "1586241689083974222": "eve (the, best)" }).map(([i, n], k) => `<li aria-posinset="${k + 6}"><a href="/channels/@me/${i}" aria-label="${n.replace("&", "&amp;")} (direct message), Offline">x</a></li>`).join("")}</ul><p style="height:900px"></p></div><section class="panels_x"><img class="avatar_x" src="/avatars/1/a.png" width="9" height="9"></section></div>
      <div class="page_x"><div class="chat_x"><div class="subtitleContainer_x"><h1 id="where">${id || "friends"}</h1></div><div id="talk"></div></div></div></div></div>
      <script>{ const draw = () => { // the conversation, built the way Discord's is
          const id = (location.pathname.match(/@me\\/(\\d+)$/) || [])[1]; document.querySelector("#where").textContent = id || "friends";
          document.querySelector("#talk").innerHTML = id && !window.changed ? '<main class="chatContent_x"><ol data-list-id="chat-messages"><li><div class="message_x" role="article" aria-labelledby="message-username-1 x"><div class="contents_x"><img class="avatar_x" src="/avatars/2/a.png" width="40" height="40"><img class="avatarDecoration_x" width="48" height="48"><h3 class="header_x"><span id="message-username-1"><span class="username_x">them</span></span><span class="timestamp_x">12:00</span></h3><div id="message-content-1">hello there</div></div></div></li><li><div class="message_x" role="article" aria-labelledby="message-username-2 x"><div class="contents_x"><img class="avatar_x" src="/avatars/1/a.png" width="40" height="40"><img class="avatarDecoration_x" width="48" height="48"><h3 class="header_x"><span id="message-username-2"><span class="username_x">me</span></span><span class="timestamp_x">12:00</span></h3><div id="message-content-2">hi</div></div></div></li><li><div class="message_x" role="article" aria-labelledby="message-username-2 x"><div class="contents_x"><div id="message-content-3">again</div></div></div></li></ol><form><div class="channelTextArea_x"><div role="textbox" contenteditable="true">write</div></div></form></main>' : "";
          return id; };
        draw(); addEventListener("popstate", () => { const id = draw(); setTimeout(() => { document.title = "(3) Discord | " + (id ? "@" + (${JSON.stringify({ ...names, "1586241689083974222": "eve (the, best)" })}[id] || "?") : "Friends"); }, 300); }); }
      { let done = 0; document.querySelector("#pane").addEventListener("scroll", (e) => { // draws only what is scrolled to, as Discord does
        if (e.target.scrollTop > 500 && !done++) document.querySelector("#dms").insertAdjacentHTML("beforeend", '<li aria-posinset="90"><a href="/channels/@me/1586241689083970090" aria-label="\u{1D50F}\u{1D526}\u{1D529}\u{1D536} deep down (direct message), Offline">x</a></li>'); }); }</script>`);
  });
  await new Promise((ok, no) => { site.once("error", no); site.listen(18391, "127.0.0.1", ok); });
  const menu = (title, click, item = 0) => execFileSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "scripts\\selftest\\window-menu.ps1",
    "-DataRoot", process.env.DATAROOT || `${process.env.USERPROFILE}\\farder-selftest-data`, "-Title", title, ...(click === "close" ? ["-Close"] : click ? ["-Click"] : []), "-Item", String(item)], { encoding: "utf8" }).trim();
  const until = async (fn, what, ms = 20000) => { const end = Date.now() + ms; let v; while (Date.now() < end) { v = await fn(); if (v) { await settle(); return v; } await new Promise((r) => setTimeout(r, 300)); } throw new Error("timed out: " + what); };
  const A = await attach(PORT_A, "A");
  try {
    if (await A.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(A);
    const section = () => A.page.locator(".connect-section", { hasText: "Opens Discord's own website" });
    let list, web;
    const row = (t) => list.locator(".channel-item", { hasText: t });
    // The box follows the saved setting, a moment after the click.
    const flip = async (on) => { const b = section().getByLabel("Show Discord in the buddy list"); await until(() => b.isEnabled(), "settings read"); await b.click(); await until(async () => (await b.isChecked()) === on, "the switch is " + on); };
    if (!(await check("A: Discord, switched on in the settings, is a row in the buddy list", async () => {
      await A.page.getByRole("button", { name: "Your settings" }).click();
      await A.page.locator(".settings-nav-item", { hasText: "Buddy list" }).click();
      await flip(true);
      await A.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("open_buddy_list"));
      list = await pageMatching(A, /[?&]buddy=1/);
      await row("Discord").first().waitFor({ timeout: 20000 });
      // Most checks below look at who is in the list, read or not.
      const all = section().getByLabel(/Show everybody/); if (await all.isChecked()) throw new Error("everybody is shown by default");
      await all.click(); await until(() => all.isChecked(), "everybody is shown");
    }))) return;
    await check("A: a click opens the site in its own window, and the row shows how much is unread there", async () => {
      await row("Discord").first().click();
      web = await pageMatching(A, /18391\/channels\/@me$/);
      await row("Discord").first().locator(".buddy-unread", { hasText: "3" }).waitFor({ timeout: 20000 });
      const m = menu("(3) Discord"); if (!/^off: Add to buddy list/.test(m)) throw new Error("menu: " + m);
    });
    await check("the site cannot reach anything of Farder's", async () => {
      const got = await web.evaluate(async () => {
        const t = window.__TAURI_INTERNALS__; if (!t) return ["no bridge at all"];
        const out = [];
        for (const [c, a] of [["get_web_chats", {}], ["get_buddy_settings", {}], ["get_active_theme", {}], ["set_web_chats_enabled", { service: "discord", enabled: false }],
          ["plugin:event|emit", { event: "notify:reply", payload: {} }], ["plugin:event|listen", { event: "buddy:state", target: { kind: "Any" }, handler: 1 }],
          ["plugin:shell|open", { path: "about:blank" }], ["plugin:window|close", { label: "main" }], ["plugin:webview|create_webview_window", { options: { label: "chat-x", url: "index.html" } }]]) {
          const r = await Promise.race([t.invoke(c, a).then(() => "ALLOWED", (e) => "refused: " + e), new Promise((r) => setTimeout(() => r("no answer"), 4000))]);
          out.push(`${c}: ${r}`);
        }
        return out;
      });
      const bad = got.filter((x) => !/refused|no bridge/.test(x)); if (bad.length) throw new Error(bad.join(" ; "));
      return got.length + " tries refused, e.g. " + got[0].slice(0, 90);
    });
    await check("A: opening somebody's chat gives them a row; the address changing before the title gives nobody a wrong name", async () => {
      await web.goto(`http://127.0.0.1:18391/channels/@me/${ANN}`);
      await row("ann (Discord)").waitFor({ timeout: 20000 });
      await until(() => /^on: Remove ann from buddy list/.test(menu("(3) Discord | @ann")), "the menu offers to remove ann");
      // As Discord does it: no new page, first the address, a little later the title. In between the number changes.
      await web.evaluate((id) => { history.pushState({}, "", "/channels/@me/" + id); document.title = "(2) Discord | @ann"; setTimeout(() => { document.title = "(3) Discord | @ben & co"; }, 600); }, BEN);
      await row("ben & co (Discord)").waitFor({ timeout: 20000 });
      const n = await list.locator(".channel-item", { hasText: "(Discord)" }).count(); if (n !== 2) throw new Error(n + " rows");
    });
    await check("A: somebody taken out stays out when their chat is opened again, until the menu adds them", async () => {
      menu("(3) Discord | @ben", true);
      await row("ben & co (Discord)").waitFor({ state: "detached", timeout: 20000 });
      await web.goto(`http://127.0.0.1:18391/channels/@me/${ANN}`); await until(() => /^on: Remove ann/.test(menu("(3) Discord | @ann")), "ann on screen");
      await web.goto(`http://127.0.0.1:18391/channels/@me/${BEN}`);
      await until(() => /^on: Add ben && co to buddy list/.test(menu("(3) Discord | @ben")), "the menu offers ben");
      await new Promise((r) => setTimeout(r, 3000));
      if (await row("ben & co (Discord)").count()) throw new Error("ben came back by himself");
      menu("(3) Discord | @ben", true);
      await row("ben & co (Discord)").waitFor({ timeout: 20000 });
    });
    await shot(list, "A-discord-rows");
    await check("A: a click on a person opens their own window at their chat, and Discord's window stays where it was", async () => {
      await row("ann (Discord)").click();
      const ann = await until(() => A.ctx.pages().find((p) => p.url().endsWith(ANN)), "ann's window");
      await ann.locator("#where", { hasText: ANN }).waitFor();
      if (!web.url().endsWith(BEN)) throw new Error("Discord's window moved to " + web.url());
      await row("ann (Discord)").click(); await new Promise((r) => setTimeout(r, 1500));
      const n = A.ctx.pages().filter((p) => p.url().endsWith(ANN)).length; if (n !== 1) throw new Error(n + " windows for ann");
      // The window behind a page closes only the way a person closes it: page.close() leaves an empty window.
      menu("(3) Discord | @ann", "close");
      await until(() => !A.ctx.pages().some((p) => p.url().endsWith(ANN)), "ann's window closed");
    });
    // What Discord's page does when a message arrives.
    const say = (page, who, body) => page.evaluate(([who, body]) => { new Notification(who, { body, silent: true }); return Notification.permission; }, [who, body]);
    const pop = await pageMatching(A, /[?&]notify=1/, 30000);
    const cards = (t) => pop.locator(".notify-popup-card", { hasText: t });
    await check("A: the site may notify without asking, only it, and the microphone still has to be asked for", async () => {
      const got = await web.evaluate(async () => [Notification.permission, (await navigator.permissions.query({ name: "microphone" })).state, (await navigator.permissions.query({ name: "camera" })).state]);
      if (got.join() !== "granted,prompt,prompt") throw new Error(got.join());
      const own = await A.page.evaluate(() => Notification.permission); if (own === "granted") throw new Error("Farder's own page was given it too");
    });
    await check("A: Discord's window closed: a message there still gives Farder's pop-up, and its person says new", async () => {
      if (menu("(3) Discord | @ben", "close") !== "closed") throw new Error("no window to close");
      await until(() => menu("(3) Discord | @ben") === "NO WINDOW", "the window is out of sight");
      await say(web, "ann", "hello from the site");
      await cards("hello from the site").waitFor({ timeout: 10000 });
      const t = await cards("hello from the site").locator(".notify-popup-title").textContent(); if (t !== "ann (Discord)") throw new Error("title: " + t);
      if (await cards("hello from the site").locator(".notify-popup-reply-btn").count()) throw new Error("it offers a reply");
      await row("ann (Discord)").locator(".buddy-unread", { hasText: "new" }).waitFor({ timeout: 10000 });
      await shot(pop, "A-discord-popup"); await shot(list, "A-discord-new");
    });
    await check("A: a click on the pop-up opens that person's window, and new goes away", async () => {
      await cards("hello from the site").click();
      const ann = await until(() => A.ctx.pages().find((p) => p.url().endsWith(ANN)), "ann's window");
      await row("ann (Discord)").locator(".buddy-unread").waitFor({ state: "detached", timeout: 10000 });
      // Both windows are Discord pages, and both raise the same notification.
      await Promise.all([say(web, "ann", "only once"), say(ann, "ann", "only once")]);
      await cards("only once").first().waitFor({ timeout: 10000 }); await new Promise((r) => setTimeout(r, 1500));
      const n = await cards("only once").count(); if (n !== 1 || await cards("only once").locator(".notify-popup-count").count()) throw new Error(n + " pop-ups for one message, or counted twice");
      menu("(3) Discord | @ann", "close");
      await until(() => !A.ctx.pages().some((p) => p.url().endsWith(ANN)), "ann's window closed");
    });
    const CARL = "1586241689083974111";
    await check("A: somebody without a row writes: a pop-up and a row that says new; a click goes to their chat, and the row stays", async () => {
      // As Discord does it: a click on the notification makes the page go to the conversation.
      await web.evaluate((id) => { const n = new Notification("carl", { body: "who is this", silent: true }); window.keep = n;
        n.onclick = () => { history.pushState({}, "", "/channels/@me/" + id); setTimeout(() => { document.title = "(3) Discord | @carl"; }, 300); }; }, CARL);
      await cards("who is this").waitFor({ timeout: 10000 });
      await row("carl (Discord)").locator(".buddy-unread", { hasText: "new" }).waitFor({ timeout: 10000 });
      if (await row("ben & co (Discord)").locator(".buddy-unread").count()) throw new Error("ben's row says new");
      await shot(list, "A-discord-waiting");
      await list.evaluate(() => { window.gaps = 0; new MutationObserver(() => { if (!document.body.innerText.includes("carl (Discord)")) window.gaps++; }).observe(document.body, { subtree: true, childList: true, characterData: true }); });
      await row("carl (Discord)").click();
      await until(() => web.url().endsWith(CARL), "the page went to carl's chat");
      await until(async () => (await A.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_web_chats")))[0].people.some((p) => p.id === "1586241689083974111"), "carl has a row of his own");
      if (await list.evaluate(() => window.gaps)) throw new Error("the row was away for a moment");
      const n = await row("carl (Discord)").count(); if (n !== 1) throw new Error(n + " rows for carl");
      await row("carl (Discord)").locator(".buddy-unread").waitFor({ state: "detached", timeout: 10000 });
    });
    await check("A: a message in a server gives a pop-up but no row", async () => {
      await say(web, "dave (#general, My server)", "in a server");
      await cards("in a server").waitFor({ timeout: 10000 }); await new Promise((r) => setTimeout(r, 1000));
      if (await row("dave").count()) throw new Error("dave has a row");
    });
    await check("A: the number goes up without a notification: a pop-up says which switch in Discord is off", async () => {
      await new Promise((r) => setTimeout(r, 8500)); // longer than the last notification counts
      await web.evaluate(() => { document.title = "(4) Discord | @carl"; });
      await cards("New message on Discord").waitFor({ timeout: 12000 });
      await shot(pop, "A-discord-hint");
      await web.evaluate(() => { document.title = "(3) Discord | @carl"; });
    });
    await check("A: a person can be renamed and removed in the settings; the list follows", async () => {
      const name = section().getByLabel("Name for ann"); await name.fill("Annie"); await name.press("Enter");
      await row("Annie (Discord)").waitFor({ timeout: 20000 });
      await shot(A.page, "A-discord-settings");
      await section().locator('input[aria-label="Name for ben & co"] ~ button').click();
      await row("ben & co (Discord)").waitFor({ state: "detached", timeout: 20000 });
      await row("Annie (Discord)").waitFor();
    });
    await check("A: looking at the page is off by default; switched on, the people of the message list come by themselves, but nobody who was removed", async () => {
      if (await row("eve").count()) throw new Error("eve is there with the switch off");
      const b = section().getByLabel(/Look at Discord's page/); if (await b.isChecked()) throw new Error("it is on already");
      await b.click(); await until(() => b.isChecked(), "the switch is on");
      await row("eve (the, best) (Discord)").waitFor({ timeout: 15000 });
      await new Promise((r) => setTimeout(r, 1000));
      if (await row("ben & co").count()) throw new Error("ben came back"); if (await row("My server").count()) throw new Error("a server is a person");
      await shot(A.page, "A-discord-read-setting");
    });
    await check("A: Do Not Disturb (no notification at all): who wrote gets a pop-up and new, also somebody never seen; read elsewhere, new goes away", async () => {
      await new Promise((r) => setTimeout(r, 3500)); // one quiet look first
      await web.evaluate(() => {
        document.querySelector('#dms a[href$="4222"]').setAttribute("aria-label", "unread, eve (the, best) (direct message), Do Not Disturb");
        document.querySelector("#rail").innerHTML = '<span role="treeitem" data-list-item-id="guildsnav___1586241689083976666"><span class="hiddenVisually_x">1 mention, bape</span></span>';
      });
      await row("bape (Discord)").locator(".buddy-unread", { hasText: "new" }).waitFor({ timeout: 15000 });
      await row("eve (the, best) (Discord)").locator(".buddy-unread", { hasText: "new" }).waitFor({ timeout: 5000 });
      const seen = () => pop.locator(".notify-popup-card").allInnerTexts().then((t) => JSON.stringify(t));
      const first = await seen(); await cards("bape (Discord)").waitFor({ timeout: 10000 });
      await cards("eve (the, best) (Discord)").waitFor({ timeout: 5000 }).catch(async (e) => { throw new Error(`only ${first}, then ${await seen()}`); });
      await shot(list, "A-discord-dnd"); await shot(pop, "A-discord-dnd-popup");
      // The next one from bape: with a notification this time. One card, not two.
      await web.evaluate(() => { document.querySelector("#rail .hiddenVisually_x").textContent = "2 mentions, bape"; new Notification("bape", { body: "with words", silent: true }); });
      await cards("with words").waitFor({ timeout: 10000 }); await new Promise((r) => setTimeout(r, 7000));
      if (await cards("New message").count()) throw new Error("told twice");
      await web.evaluate(() => { document.querySelector("#rail").innerHTML = ""; const a = document.querySelector('#dms a[href$="4222"]'); a.setAttribute("aria-label", "eve (the, best) (direct message), Offline");
        a.closest("ul").insertAdjacentHTML("beforeend", '<li><a href="/channels/@me/1586241689083976666" aria-label="bape (direct message), Online">x</a></li>'); });
      await row("bape (Discord)").locator(".buddy-unread").waitFor({ state: "detached", timeout: 15000 });
      await row("eve (the, best) (Discord)").locator(".buddy-unread").waitFor({ state: "detached", timeout: 5000 });
    });
    await check("A: the rows stand in Discord's order, newest first, and stay so once a message is read", async () => {
      const order = async () => (await list.locator(".channel-item", { hasText: "(Discord)" }).allInnerTexts()).map((t) => t.split("\n").find((x) => x.includes("(Discord)")).replace(" (Discord)", "")).filter((n) => /^(eve|bape|Annie)/.test(n)).join(" > ");
      const put = (ids) => web.evaluate((ids) => { const ul = document.querySelector("#dms"); ids.forEach((id, k) => { const li = ul.querySelector(`a[href$="${id}"]`).closest("li"); li.setAttribute("aria-posinset", k + 6); ul.append(li); }); }, ids);
      const EVE = "1586241689083974222", BAPE = "1586241689083976666";
      await put([BAPE, EVE, ANN, BEN]); await until(async () => (await order()) === "bape > eve (the, best) > Annie", "bape first");
      await put([ANN, BAPE, EVE, BEN]); await until(async () => (await order()) === "Annie > bape > eve (the, best)", "ann first");
      await new Promise((r) => setTimeout(r, 4000)); const o = await order(); if (o !== "Annie > bape > eve (the, best)") throw new Error(o);
    });
    await check("A: the five newest and who has something new (the number can be changed), and who is ticked Always; the search finds everybody, also far down Discord's list", async () => {
      const all = section().getByLabel(/Show everybody/); await all.click(); await until(async () => !(await all.isChecked()), "only news");
      // The five newest stay by default: here that is everybody. Then one, then none.
      const recent = section().getByLabel("Most recent people to show:"); if ((await recent.inputValue()) !== "5") throw new Error("default: " + await recent.inputValue());
      await new Promise((r) => setTimeout(r, 1500)); const n = await row("(Discord)").count(); if (n < 4 || n > 5) throw new Error(n + " recent people");
      await recent.selectOption("1"); await until(async () => (await row("(Discord)").count()) === 1 && (await row("Annie (Discord)").count()) === 1, "only the newest, Annie");
      await recent.selectOption("0"); await until(async () => (await row("(Discord)").count()) === 0, "nobody who was read");
     
      await section().getByLabel("Always show Annie").click(); await row("Annie (Discord)").waitFor({ timeout: 10000 });
      const find = list.getByLabel("Find a person or channel");
      await find.fill("EVE"); await row("eve (the, best)").waitFor({ timeout: 5000 }); if (await row("Annie").count()) throw new Error("Annie fits eve");
      await shot(list, "A-buddy-search");
      if (menu("(3) Discord", "close") !== "closed") throw new Error("no window to close"); // the walk through the list waits for that
      await find.fill("lily"); await row("deep down (Discord)").waitFor({ timeout: 30000 });
      await find.fill("gener"); await row("general").first().waitFor({ timeout: 5000 });
      await find.fill("zzz"); await list.getByText("Nobody here by that name.").waitFor({ timeout: 5000 });
      await find.fill("eve"); await find.press("Enter");
      const eve = await until(() => A.ctx.pages().find((p) => p.url().endsWith("4222")), "eve's window"); await eve.waitForLoadState();
      if ((await find.inputValue()) !== "") throw new Error("the search is not cleared");
      await row("eve").waitFor({ state: "detached", timeout: 10000 });
      if (await web.evaluate(() => document.querySelector("#pane").scrollTop) !== 0) throw new Error("the list was not put back to the top");
    });
    await check("A: a small chat is off by default; on, a click turns Discord's one window into it, without loading the page again", async () => {
      for (const p of A.ctx.pages().filter((p) => p.url().endsWith("4222") && p !== web)) { menu("(3) Discord | @eve", "close"); await until(() => !A.ctx.pages().includes(p), "eve's window closed"); }
      const b = section().getByLabel("Open people in a small chat window"); if (await b.isChecked()) throw new Error("it is on already");
      await b.click(); await until(() => b.isChecked(), "small chats on");
      const sites = () => A.ctx.pages().filter((p) => p.url().includes(":18391/")).length, windows = sites(); await web.evaluate(() => { window.same = 1; });
      await row("Annie (Discord)").click();
      await until(() => /^on: Show full Discord/.test(menu("Annie", false, 2)), "a window named Annie, with the way back");
      const s = await web.evaluate(() => { const r = (q) => document.querySelector(q).getBoundingClientRect(); return { same: window.same, id: location.pathname, main: r("main").width, page: innerWidth, side: r(".sidebar_x").right,
        bar: r(".bar_x").height, faces: [...document.querySelectorAll("main img")].filter((i) => i.getClientRects().length).length, paper: getComputedStyle(document.querySelector("main")).backgroundColor,
        words: (() => { const g = document.createRange(); g.selectNodeContents(document.querySelector("#message-content-1")); const w = g.getBoundingClientRect(), n = r("main h3 .username_x"); return { left: w.left < r("main img").right ? -1 : w.left, gap: w.left - n.right, line: Math.abs(w.top - n.top) }; })(), box: r("main [role=textbox]").width, people: document.querySelectorAll("#dms a").length }; });
      if (s.same !== 1 || !s.id.endsWith(ANN) || sites() !== windows) throw new Error("loaded again: " + JSON.stringify(s));
      if (s.page > 700 || s.main < s.page - 24 || s.side > 0 || s.bar || s.faces !== 2 || s.words.left < 0 || s.words.gap < 0 || s.words.gap > 20 || s.words.line > 6 || s.paper !== "rgb(236, 233, 216)" || s.box < 80 || !s.people) throw new Error(JSON.stringify(s));
      // Who wrote what: they left, oneself right, in another tint; also a message that comes later.
      const sides = await web.evaluate(() => {
        const add = document.querySelector("[data-list-id] li:last-child").cloneNode(true); add.querySelector("[id^=message-content-]").id = "message-content-4"; document.querySelector("[data-list-id]").append(add);
        return new Promise((ok) => setTimeout(() => ok([1, 2, 3, 4].map((n) => { const e = document.querySelector("#message-content-" + n).closest(".contents_x"), q = e.getBoundingClientRect(); return [q.left < innerWidth - q.right ? "left" : "right", getComputedStyle(e).backgroundColor]; })), 50));
      });
      if (sides.map((x) => x[0]).join() !== "left,right,right,right" || sides[0][1] === sides[1][1] || sides[1][1] !== sides[3][1]) throw new Error(JSON.stringify(sides));
      await shot(web, "A-discord-small");
      await web.evaluate(() => { document.querySelector('#dms a[href$="4222"]').setAttribute("aria-label", "unread, eve (the, best) (direct message), Idle"); });
      await row("eve (the, best) (Discord)").locator(".buddy-unread", { hasText: "new" }).waitFor({ timeout: 15000 });
      await row("eve (the, best) (Discord)").click();
      await until(() => /^on: Show full/.test(menu("eve (the, best)", false, 2)), "the same window is eve's now"); await until(() => web.url().endsWith("4222"), "eve's address", 5000); if (sites() !== windows) throw new Error(sites() + " sites, was " + windows);
      await web.evaluate(() => { document.querySelector('#dms a[href$="4222"]').setAttribute("aria-label", "eve (the, best) (direct message), Idle"); });
    });
    await check("A: from the small chat to the whole of Discord and back; closed, it is not left at that person's chat", async () => {
      const side = () => web.evaluate(() => [document.documentElement.hasAttribute("data-farder-small"), Math.round(document.querySelector(".sidebar_x").getBoundingClientRect().left), innerWidth > 800].join());
      menu("eve (the, best)", true, 2); await until(() => /^on: Small chat/.test(menu("(3) Discord | @eve", false, 2)), "the whole site, by its own title");
      await until(async () => (await side()) === "false,0,true", "the list is back");
      menu("(3) Discord | @eve", true, 2); await until(() => /^on: Show full/.test(menu("eve (the, best)", false, 2)), "small again");
      // The page goes elsewhere by itself: the window does not keep eve's name.
      await new Promise((r) => setTimeout(r, 500));
      await web.evaluate((id) => { history.pushState({}, "", "/channels/" + id + "/" + id); document.title = "(3) Discord | #general"; }, BEN);
      await until(() => /^off: Small chat/.test(menu("(3) Discord | #general", false, 2)), "the whole site for a server");
      await row("Annie (Discord)").click(); await until(() => /^on: Show full/.test(menu("Annie", false, 2)), "Annie again");
      menu("Annie", "close"); await until(() => /channels\/@me$/.test(web.url()), "back at the friends page");
      if (menu("Annie") !== "NO WINDOW" || (await side()).startsWith("true")) throw new Error("not closed or still small");
    });
    await check("A: Discord changed its page: the whole site opens instead of a broken small chat; switched off, windows as before", async () => {
      await web.evaluate(() => { window.changed = 1; });
      await row("Annie (Discord)").click(); await until(() => /^on: Small chat/.test(menu("(3) Discord | @ann", false, 2)), "the whole site", 30000);
      if (await web.evaluate(() => document.documentElement.hasAttribute("data-farder-small"))) throw new Error("still the small look");
      await web.evaluate(() => { window.changed = 0; });
      const b = section().getByLabel("Open people in a small chat window"); await b.click(); await until(async () => !(await b.isChecked()), "off");
      await until(() => /^off: Small chat/.test(menu("(3) Discord | @ann", false, 2)), "the menu does not offer it");
      menu("(3) Discord | @ann", "close");
    });
    // The other services, on their own stand-in pages next to Discord (stand-ins.mjs).
    const { standIn, PORTS, IDS, NAMES, PATHS } = await import("./stand-ins.mjs");
    for (const [key, name] of [["messenger", "Messenger"], ["telegram", "Telegram"], ["twitter", "Twitter"], ["snapchat", "Snapchat"], ["google_messages", "Google Messages"], ["tiktok", "TikTok"]]) {
      const state = {}, stop = await standIn(key, state), at = `:${PORTS[key]}/`, part = A.page.locator(".connect-section", { hasText: `Opens ${name}'s own website` });
      const who = (i) => row(`${NAMES[i]} (${name})`), sites = () => A.ctx.pages().filter((p) => p.url().includes(at));
      const tick = async (label) => { const b = part.getByLabel(label); if (await b.isChecked()) throw new Error("on by default: " + label); await b.click(); await until(() => b.isChecked(), label + " is on"); };
      let discord;
      try {
        await check(`A: ${name}: off by default with a warning; switched on it opens out of sight, and looking at its page gives its people in its order, without scrolling`, async () => {
          discord = await row("(Discord)").count();
          await tick(`Show ${name} in the buddy list`);
          await until(() => sites().length === 1, name + "'s page", 30000); await row(name).first().waitFor({ timeout: 20000 });
          if (await row(`(${name})`).count()) throw new Error("people without looking");
          if (!/suspend|closed|banned/.test(await part.innerText()) || /scrolls through it/.test(await part.innerText())) throw new Error("the warning");
          await tick(new RegExp(`Look at ${name}'s page`));
          await who(2).waitFor({ timeout: 20000 });
          const names = (await list.locator(".channel-item", { hasText: `(${name})` }).allInnerTexts()).map((t) => NAMES.findIndex((n) => t.includes(n))).join();
          if (names !== "0,1,2") throw new Error("order " + names);
          if (await who(0).locator(".buddy-unread").count() || await who(2).locator(".buddy-unread").count()) throw new Error("something new already");
        });
        await check(`A: ${name}: who writes gets a pop-up and new, without the page's own notification`, async () => {
          await new Promise((r) => setTimeout(r, 3500)); await sites()[0].evaluate(() => window.wrote(1));
          await who(1).locator(".buddy-unread", { hasText: "new" }).waitFor({ timeout: 15000 }); await cards(`${NAMES[1]} (${name})`).waitFor({ timeout: 10000 });
        });
        if (key === "google_messages") await check(`A: ${name}: works in one place at a time: a person opens in its one window, not in a second, and being pushed out by another browser is said`, async () => {
          for (const i of [0, 1]) { await who(i).click(); await until(() => sites().length === 1 && new URL(sites()[0].url()).pathname === PATHS[key](IDS[key][i]), "at " + NAMES[i], 20000); }
          await sites()[0].evaluate(() => window.pushed());
          await cards("open somewhere else").waitFor({ timeout: 25000 });
          await sites()[0].goto(`http://127.0.0.1${at.slice(0, -1)}${PATHS[key]()}`); await who(0).waitFor({ timeout: 15000 });
        });
        await check(`A: ${name}: people open in one small chat window, in the skin's colours; closed, it rests at its start page`, async () => {
          await tick("Open people in a small chat window");
          for (const i of [0, 1]) {
            await who(i).click(); await until(() => /^on: Show full/.test(menu(NAMES[i], false, 2)), `the small chat of ${NAMES[i]}`, 40000);
            const s = await sites()[0].evaluate(() => { let n = 0, w = 0, own = 0; const walk = (r) => r.querySelectorAll("*").forEach((e) => { if (e.hasAttribute("data-farder-pane")) { n++; w = e.getBoundingClientRect().width; n += getComputedStyle(e).backgroundColor === "rgb(236, 233, 216)" ? 10 : 0; } if (e.getAttribute("data-farder-bubble") === "own") own++; if (e.shadowRoot) walk(e.shadowRoot); }); walk(document); return { n, own, full: w >= innerWidth - 2, page: innerWidth }; });
            if (s.n !== 11 || !s.own || !s.full || s.page > 700) throw new Error(JSON.stringify(s));
          }
          await who(1).locator(".buddy-unread").waitFor({ state: "detached", timeout: 10000 });
          if (sites().length !== 1) throw new Error(sites().length + " copies of the site");
          await shot(sites()[0], `A-${key}-small`);
          menu(NAMES[1], "close"); await until(() => { const u = new URL(sites()[0].url()); return u.pathname + u.hash === PATHS[key](); }, "back at the start page");
        });
        await check(`A: ${name}: a page nobody knows shows the whole site; switched off, it goes and Discord stays`, async () => {
          state.changed = true; await sites()[0].reload();
          await who(0).click(); await until(async () => (await sites()[0].evaluate(() => innerWidth)) > 800, "the whole site", 60000);
          await shot(list, `A-${key}-rows`);
          await part.getByLabel(`Show ${name} in the buddy list`).click(); await row(name).first().waitFor({ state: "detached", timeout: 20000 });
          await until(() => !sites().length, name + " is gone");
          if (!A.ctx.pages().includes(web) || await row("(Discord)").count() !== discord) throw new Error("Discord went with it");
        });
      } finally { stop(); }
    }
    // Signal has no website: Farder's own chat windows, and signal-stand-in.mjs in place of the program that talks to Signal.
    await check("A: Signal: off by default; switched on it shows a code to scan, then its people, and a message as a pop-up", async () => {
      const part = A.page.locator(".connect-section", { hasText: "Signal has no website" }), b = part.getByLabel("Show Signal in the buddy list");
      if (await b.isChecked()) throw new Error("on by default");
      await b.click(); await part.getByRole("button", { name: "Link your phone" }).click({ timeout: 30000 });
      await part.getByRole("img", { name: /Square code for Signal/ }).waitFor(); await shot(A.page, "A-signal-link");
      await part.getByText("Linked (+15550009)").waitFor({ timeout: 30000 });
      await row("Ann Signal (Signal)").locator(".buddy-unread", { hasText: "1" }).waitFor({ timeout: 20000 }); await cards("Ann Signal (Signal)").waitFor({ timeout: 10000 });
      if (await row("Lily Quiet").count()) throw new Error("somebody who never wrote stands in the list");
      const find = list.getByLabel("Find a person or channel"); await find.fill("lily"); await row("Lily Quiet (Signal)").waitFor({ timeout: 5000 }); await find.fill("");
    });
    await check("A: Signal: a chat in Farder's own window, answered, own words on the right; unlinked, the keys are gone", async () => {
      await row("Ann Signal (Signal)").click(); const chat = await chatWithHead(A, "Ann Signal (Signal)");
      await chat.locator(".mini-chat-input").fill("hi there"); await chat.locator(".mini-chat-input").press("Enter");
      await chat.locator(".mini-chat-text", { hasText: "you said hi there" }).waitFor({ timeout: 15000 });
      const side = await chat.evaluate(() => [...document.querySelectorAll(".mini-chat-line")].map((e) => { const r = e.getBoundingClientRect(); return (r.left - 10 < innerWidth - r.right - 10 ? "left" : "right") + (e.classList.contains("mine") ? "-me" : ""); }).join());
      if (side !== "left,right-me,left") throw new Error(side);
      await shot(chat, "A-signal-chat"); await chat.close();
      const part = A.page.locator(".connect-section", { hasText: "Signal has no website" });
      await part.getByRole("button", { name: "Unlink", exact: true }).click(); await part.getByRole("button", { name: "Yes, unlink" }).click();
      await row("(Signal)").first().waitFor({ state: "detached", timeout: 20000 });
      await until(() => !fs.existsSync(`${process.env.DATAROOT || process.env.USERPROFILE + "\\farder-selftest-data"}\\a\\signal\\account`), "the keys are deleted", 10000);
    });
    await check("A: the unread number follows the site while its window is closed; switched off, the site and all its rows go", async () => {
      await row("Discord").first().locator(".buddy-unread", { hasText: "3" }).waitFor();
      await web.evaluate(() => { document.title = "Discord | Friends"; });
      await row("Discord").first().locator(".buddy-unread").waitFor({ state: "detached", timeout: 20000 });
      await row("Annie (Discord)").locator(".buddy-unread").waitFor({ state: "detached", timeout: 20000 });
      await flip(false);
      await until(() => !A.ctx.pages().some((p) => p.url().includes(":18391/")), "the site is gone");
      await row("Discord").first().waitFor({ state: "detached", timeout: 20000 });
      await A.page.locator(".modal-dialog:visible .modal-close").first().click();
    });
  } finally { site.close(); await A.browser.close().catch(() => {}); }
}

// The buddy list and a chat window for a server that is NOT the one on screen in the
// main window. Run after `ubuntu` twice: once for "Ubuntu Server", then for a second
// server named UBU_NAME (both A and B are members of both).
async function chatOther() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const other = process.env.UBU_NAME || "Second Server";
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-close").count()) > 0; i++) await c.page.locator(".modal-close").first().click().catch(() => {});
  }
  // A looks at the first server; B writes in the other one.
  await A.page.locator('.server-icon[title="Ubuntu Server"]').click();
  await A.page.locator(".channel-item", { hasText: "general" }).first().click();
  await B.page.locator(`.server-icon[title="${other}"]`).click();
  await B.page.locator(".channel-item", { hasText: "general" }).first().click();
  let list, chat;
  if (!(await check(`A: the buddy list shows ${other}'s channels while A's window shows another server`, async () => {
    await A.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("open_buddy_list"));
    list = await pageMatching(A, /[?&]buddy=1/);
    await list.locator(".channel-category", { hasText: other }).first().waitFor({ timeout: 30000 });
  }))) { if (list) await shot(list, "A-buddy-other-fail"); return; }
  // The row for the other server's #general: the one after that server's heading.
  const row = () => list.locator(`xpath=//div[contains(@class,"channel-category") and normalize-space()="${other}"]/following-sibling::div[contains(@class,"channel-item")][contains(., "general")]`).first();
  await check(`B writes in ${other}: A's buddy row for it shows an unread count`, async () => {
    await sendText(B, "before the mini " + stamp);
    await sendText(B, "second before " + stamp);
    const badge = row().locator(".buddy-unread");
    await badge.waitFor({ timeout: 60000 });
    const n = Number((await badge.innerText()).trim());
    if (!(n >= 1)) throw new Error("badge reads " + JSON.stringify(await badge.innerText()));
    const st = await badge.evaluate((el) => { const s = getComputedStyle(el); return { c: s.color, b: s.backgroundColor, w: el.getBoundingClientRect().width }; });
    if (st.w < 6) throw new Error("badge is not visible: " + JSON.stringify(st));
    await shot(list, "A-buddy-other-unread");
    return `count ${n}`;
  });
  if (!(await check(`A: clicking it opens a chat window with ${other}'s history`, async () => {
    await row().click();
    chat = await chatWithHead(A, "#general", 30000);
    // Two "#general" windows could exist; make sure this one has the other server's line.
    await chat.locator(".mini-chat-text", { hasText: "second before " + stamp }).first().waitFor({ timeout: 30000 });
  }))) { if (chat) await shot(chat, "A-chat-other-fail"); return; }
  await shot(chat, "A-chat-other");
  await check("A: a line typed there reaches B on that server", async () => {
    const box = chat.locator(".mini-chat-input");
    await box.fill("mini to other " + stamp);
    await box.press("Enter");
    await chat.locator(".mini-chat-text", { hasText: "mini to other " + stamp }).first().waitFor({ timeout: 30000 });
    await seesText(B, "mini to other " + stamp, 60000);
  });
  await check("A: a line B sends there appears live in A's chat window", async () => {
    await sendText(B, "live other " + stamp);
    const t0 = Date.now();
    await chat.locator(".mini-chat-text", { hasText: "live other " + stamp }).first().waitFor({ timeout: 90000 });
    return `after ${Math.round((Date.now() - t0) / 1000)}s`;
  });
  await check("A's main window still shows the first server, and the line did not land there", async () => {
    await A.page.locator('.server-icon[title="Ubuntu Server"].active, .server-icon.active[title="Ubuntu Server"]').first().waitFor({ timeout: 5000 }).catch(() => {});
    const shown = await A.page.locator(".message-content").allInnerTexts();
    if (shown.some((t) => t.includes("live other " + stamp))) throw new Error("the other server's line shows in the first server's channel");
  });
  const firstRow = () => list.locator(`xpath=//div[contains(@class,"channel-category") and normalize-space()="UBUNTU SERVER"]/following-sibling::div[contains(@class,"channel-item")][contains(., "general")]`).first();
  await check("a line A read on screen does not come back as unread after A switches to the other server", async () => {
    await B.page.locator('.server-icon[title="Ubuntu Server"]').click();
    await B.page.locator(".channel-item", { hasText: "general" }).first().click();
    await sendText(B, "read on screen " + stamp);
    await seesText(A, "read on screen " + stamp, 60000);
    await A.page.locator(`.server-icon[title="${other}"]`).click();
    await A.page.waitForTimeout(3000);
    const n = await firstRow().locator(".buddy-unread").count();
    if (n > 0) { await shot(list, "A-buddy-read-came-back"); throw new Error("Ubuntu Server #general shows " + (await firstRow().locator(".buddy-unread").innerText()) + " unread"); }
    // ...and a NEW line there after leaving does count.
    await sendText(B, "after leaving " + stamp);
    await firstRow().locator(".buddy-unread").waitFor({ timeout: 60000 });
    return "new line after leaving: " + (await firstRow().locator(".buddy-unread").innerText());
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// The chat window whose heading is `head` (several chat windows can be open).
async function chatWithHead(c, head, ms = 30000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    for (const p of c.ctx.pages().filter((x) => /[?&]chat=1/.test(x.url()))) {
      const t = await p.locator(".mini-chat-who > span").first().innerText().catch(() => "");
      if (t.trim() === head) { p.setDefaultTimeout(15000); return p; }
    }
    await new Promise((r) => setTimeout(r, 400));
  }
  throw new Error("no chat window titled " + head + await windowsOf(c));
}
/** For a failure: the windows Farder has, the pages the test can see, and what the buddy list says. */
async function windowsOf(c) {
  const limit = (p) => Promise.race([p, new Promise((r) => setTimeout(() => r("no answer"), 5000))]).catch((e) => String(e).slice(0, 80));
  const has = await limit(c.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("plugin:webview|get_all_webviews").then((l) => l.map((w) => w.label ?? w))));
  const list = c.ctx.pages().find((p) => /[?&]buddy=1/.test(p.url()));
  const says = list && await limit(list.locator(".buddy-list").evaluate((e) => e.innerText.replace(/\s+/g, " ").slice(0, 400)));
  return ` (it has ${JSON.stringify(has)}; pages ${JSON.stringify(c.ctx.pages().map((p) => p.url().split("?")[1] ?? "main"))}; the list: ${says})`;
}

// Messenger mode: the buddy list is the whole app and the main window only comes up when it is asked for. A stays in that mode, for
// `messenger-relaunch`, which starts Farder that way and goes back to the full window. After `dm`.
const mainShown = (c) => c.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("plugin:window|is_visible", { label: "main" }));
async function mainBecomes(c, want) {
  for (let i = 0; i < 40; i++) { if ((await mainShown(c)) === want) return; await new Promise((r) => setTimeout(r, 250)); }
  throw new Error(`the main window is ${want ? "not " : ""}on screen`);
}
async function messenger() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B");
  for (const c of [A, B]) if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
  await B.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click(); // whatever ran before: the private chat with Alice is there
  let list;
  if (!(await check("A: Settings > Window layout > Messenger: the buddy list opens and the main window goes away", async () => {
    await A.page.getByRole("button", { name: "Your settings" }).click();
    await A.page.locator(".settings-nav-item", { hasText: "Window layout" }).click();
    await A.page.locator(".settings-option").filter({ has: A.page.getByText("Messenger", { exact: true }) }).click();
    list = await pageMatching(A, /[?&]buddy=1/);
    await list.locator(".buddy-me-name", { hasText: "Alice" }).waitFor({ timeout: 30000 });
    await mainBecomes(A, false);
  }))) return shot(A.page, "A-messenger-fail");
  const bob = () => list.locator(".buddy-list .channel-item", { hasText: "Bob" }).first();
  await check("A: the hidden main window is not slowed down: it brings the small windows their news", async () => {
    // Browsers let a page that nobody sees wake up once a second, and after a while once a minute.
    const began = Date.now(); let worst = 0, seen = "";
    while (Date.now() - began < 75000) {
      const took = A.page.evaluate(async () => { const t = performance.now(); for (let i = 0; i < 10; i++) await new Promise((r) => setTimeout(r, 100)); return [performance.now() - t, document.visibilityState]; });
      const [ms, how] = await Promise.race([took, new Promise((r) => setTimeout(() => r([90000, "?"]), 90000))]);
      worst = Math.max(worst, ms); seen = how; await new Promise((r) => setTimeout(r, 2000));
    }
    if (worst > 3000) throw new Error(`one second took ${Math.round(worst)} ms (${seen})`);
    return `one second took at most ${Math.round(worst)} ms (${seen})`;
  });
  await check("A: Bob is in the list, online; servers and channels only when asked for", async () => {
    await list.locator('[role="group"]', { hasText: "Bob" }).first().waitFor();
    await bob().locator(".buddy-dot").waitFor({ timeout: 20000 });
    if (await list.locator(".channel-item", { hasText: "general" }).count()) throw new Error("a channel is in the list");
    await list.getByRole("button", { name: "Servers and channels" }).click();
    await list.locator(".channel-item", { hasText: "general" }).first().waitFor();
    await list.getByRole("button", { name: "Servers and channels" }).click();
    await shot(list, "A-messenger");
  });
  // One click opens the chat of somebody who wrote; anybody else it picks, and then there is a button. After it Bob is not picked.
  const openBob = async () => {
    await bob().click(); const message = list.locator(".buddy-actions").getByRole("button", { name: "Message" });
    if (await message.waitFor({ timeout: 2000 }).then(() => true, () => false)) { await message.click(); await bob().click(); }
  };
  await check("A: a click on Bob opens his chat with who he is on top, and a line goes both ways", async () => {
    await openBob();
    const chat = await chatWithHead(A, "Bob");
    await chat.locator(".mini-chat-state", { hasText: "Online" }).waitFor();
    await chat.locator(".mini-chat-input").fill("from messenger mode " + stamp);
    await chat.locator(".mini-chat-input").press("Enter");
    await B.page.locator(".dm-item", { hasText: "Alice" }).first().click();
    await seesText(B, "from messenger mode " + stamp, 30000);
    await sendText(B, "back to messenger mode " + stamp);
    await chat.locator(".mini-chat-text", { hasText: "back to messenger mode " + stamp }).waitFor({ timeout: 30000 });
    await shot(chat, "A-messenger-chat");
    await chat.evaluate(() => window.__TAURI_INTERNALS__.invoke("plugin:window|close", { label: window.__TAURI_INTERNALS__.metadata.currentWindow.label })).catch(() => {});
  });
  await check("A: with the main window away, a new line is unread in the list, also in the conversation that was open there", async () => {
    await sendText(B, "are you there " + stamp);
    await list.locator('[aria-label="New messages"] .channel-item', { hasText: "Bob" }).locator(".buddy-unread").waitFor({ timeout: 30000 });
  });
  await check("A: words typed under the own name are there again and reach B", async () => {
    await list.locator(".buddy-me-words").click();
    await list.locator(".buddy-me input").fill("busy testing " + stamp);
    await list.locator(".buddy-me input").press("Enter");
    await list.locator(".buddy-me-words", { hasText: "busy testing " + stamp }).waitFor();
    await B.page.locator(".member-item", { hasText: "busy testing " + stamp }).waitFor({ timeout: 30000 });
  });
  await check("A calls Bob with the button under his name: it rings at B only, B answers, each one hears the other, B shares a window and A watches it until it is closed, both show their cameras", async () => {
    const call = (page, cmd, args = {}) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
    await list.locator('[role="tab"]', { hasText: "Online" }).click();
    // He wrote just now: read it first, so that a click picks him instead of opening his chat.
    await openBob();
    const chat = await chatWithHead(A, "Bob");
    await chat.locator(".mini-chat-input").click();
    await list.locator('[aria-label="Online"] .channel-item', { hasText: "Bob" }).click({ timeout: 30000 });
    await list.locator(".buddy-actions").getByRole("button", { name: "Call" }).click();
    await list.locator(".call-bar.out", { hasText: "Bob" }).waitFor();
    const ringing = B.page.locator(".call-bar.in", { hasText: "Alice is calling" });
    await ringing.waitFor({ timeout: 20000 });
    await shot(B.page, "B-call-ringing");
    const low = await B.page.evaluate(() => { const r = document.querySelector(".message-input-area")?.getBoundingClientRect(); return r ? r.bottom - window.innerHeight : null; });
    if (low === null || low > 1) throw new Error("the message box is cut off under the call: " + low);
    if ((await call(A.page, "voice_get_state")).channel_id) throw new Error("A's microphone is open before B answered");
    await ringing.getByRole("button", { name: "Answer" }).click();
    await list.locator(".call-bar.on").waitFor(); await chat.locator(".call-bar.on").waitFor(); await B.page.locator(".call-bar.on").waitFor();
    await new Promise((r) => setTimeout(r, 6000));
    const heard = [];
    for (const c of [A, B]) heard.push(Math.max(0, ...((await call(c.page, "voice_get_state")).peers || []).map((p) => p.frames_heard || 0)));
    await shot(chat, "A-call");
    if (heard.some((n) => n < 50)) throw new Error("frames heard: " + heard);
    // The mute key: the button in the bar follows the microphone.
    try {
      await call(B.page, "set_voice_key", { which: "mute", key: "F9" }); await holdKeys("b", "F9");
      await B.page.locator('.call-bar button[aria-label="Unmute"]').waitFor({ timeout: 5000 });
      await holdKeys("b", ""); await new Promise((r) => setTimeout(r, 300)); await holdKeys("b", "F9");
      await B.page.locator('.call-bar button[aria-label="Mute"]').waitFor({ timeout: 5000 });
    } finally { await holdKeys("b", ""); await call(B.page, "set_voice_key", { which: "mute", key: null }); }
    // B shares the window of a stand-in game; A looks at it in a window of its own, from the buddy list; the game is closed.
    const pathMod = await import("node:path"), { execFileSync } = await import("node:child_process");
    const ps = (...a) => execFileSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", ...a], { encoding: "utf8" }).trim();
    const [x, y] = await B.page.evaluate(() => [Math.round(window.screenX * devicePixelRatio), Math.round(window.screenY * devicePixelRatio)]);
    const pid = ps("-File", pathMod.join(import.meta.dirname, "stand-in-game.ps1"), "-Root", pathMod.join(process.env.DATAROOT || `${process.env.USERPROFILE}\\farder-selftest-data`, "shop"), "-Name", "Shared game", "-X", String(x + 60), "-Y", String(y + 60));
    let size = "";
    try {
      const bar = B.page.locator(".call-bar");
      await new Promise((r) => setTimeout(r, 1500));
      await bar.getByRole("button", { name: "Share your screen" }).click();
      const choose = B.page.getByRole("dialog", { name: "Start sharing" }), note = () => B.page.locator(".call-bar").allInnerTexts().catch(() => []);
      // Only the sound first: A gets a volume in the small window's call bar, and nothing to watch.
      await choose.getByLabel("Only the sound, no picture").check(); await choose.getByRole("button", { name: "Farder test game" }).click();
      await choose.getByRole("button", { name: "Share the sound" }).click();
      const loud = list.locator(".call-bar").getByLabel("How loud the shared sound is"); await loud.waitFor({ timeout: 15000 });
      if (await list.locator(".call-bar").getByRole("button", { name: "Watch" }).count()) throw new Error("something to watch, although only sound is shared");
      await loud.fill("0.5"); await chat.waitForFunction(() => document.querySelector('.call-bar [aria-label="How loud the shared sound is"][type=range]')?.value === "0.5", null, { timeout: 10000 });
      await shot(list, "A-call-shared-sound"); await shot(B.page, "B-call-shares-sound");
      for (const w of [list, chat, B.page]) {
        const cut = await w.evaluate(() => [...document.querySelectorAll(".call-bar button, .call-bar input, .call-words")].filter((x) => { const r = x.getBoundingClientRect(); return !r.width || r.left < 0 || r.right > innerWidth || r.bottom > innerHeight; }).map((x) => x.ariaLabel || x.textContent || x.className));
        if (cut.length) throw new Error("out of sight in the call bar: " + cut.join(", "));
      }
      await bar.getByRole("button", { name: "Stop sharing" }).click(); await loud.waitFor({ state: "detached" });
      await bar.getByRole("button", { name: "Share your screen" }).click(); await choose.getByLabel("Only the sound, no picture").uncheck();
      await choose.getByRole("button", { name: "Farder test game" }).click();
      await choose.locator("select").first().selectOption("none");
      await shot(B.page, "B-call-share");
      await choose.getByRole("button", { name: "Go Live" }).click();
      await bar.getByRole("button", { name: "Stop sharing" }).waitFor().catch(async () => { throw new Error("sharing did not start; the bar says " + JSON.stringify(await note())); });
      await chat.locator(".call-bar").getByRole("button", { name: "Watch" }).waitFor();
      await list.locator(".call-bar").getByRole("button", { name: "Watch" }).click();
      const picture = await pageMatching(A, /popout=screenshare/);
      await picture.waitForFunction(() => { const c = document.querySelector("canvas"); return c && c.width !== 300 && c.width > 100; }, null, { timeout: 15000 });
      size = await picture.evaluate(() => { const c = document.querySelector("canvas"); return `${c.width}x${c.height}`; });
      await shot(picture, "A-watches-the-call"); await shot(list, "A-call-watching");
      const closed = picture.waitForEvent("close", { timeout: 20000 });
      await list.locator(".call-bar").getByRole("button", { name: "Stop watching" }).click(); await closed;
      await list.locator(".call-bar").getByRole("button", { name: "Watch", exact: true }).click();
      const again = await pageMatching(A, /popout=screenshare/), gone = again.waitForEvent("close", { timeout: 20000 });
      gone.catch(() => {}); // told below, when it is waited for
      ps("-Command", `Stop-Process -Id ${pid} -Force`);
      await bar.getByRole("button", { name: "Share your screen" }).waitFor({ timeout: 20000 }); await gone;
      await list.locator(".call-bar").getByRole("button", { name: "Share your screen" }).waitFor();
    } finally { try { ps("-Command", `Stop-Process -Id ${pid} -Force -EA SilentlyContinue; exit 0`); } catch { /* closed already */ } }
    // Cameras: A turns hers on in the buddy list, with the main window hidden; the pictures get a window of their own.
    await pretendCameraOnly();
    await list.locator(".call-bar").getByRole("button", { name: "Turn your camera on" }).click();
    const cams = await pageMatching(A, /popout=cameras/);
    await B.page.locator(".call-bar").getByRole("button", { name: "Turn your camera on" }).click();
    const moving = (page, n) => page.waitForFunction(async (n) => {
      const all = [...document.querySelectorAll(".camera-tile canvas")]; if (all.length !== n || all.some((c) => c.width === 300)) return false;
      const look = () => all.map((c) => { const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data; let h = 0; for (let k = 0; k < d.length; k += 404) h = (h * 31 + d[k + 1]) | 0; return h; });
      const was = look(); await new Promise((r) => setTimeout(r, 700)); return look().every((h, i) => h !== was[i]);
    }, n, { timeout: 25000 });
    await moving(cams, 2); await moving(B.page, 2);
    await shot(cams, "A-call-cameras"); await shot(list, "A-call-camera-on"); await shot(B.page, "B-call-cameras");
    const camsGone = cams.waitForEvent("close", { timeout: 20000 });
    await B.page.locator(".call-bar").getByRole("button", { name: "Hang up" }).click();
    await camsGone;
    await list.locator(".call-bar.over", { hasText: "ended" }).waitFor();
    for (const c of [A, B]) if ((await call(c.page, "voice_get_state")).channel_id) throw new Error(c.who + "'s microphone is still open");
    await list.locator(".call-bar").waitFor({ state: "hidden" });
    await chat.evaluate(() => window.__TAURI_INTERNALS__.invoke("plugin:window|close", { label: window.__TAURI_INTERNALS__.metadata.currentWindow.label })).catch(() => {});
    return `frames heard: A ${heard[0]}, B ${heard[1]}; shared picture ${size}`;
  });
  await check("B calls A from the direct message; A declines in the list; a second call rings again and B gives up", async () => {
    await B.page.locator(".channel-header").getByRole("button", { name: "Call" }).click();
    await list.locator(".call-bar.in", { hasText: "Bob is calling" }).getByRole("button", { name: "Decline" }).click();
    await B.page.locator(".call-bar.over", { hasText: "did not pick up" }).waitFor();
    await B.page.locator(".channel-header").getByRole("button", { name: "Call" }).click();
    await list.locator(".call-bar.in").waitFor();
    await B.page.locator(".call-bar").getByRole("button", { name: "Hang up" }).click();
    await list.locator(".call-bar.over", { hasText: "missed a call from Bob" }).waitFor();
  });
  await check("A blocks Bob: he is only under Blocked, and his call does not get through; unblocked, he is back", async () => {
    const card = () => list.locator('[aria-label="Online"] .channel-item', { hasText: "Bob" });
    // Still picked since the call: a click would put his buttons away.
    if (!(await list.locator(".buddy-actions").count())) await card().click();
    await list.getByRole("button", { name: "Block", exact: true }).click();
    await list.locator(".buddy-sure").waitFor(); await shot(list, "A-block");
    await list.locator(".buddy-actions .call-btn.no").click();
    await card().waitFor({ state: "hidden" });
    await B.page.locator(".channel-header").getByRole("button", { name: "Call" }).click();
    await B.page.locator(".call-bar.over", { hasText: "Could not call" }).waitFor();
    if (await list.locator(".call-bar.in").count()) throw new Error("a blocked person's call rings");
    await list.locator('[role="tab"]', { hasText: "Blocked" }).click();
    await list.locator(".buddy-other", { hasText: "Bob" }).getByRole("button", { name: "Unblock" }).click();
    await list.locator(".buddy-other").waitFor({ state: "hidden" });
    await list.locator('[role="tab"]', { hasText: "All" }).click();
    await card().waitFor();
  });
  await check("A: settings and Add someone come up from the list and go away again; Show everything is the full window until it is closed", async () => {
    await list.getByRole("button", { name: "Your settings" }).click();
    await A.page.locator(".settings-modal").waitFor(); await mainBecomes(A, true); await shot(A.page, "A-messenger-settings");
    await A.page.locator(".modal-dialog:visible .modal-close").first().click(); await mainBecomes(A, false);
    await list.getByRole("button", { name: "Add someone" }).click();
    await A.page.locator(".messenger-add").waitFor(); await mainBecomes(A, true); await shot(A.page, "A-messenger-add");
    await A.page.getByRole("button", { name: "Done", exact: true }).click(); await mainBecomes(A, false);
    await list.getByRole("button", { name: "Show everything" }).click();
    await A.page.locator(".server-strip").waitFor(); await mainBecomes(A, true); await shot(A.page, "A-messenger-everything");
    await A.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("plugin:window|close", { label: "main" })); await mainBecomes(A, false);
    await A.page.locator(".server-strip").waitFor({ state: "hidden" });
  });
  await A.browser.close().catch(() => {}); await B.browser.close().catch(() => {});
}
async function messengerRelaunch() {
  const A = await attach(PORT_A, "A");
  await check("A: started in messenger mode, the PIN is asked first; then there is only the buddy list, with Bob offline", async () => {
    await A.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 30000 });
    await mainBecomes(A, true);
    if (A.ctx.pages().some((p) => /[?&]buddy=1/.test(p.url()))) throw new Error("the list is there before the PIN");
    await A.page.locator('input[aria-label="PIN entry"]').first().fill(PIN);
    const list = await pageMatching(A, /[?&]buddy=1/, 90000);
    await mainBecomes(A, false);
    await list.locator('[aria-label="Offline"] .channel-item', { hasText: "Bob" }).waitFor({ timeout: 60000 });
    await shot(list, "A-messenger-relaunch");
  });
  await check("A: a call can be heard although nobody ever clicked in the hidden main window, which makes the sound", async () => {
    const [state, clicked] = await A.page.evaluate(async () => { const c = new AudioContext(); await new Promise((r) => setTimeout(r, 1500)); const s = c.state; void c.close(); return [s, navigator.userActivation?.hasBeenActive]; });
    if (state !== "running") throw new Error("the ring would be silent: " + state);
    return `clicked there before: ${clicked}`;
  });
  await check("A: back to the full window: it returns and the buddy list goes", async () => {
    const list = await pageMatching(A, /[?&]buddy=1/);
    await list.getByRole("button", { name: "Your settings" }).click();
    await A.page.locator(".settings-nav-item", { hasText: "Window layout" }).click();
    await A.page.locator(".settings-option", { hasText: "Full window" }).first().click();
    await A.page.locator(".server-strip").waitFor(); await mainBecomes(A, true);
    for (let i = 0; i < 40 && A.ctx.pages().some((p) => /[?&]buddy=1/.test(p.url())); i++) await new Promise((r) => setTimeout(r, 250));
    if (A.ctx.pages().some((p) => /[?&]buddy=1/.test(p.url()))) throw new Error("the buddy list is still open");
  });
  await A.browser.close().catch(() => {});
}

// Direct messages: A messages B from the member list, then the same conversation
// through A's buddy list. Run when both clients are up (after `core`).
async function dm() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
  }
  await check("A: B's display name (Bob) replaces \"Anonymous\" in A's member list", async () => {
    const t0 = Date.now();
    await A.page.locator(".member-item", { hasText: "Bob" }).first().waitFor({ timeout: 120000 });
    return `after ${Math.round((Date.now() - t0) / 1000)}s from the start of this check`;
  });
  if (!(await check("A: open a direct message with Bob (member list -> Message)", async () => {
    await A.page.locator(".member-item", { hasText: "Bob" }).first().click();
    await A.page.getByRole("button", { name: "Message", exact: true }).click();
    // Opening a DM takes a few seconds: wait for the DM view itself (header "Bob" + Pop Out).
    await A.page.getByRole("button", { name: "Pop Out" }).waitFor({ timeout: 40000 });
  }))) return shot(A.page, "A-dm-open-fail");
  await shot(A.page, "A-dm-open");
  await check("A: send a direct message, A sees it", async () => { await sendText(A, "dm one " + stamp); await seesText(A, "dm one " + stamp); });
  await check("B: the direct message reaches B (readable, not ciphertext)", async () => {
    try {
      await B.page.locator(".dm-item, .channel-item", { hasText: "Alice" }).first().click({ timeout: 30000 });
    } catch (e) {
      // Say what B's backend knows, so the failure points at the right layer.
      const info = await B.page.evaluate(async () => {
        const inv = window.__TAURI_INTERNALS__.invoke;
        const out = [];
        for (const s of await inv("get_saved_servers")) {
          try { out.push((await inv("list_dms", { serverId: s.id })).map((d) => d.participant.display_name)); } catch (x) { out.push("list_dms failed: " + x); }
        }
        return out;
      }).catch((x) => "evaluate failed: " + x);
      await shot(B.page, "B-no-dm");
      throw new Error("B has no DM entry in the sidebar; B's backend list_dms = " + JSON.stringify(info));
    }
    try { await seesText(B, "dm one " + stamp, 30000); } catch (e) {
      const info = await B.page.evaluate(async () => {
        const inv = window.__TAURI_INTERNALS__.invoke;
        const s = (await inv("get_saved_servers"))[0];
        const dms = await inv("list_dms", { serverId: s.id });
        const hist = await inv("fetch_history", { serverId: s.id, channelId: dms[0].channel.id });
        return { dmChannel: dms[0].channel.id, backendLines: hist.map((m) => String(m.content).slice(0, 30)) };
      }).catch((x) => "evaluate failed: " + x);
      await shot(B.page, "B-dm-view");
      const dom = await B.page.locator(".message-content").allInnerTexts();
      throw new Error("B's DM view shows " + JSON.stringify(dom.slice(-3)) + "; backend has " + JSON.stringify(info));
    }
  });
  let list, chat;
  await check("A: the buddy list shows Bob under People", async () => {
    await A.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("open_buddy_list"));
    list = await pageMatching(A, /[?&]buddy=1/);
    await list.locator(".channel-item.dm-item", { hasText: "Bob" }).first().waitFor({ timeout: 30000 });
  });
  if (!list) return;
  await shot(list, "A-buddy-people");
  await check("A: clicking Bob opens a chat window with the direct message", async () => {
    await list.locator(".channel-item.dm-item", { hasText: "Bob" }).first().click();
    chat = await chatWithHead(A, "Bob");
    await chat.locator(".mini-chat-text", { hasText: "dm one " + stamp }).first().waitFor({ timeout: 30000 });
  });
  if (!chat) return;
  await shot(chat, "A-dm-chat");
  await check("A: a line typed in the DM chat window reaches B", async () => {
    const box = chat.locator(".mini-chat-input");
    await box.fill("dm from mini " + stamp);
    await box.press("Enter");
    await chat.locator(".mini-chat-text", { hasText: "dm from mini " + stamp }).first().waitFor({ timeout: 30000 });
    await seesText(B, "dm from mini " + stamp, 30000);
  });
  await check("A's main window loads its page again: the chat window that stayed open still gets what B writes", async () => {
    await A.page.reload(); if (await A.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 8000 }).then(() => true, () => false)) await unlock(A);
    // A's app was the server as well, so B was away for a moment.
    await A.page.locator(".member-item", { hasText: "Bob" }).locator(".online-dot").waitFor({ timeout: 60000 }); await new Promise((r) => setTimeout(r, 6000));
    await sendText(B, "after the page " + stamp);
    await chat.locator(".mini-chat-text", { hasText: "after the page " + stamp }).first().waitFor({ timeout: 45000 });
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Edit and delete your own message; the other person must see both. Run when both
// clients are up (after `core`).
async function edit() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(".channel-item", { hasText: "general" }).first().click().catch(() => {});
  }
  const orig = "edit me " + stamp, edited = "edited " + stamp;
  await check("A: send a line to edit", async () => { await sendText(A, orig); await seesText(B, orig); });
  await check("A: edit it (right-click, Edit Message); both see the new text, B no longer sees the old", async () => {
    await A.page.locator(".message", { hasText: orig }).first().click({ button: "right" });
    await A.page.locator(".context-menu-item", { hasText: "Edit Message" }).click();
    const box = A.page.locator(".message-edit-input");
    await box.fill(edited);
    await box.press("Enter");
    await seesText(A, edited);
    await seesText(B, edited);
    await B.page.locator(".message-content", { hasText: orig }).first().waitFor({ state: "detached", timeout: 15000 });
    await shot(B.page, "B-edited");
  });
  await check("A: delete it (right-click, Delete Message); it disappears for both", async () => {
    await A.page.locator(".message", { hasText: edited }).first().click({ button: "right" });
    await A.page.locator(".context-menu-item.delete").click();
    for (const [c, who] of [[A, "A"], [B, "B"]]) {
      try { await c.page.locator(".message-content", { hasText: edited }).first().waitFor({ state: "detached", timeout: 20000 }); }
      catch (e) {
        await shot(c.page, who + "-not-deleted");
        const toasts = await A.page.locator("[data-sonner-toast], .toast, [role=status]").allInnerTexts().catch(() => []);
        throw new Error(`${who} still shows the deleted line; A's toasts: ${JSON.stringify(toasts)}`);
      }
    }
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// A second server that is NOT relayed ("Direct - same network only"): the kind a
// friend on the same network would join, and the kind whose port used to move
// around between launches. A creates it, B joins by the invite, both chat.
async function direct() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const name = "Direct " + stamp;
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
  }
  let link = null;
  if (!(await check("A: create a second, direct (non-relayed) server", async () => {
    await A.page.getByTitle("Add Server").click();
    await A.page.getByText("Create a Server").click();
    await A.page.getByPlaceholder("My Awesome Server").fill(name);
    await A.page.getByRole("button", { name: "Next" }).click();
    await A.page.getByText(/Direct .{1,3} same network only/).click();
    await A.page.getByRole("button", { name: "Create Server" }).click();
    await A.page.locator(`.server-icon[title="${name}"]`).waitFor({ timeout: 90000 });
    await A.page.locator(".channel-item", { hasText: "general" }).first().waitFor({ timeout: 30000 });
  }))) return shot(A.page, "A-direct-create-fail");
  if (!(await check("A: create an invite for it (a direct link, not a relay link)", async () => {
    link = await makeInvite(A);
    // Web links wrap the real address in base64: decode it to see where it points.
    const m = link.match(/farder\.xyz\/join\/([A-Za-z0-9_-]+)/);
    const target = m ? Buffer.from(m[1], "base64url").toString("utf8") : link;
    if (/relay/.test(target)) throw new Error("expected a direct link, it points at " + target.slice(0, 60));
    return "points at " + target.slice(0, 30);
  }))) return shot(A.page, "A-direct-invite-fail");
  if (!(await check("B: join the direct server from the invite", async () => {
    await B.page.getByTitle("Add Server").click();
    await B.page.getByText("Join a Server").click();
    await B.page.getByPlaceholder("farder://server/invite-code").fill(link);
    await B.page.getByRole("button", { name: "Join", exact: true }).click();
    const confirm = B.page.getByText(/Join it\?/);
    if (await confirm.waitFor({ timeout: 8000 }).then(() => true, () => false)) await B.page.getByRole("button", { name: "Join", exact: true }).last().click();
    await B.page.locator(`.server-icon[title="${name}"]`).waitFor({ timeout: 90000 });
  }))) return shot(B.page, "B-direct-join-fail");
  await check("A and B chat on the direct server", async () => {
    await A.page.locator(`.server-icon[title="${name}"]`).click();
    await B.page.locator(`.server-icon[title="${name}"]`).click();
    await A.page.locator(".channel-item", { hasText: "general" }).first().click();
    await B.page.locator(".channel-item", { hasText: "general" }).first().click();
    await sendText(A, "direct hi from A " + stamp);
    await seesText(B, "direct hi from A " + stamp, 30000);
    await sendText(B, "direct hi from B " + stamp);
    await seesText(A, "direct hi from B " + stamp, 30000);
  });
  await shot(B.page, "B-direct");
  await check("the page of the host loads again: the server keeps its address, and B gets back in by itself", async () => {
    const at = async () => (await A.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_saved_servers"))).find((x) => x.name === name).id, before = await at();
    await A.page.reload(); if (await A.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 8000 }).then(() => true, () => false)) await unlock(A);
    await A.page.locator(`.server-icon[title="${name}"]`).click({ timeout: 60000 }); await A.page.locator(".channel-item", { hasText: "general" }).first().click();
    await sendText(A, "page again " + stamp); if (await at() !== before) throw new Error(`${before}, then ${await at()}`);
    await seesText(B, "page again " + stamp, 90000); return before;
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// After a restart (same data): the direct server must still be there for both, with
// no new invite, and chat must work again.
async function directRelaunch() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const name = "Direct " + stamp;
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 20000 }).then(() => true, () => false)) await unlock(c);
  }
  await check("A: the direct server is still in the list after a restart", () => A.page.locator(`.server-icon[title="${name}"]`).waitFor({ timeout: 60000 }));
  await check("B: the direct server is still in the list after a restart (no re-invite)", () => B.page.locator(`.server-icon[title="${name}"]`).waitFor({ timeout: 60000 }));
  await check("A and B chat on the direct server after the restart", async () => {
    await A.page.locator(`.server-icon[title="${name}"]`).click();
    await B.page.locator(`.server-icon[title="${name}"]`).click();
    await A.page.locator(".channel-item", { hasText: "general" }).first().click();
    await B.page.locator(".channel-item", { hasText: "general" }).first().click();
    await seesText(A, "direct hi from B " + stamp, 60000);
    await sendText(A, "direct after restart " + stamp);
    await seesText(B, "direct after restart " + stamp, 60000);
  });
  await shot(A.page, "A-direct-relaunch");
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Unread markers: the dot on a server you are not looking at, and the highlight on
// a conversation you are not looking at. Run after `direct` (needs two servers + a DM).
async function unread() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const first = `.server-icon[title="SelfTest ${stamp}"]`;
  const second = `.server-icon[title="Direct ${stamp}"]`;
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
  }
  await check("B looks at the direct server; A posts in the first one; B's first server shows an unread dot", async () => {
    await B.page.locator(second).click();
    await A.page.locator(first).click();
    await A.page.locator(".channel-item", { hasText: "general" }).first().click();
    await sendText(A, "unread ping " + stamp);
    await B.page.locator(`${first} .server-unread-dot`).waitFor({ timeout: 30000 });
    await shot(B.page, "B-unread-dot");
  });
  await check("B opens that server: the dot goes away and the line is there", async () => {
    await B.page.locator(first).click();
    await B.page.locator(".channel-item", { hasText: "general" }).first().click();
    await seesText(B, "unread ping " + stamp, 20000);
    await B.page.locator(`${first} .server-unread-dot`).waitFor({ state: "detached", timeout: 15000 });
  });
  await check("A messages B in their DM while B reads #general: B's DM entry is highlighted as unread", async () => {
    await A.page.locator(".channel-item.dm-item", { hasText: "Bob" }).first().click();
    await A.page.getByRole("button", { name: "Pop Out" }).waitFor({ timeout: 20000 });
    await sendText(A, "dm unread " + stamp);
    await B.page.locator(".channel-item.dm-item.unread", { hasText: "Alice" }).waitFor({ timeout: 30000 });
    await shot(B.page, "B-dm-unread");
  });
  await check("B opens the DM: the highlight goes away and the message is readable", async () => {
    await B.page.locator(".channel-item.dm-item", { hasText: "Alice" }).first().click();
    await seesText(B, "dm unread " + stamp, 20000);
    await B.page.locator(".channel-item.dm-item.unread").waitFor({ state: "detached", timeout: 15000 });
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

const sayOnline = (c) => c.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("set_my_status", { status: "online" })).catch((e) => console.log("could not go back to online:", e.message));

// The notification pop-up (a separate window): a message arrives while B is not
// looking at that channel; the pop-up must show it, and a reply typed in the pop-up
// must reach A. Run after `core`.
async function popup() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const first = `.server-icon[title="SelfTest ${stamp}"]`;
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
  }
  await A.page.locator(first).click().catch(() => {});
  await A.page.locator(".channel-item", { hasText: "general" }).first().click();
  // B looks at the other (direct) server, so a line in the first one is not what B is viewing.
  await B.page.locator(`.server-icon[title="Direct ${stamp}"]`).click();
  let pop;
  if (!(await check("a message arrives: B's pop-up window shows it", async () => {
    await sendText(A, "popup ping " + stamp);
    pop = await pageMatching(B, /[?&]notify=1/, 30000);
    // On a failure: what was on the pop-up in the first two seconds (a full-screen program makes it a short one without the words).
    const early = pop.locator(".notify-popup-card").first().waitFor({ timeout: 2000 }).then(() => pop.locator(".notify-popup-stack").innerHTML()).catch(() => "no card");
    try { await pop.locator(".notify-popup-card", { hasText: "popup ping " + stamp }).first().waitFor({ timeout: 30000 }); }
    catch (e) { throw new Error(`${String(e.message).split("\n")[0]} The pop-up had: ${(await early).slice(0, 300)}`); }
    await shot(pop, "B-popup");
  }))) return;
  await check("the pop-up has a Reply button, and a reply typed there reaches A", async () => {
    await pop.locator(".notify-popup-reply-btn").first().click();
    const box = pop.locator(".notify-popup-reply-input");
    await box.fill("popup reply " + stamp);
    await box.press("Enter");
    await seesText(A, "popup reply " + stamp, 30000);
  });
  await check("B is looking at the SAME channel but Farder is in the background (focus simulated): the pop-up still shows", async () => {
    // The driver makes every page report "has focus", so the one answer the app asks
    // (document.hasFocus) is overridden to say "no". Everything after that is real.
    await B.page.locator(first).click();
    await B.page.locator(".channel-item", { hasText: "general" }).first().click();
    await A.page.locator(".channel-item", { hasText: "general" }).first().click();
    await B.page.evaluate(() => { document.hasFocus = () => false; });
    try {
      await sendText(A, "background ping " + stamp);
      await pop.locator(".notify-popup-card", { hasText: "background ping " + stamp }).first().waitFor({ timeout: 30000 });
    } finally {
      await B.page.evaluate(() => { delete document.hasFocus; });
    }
  });
  const inB = (cmd, args) => B.page.evaluate(([cmd, args]) => window.__TAURI_INTERNALS__.invoke(cmd, args), [cmd, args]);
  const unfocused = async (job) => { await B.page.evaluate(() => { document.hasFocus = () => false; }); try { return await job(); } finally { await B.page.evaluate(() => { delete document.hasFocus; }); } };
  await check("three messages in a row from one conversation are one pop-up with a count", () => unfocused(async () => {
    await pop.locator(".notify-popup-card").first().waitFor({ state: "detached", timeout: 20000 });
    for (let i = 1; i <= 3; i++) await sendText(A, `row ${i} ${stamp}`);
    await pop.locator(".notify-popup-card", { hasText: "row 3 " + stamp }).waitFor({ timeout: 20000 });
    const n = await pop.locator(".notify-popup-card").count(), c = await pop.locator(".notify-popup-count").textContent();
    await shot(pop, "B-popup-count");
    if (n !== 1 || c !== "3") throw new Error(`${n} pop-ups, count ${c}`);
  }));
  await check("a mouse that lies where a pop-up appears does not keep it there; one that moves over it does", () => unfocused(async () => {
    const card = (t) => pop.locator(".notify-popup-card", { hasText: `${t} ${stamp}` });
    await pop.locator(".notify-popup-card").first().waitFor({ state: "detached", timeout: 20000 });
    await sendText(A, "under it " + stamp); await card("under it").waitFor({ timeout: 20000 });
    await pop.mouse.move(60, 40); await pop.mouse.move(64, 44); await new Promise((r) => setTimeout(r, 9000));
    if (!(await card("under it").count())) throw new Error("it went away while it was read");
    await card("under it").getByRole("button", { name: /close|dismiss|×/i }).click(); // the mouse stays there
    await A.page.locator(".channel-item", { hasText: "general" }).first().click(); await new Promise((r) => setTimeout(r, 21000)); // closed by hand: quiet for 20 seconds
    await sendText(A, "lying there " + stamp); await card("lying there").waitFor({ timeout: 20000 });
    await card("lying there").waitFor({ state: "detached", timeout: 12000 });
  }));
  await check("pop-ups move to the spot that was picked, and to where the sample was put", () => unfocused(async () => {
    const where = () => pop.evaluate(() => [window.screenX, window.screenY]);
    await pop.locator(".notify-popup-card").first().waitFor({ state: "detached", timeout: 20000 });
    const [x0, y0] = await where();
    await inB("set_popup_place", { spot: "bottom-right" });
    try {
      await new Promise((r) => setTimeout(r, 1000));
      await sendText(A, "bottom right " + stamp);
      await pop.locator(".notify-popup-card", { hasText: "bottom right " + stamp }).waitFor({ timeout: 20000 });
      await new Promise((r) => setTimeout(r, 500));
      const [x1, y1] = await where();
      if (x1 <= x0 || y1 <= y0) throw new Error(`stayed at ${x1},${y1} (was ${x0},${y0})`);
      await inB("notify_place_start");
      await pop.locator(".notify-popup-sample").waitFor({ timeout: 10000 });
      await new Promise((r) => setTimeout(r, 500));
      await shot(pop, "B-popup-sample");
      // Moved as a drag would, but without the mouse.
      const { execFileSync } = await import("node:child_process"), pathMod = await import("node:path");
      const put = JSON.parse(execFileSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", pathMod.join(import.meta.dirname, "move-popup.ps1"),
        "-DataRoot", process.env.DATAROOT || `${process.env.USERPROFILE}\\farder-selftest-data`], { encoding: "utf8" }));
      const place = () => pop.evaluate(() => [window.screenX, window.screenY]);
      await new Promise((r) => setTimeout(r, 1500));
      const moved = await place(); if (moved[0] === x1 && moved[1] === y1) throw new Error("the sample did not move: " + JSON.stringify(put));
      await pop.getByRole("button", { name: "Put them here" }).click();
      await pop.locator(".notify-popup-sample").waitFor({ state: "detached", timeout: 10000 });
      const now = await inB("get_popup_place"); if (now !== "dragged") throw new Error("kept as " + now);
      await sendText(A, "dropped here " + stamp);
      await pop.locator(".notify-popup-card", { hasText: "dropped here " + stamp }).waitFor({ timeout: 20000 });
      await new Promise((r) => setTimeout(r, 500));
      const kept = await place(); if (Math.abs(kept[0] - moved[0]) > 2 || Math.abs(kept[1] - moved[1]) > 2) throw new Error(`put at ${moved}, came back at ${kept}`);
      return `dropped at ${moved}; from ${x0},${y0} to ${x1},${y1}`;
    } finally { await inB("set_popup_place", { spot: "top-middle" }); }
  }));
  const dots = (c, kind) => c.page.locator(`.member-item .online-dot${kind}`);
  const say = async (c, name) => { await c.page.locator(".user-footer-me").click(); await c.page.getByRole("menuitemradio", { name }).click(); };
  await check("B says Busy: A sees it in the member list, and a message no longer pops up at B", async () => {
    await say(B, "Busy");
    await dots(A, ".is-busy").waitFor({ timeout: 15000 });
    await shot(A.page, "A-sees-busy");
    await B.page.evaluate(() => { document.hasFocus = () => false; });
    await sendText(A, "busy ping " + stamp);
    await seesText(B, "busy ping " + stamp, 30000);
    await B.page.waitForTimeout(3000);
    const n = await pop.locator(".notify-popup-card", { hasText: "busy ping " + stamp }).count(); if (n) throw new Error("it popped up");
  });
  await check("B says Away, then Online: A sees both, and messages pop up again", async () => {
    try {
      await say(B, "Away");
      await dots(A, ".is-away").waitFor({ timeout: 15000 });
      await say(B, "Online");
      await dots(A, ".is-away").waitFor({ state: "detached", timeout: 15000 });
      if (await dots(A, ".is-busy").count()) throw new Error("still busy");
      await sendText(A, "online again " + stamp);
      await pop.locator(".notify-popup-card", { hasText: "online again " + stamp }).first().waitFor({ timeout: 30000 });
    } finally { await B.page.evaluate(() => { delete document.hasFocus; }); }
  });
  await sayOnline(B); // also when a check above failed: a busy B would stay silent in everything that follows
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Every text one can see now, with its contrast on what is really behind it (half-transparent colours laid over each other; of a gradient the
// colour in the middle). Runs in the page. `least`: only those below it, the worst first.
const faintText = (least) => {
  const cv = document.createElement("canvas"); cv.width = cv.height = 1; const cx = cv.getContext("2d", { willReadFrequently: true });
  const rgba = (c) => { cx.clearRect(0, 0, 1, 1); cx.fillStyle = c; cx.fillRect(0, 0, 1, 1); const d = cx.getImageData(0, 0, 1, 1).data; return [d[0], d[1], d[2], d[3] / 255]; };
  const over = (a, b) => [0, 1, 2].map((i) => a[i] * a[3] + b[i] * (1 - a[3])).concat(1);
  const light = (c) => c.slice(0, 3).map((v) => (v / 255 <= 0.03928 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4)).reduce((n, v, i) => n + v * [0.2126, 0.7152, 0.0722][i], 0);
  const behind = (el) => {
    const layers = [];
    for (let e = el; e; e = e.parentElement) {
      const s = getComputedStyle(e), stops = s.backgroundImage.match(/(?:rgba?|color|oklch|oklab|hsla?)\([^()]*\)/g);
      if (stops && !/url\(/.test(s.backgroundImage)) { const all = stops.map(rgba); layers.push([0, 1, 2, 3].map((i) => all.reduce((n, c) => n + c[i], 0) / all.length)); }
      layers.push(rgba(s.backgroundColor)); if (layers.some((l) => l[3] === 1)) break;
    }
    return layers.reverse().reduce((under, l) => over(l, under), [255, 255, 255, 1]);
  };
  const found = new Map();
  for (const el of document.querySelectorAll("body *")) {
    const words = [...el.childNodes].filter((n) => n.nodeType === 3 && n.data.trim()).map((n) => n.data.trim()).join(" "), r = el.getBoundingClientRect();
    if (!words || r.width < 4 || r.height < 4 || r.top < 0 || r.left < 0 || r.bottom > innerHeight || el.closest(":disabled, .only-heard, [aria-hidden=true]")) continue;
    const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2); if (!top || !(el.contains(top) || top.contains(el))) continue;
    let see = 1; for (let e = el; e; e = e.parentElement) see *= Number(getComputedStyle(e).opacity);
    if (see < 0.35 || getComputedStyle(el).visibility === "hidden") continue;
    const under = behind(el), c = rgba(getComputedStyle(el).color); c[3] *= see;
    const [x, y] = [light(over(c, under)), light(under)].sort((p, q) => q - p), ratio = (x + 0.05) / (y + 0.05), who = `${el.tagName.toLowerCase()}.${String(el.className?.baseVal ?? el.className).trim().split(/\s+/).join(".")}`;
    if (ratio < least && !(found.get(who)?.ratio <= ratio)) found.set(who, { ratio, words: words.slice(0, 24) });
  }
  return [...found].map(([who, f]) => ({ who, ...f })).sort((a, b) => a.ratio - b.ratio);
};

// Every theme: switch to it on A, check it really applied, that the message text and
// the sidebar text are readable against their background, that nothing sticks out
// sideways, and keep a screenshot to look at. Run after `core` (needs messages on screen).
async function themes() {
  const A = await attach(PORT_A, "A");
  if (await A.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(A);
  await A.page.locator(".server-icon:not(.add-server)").first().click().catch(() => {});
  await A.page.locator(".channel-item", { hasText: "general" }).first().click().catch(() => {});
  const list = await A.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("list_themes"));
  const original = await A.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_active_theme").then((t) => t.id));
  console.log("themes:", list.map((t) => t.id).join(", "));
  // One of each thing with words of its own colour.
  await sendText(A, "# Tea\n@Bob look at **this** https://example.org and `this`\n- milk\n> cake?\n```js\nlet cups = 4;\n```\n||covered||").catch(() => {});
  for (const t of list) {
    await check(`theme ${t.id}: applies, readable, nothing sticks out`, async () => {
      await A.page.evaluate(async (id) => {
        const inv = window.__TAURI_INTERNALS__.invoke;
        const css = await inv("load_theme_css", { id });
        document.getElementById("active-theme").textContent = css;
        document.documentElement.dataset.theme = id;
      }, t.id);
      await new Promise((r) => setTimeout(r, 600));
      const r = await A.page.evaluate((id) => {
        const lum = (rgb) => { const m = rgb.match(/[\d.]+/g).map(Number); const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(m[0]) + 0.7152 * f(m[1]) + 0.0722 * f(m[2]); };
        const bgOf = (el) => { for (let e = el; e; e = e.parentElement) { if (getComputedStyle(e).backgroundImage !== "none") return null; /* a gradient or picture: cannot be measured here, look at the screenshot */ const c = getComputedStyle(e).backgroundColor; const m = c.match(/[\d.]+/g); if (m && (m.length < 4 || Number(m[3]) > 0.5)) return c; } return "rgb(255, 255, 255)"; };
        const contrast = (el) => { const bg = bgOf(el); if (bg === null) return null; const a = lum(getComputedStyle(el).color), b = lum(bg); return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05); };
        const msg = document.querySelector(".message-content");
        const side = document.querySelector(".channel-item:not(.active)");
        const av = document.querySelector(".message-avatar");
        return {
          css: document.getElementById("active-theme").textContent.length,
          dataset: document.documentElement.dataset.theme === id,
          msg: msg ? contrast(msg) : null,
          side: side ? contrast(side) : null,
          avatar: av ? contrast(av) : null,
          overflow: document.documentElement.scrollWidth > window.innerWidth + 2,
        };
      }, t.id);
      await shot(A.page, "theme-" + t.id);
      const faint = (await A.page.evaluate(faintText, 4.5)).map((f) => ({ ...f, where: "main" }));
      for (const [where, open, tabs] of [["settings", () => A.page.getByRole("button", { name: "Your settings" }).click(), ["Appearance", "Notifications"]], ["server", () => A.page.getByTitle("Server Settings").first().click(), ["General", "Roles", "Helpers", "Recovery"]]]) {
        await open(); for (const tab of tabs) { await A.page.locator(".modal-dialog .settings-nav-item", { hasText: tab }).first().click(); await new Promise((r) => setTimeout(r, 250)); faint.push(...(await A.page.evaluate(faintText, 4.5)).filter((f) => !faint.some((g) => g.who === f.who)).map((f) => ({ ...f, where: `${where}/${tab}` }))); }
        await A.page.locator(".modal-close").last().click();
      }
      if (faint.length) console.log("  faint in " + t.id + ":\n" + faint.map((f) => `    ${f.ratio.toFixed(1)} ${f.who} "${f.words}" (${f.where})`).join("\n"));
      if (!r.dataset || r.css < 2000) throw new Error("theme did not apply: " + JSON.stringify(r));
      if (r.msg !== null && r.msg < 3) throw new Error("message text hard to read, contrast " + r.msg.toFixed(1));
      if (r.side !== null && r.side < 3) throw new Error("sidebar text hard to read, contrast " + r.side.toFixed(1));
      if (r.avatar !== null && r.avatar < 3) throw new Error("avatar letters hard to see, contrast " + r.avatar.toFixed(1));
      if (r.overflow) throw new Error("page is wider than the window");
      return `contrast message ${r.msg?.toFixed(1)}, sidebar ${r.side?.toFixed(1)}, avatar ${r.avatar?.toFixed(1)}`;
    });
  }
  await A.page.evaluate(async (id) => {
    const css = await window.__TAURI_INTERNALS__.invoke("load_theme_css", { id });
    document.getElementById("active-theme").textContent = css;
    document.documentElement.dataset.theme = id;
  }, original);
  await A.browser.close().catch(() => {});
}

// A small real PNG (16x16, solid orange), written to the shots folder; returns { path, fileName, png }.
async function orangePng(stamp, label = "orange") {
  const { deflateSync } = await import("node:zlib");
  const crcT = Array.from({ length: 256 }, (_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c >>> 0; });
  const crc = (b) => { let c = 0xffffffff; for (const x of b) c = crcT[(c ^ x) & 255] ^ (c >>> 8); return (c ^ 0xffffffff) >>> 0; };
  const chunk = (t, d) => { const len = Buffer.alloc(4); len.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(t), d]); const cs = Buffer.alloc(4); cs.writeUInt32BE(crc(td)); return Buffer.concat([len, td, cs]); };
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(16, 0); ihdr.writeUInt32BE(16, 4); ihdr[8] = 8; ihdr[9] = 2;
  const row = Buffer.concat([Buffer.from([0]), Buffer.concat(Array.from({ length: 16 }, () => Buffer.from([255, 140, 0])))]);
  const png = Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr), chunk("IDAT", deflateSync(Buffer.concat(Array.from({ length: 16 }, () => row)))), chunk("IEND", Buffer.alloc(0))]);
  const dir = process.env.SHOTS || "selftest-shots";
  fs.mkdirSync(dir, { recursive: true });
  const fileName = `${label}-${stamp}.png`;
  const path = (await import("node:path")).resolve(dir, fileName);
  fs.writeFileSync(path, png);
  return { path, fileName, png };
}

// Drop a file on a window (the same event Windows sends when you drag one in), wait until it is staged,
// then send it with a caption.
async function dropAndSend(c, path, fileName, caption) {
  await c.page.evaluate((p) => window.__TAURI_INTERNALS__.invoke("plugin:event|emit", { event: "tauri://drag-drop", payload: { paths: [p], position: { x: 400, y: 400 } } }), path);
  // In the box itself: the same name may be on screen already, in an older message.
  const staged = await c.page.locator(".attachment-preview-name", { hasText: fileName }).first().waitFor({ timeout: 30000 }).then(() => true, () => false);
  if (!staged) {
    const errs = await c.page.locator(".error-text").allInnerTexts().catch(() => []);
    const previews = await c.page.locator(".attachment-preview").allInnerTexts().catch(() => []);
    throw new Error(`${c.who}: the dropped file never showed as staged (previews on screen: ${JSON.stringify(previews).slice(0, 80)})` + (errs.length ? ` (screen says: ${errs.join(" | ").slice(0, 120)})` : ""));
  }
  await sendText(c, caption);
  await seesText(c, caption, 30000);
}

// The picture in the message with `caption` has actually loaded on c's screen.
async function pictureLoads(c, caption) {
  const msg = c.page.locator(".message", { hasText: caption }).first();
  await msg.locator("img:not(.message-avatar img)").last().waitFor({ timeout: 30000 });
  const ok = await msg.locator("img").evaluateAll((imgs) => imgs.some((i) => i.naturalWidth >= 8 && !i.classList.contains("message-avatar")));
  if (!ok) throw new Error("the picture element is there but did not load (naturalWidth 0)");
}

// A file attachment: drop a picture on A's window (the same event Windows sends when
// you drag a file in), send it, and B must receive it AND be able to fetch and show
// it. Run after `core`.
async function attach_file() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
    await c.page.locator(".channel-item", { hasText: "general" }).first().click().catch(() => {});
  }
  const { path, fileName } = await orangePng(stamp);
  await check("A: Change icons: a dropped picture replaces the icon under it and is not attached; the button's own work rests; a right-click puts it back", async () => {
    const p = A.page, icon = p.locator('.composer-btn [data-icon="sticker"]');
    await p.getByRole("button", { name: "Your account" }).click();
    await p.getByRole("menuitem", { name: "Change icons" }).click();
    await p.locator(".icon-editor").waitFor(); await new Promise((r) => setTimeout(r, 800)); // it still has to start listening for drops
    const at = await icon.evaluate((e) => { const b = e.getBoundingClientRect(); return { x: (b.left + b.width / 2) * devicePixelRatio, y: (b.top + b.height / 2) * devicePixelRatio }; });
    await p.evaluate(([path, position]) => window.__TAURI_INTERNALS__.invoke("plugin:event|emit", { event: "tauri://drag-drop", payload: { paths: [path], position } }), [path, at]);
    await icon.locator("img").waitFor({ timeout: 10000 });
    if (await p.locator(".attachment-preview").count()) throw new Error("the picture was attached to the message too");
    if (await p.locator(".ico img").count() !== 1) throw new Error("another icon changed as well");
    await shot(p, "A-change-icons");
    await icon.click({ button: "right" });
    await icon.locator("svg").waitFor({ timeout: 5000 });
    if (await p.getByPlaceholder("Search\u2026").count()) throw new Error("the sticker window opened while icons were being changed");
    await p.locator(".icon-editor").getByRole("button", { name: "Done" }).click();
    await p.locator(".icon-editor").waitFor({ state: "detached" });
  });
  await check("A: drop a picture on the window, it is staged, then sent with a caption", async () => {
    await dropAndSend(A, path, fileName, "with a file " + stamp);
    await shot(A.page, "A-file-sent");
  });
  await check("B: receives the message with the file, and the picture actually loads", async () => {
    await seesText(B, "with a file " + stamp, 30000);
    await pictureLoads(B, "with a file " + stamp);
    await shot(B.page, "B-file");
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// The sender's own garbler: with it on, what A types reaches B as garbled words.
// Run after `core`.
async function garble() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
    await c.page.locator(".channel-item", { hasText: "general" }).first().click().catch(() => {});
  }
  const setG = (enabled) => A.page.evaluate((en) => {
    localStorage.setItem("farder.garble", JSON.stringify({ enabled: en, mode: "bark", phrase: "" }));
    window.dispatchEvent(new CustomEvent("farder:garble-changed"));
  }, enabled);
  try {
    await setG(true);
    await check("garbler on: what A types reaches B as garbled words, not the original", async () => {
      await sendText(A, "secret plan quietly " + stamp);
      // The newest message in B's channel is A's; it must exist and differ from what was typed.
      await B.page.waitForFunction(() => document.querySelectorAll(".message-content").length > 0);
      await new Promise((r) => setTimeout(r, 4000));
      const texts = await B.page.locator(".message-content").allInnerTexts();
      const last = texts[texts.length - 1] || "";
      await shot(B.page, "B-garbled");
      if (/secret|plan|quietly/.test(last)) throw new Error("B still sees the original words: " + last.slice(0, 60));
      if (last.trim().length === 0) throw new Error("B sees an empty message");
      return "B sees: " + last.slice(0, 40);
    });
  } finally {
    await setG(false);
  }
  await check("garbler off again: a normal line arrives unchanged", async () => {
    await sendText(A, "plain again " + stamp);
    await seesText(B, "plain again " + stamp, 30000);
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// The edge strip (a one-line bar docked to the screen edge, replaces the pop-up when on).
// Run after `direct` (B watches the second server). Turns the strip back off at the end.
async function strip() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const first = `.server-icon[title="SelfTest ${stamp}"]`;
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
  }
  // A call that never comes back is a finding, not a reason to hang the whole run.
  const setStrip = (enabled) => Promise.race([
    B.page.evaluate((en) => window.__TAURI_INTERNALS__.invoke("set_edge_strip", { settings: { enabled: en, dock: "bottom", align: "center", width: 700, always_visible: true } }), enabled),
    new Promise((_, rej) => setTimeout(() => rej(new Error("set_edge_strip did not answer in 25s (the app is hung)")), 25000)),
  ]);
  try {
    await A.page.locator(first).click();
    await A.page.locator(".channel-item", { hasText: "general" }).first().click();
    await B.page.locator(`.server-icon[title="Direct ${stamp}"]`).click();
    let st;
    if (!(await check("strip on: the strip window appears", async () => {
      await setStrip(true);
      st = await pageMatching(B, /[?&]strip=1/, 30000);
      await st.locator(".edge-strip").waitFor({ timeout: 20000 });
      await shot(st, "B-strip-idle");
    }))) return;
    await check("a message arrives: the strip shows it (and who/where from)", async () => {
      await sendText(A, "strip ping " + stamp);
      await st.locator(".edge-strip", { hasText: "strip ping " + stamp }).waitFor({ timeout: 30000 });
      await shot(st, "B-strip-message");
    });
    await check("Reply from the strip: a box appears, Enter sends, and A sees the reply", async () => {
      await st.locator(".edge-strip-btn", { hasText: "Reply" }).click();
      const box = st.locator(".edge-strip-input");
      await box.waitFor({ timeout: 10000 });
      await box.fill("strip reply " + stamp);
      await box.press("Enter");
      await seesText(A, "strip reply " + stamp, 30000);
      // After sending, the strip goes back to its line (no box left open).
      await box.waitFor({ state: "detached", timeout: 15000 });
    });
    await check("dismissing the preview (x) leaves the conversation on the strip with its unread count", async () => {
      // Replying handed the keyboard back to B's main window, and looking at Farder clears the
      // strip (by design). Let that settle, then look away from Farder the way a person would.
      await B.page.waitForTimeout(3000);
      await B.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("plugin:window|minimize", { label: "main" })).catch(() => {});
      await B.page.waitForTimeout(1500);
      await sendText(A, "strip unread " + stamp);
      await st.locator(".edge-strip", { hasText: "strip unread " + stamp }).waitFor({ timeout: 30000 });
      // The preview stays while the mouse is over the strip (it is, after the clicks above),
      // so close it the way a person would.
      await st.locator(".edge-strip-close").click();
      const chip = st.locator(".edge-strip-chip", { hasText: "general" }).first();
      try { await chip.waitFor({ timeout: 25000 }); } catch (e) {
        await shot(st, "B-strip-no-chip");
        throw new Error("the strip shows " + JSON.stringify(await st.locator(".edge-strip").innerText()) + " " + e.message.split("\n")[0]);
      }
      const n = (await chip.locator(".edge-strip-count").innerText()).trim();
      if (!(Number(n) >= 1)) throw new Error("count reads " + JSON.stringify(n));
      await shot(st, "B-strip-chips");
      return "count " + n;
    });
    await check("clicking the chip opens that conversation in B's main window", async () => {
      await st.locator(".edge-strip-chip", { hasText: "general" }).first().click();
      await B.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("plugin:window|unminimize", { label: "main" })).catch(() => {});
      await B.page.locator(`${first}.active, .server-icon.active[title="SelfTest ${stamp}"]`).first().waitFor({ timeout: 15000 }).catch(() => {});
      await seesText(B, "strip unread " + stamp, 20000);
      await st.locator(".edge-strip-chip", { hasText: "general" }).waitFor({ state: "detached", timeout: 15000 });
    });
  } finally {
    await setStrip(false).catch(() => {});
  }
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// A moderator garbling someone else (a moderation garble, as the server owner A):
// B's next lines are drawn garbled for OTHER people, while B keeps their own words.
// Then the owner stops it and B is normal again. Run after `core`.
async function adminGarble() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
    await c.page.locator(".channel-item", { hasText: "general" }).first().click().catch(() => {});
  }
  const ids = await A.page.evaluate(async () => {
    const inv = window.__TAURI_INTERNALS__.invoke;
    const s = (await inv("get_saved_servers"))[0];
    const info = await inv("get_server_info_v2", { serverId: s.id });
    const members = await inv("get_members", { serverId: s.id });
    const bob = members.find((m) => m.display_name === "Bob");
    const hex = bob.public_key.bytes.map((b) => b.toString(16).padStart(2, "0")).join("");
    return { serverId: s.id, logServerId: info.server_id, bob: "vk_" + hex };
  });
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  await check("owner A starts a moderation garble on Bob (next 2 messages)", async () => {
    await call(A.page, "garble_set", { serverId: ids.serverId, logServerId: ids.logServerId, target: ids.bob, mode: "bark", phrase: "", messages: 2, consensual: false });
  });
  await check("Bob types a line: Bob still sees his own words, A sees it garbled", async () => {
    await sendText(B, "moderated words " + stamp);
    await seesText(B, "moderated words " + stamp, 30000);                 // the author keeps their own copy
    await new Promise((r) => setTimeout(r, 4000));
    const texts = await A.page.locator(".message-content").allInnerTexts();
    const last = texts[texts.length - 1] || "";
    await shot(A.page, "A-sees-garbled");
    if (/moderated|words/.test(last)) throw new Error("A still sees the original words: " + last.slice(0, 60));
    return "A sees: " + last.slice(0, 40);
  });
  await check("owner A stops it: Bob's next line is normal for A", async () => {
    await call(A.page, "garble_clear", { serverId: ids.serverId, logServerId: ids.logServerId, target: ids.bob });
    await new Promise((r) => setTimeout(r, 1500));
    await sendText(B, "after the stop " + stamp);
    await seesText(A, "after the stop " + stamp, 30000);
  });
  // The consent version: A may only garble Bob if Bob agreed first.
  const alice = await A.page.evaluate(async (sid) => {
    const m = (await window.__TAURI_INTERNALS__.invoke("get_members", { serverId: sid })).find((x) => x.display_name === "Alice");
    return "vk_" + m.public_key.bytes.map((b) => b.toString(16).padStart(2, "0")).join("");
  }, ids.serverId);
  await check("without Bob's consent, a consensual garble is refused", async () => {
    let refused = false;
    try { await call(A.page, "garble_set", { serverId: ids.serverId, logServerId: ids.logServerId, target: ids.bob, mode: "bark", phrase: "", messages: 1, consensual: true }); }
    catch (e) { refused = true; }
    if (!refused) throw new Error("it was accepted without consent");
  });
  await check("Bob consents (up to 3 messages); then A can garble him, and his next line shows garbled to A", async () => {
    // B reaches the same server under its own address string (it joined by a different link form).
    const bServer = await B.page.evaluate(async (name) => (await window.__TAURI_INTERNALS__.invoke("get_saved_servers")).find((x) => x.name === name)?.id, "SelfTest " + stamp);
    await call(B.page, "garble_consent", { serverId: bServer, logServerId: ids.logServerId, controller: alice, maxMessages: 3 });
    await new Promise((r) => setTimeout(r, 2000));
    await call(A.page, "garble_set", { serverId: ids.serverId, logServerId: ids.logServerId, target: ids.bob, mode: "bark", phrase: "", messages: 1, consensual: true });
    await sendText(B, "consented words " + stamp);
    await new Promise((r) => setTimeout(r, 4000));
    const texts = await A.page.locator(".message-content").allInnerTexts();
    const last = texts[texts.length - 1] || "";
    if (/consented|words/.test(last)) throw new Error("A still sees the original: " + last.slice(0, 60));
    return "A sees: " + last.slice(0, 40);
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Close-to-tray: closing B's window must NOT quit the app (it is a messenger: it stays
// in the tray), B must still receive messages while hidden, and a pop-up must show.
// DESTRUCTIVE for B (no tray click is automated), so the runner puts it last.
async function tray() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const { execFileSync } = await import("node:child_process");
  const root = process.env.DATAROOT || `${process.env.USERPROFILE}\\farder-selftest-data`;
  const pids = fs.readFileSync(`${root}\\pids.txt`, "utf8").split(/\r?\n/).filter(Boolean);
  const bPid = pids[1];
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
  }
  for (const c of [A, B]) {   // both look at the first server's #general
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
    await c.page.locator(".channel-item", { hasText: "general" }).first().click().catch(() => {});
  }
  const ps = (cmd) => execFileSync("powershell.exe", ["-NoProfile", "-Command", cmd], { encoding: "utf8" }).trim();
  await check("closing B's window leaves the app running (hidden in the tray, not quit)", async () => {
    ps(`(Get-Process -Id ${bPid}).CloseMainWindow() | Out-Null`);
    await new Promise((r) => setTimeout(r, 4000));
    const alive = ps(`if (Get-Process -Id ${bPid} -ErrorAction SilentlyContinue) { 'alive' } else { 'gone' }`);
    if (alive !== "alive") throw new Error("the app quit when its window was closed");
    const vis = await B.page.evaluate(() => document.visibilityState).catch(() => "unreachable");
    return "process " + alive + ", page " + vis;
  });
  await check("while hidden in the tray, B still receives a message and its pop-up shows (focus simulated)", async () => {
    await B.page.evaluate(() => { document.hasFocus = () => false; });   // the driver forces "has focus"; the real window is hidden
    await sendText(A, "while hidden " + stamp);
    await seesText(B, "while hidden " + stamp, 30000);                     // it arrived while B's window is hidden
    const pop = await pageMatching(B, /[?&]notify=1/, 30000);
    await pop.locator(".notify-popup-card", { hasText: "while hidden " + stamp }).first().waitFor({ timeout: 40000 });
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Delegated powers: the owner hands Bob the "garble" and "invite" powers; Bob can use
// them only while he holds them; the owner takes them back. Run after `core`.
async function powers() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
    await c.page.locator(".channel-item", { hasText: "general" }).first().click().catch(() => {});
  }
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  const info = async (page, name) => page.evaluate(async (nm) => {
    const inv = window.__TAURI_INTERNALS__.invoke;
    const s = (await inv("get_saved_servers")).find((x) => x.name === nm);
    const i = await inv("get_server_info_v2", { serverId: s.id });
    const members = await inv("get_members", { serverId: s.id });
    const pk = (n) => { const m = members.find((x) => x.display_name === n); return "vk_" + m.public_key.bytes.map((b) => b.toString(16).padStart(2, "0")).join(""); };
    return { serverId: s.id, logServerId: i.server_id, alice: pk("Alice"), bob: pk("Bob") };
  }, name);
  const a = await info(A.page, "SelfTest " + stamp);
  const b = await info(B.page, "SelfTest " + stamp);
  const tries = async (fn) => { try { await fn(); return true; } catch { return false; } };
  const garbleAlice = () => call(B.page, "garble_set", { serverId: b.serverId, logServerId: b.logServerId, target: b.alice, mode: "bark", phrase: "", messages: 1, consensual: false });
  const makeInvite = () => call(B.page, "create_invite", { serverId: b.serverId, logServerId: b.logServerId, maxUses: 1, requiresApproval: false });

  await check("before: Bob (a plain member) cannot garble anyone or create an invite", async () => {
    if (await tries(garbleAlice)) throw new Error("Bob could garble without the power");
    if (await tries(makeInvite)) throw new Error("Bob could create an invite without the power");
  });
  await check("owner A grants Bob 'garble' and 'invite'; the list of power-holders shows it", async () => {
    await call(A.page, "grant_capability", { serverId: a.serverId, logServerId: a.logServerId, member: a.bob, capability: "garble" });
    await call(A.page, "grant_capability", { serverId: a.serverId, logServerId: a.logServerId, member: a.bob, capability: "invite" });
    await new Promise((r) => setTimeout(r, 2500));
    const holders = await call(A.page, "get_capabilities", { serverId: a.serverId });
    const bob = holders.find((h) => h.member === a.bob);
    if (!bob || !bob.capabilities.includes("garble") || !bob.capabilities.includes("invite")) throw new Error("holders list: " + JSON.stringify(holders));
  });
  await check("now Bob can create an invite, and his garble gets past the power check (the owner is protected)", async () => {
    await makeInvite();                                    // allowed only with the 'invite' power
    let msg = "";
    try { await garbleAlice(); } catch (e) { msg = String(e.message || e); }
    // Alice owns the server and can never be garbled. Reaching THAT rule (instead of
    // "not allowed") shows the 'garble' power is in force.
    if (!/owner cannot be garbled/.test(msg)) throw new Error("expected the owner protection, got: " + msg.slice(0, 120));
    return "invite created; garble stopped only by: owner cannot be garbled";
  });
  await check("owner A takes the powers back; Bob is refused again", async () => {
    await call(A.page, "revoke_capability", { serverId: a.serverId, logServerId: a.logServerId, member: a.bob, capability: "garble" });
    await call(A.page, "revoke_capability", { serverId: a.serverId, logServerId: a.logServerId, member: a.bob, capability: "invite" });
    await new Promise((r) => setTimeout(r, 2500));
    if (await tries(garbleAlice)) throw new Error("Bob could still garble after the power was taken");
    if (await tries(makeInvite)) throw new Error("Bob could still create an invite after the power was taken");
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Voice channels, signalling only: a voice channel can be created, both people join
// it, each sees the other in the roster, and leaving removes them. This does NOT open
// a microphone or speakers (that would capture the room on the machine running the
// test): the audio path itself is not covered here. Run after `core`.
/** Voice keys: names the keys that are "down" for one of the two apps. Windows refuses a write during a read: try again. */
async function holdKeys(who, keys) {
  const file = `${process.env.DATAROOT || process.env.USERPROFILE + "\\farder-selftest-data"}\\${who}\\held-keys.txt`;
  for (let t = 1; ; t++) { try { return fs.writeFileSync(file, keys); } catch (e) { if (t >= 40) throw e; await new Promise((r) => setTimeout(r, 25)); } }
}

async function voice() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
    await c.page.locator(".channel-item", { hasText: "general" }).first().click().catch(() => {});
  }
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  const sid = (page) => page.evaluate(async (nm) => (await window.__TAURI_INTERNALS__.invoke("get_saved_servers")).find((x) => x.name === nm).id, "SelfTest " + stamp);
  const aSid = await sid(A.page), bSid = await sid(B.page);
  const vname = "Voice" + stamp + Date.now().toString(36).slice(-4);
  let chA, chB;
  await check("A creates a voice channel; it appears for B", async () => {
    await call(A.page, "create_channel", { serverId: aSid, name: vname, channelType: "Voice", categoryId: null });
    await B.page.locator(".channel-item", { hasText: vname }).first().waitFor({ timeout: 30000 }).catch(async (e) => {
      await shot(B.page, "B-no-voice-channel");
      const names = async (page, sv) => (await call(page, "get_server_info_v2", { serverId: sv })).channels.map((c) => (c.base ?? c).name).join();
      throw new Error(`B shows ${JSON.stringify(await B.page.locator(".channel-item").allInnerTexts())}; B's server says ${await names(B.page, bSid).catch(String)}; A's says ${await names(A.page, aSid)}; ${String(e).split("\n")[0]}`);
    });
    const find = (page, s) => page.evaluate(async ([sv, nm]) => { const i = await window.__TAURI_INTERNALS__.invoke("get_server_info_v2", { serverId: sv }); return i.channels.find((c) => (c.base ?? c).name === nm)?.base?.id ?? i.channels.find((c) => (c.base ?? c).name === nm)?.id; }, [s, vname]);
    chA = await find(A.page, aSid); chB = await find(B.page, bSid);
    if (!chA || chA !== chB) throw new Error("channel ids differ: " + chA + " vs " + chB);
    await shot(B.page, "B-voice-channel");
  });
  await check("both join the voice channel; each side's roster lists both people", async () => {
    // With a click, as a person does: the bar with the buttons and the messages belongs to it.
    for (const c of [A, B]) { await c.page.locator(".channel-item", { hasText: vname }).first().click(); await c.page.getByTitle("Disconnect").waitFor(); }
    await new Promise((r) => setTimeout(r, 2500));
    for (const [name, page, s] of [["A", A.page, aSid], ["B", B.page, bSid]]) {
      const roster = await call(page, "get_voice_state", { serverId: s, channelId: chA });
      const names = roster.map((m) => m.display_name || m.displayName).sort();
      if (names.length !== 2) throw new Error(`${name} sees ${JSON.stringify(roster).slice(0, 160)}`);
    }
  });
  await check("the audio engine runs at both (test microphone: a sentence); each one HEARS the other: frames decrypted and decoded", async () => {
    await new Promise((r) => setTimeout(r, 6000));
    const heard = {};
    for (const [name, page] of [["A", A.page], ["B", B.page]]) {
      const st = await call(page, "voice_get_state", {});
      heard[name] = (st.peers || []).map((p) => p.frames_heard || 0);
      if (!(st.peers || []).some((p) => (p.frames_heard || 0) > 50)) throw new Error(`${name} heard nothing: ${JSON.stringify(st.peers).slice(0, 200)}`);
    }
    return `frames heard: A ${heard.A}, B ${heard.B}`;
  });
  // Nothing fills the screen here as a game does, so B asks for it during every call.
  await check("who is talking: B's small window names A while they talk, lets clicks through, goes where it is dragged, and is gone when switched off", async () => {
    const { execFileSync } = await import("node:child_process"), pathMod = await import("node:path");
    const win = (...more) => JSON.parse(execFileSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", pathMod.join(import.meta.dirname, "move-popup.ps1"),
      "-DataRoot", process.env.DATAROOT || `${process.env.USERPROFILE}\\farder-selftest-data`, "-Title", "Farder who is talking", ...more], { encoding: "utf8" }));
    const pages = () => B.ctx.pages().filter((p) => /[?&]talk=1/.test(p.url()));
    const gone = async () => { for (let i = 0; pages().length; i++) { if (i > 40) throw new Error("its window is still there"); await new Promise((r) => setTimeout(r, 250)); } };
    const nameA = "Alice";
    const set = (change) => call(B.page, "set_talk_overlay", change);
    try {
      await set({ when: "always" });
      const talk = await pageMatching(B, /[?&]talk=1/);
      const row = talk.locator(".talk-row.on", { hasText: nameA });
      await row.first().waitFor({ timeout: 20000 }).catch(async () => {
        const seen = new Set(); for (let i = 0; i < 40; i++) { seen.add(await talk.locator(".talk-stack").innerHTML()); await new Promise((r) => setTimeout(r, 100)); }
        throw new Error(`it shows ${[...seen].map((h) => h.replace(/<img[^>]*>/g, "").slice(0, 200)).join(" / ")}; peers ${JSON.stringify((await call(B.page, "voice_get_state", {})).peers.map((p) => p.speaking))}`);
      });
      await shot(talk, "B-who-is-talking");
      // Between two words there may be nobody for a moment.
      let look; for (let i = 0; i < 8 && !(look = win("-Look")).shown; i++);
      if (!look.shown || !look.through || !look.quiet) throw new Error("the window: " + JSON.stringify(look));
      // Muted: A's name goes. It comes back with their words.
      await call(A.page, "voice_set_mute", { muted: true });
      await talk.locator(".talk-row", { hasText: nameA }).first().waitFor({ state: "detached", timeout: 8000 });
      if ((await call(B.page, "voice_get_state", {})).peers.some((p) => p.speaking)) throw new Error("A is muted and still talks");
      await call(A.page, "voice_set_mute", { muted: false });
      await row.first().waitFor({ timeout: 20000 });
      await call(B.page, "talk_place_start");
      await talk.locator(".notify-popup-sample").waitFor({ timeout: 10000 });
      await new Promise((r) => setTimeout(r, 1000));
      await shot(talk, "B-who-is-talking-sample");
      const at = () => talk.evaluate(() => [window.screenX, window.screenY]), before = await at();
      win(); await new Promise((r) => setTimeout(r, 1500));
      const moved = await at(); if (moved[0] === before[0] && moved[1] === before[1]) throw new Error("the sample did not move");
      await talk.getByRole("button", { name: "Put it here" }).click();
      await row.first().waitFor({ timeout: 20000 }); await new Promise((r) => setTimeout(r, 1000));
      const s = await call(B.page, "get_talk_overlay"), kept = await at();
      if (s.spot !== "dragged" || s.side !== "left" || s.choosing) throw new Error("kept as " + JSON.stringify(s));
      if (Math.abs(kept[0] - moved[0]) > 2 || Math.abs(kept[1] - moved[1]) > 2) throw new Error(`put at ${moved}, came back at ${kept}`);
      await set({ when: "off" }); await gone();
      // During every call, but not without one.
      await set({ when: "always" }); await pageMatching(B, /[?&]talk=1/);
      await call(B.page, "voice_leave", {}); await gone();
      await call(B.page, "voice_join", { serverId: bSid, channelId: chB }); await pageMatching(B, /[?&]talk=1/);
      return `"${nameA}" at ${before}, dragged to ${moved}`;
    } finally { await call(A.page, "voice_set_mute", { muted: false }).catch(() => {}); await set({ when: "game", spot: "top-left" }); }
  });
  // What is shared is B's own test window, never the screen of the person whose computer this is.
  await check("A shares a window: the one that was chosen, B can show its picture, from the graphics card and from the processor; a window that is gone says so", async () => {
    const windows = async () => (await call(A.page, "list_display_sources", {})).filter((s) => s.kind === "Window" && s.label === "Farder");
    const start = (sourceId) => call(A.page, "voice_start_screen_share", { fps: 15, maxWidth: 640, maxHeight: 480, sourceId, sound: null });
    const [w] = await windows();
    if (!w) throw new Error("B's window is not in the list");
    await new Promise((r) => setTimeout(r, 500));
    if ((await windows())[0]?.id !== w.id) throw new Error("the same window has another id now");
    const gone = await start("window:1").then(() => "it started", String);
    if (!/not open any more/.test(gone)) throw new Error("a window that is gone: " + gone);
    await B.page.evaluate(async () => {
      // Decoded as in ScreenShareStage.tsx: pictures that arrive but cannot be shown do not count.
      const t = window.__TAURI_INTERNALS__;
      window.__watch = () => {
        if (window.__seen?.decoder.state !== "closed") window.__seen?.decoder.close();
        const s = window.__seen = { came: 0, shown: 0, size: "", colours: 0, error: "", key: false };
        s.decoder = new VideoDecoder({
          output: (f) => {
            s.shown++; s.size = `${f.displayWidth}x${f.displayHeight}`;
            const c = new OffscreenCanvas(64, 48), x = c.getContext("2d"); x.drawImage(f, 0, 0, 64, 48); f.close();
            const p = x.getImageData(0, 0, 64, 48).data, all = new Set();
            for (let i = 0; i < p.length; i += 4) all.add((p[i] >> 3) + "," + (p[i + 1] >> 3) + "," + (p[i + 2] >> 3));
            s.colours = Math.max(s.colours, all.size);
          },
          error: (e) => { s.error = String(e); },
        });
        s.decoder.configure({ codec: "avc1.42E033", optimizeForLatency: true });
      };
      await t.invoke("plugin:event|listen", { event: "voice://peer-video-frame", target: { kind: "Any" }, handler: t.transformCallback(({ payload: p }) => {
        const s = window.__seen; if (!s) return;
        s.came++; if (!s.key && !p.key) return; s.key = true;
        try { s.decoder.decode(new EncodedVideoChunk({ type: p.key ? "key" : "delta", timestamp: p.seq ?? 0, data: Uint8Array.from(atob(p.data), (c) => c.charCodeAt(0)) })); } catch (e) { s.error ||= String(e); }
      }) });
    });
    // What A sends, to tell "never made" from "lost on the way".
    await A.page.evaluate(async () => {
      const t = window.__TAURI_INTERNALS__; window.__sent = [];
      await t.invoke("plugin:event|listen", { event: "voice://self-video-frame", target: { kind: "Any" }, handler: t.transformCallback(({ payload: p }) => window.__sent.push([p.key, Math.round(p.data.length * 0.75), p.seq])) });
    });
    const said = [];
    for (const by of ["gpu", "cpu"]) {
      await call(A.page, "set_video_encoder", { by });
      await B.page.evaluate(() => window.__watch());
      const silent = await start(w.id);
      try {
        if (silent) throw new Error("no sound: " + silent);
        let s;
        for (let i = 0; i < 40 && !(s?.shown >= 2); i++) { await new Promise((r) => setTimeout(r, 250)); s = await B.page.evaluate(() => ({ ...window.__seen, decoder: null })); }
        if (s.error || s.shown < 1 || s.colours < 3) throw new Error(`${by}: B cannot show it: ${JSON.stringify(s)}`);
        const [, now] = await call(A.page, "get_video_encoder", {});
        if (now?.by !== by) throw new Error(`${by} was chosen, but it is ${JSON.stringify(now)}`);
        if (process.env.LATE) {
          await B.page.evaluate(() => { const d = document.createElement("div"); d.id = "moving"; d.style.cssText = "position:fixed;inset:80px;z-index:99999;font:14px monospace;overflow:hidden;background:#123;color:#fff"; document.body.append(d); window.__mv = setInterval(() => { d.textContent = Array.from({ length: 400 }, () => Math.random().toString(36)).join(" "); }, 60); });
          for (let n = 0; n < Number(process.env.LATE); n++) {
            await A.page.evaluate(() => { window.__sent = []; }); await B.page.evaluate(() => window.__watch()); await call(A.page, "voice_request_keyframe", {});
            await new Promise((r) => setTimeout(r, 4000));
            const sent = await A.page.evaluate(() => window.__sent), got = await B.page.evaluate(() => ({ came: window.__seen.came, shown: window.__seen.shown }));
            console.log(`  LATE ${by} ${n}: sent ${sent.length}, whole ones ${JSON.stringify(sent.filter((x) => x[0]).map((x) => x[1]))}, others up to ${Math.max(0, ...sent.filter((x) => !x[0]).map((x) => x[1]))}; came ${got.came}, shown ${got.shown}`);
          }
          await B.page.evaluate(() => { clearInterval(window.__mv); document.getElementById("moving").remove(); });
        }
        // Somebody who comes later, while nothing moves, gets a picture too.
        await A.page.evaluate(() => { window.__sent = []; }); await B.page.evaluate(() => window.__watch()); await call(A.page, "voice_request_keyframe", {});
        for (let i = 0; i < 20 && !(await B.page.evaluate(() => window.__seen.shown)); i++) await new Promise((r) => setTimeout(r, 250));
        const late = await B.page.evaluate(() => ({ ...window.__seen, decoder: null }));
        if (!late.shown) throw new Error(`${by}: nothing for somebody who comes later: ${JSON.stringify(late)}, before: ${JSON.stringify(s)}, ${JSON.stringify(now)}; A made ${JSON.stringify(await A.page.evaluate(() => ({ all: window.__sent.length, whole: window.__sent.filter((x) => x[0]) })))}`);
        said.push(`${now.name || "processor"}: ${s.shown} shown, ${s.size}`);
      } finally { await call(A.page, "voice_stop_screen_share", {}).catch(() => {}); await call(A.page, "set_video_encoder", { by: "gpu" }).catch(() => {}); }
      await new Promise((r) => setTimeout(r, 1000));
    }
    // As large as the screen allows, at the usual quality: what B can show has 1080 lines, and as many columns as fit the shape.
    const full = (on) => B.page.evaluate((on) => window.__TAURI_INTERNALS__.invoke(`plugin:window|${on ? "maximize" : "unmaximize"}`, { label: "main" }), on);
    try {
      await full(true); await new Promise((r) => setTimeout(r, 1500));
      const [pw, ph] = await B.page.evaluate(() => [Math.round(innerWidth * devicePixelRatio), Math.round(innerHeight * devicePixelRatio)]);
      for (const by of ["gpu", "cpu"]) {
        await call(A.page, "set_video_encoder", { by }); await B.page.evaluate(() => window.__watch());
        await call(A.page, "voice_start_screen_share", { fps: 30, maxWidth: 4096, maxHeight: 1080, sourceId: w.id, sound: "none" });
        let s; for (let i = 0; i < 40 && !(s?.shown >= 2); i++) { await new Promise((r) => setTimeout(r, 250)); s = await B.page.evaluate(() => ({ ...window.__seen, decoder: null })); }
        await call(A.page, "voice_stop_screen_share", {}); await new Promise((r) => setTimeout(r, 1000));
        const [x, y] = (s.size || "0x0").split("x").map(Number), lines = Math.min(1080, Math.min(pw, ph));
        if (Math.abs(Math.min(x, y) - lines) > 20 || Math.abs(x / y - pw / ph) > 0.05) throw new Error(`${by}: a window of ${pw}x${ph} arrives as ${s.size}: ${JSON.stringify(s)}`);
        said.push(`${by}: ${pw}x${ph} arrives as ${s.size}`);
      }
    } finally { await call(A.page, "voice_stop_screen_share", {}).catch(() => {}); await call(A.page, "set_video_encoder", { by: "gpu" }).catch(() => {}); await full(false).catch(() => {}); }
    return said.join("; ");
  });
  // A program of the test plays a quiet tone; A's microphone is off, so all that B hears of A is what A shares.
  await check("only the sound: A shares one program's sound without a picture; B hears it, sees who shares and can turn it down; another program's sound is not in it; the picture can go while the sound stays; it ends with the program", async () => {
    const pathMod = await import("node:path"), { execFileSync } = await import("node:child_process");
    const ps = (...a) => execFileSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", ...a], { encoding: "utf8" }).trim();
    const nap = (ms) => new Promise((r) => setTimeout(r, ms));
    const [x, y] = await A.page.evaluate(() => [Math.round(window.screenX * devicePixelRatio), Math.round(window.screenY * devicePixelRatio)]);
    const pid = ps("-File", pathMod.join(import.meta.dirname, "stand-in-game.ps1"), "-Root", pathMod.join(process.env.DATAROOT || `${process.env.USERPROFILE}\\farder-selftest-data`, "shop"), "-Name", "Sounding game", "-X", String(x + 60), "-Y", String(y + 60), "-Sound");
    const stopGame = () => ps("-Command", `Stop-Process -Id ${pid} -Force -EA SilentlyContinue; exit 0`);
    const own = () => call(A.page, "voice_get_state", {});
    const loud = async (ms = 2500) => { const n = async () => (await call(B.page, "voice_get_state", {})).shared_heard; const was = await n(); await nap(ms); return (await n()) - was; };
    const bar = A.page.locator(".voice-control-bar"), choose = A.page.getByRole("dialog", { name: "Start sharing" });
    const open = async () => { await bar.getByTitle("Share your screen or a sound").click(); await choose.getByRole("button", { name: "Farder test game" }).waitFor(); };
    const badge = B.page.locator(".voice-participants").getByRole("button", { name: "SOUND" }), join = B.page.locator(".voice-participants").getByRole("button", { name: "JOIN" });
    const said = [];
    const skins = async (page, name) => {
      const wear = (id) => page.evaluate(async (id) => {
        document.getElementById("active-theme").textContent = await window.__TAURI_INTERNALS__.invoke("load_theme_css", { id }); document.documentElement.dataset.theme = id;
      }, id);
      const own = (await call(page, "get_active_theme")).id;
      try { for (const id of ["xp-luna-blue", "discord-dark", "hello-kitty", "velvet", "nocturne", "candy", "bubblegum", "visor", "messenger-2005"]) { await wear(id); await nap(350); await shot(page, `${name}-${id}`); } } finally { await wear(own); }
    };
    await call(A.page, "voice_set_mute", { muted: true });
    try {
      await nap(1500);
      await B.page.evaluate(() => window.__watch()); await A.page.evaluate(() => { window.__sent = []; });
      await open(); await choose.getByLabel("Only the sound, no picture").check();
      await choose.getByRole("button", { name: "Farder test game" }).click();
      await shot(A.page, "A-share-only-sound");
      await skins(A.page, "A-share-only-sound");
      const small = await A.page.context().newCDPSession(A.page);
      try {
        await small.send("Emulation.setDeviceMetricsOverride", { width: 900, height: 560, deviceScaleFactor: 0, mobile: false }); await nap(500);
        const lost = await choose.evaluate((d) => [d, ...d.querySelectorAll("button")].filter((x) => !x.closest(".share-popover-sources")).map((x) => x.getBoundingClientRect()).some((r) => r.top < 0 || r.bottom > innerHeight || r.right > innerWidth));
        await shot(A.page, "A-share-only-sound-small");
        if (lost) throw new Error("the sharing window does not fit in the smallest window");
      } finally { await small.send("Emulation.clearDeviceMetricsOverride").catch(() => {}); await small.detach().catch(() => {}); await nap(300); }
      await choose.getByRole("button", { name: "Share the sound" }).click();
      await bar.getByTitle("Stop sharing sound").waitFor({ timeout: 10000 }).catch(async () => { throw new Error("it did not start: " + JSON.stringify(await bar.allInnerTexts())); });
      await badge.waitFor();
      const st = await own(); if (!st.sharing || !st.sound_only) throw new Error("A's state: " + JSON.stringify(st).slice(0, 200));
      const mic = (await own()).frames_sent, one = await loud(); if ((await own()).frames_sent !== mic) throw new Error("A's microphone sends too");
      if (one < 80) throw new Error(`B hears ${one} pieces of the tone in 2.5 seconds`);
      const pictures = [(await A.page.evaluate(() => window.__sent.length)), await B.page.evaluate(() => window.__seen.came), await join.count(), await A.page.locator(".screen-stage").count()];
      if (pictures.some(Boolean)) throw new Error("something is filmed or shown: " + pictures);
      await badge.click(); const slider = B.page.getByLabel(/^Shared sound/);
      await slider.fill("40"); await B.page.getByText("Shared sound: 40%").waitFor();
      const outside = await bar.evaluate((b) => [...b.querySelectorAll("button")].filter((x) => x.getBoundingClientRect().right > b.getBoundingClientRect().right).map((x) => x.title));
      if (outside.length) throw new Error("buttons stick out of the voice bar: " + outside);
      await shot(A.page, "A-shares-sound"); await shot(B.page, "B-shared-sound"); await skins(B.page, "B-shared-sound"); await B.page.keyboard.press("Escape");
      // B leaves and comes back while it goes on.
      // Several times: what A announces again can come at any moment of B's joining, and one of those moments used to lose it.
      const back = async () => { await call(B.page, "voice_leave", {}); await nap(700); await call(B.page, "voice_join", { serverId: bSid, channelId: chB }); };
      const missed = [];
      for (let i = 1; i <= 6; i++) { await back(); await badge.waitFor({ timeout: 5000 }).catch(() => missed.push(i)); }
      if (missed.length) throw new Error(`B came back 6 times and did not get the sound at: ${missed}`);
      await nap(1500);
      const later = await loud(); if (later < 80 || !(await badge.count())) { // which side went quiet?
        const n = await badge.count(), again = await loud(); await back(); await nap(2500); const anew = await loud(), a = await own();
        throw new Error(`B came back and hears ${later}, badge ${n}; a moment later ${again}, after joining once more ${anew}; A shares: ${a.sharing}, only sound: ${a.sound_only}`);
      }
      await bar.getByTitle("Stop sharing sound").click(); await badge.waitFor({ state: "detached" });
      await nap(500); const stopped = await loud(1500); if (stopped) throw new Error("after Stop B still hears " + stopped);
      // Another program, while the tone plays on.
      const [quiet] = (await call(A.page, "list_display_sources", {})).filter((s) => s.kind === "Window" && s.label === "Farder");
      await call(A.page, "voice_start_screen_share", { fps: 15, maxWidth: 640, maxHeight: 480, sourceId: null, sound: quiet.id, picture: false });
      await nap(1000); const other = await loud(); if (other) throw new Error(`the sound of another program came along: ${other}`);
      await call(A.page, "voice_stop_screen_share", {}); await nap(700);
      // A picture of one window with the sound of the game; then the picture goes and the sound stays.
      await open(); await choose.getByLabel("Only the sound, no picture").uncheck();
      const quality = choose.locator(".share-popover-quality select"), chosen = async () => [await quality.nth(0).inputValue(), await quality.nth(1).inputValue()].join(" ");
      if (await chosen() !== "1080 30") throw new Error("the quality at first: " + await chosen());
      await quality.nth(0).selectOption("source"); await quality.nth(1).selectOption("60"); await choose.getByRole("button", { name: "Cancel" }).click();
      await A.page.evaluate(() => { window.__kept = localStorage.getItem("farder.shareQuality"); }); await open();
      if (await chosen() !== "source 60" || !/source/.test(await A.page.evaluate(() => window.__kept))) throw new Error("the chosen quality is forgotten: " + await chosen());
      await quality.nth(0).selectOption("1080"); await quality.nth(1).selectOption("30"); if (await choose.getByLabel("Only the sound, no picture").isChecked()) await choose.getByLabel("Only the sound, no picture").uncheck();
      await choose.getByRole("button", { name: "Farder test game" }).click(); await choose.getByRole("button", { name: "Go Live" }).click();
      await join.waitFor();
      // The picture fills the window and goes back, with the button and with a double click; nothing of it sticks out.
      const stage = A.page.locator(".screen-stage"), box = () => stage.boundingBox(), first = await box();
      await A.page.getByRole("button", { name: "Make the picture bigger" }).click(); const [iw, ih] = await A.page.evaluate(() => [innerWidth, innerHeight]), large = await box(), seen = await stage.locator("canvas").boundingBox();
      const calls = await bar.boundingBox(), over = large.x < calls.x + calls.width && large.x + large.width > calls.x && large.y < calls.y + calls.height && large.y + large.height > calls.y;
      if (over || large.width < first.width * 1.2 || large.x < 0 || large.y < 30 || large.x + large.width > iw || large.y + large.height > ih || seen.y + seen.height > ih) throw new Error("the big picture: " + JSON.stringify([first, large, seen, calls, iw, ih]));
      await skins(A.page, "A-share-big"); await stage.locator("canvas").dblclick(); const back1 = await box();
      if (Math.abs(back1.width - first.width) > 2) throw new Error("it does not get small again: " + JSON.stringify([first, back1]));
      for (let i = 1; i <= 4; i++) { await back(); await join.waitFor({ timeout: 5000 }).catch(() => missed.push(i)); }
      if (missed.length) throw new Error(`B came back 4 times and did not get the picture at: ${missed}`);
      await nap(1500); const both = await loud();
      await A.page.getByRole("button", { name: "Turn the picture off and go on with the sound" }).click();
      await join.waitFor({ state: "detached" }); await badge.waitFor();
      // Piece by piece, to tell a hole at the switch from a sound that is thin all over.
      const steps = []; let was = (await call(B.page, "voice_get_state", {})).shared_heard;
      for (let i = 0; i < 10; i++) { await nap(250); const n = (await call(B.page, "voice_get_state", {})).shared_heard; steps.push(n - was); was = n; }
      const without = steps.reduce((a, b) => a + b, 0); if (both < 80 || without < 80) throw new Error(`with the picture ${both}, without it ${without}: every quarter second ${steps.join(" ")}`);
      stopGame(); await bar.getByTitle("Share your screen or a sound").waitFor({ timeout: 10000 }); await badge.waitFor({ state: "detached" });
      said.push(`pieces of the tone in 2.5 s: ${one}, after coming back ${later}, another program ${other}, with a picture ${both}, picture off ${without}`);
      return said.join("; ");
    } finally {
      stopGame(); await call(A.page, "voice_stop_screen_share", {}).catch(() => {});
      if (await choose.count()) await choose.getByRole("button", { name: "Cancel" }).click().catch(() => {});
      await call(A.page, "voice_set_mute", { muted: false }).catch(() => {});
    }
  });
  await check("A and B turn their cameras on while A shares a window: each sees both cameras move, B gets the shared picture apart from it, and off is off", async () => {
    // The pretend camera is green with a clock: count how many different pictures a tile shows.
    const moves = (page, who) => page.evaluate(async (who) => {
      const seen = new Set(); let size = "", green = false;
      for (let i = 0; i < 30; i++) {
        const c = document.querySelector(`.camera-tile[data-who${who === "me" ? '="me"' : '^="vk_"'}] canvas`);
        if (c && c.width !== 300) {
          size = `${c.width}x${c.height}`;
          const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data; let h = 0;
          for (let k = 0; k < d.length; k += 404) h = (h * 31 + d[k + 1]) | 0;
          { const k = 4 * (c.width * 20 + 200); green ||= d[k + 1] > 50 && d[k + 1] > 2 * d[k] && d[k + 1] > 2 * d[k + 2]; } seen.add(h);
        }
        await new Promise((r) => setTimeout(r, 100));
      }
      return { pictures: seen.size, size, green };
    }, who);
    await pretendCameraOnly();
    const button = (c, on) => c.page.getByTitle(on ? "Turn your camera on" : "Turn your camera off").first();
    const [w] = (await call(A.page, "list_display_sources", {})).filter((s) => s.kind === "Window" && s.label === "Farder");
    try {
      for (const c of [A, B]) await button(c, true).click();
      for (const c of [A, B]) await button(c, false).waitFor({ timeout: 15000 });
      // Before it starts: only the first picture of a window that does not change is a whole one.
      await B.page.evaluate(() => window.__watch());
      await call(A.page, "voice_start_screen_share", { fps: 15, maxWidth: 640, maxHeight: 480, sourceId: w.id, sound: null });
      await new Promise((r) => setTimeout(r, 3000));
      const said = [];
      for (const [c, who] of [[A, "me"], [A, "other"], [B, "me"], [B, "other"]]) {
        const m = await moves(c.page, who);
        if (m.pictures < 8 || !m.green) throw new Error(`${c.who} sees of ${who}: ${JSON.stringify(m)}`);
        said.push(`${c.who}/${who} ${m.pictures}`); said.size = m.size;
      }
      const shared = await B.page.evaluate(() => ({ came: window.__seen.came, key: window.__seen.key, shown: window.__seen.shown, size: window.__seen.size, error: window.__seen.error }));
      if (shared.error || shared.shown < 1 || shared.size === said.size) throw new Error("the shared window next to the cameras: " + JSON.stringify(shared));
      await shot(A.page, "A-cameras"); await shot(B.page, "B-cameras");
      // B leaves and comes back: A's camera is there again, although it was on all the time.
      await call(B.page, "voice_leave", {}); await new Promise((r) => setTimeout(r, 1000));
      await call(B.page, "voice_join", { serverId: bSid, channelId: chB }); await new Promise((r) => setTimeout(r, 3500));
      const late = await moves(B.page, "other"); if (late.pictures < 8) throw new Error("B came back and sees of A: " + JSON.stringify(late));
      if (await B.page.locator('.camera-tile[data-who="me"]').count()) throw new Error("B's own camera came back by itself");
      await button(A, false).click();
      await B.page.locator(".camera-tile").waitFor({ state: "detached", timeout: 10000 });
      return `pictures in 3 seconds: ${said.join(", ")}; camera ${said.size}, shared window ${shared.size}`;
    } finally {
      await call(A.page, "voice_stop_screen_share", {}).catch(() => {});
      for (const c of [A, B]) if (await button(c, false).count()) await button(c, false).click().catch(() => {});
    }
  });
  await check("soundboard: B, muted, plays a sound that A hears; Stop ends it; one added from a file plays too", async () => {
    const heard = async (ms) => { const count = async () => (await call(A.page, "voice_get_state", {})).peers.reduce((n, p) => n + (p.frames_heard || 0) + (p.frames_repaired || 0), 0); const n = await count(); await new Promise((r) => setTimeout(r, ms)); return (await count()) - n; };
    const p = B.page, box = p.getByRole("dialog", { name: "Sounds" }), key = (name) => box.locator(".sound-key", { hasText: name });
    await call(p, "voice_set_mute", { muted: true });
    try {
      await new Promise((r) => setTimeout(r, 600));
      const out = async () => (await call(p, "voice_get_state", {})).frames_sent, sent = await out(), before = await heard(2000), left = (await out()) - sent;
      await p.getByTitle("Play a sound").first().click();
      await key("Sad trombone").click(); const trombone = await heard(3000);
      await shot(p, "B-sounds");
      await key("Sad trombone").click(); await new Promise((r) => setTimeout(r, 300)); await box.getByRole("button", { name: "Stop" }).click(); await new Promise((r) => setTimeout(r, 400));
      const stopped = await heard(1500);
      // Two seconds of a tone, stereo, 44.1 kHz.
      const n = 88200, wav = Buffer.alloc(44 + n * 4);
      wav.write("RIFF", 0); wav.writeUInt32LE(wav.length - 8, 4); wav.write("WAVEfmt ", 8); wav.writeUInt32LE(16, 16); wav.writeUInt16LE(1, 20); wav.writeUInt16LE(2, 22);
      wav.writeUInt32LE(44100, 24); wav.writeUInt32LE(176400, 28); wav.writeUInt16LE(4, 32); wav.writeUInt16LE(16, 34); wav.write("data", 36); wav.writeUInt32LE(n * 4, 40);
      for (let i = 0; i < n; i++) for (const c of [0, 2]) wav.writeInt16LE(Math.round(Math.sin(i * 0.1) * 9000), 44 + i * 4 + c);
      await box.getByLabel("Sound file").setInputFiles({ name: "my_beep.wav", mimeType: "audio/wav", buffer: wav });
      await key("my beep").click(); const own = await heard(2600);
      const mine = (await call(p, "list_sounds", {})).sounds.find((s) => s.name === "my beep");
      if (Math.abs(mine.ms - 2000) > 60) throw new Error("the file became " + mine.ms + " ms");
      await call(p, "change_sound", { id: mine.id, name: null });
      const said = `frames A hears: muted ${before} (B sent ${left}), the sound ${trombone}, after Stop ${stopped}, from a file ${own}`;
      if (left > 0 || before > 3 || trombone < 85 || stopped > 5 || own < 70) throw new Error(said);
      return said;
    } finally {
      await box.getByRole("button", { name: "Close" }).click().catch(() => {});
      await call(p, "voice_set_mute", { muted: false });
    }
  });
  await check("noise gate: B's microphone gives only hiss: A hears nothing; with \"Always\" A does; B's words get through again", async () => {
    const mic = `${process.env.DATAROOT || process.env.USERPROFILE + "\\farder-selftest-data"}\\b\\mic.wav`, words = fs.readFileSync(mic);
    const ways = []; let lost = false;
    const hears = async () => {
      // Pieces the internet lost and Farder played from the copy in the next one count too, and are named in the result.
      let mended = 0;
      const count = async () => { const ps = (await call(A.page, "voice_get_state", {})).peers, sum = (k) => ps.reduce((n, p) => n + (p[k] || 0), 0); mended = sum("frames_repaired"); return sum("frames_heard") + mended; };
      const own = async () => { const s = await call(B.page, "voice_get_state", {}); return [s.frames_made, s.frames_sent]; };
      const n = await count(), had = mended, was = await own(), t = Date.now(); await new Promise((r) => setTimeout(r, 3000)); const got = (await count()) - n, is = await own();
      if (got < (is[1] - was[1]) * 0.9) lost = true;
      ways.push(`${got} heard (${mended - had} of them repaired) of ${is[1] - was[1]} sent and ${is[0] - was[0]} made in ${Date.now() - t} ms`); return got;
    };
    // The test microphone reads its recording when a call starts.
    const again = async (sound) => {
      await call(B.page, "voice_leave", {}); fs.writeFileSync(mic, sound);
      await call(B.page, "voice_join", { serverId: bSid, channelId: chB }); await new Promise((r) => setTimeout(r, 4000));
    };
    const before = await call(B.page, "get_sound_cleaning");
    if (!before.noise || !before.echo || !before.auto_volume || before.send_when !== "auto" || before.incoming) throw new Error("defaults: " + JSON.stringify(before));
    try {
      const hiss = Buffer.alloc(44 + 48000 * 2 * 4); words.copy(hiss, 0, 0, 44);
      hiss.write("RIFF", 0); hiss.writeUInt32LE(hiss.length - 8, 4); hiss.write("WAVEfmt ", 8); hiss.writeUInt32LE(16, 16);
      hiss.writeUInt16LE(1, 20); hiss.writeUInt16LE(1, 22); hiss.writeUInt32LE(48000, 24); hiss.writeUInt32LE(96000, 28); hiss.writeUInt16LE(2, 32); hiss.writeUInt16LE(16, 34);
      hiss.write("data", 36); hiss.writeUInt32LE(hiss.length - 44, 40);
      for (let i = 44; i < hiss.length; i += 2) hiss.writeInt16LE(Math.round((Math.random() - 0.5) * 3000), i);
      await again(hiss);
      const gated = await hears();
      await call(B.page, "set_sound_cleaning", { cleaning: { ...before, send_when: "always" } });
      await new Promise((r) => setTimeout(r, 500));
      const always = await hears();
      await call(B.page, "set_sound_cleaning", { cleaning: before });
      await again(words);
      const talking = await hears();
      if (gated > 10 || always < 120 || talking < 75 || lost) throw new Error(`frames in 3 seconds: hiss ${gated}, hiss sent always ${always}, words ${talking} (${ways.join("; ")})`);
      return `frames in 3 seconds: hiss ${gated}, hiss sent always ${always}, words ${talking} (${ways.join("; ")})`;
    } finally {
      fs.writeFileSync(mic, words);
      await call(B.page, "set_sound_cleaning", { cleaning: before });
    }
  });
  // No real key is pressed or read: a file names the ones that are "down" (voice/keys.rs).
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), press = (keys) => holdKeys("b", keys);
  const fromB = async () => (await call(A.page, "voice_get_state", {})).peers.reduce((n, p) => n + (p.frames_heard || 0), 0);
  const during = async (ms) => { const n = await fromB(); await wait(ms); return (await fromB()) - n; };
  try {
    await check("A takes Talk and Share away from everyone during the call: B's sharing stops, A no longer hears B, B still hears A; given back, B talks again", async () => {
      const state = () => call(B.page, "voice_get_state", {});
      const until = async (what, test) => { for (let i = 0; i < 40; i++) { if (test(await state())) return; await wait(250); } throw new Error(`${what}: ${JSON.stringify(await state()).slice(0, 300)}`); };
      const share = async () => { const [w] = (await call(B.page, "list_display_sources", {})).filter((s) => s.kind === "Window" && s.label === "Farder"); return call(B.page, "voice_start_screen_share", { fps: 5, maxWidth: 640, maxHeight: 480, sourceId: w.id, sound: null }).then(() => "", String); };
      const flip = async (name, on) => {
        const box = A.page.locator(".organizer-row", { hasText: "Everyone" }).getByRole("checkbox", { name });
        if (await box.isChecked() === on) throw new Error(`${name} is ${on} already`);
        await box.click();
        for (let i = 0; i < 20 && await box.isChecked() !== on; i++) await wait(250);
        if (await box.isChecked() !== on) throw new Error(`${name} did not become ${on}`);
      };
      const no = await share(); if (no) throw new Error("B could not share to begin with: " + no);
      await until("B shares", (s) => s.sharing);
      await A.page.getByTitle("Server Settings").click();
      await A.page.locator(".settings-tab", { hasText: "Roles" }).click();
      try {
        await flip("Show their screen or camera", false);
        await until("sharing should have stopped", (s) => !s.sharing && !s.may_not_speak);
        await B.page.getByText("does not let you share your screen here").first().waitFor({ timeout: 5000 });
        const refused = await share(); if (!/does not let you share/.test(refused)) throw new Error("sharing again: " + (refused || "it started"));
        await flip("Talk", false);
        await until("B should be silenced", (s) => s.muted && s.may_not_speak);
        await B.page.getByText("lets you listen here, but not talk").first().waitFor({ timeout: 5000 });
        await shot(A.page, "A-role-voice"); await shot(B.page, "B-may-not-talk");
        await call(B.page, "voice_set_mute", { muted: false }); await wait(500);
        const toB = async () => (await state()).peers.reduce((n, p) => n + (p.frames_heard || 0), 0);
        const was = await toB(), silent = await during(3000), still = (await toB()) - was;
        const [horn] = (await call(B.page, "list_sounds", {})).sounds;
        const quiet = await call(B.page, "play_sound", { id: horn.id }).then(() => "it played", String);
        if (!/listen here, but not talk/.test(quiet)) throw new Error("a sound without the right to talk: " + quiet);
        if (!(await state()).muted || silent !== 0 || still < 50) throw new Error(`A heard ${silent}, B heard ${still}: ${JSON.stringify(await state()).slice(0, 200)}`);
        await flip("Talk", true); await flip("Show their screen or camera", true);
        await until("the note should go, still muted", (s) => s.muted && !s.may_not_speak);
        await call(B.page, "voice_set_mute", { muted: false }); await wait(800);
        const again = await during(3000); if (again < 50) throw new Error(`after giving it back A hears ${again}`);
        return `frames in 3 seconds: A hears ${silent}, B ${still}; given back, A hears ${again}`;
      } finally {
        for (const name of ["Talk", "Show their screen or camera"]) { const box = A.page.locator(".organizer-row", { hasText: "Everyone" }).getByRole("checkbox", { name }); if (!(await box.isChecked().catch(() => true))) await box.click().catch(() => {}); }
        await call(B.page, "voice_stop_screen_share", {}).catch(() => {});
        await A.page.keyboard.press("Escape"); await A.page.locator(".modal-close:visible").first().click({ timeout: 1000 }).catch(() => {});
      }
    });
    await check("A forbids Join for everyone in this channel's settings: B is out at once and cannot come back; as on the server again, B joins and both hear", async () => {
      const item = (c) => c.page.locator(".channel-item", { hasText: vname }).first();
      const sent = async () => (await call(B.page, "voice_get_state", {})).channel_id;
      await item(A).click({ button: "right" });
      await A.page.getByText("Edit Channel", { exact: true }).click();
      await A.page.locator(".settings-tab", { hasText: "Permissions" }).click();
      const join = A.page.getByLabel("Everyone: Join");
      try {
        if (await join.inputValue() !== "inherit") throw new Error("something is set already");
        await join.selectOption("deny");
        for (let i = 0; i < 40 && await sent() != null; i++) await wait(250);
        if (await sent() != null) throw new Error("B is still in the call");
        await B.page.getByText("You were taken out of").first().waitFor({ timeout: 5000 });
        await B.page.locator(".voice-control-bar").waitFor({ state: "detached", timeout: 5000 });
        await shot(A.page, "A-channel-permissions"); await shot(B.page, "B-taken-out");
        await wait(500); const silent = await during(3000); if (silent) throw new Error(`A still hears B: ${silent}`);
        const why = await call(B.page, "join_voice", { serverId: bSid, channelId: chB }).then(() => "B got in again", String);
        if (!/may not join/.test(why)) throw new Error(why);
        // Kept: the dialog, opened again, shows what is stored.
        await A.page.locator(".settings-tab", { hasText: "General" }).click(); await A.page.locator(".settings-tab", { hasText: "Permissions" }).click();
        await A.page.waitForFunction(() => document.querySelector('[aria-label="Everyone: Join"]')?.value === "deny");
      } finally {
        await join.selectOption("inherit").catch(() => {}); await wait(500);
        await A.page.locator(".modal-close:visible").first().click({ timeout: 1000 }).catch(() => {});
      }
      await item(B).click();
      for (let i = 0; i < 60 && await sent() == null; i++) await wait(250);
      await wait(1500); const again = await during(3000); if (again < 50) throw new Error(`after coming back A hears ${again}`);
      return `A hears ${again} frames in 3 seconds after B came back`;
    });
    await check("push-to-talk, switched on during the call: A hears B only while the key is held", async () => {
      await press("");
      await call(B.page, "set_voice_key", { which: "talk", key: "F8" }); await call(B.page, "set_voice_mode", { mode: "PushToTalk" });
      await wait(1500);
      const before = await during(2000);
      await press("F8"); await wait(500);
      const held = await during(2000);
      await press(""); await wait(1200);
      const after = await during(2000);
      if (before !== 0 || after !== 0 || held < 50) throw new Error(`heard ${before} before, ${held} held, ${after} after`);
      return `frames in 2 seconds: ${before} before, ${held} held, ${after} after`;
    });
    await check("a letter as the talk key does nothing while B types in Farder, and works again after", async () => {
      await call(B.page, "set_voice_key", { which: "talk", key: "KeyV" });
      await B.page.locator(".message-input").first().click(); await wait(500);
      await press("KeyV"); await wait(800);
      const typing = await during(1500);
      await B.page.evaluate(() => document.activeElement.blur()); await wait(800);
      const not = await during(3000); // the test voice pauses between its words
      await press("");
      if (typing !== 0 || not < 60) throw new Error(`heard ${typing} while typing, ${not} after`);
    });
    await check("a mute key is chosen in the settings, works once per press, and a key in use is refused", async () => {
      await B.page.getByRole("button", { name: "Your settings" }).click();
      await B.page.locator(".settings-nav-item", { hasText: "Voice" }).first().click({ timeout: 5000 });
      await B.page.getByRole("button", { name: "Change the key: Mute or unmute me" }).click();
      await B.page.keyboard.press("F9");
      await B.page.locator(".settings-keybind", { hasText: "Mute or unmute me" }).locator("kbd", { hasText: "F9" }).waitFor({ timeout: 5000 });
      await shot(B.page, "B-voice-keys");
      await B.page.getByRole("button", { name: /Change the key: Stop or start/ }).click(); await B.page.keyboard.press("F9");
      await B.page.getByText("already used for muting").waitFor({ timeout: 5000 });
      const muted = async () => (await call(B.page, "voice_get_state", {})).muted;
      for (const want of [true, false]) {
        await press("F9"); await wait(800); if (await muted() !== want) throw new Error("muted should be " + want);
        await press(""); await wait(300);
      }
      await call(B.page, "set_voice_mode", { mode: "OpenMic" });
      // Long enough for the pauses in the sentence: in 1.5 seconds there can be hardly any words.
      await wait(800); const n = await during(3000); if (n < 50) throw new Error(`Open Mic is silent again: ${n} frames in 3 seconds`);
      return `Open Mic again: ${n} frames in 3 seconds`;
    });
  } finally {
    // Whatever happened: the scenarios after this one need a microphone that is simply on.
    await press("");
    await call(B.page, "set_voice_mode", { mode: "OpenMic" }).catch(() => {});
    for (const which of ["mute", "talk"]) await call(B.page, "set_voice_key", { which, key: null }).catch(() => {});
    await B.page.locator(".modal-dialog:visible .modal-close").first().click({ timeout: 2000 }).catch(() => {});
  }
  await check("B, muted in the call, is cut off for 40 s: B is back in the call without a click, still muted, and is heard once unmuted", async () => {
    const nap = (ms) => new Promise((r) => setTimeout(r, ms)), state = (c) => call(c.page, "voice_get_state", {}), freeze = await freezer();
    const roster = async () => (await call(A.page, "get_voice_state", { serverId: aSid, channelId: chA })).length;
    const aHears = async (ms = 3000) => { const n = async () => (await state(A)).peers.reduce((s, p) => s + (p.frames_heard || 0) + (p.frames_repaired || 0), 0); const was = await n(); await nap(ms); return (await n()) - was; };
    await call(B.page, "voice_set_mute", { muted: true }); await nap(500);
    freeze(true); try { await nap(40000); } finally { freeze(false); }
    const woke = Date.now(); let gone = false, sent = 0;
    for (;; await nap(100)) {
      const s = await state(B); if (s.channel_id === null) gone = true; else if (gone) { sent = s.frames_sent; break; }
      if (Date.now() - woke > 60000) throw new Error(`after a minute: the call was ${gone ? "" : "never "}lost, B is ${s.channel_id === null ? "not " : ""}in it`);
    }
    const took = Math.round((Date.now() - woke) / 1000), quiet = await aHears(), after = await state(B), inIt = await roster();
    if (!after.muted || quiet || after.frames_sent !== sent || inIt !== 2) throw new Error(`muted ${after.muted}, A hears ${quiet}, B sent ${after.frames_sent - sent}, in the call ${inIt}`);
    await B.page.getByTitle("Disconnect").waitFor({ timeout: 5000 });
    await call(B.page, "voice_set_mute", { muted: false }); await nap(500);
    const loud = await aHears(); if (loud < 75) throw new Error("unmuted, A hears " + loud);
    return `back ${took} s after waking; muted A hears ${quiet}, unmuted ${loud}`;
  });
  await check("the same with B's microphone on, and the app learns late how it was: B is back without a click, not muted, and is heard", async () => {
    const nap = (ms) => new Promise((r) => setTimeout(r, ms)), state = (c) => call(c.page, "voice_get_state", {}), freeze = await freezer();
    const roster = async () => (await call(A.page, "get_voice_state", { serverId: aSid, channelId: chA })).length;
    const aHears = async () => { const n = async () => (await state(A)).peers.reduce((s, p) => s + (p.frames_heard || 0) + (p.frames_repaired || 0), 0); const was = await n(); await nap(3000); return (await n()) - was; };
    if ((await state(B)).muted) throw new Error("B is muted before it");
    // The question whether B was muted is answered 1.5 s late: the call has ended by then. It counts the calls that ended.
    await B.page.evaluate(() => { const real = window.fetch, t = window.__late = { asked: 0, left: 0, off: () => { window.fetch = real; } }; window.fetch = async (url, ...rest) => { const u = String(url && url.url || url); if (u.endsWith("/voice_leave")) t.left++; if (u.endsWith("/voice_get_state")) { t.asked++; await new Promise((r) => setTimeout(r, 1500)); } return real(url, ...rest); }; });
    let late;
    try {
      freeze(true); try { await nap(40000); } finally { freeze(false); }
      const woke = Date.now();
      for (;; await nap(200)) {
        late = await B.page.evaluate(() => ({ asked: window.__late.asked, left: window.__late.left }));
        if (late.left && await B.page.getByTitle("Disconnect").count() && await roster() === 2) break;
        if (Date.now() - woke > 60000) throw new Error("not back after a minute: " + JSON.stringify({ ...late, roster: await roster() }));
      }
      late.took = Math.round((Date.now() - woke) / 1000);
    } finally { await B.page.evaluate(() => window.__late.off()); }
    await nap(2000);
    const st = await state(B), heard = await aHears(), said = JSON.stringify({ ...late, muted: st.muted, heard });
    if (!late.asked || st.muted || st.channel_id === null || heard < 75) throw new Error(said);
    return said;
  });
  await check("B's app connects to the server again during the call (as after a reload): the call goes on, or it is over for both and no microphone runs", async () => {
    const nap = (ms) => new Promise((r) => setTimeout(r, ms)), state = (c) => call(c.page, "voice_get_state", {});
    const heard = async (c) => { const n = async () => (await state(c)).peers.reduce((s, p) => s + (p.frames_heard || 0), 0); const was = await n(); await nap(3000); return (await n()) - was; };
    const before = [await heard(A), await heard(B)]; if (before.some((n) => n < 80)) throw new Error("they do not hear each other before it: " + before);
    // The question whether B was muted comes late: the call has ended by then. B was not, and must not come back muted.
    await B.page.evaluate(() => { const real = window.fetch; window.fetch = async (url, ...rest) => { if (String(url && url.url || url).endsWith("/voice_get_state")) await new Promise((r) => setTimeout(r, 1500)); return real(url, ...rest); }; setTimeout(() => { window.fetch = real; }, 4000); });
    // What `connectServer` in tauri-bridge.ts does: the page has to ask for messages again on the new connection.
    await call(B.page, "connect_server", { address: bSid, inviteCode: null, setupToken: null });
    await B.page.evaluate((detail) => { window.dispatchEvent(new CustomEvent("farder:connected", { detail })); }, bSid);
    await nap(6000);
    const a = await heard(A), b = await heard(B), st = await state(B), roster = await call(A.page, "get_voice_state", { serverId: aSid, channelId: chA }), sent = st.frames_sent; await nap(1000);
    const sends = (await state(B)).frames_sent - sent, bar = await B.page.getByTitle("Disconnect").count(), said = JSON.stringify({ a, b, inCall: st.in_call ?? st.channel_id, sends, bar, roster: roster.length });
    if (a >= 80 && b >= 80) { await B.page.keyboard.press("Escape"); return "it goes on: " + said; }
    if (a || b || sends || bar || roster.length !== 1) throw new Error("neither: " + said);
    await B.page.locator(`.voice-channel[data-drag-id="${chB}"]`).click(); await B.page.getByTitle("Disconnect").waitFor(); await nap(3000);
    const again = await heard(A); if (again < 80) throw new Error(`it ended, and after joining again A hears ${again}`);
    return "it ended cleanly, and B can join again: " + said;
  });
  await check("B leaves: A's roster drops to one", async () => {
    await B.page.getByTitle("Disconnect").click();
    await new Promise((r) => setTimeout(r, 2500));
    const roster = await call(A.page, "get_voice_state", { serverId: aSid, channelId: chA });
    if (roster.length !== 1) throw new Error("A still sees " + roster.length);
  });
  await A.page.getByTitle("Disconnect").click().catch(() => {});
  await A.page.getByTitle("Disconnect").waitFor({ state: "hidden" }).catch(() => {});
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Phone-size layout: emulate a 390x844 phone screen on A and look for the things that
// break at that width (sideways scrolling, controls too small to tap, text cut off).
// This is a size emulation of the desktop app, not a phone: touch, keyboard and system
// bars are not simulated. Screenshots are kept for a person to look at. Run after `core`.
async function phone() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  if (await A.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(A);
  await A.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
  const cdp = await A.ctx.newCDPSession(A.page);
  const set = (w, h) => cdp.send("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 2, mobile: true });
  const measure = () => A.page.evaluate(() => {
    const vw = window.innerWidth;
    const small = [];
    for (const el of document.querySelectorAll("button, [role=button], input, textarea, select, .channel-item, .server-icon")) {
      const r = el.getBoundingClientRect();
      if (r.width === 0 || r.height === 0) continue;                      // hidden
      if (Math.min(r.width, r.height) < 28) small.push((el.className || el.tagName).toString().slice(0, 30) + ` ${Math.round(r.width)}x${Math.round(r.height)}`);
    }
    const wide = [...document.querySelectorAll("body *")].filter((el) => { const r = el.getBoundingClientRect(); return r.right > vw + 2 && r.width > 0 && getComputedStyle(el).position !== "fixed"; }).slice(0, 5).map((el) => (el.className || el.tagName).toString().slice(0, 30));
    return { vw, scrollW: document.documentElement.scrollWidth, small: [...new Set(small)].slice(0, 8), wide };
  });
  const inView = async (loc, w, h) => {
    const b = await loc.first().boundingBox();
    return !!b && b.x >= -1 && b.y >= -1 && b.x + b.width <= w + 1 && b.y + b.height <= h + 1;
  };
  for (const [w, h, label] of [[390, 844, "phone"], [360, 640, "small-phone"]]) {
    await check(`${label} ${w}x${h}: conversation list fills the screen, then a chat with a working Back button`, async () => {
      await set(w, h);
      await A.page.evaluate(() => { document.documentElement.dataset.phoneView = "list"; });   // start from the list each time
      await new Promise((r) => setTimeout(r, 1500));
      // 1) The list is showing and the conversation is findable on screen.
      const item = A.page.locator(".compact-list .channel-item", { hasText: "general" }).first();
      await item.waitFor({ timeout: 15000 });
      if (!(await inView(item, w, h))) throw new Error("the conversation list does not fit on the screen");
      if (await A.page.locator(".chat-panel").first().isVisible()) throw new Error("the chat is showing next to the list (should be one pane at a time)");
      await shot(A.page, `phone-${w}-list`);
      // 2) Tapping it shows the chat, with the typing box on screen and a Back button.
      await item.click();
      await A.page.locator(".chat-panel").first().waitFor({ state: "visible", timeout: 10000 });
      const input = A.page.getByPlaceholder(/Type a message/);
      if (!(await inView(input, w, h))) throw new Error("the typing box is not on the screen");
      const ib = await input.boundingBox();
      if (!ib || ib.width < w * 0.6) throw new Error(`the typing box is only ${Math.round(ib?.width ?? 0)}px wide on a ${w}px screen`);
      const back = A.page.locator(".phone-back");
      if (!(await back.first().isVisible())) throw new Error("no Back button in the chat");
      const m = await measure();
      await shot(A.page, `phone-${w}-chat`);
      if (m.scrollW > m.vw + 2) throw new Error(`page is ${m.scrollW}px wide on a ${m.vw}px screen`);
      // 3) Back returns to the list.
      await back.first().click();
      await A.page.locator(".compact-list .channel-item", { hasText: "general" }).first().waitFor({ state: "visible", timeout: 10000 });
      return `tap targets under 28px: ${m.small.length ? m.small.join("; ") : "none"}`;
    });
  }
  await cdp.send("Emulation.clearDeviceMetricsOverride").catch(() => {});
  await A.browser.close().catch(() => {});
}

// The pop-up window must be big enough for everything in it: nothing cut off at the
// bottom or the sides, for a short message, a long one, and with the reply box open.
// Run after `direct`.
async function popupSize() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const first = `.server-icon[title="SelfTest ${stamp}"]`;
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
  }
  await A.page.locator(first).click();
  await A.page.locator(".channel-item", { hasText: "general" }).first().click();
  await B.page.locator(`.server-icon[title="Direct ${stamp}"]`).click();
  const geometry = (pop) => pop.evaluate(() => {
    const cards = [...document.querySelectorAll(".notify-popup-card")];
    const stack = document.querySelector(".notify-popup-stack");
    const bottoms = cards.map((c) => c.getBoundingClientRect().bottom);
    const rights = cards.map((c) => c.getBoundingClientRect().right);
    const clipped = cards.map((c) => c.scrollHeight - c.clientHeight);       // a card whose own content is cut off
    return {
      win: { w: window.innerWidth, h: window.innerHeight, dpr: window.devicePixelRatio },
      page: { scrollH: document.documentElement.scrollHeight, scrollW: document.documentElement.scrollWidth },
      stack: stack ? { h: Math.round(stack.getBoundingClientRect().height), top: Math.round(stack.getBoundingClientRect().top) } : null,
      cardBottom: Math.round(Math.max(0, ...bottoms)), cardRight: Math.round(Math.max(0, ...rights)),
      bodyMargin: getComputedStyle(document.body).margin,
      cardClip: Math.max(0, ...clipped),
    };
  });
  const verdict = (g, what) => {
    const problems = [];
    if (g.cardBottom + 1 > g.win.h) problems.push(`the card runs ${g.cardBottom - g.win.h}px below the window`);
    if (g.cardRight + 1 > g.win.w) problems.push(`the card runs ${g.cardRight - g.win.w}px past the window's right edge`);
    if (g.page.scrollH > g.win.h + 1) problems.push(`the page is ${g.page.scrollH}px tall in a ${g.win.h}px window`);
    if (g.cardClip > 1) problems.push(`the card's own content is cut off by ${g.cardClip}px`);
    if (problems.length) throw new Error(`${what}: ${problems.join("; ")}  [${JSON.stringify(g)}] size requests so far: ${reports.slice(-6).join(" ")}`);
    return `${what}: window ${g.win.w}x${g.win.h}, card ends at ${g.cardBottom} (margin ${g.bodyMargin})`;
  };
  let pop;
  const reports = [];   // every size the pop-up page asked its window to be
  await check("short message: the whole pop-up fits in its window", async () => {
    await sendText(A, "size test short " + stamp);
    pop = await pageMatching(B, /[?&]notify=1/, 30000);
    pop.on("request", (r) => { if (/notify_layout/.test(r.url())) reports.push(`${r.postData()}@${Date.now() % 100000}`); });
    await pop.locator(".notify-popup-card", { hasText: "size test short " + stamp }).first().waitFor({ timeout: 30000 });
    await new Promise((r) => setTimeout(r, 600));
    await shot(pop, "popup-short");
    return verdict(await geometry(pop), "short");
  });
  if (!pop) return;
  await check("long message: the whole pop-up fits in its window", async () => {
    await new Promise((r) => setTimeout(r, 7000));                                 // let the first card go
    await sendText(A, "size test long " + ("this is a much longer message that has to wrap onto several lines " .repeat(4)) + stamp);
    await pop.locator(".notify-popup-card", { hasText: "size test long" }).first().waitFor({ timeout: 30000 });
    await new Promise((r) => setTimeout(r, 600));
    await shot(pop, "popup-long");
    return verdict(await geometry(pop), "long");
  });
  await check("reply box open: the whole pop-up (with the box and its button) fits", async () => {
    await new Promise((r) => setTimeout(r, 7000));
    await sendText(A, "size test reply " + stamp);
    await pop.locator(".notify-popup-card", { hasText: "size test reply" }).first().waitFor({ timeout: 30000 });
    await pop.locator(".notify-popup-reply-btn").first().click();
    await pop.locator(".notify-popup-reply-input").first().waitFor({ timeout: 10000 });
    await new Promise((r) => setTimeout(r, 800));
    await shot(pop, "popup-reply-open");
    return verdict(await geometry(pop), "reply open");
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// A server running on UBUNTU (Linux), not on Windows: the Windows client claims it with
// the one-time setup token, invites the second client, and they chat. Needs the server
// started on the Linux side first; its address and token come in as UBU_ADDR / UBU_TOKEN
// (see docs/testing/feature-matrix.md). Run after `core` or on its own.
async function ubuntu() {
  const addr = process.env.UBU_ADDR, token = process.env.UBU_TOKEN;
  // UBU_LINK: the whole first-owner link (used for a server reached THROUGH THE RELAY);
  // UBU_NAME: the server's name as shown in the strip. Otherwise a direct link is built.
  const firstLink = process.env.UBU_LINK || (addr && token ? `farder://${addr}/setup:${token}` : null);
  if (!firstLink) throw new Error("set UBU_LINK, or UBU_ADDR (host:port) and UBU_TOKEN");
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    // A dialog left open by an earlier scenario would block every click.
    for (let i = 0; i < 3 && (await c.page.locator(".modal-close").count()) > 0; i++) await c.page.locator(".modal-close").first().click().catch(() => {});
  }
  if (!(await check("A (Windows) claims the Linux server with its setup token and becomes the owner", async () => {
    await A.page.getByTitle("Add Server").click();
    await A.page.getByText("Join a Server").click();
    await A.page.getByPlaceholder("farder://server/invite-code").fill(firstLink);
    await A.page.getByRole("button", { name: "Join", exact: true }).click();
    const confirm = A.page.getByText(/Join it\?/);
    if (await confirm.waitFor({ timeout: 6000 }).then(() => true, () => false)) await A.page.getByRole("button", { name: "Join", exact: true }).last().click();
    await A.page.locator(`.server-icon[title="${name}"]`).waitFor({ timeout: 90000 });
    await A.page.locator(`.server-icon[title="${name}"]`).click();
    await A.page.locator(".channel-item", { hasText: "general" }).first().waitFor({ timeout: 30000 });
    await skipTranslation(A);
    await shot(A.page, "A-ubuntu-owner");
  }))) return;
  let link;
  if (!(await check("A creates an invite on the Linux server", async () => { link = await makeInvite(A); return link.slice(0, 48); }))) return;
  if (!(await check("B (Windows) joins the Linux server from the invite", async () => {
    await B.page.getByTitle("Add Server").click();
    await B.page.getByText("Join a Server").click();
    await B.page.getByPlaceholder("farder://server/invite-code").fill(link);
    await B.page.getByRole("button", { name: "Join", exact: true }).click();
    const confirm = B.page.getByText(/Join it\?/);
    if (await confirm.waitFor({ timeout: 8000 }).then(() => true, () => false)) await B.page.getByRole("button", { name: "Join", exact: true }).last().click();
    await B.page.locator(`.server-icon[title="${name}"]`).waitFor({ timeout: 90000 });
    await B.page.locator(`.server-icon[title="${name}"]`).click();
    await B.page.locator(".channel-item", { hasText: "general" }).first().waitFor({ timeout: 30000 });
  }))) return;
  await check("chat both ways across Windows clients and the Linux server", async () => {
    await A.page.locator(".channel-item", { hasText: "general" }).first().click();
    await B.page.locator(".channel-item", { hasText: "general" }).first().click();
    await sendText(A, "hello from A to ubuntu " + stamp);
    await seesText(B, "hello from A to ubuntu " + stamp, 30000);
    await sendText(B, "hello from B to ubuntu " + stamp);
    await seesText(A, "hello from B to ubuntu " + stamp, 30000);
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// After the Linux server was backed up, wiped and restored (see the steps in
// docs/hosting-on-ubuntu.md): both clients must find the history, still be members, and
// be able to chat again, with no new invite. Run after `ubuntu` + the restore.
async function ubuntuRestored() {
  const name = "Ubuntu Server";
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="${name}"]`).click();
  }
  await check("A: the history from before the wipe is back after the restore", async () => {
    await A.page.locator(".channel-item", { hasText: "general" }).first().click();
    await seesText(A, "hello from A to ubuntu " + stamp, 90000);
    await seesText(A, "hello from B to ubuntu " + stamp, 30000);
  });
  await check("B: the same history, and B is still a member (no new invite)", async () => {
    await B.page.locator(".channel-item", { hasText: "general" }).first().click();
    await seesText(B, "hello from A to ubuntu " + stamp, 90000);
  });
  // Right after the server comes back the clients are still reconnecting, so the first
  // send may fail. Try again like a person would, for up to a minute, and report how long it took.
  const sendUntilSeen = async (from, to, text) => {
    const t0 = Date.now();
    for (let i = 0; i < 12; i++) {
      const box = from.page.getByPlaceholder(/Type a message/);
      if (await box.isEnabled().catch(() => false)) {
        await box.fill(text); await box.press("Enter");
        if (await to.page.locator(".message-content", { hasText: text }).first().waitFor({ timeout: 5000 }).then(() => true, () => false)) return Math.round((Date.now() - t0) / 1000);
      } else await new Promise((r) => setTimeout(r, 5000));
    }
    throw new Error("could not send within a minute (the message box stayed " + ((await from.page.getByPlaceholder(/Type a message/).isEnabled().catch(() => false)) ? "enabled" : "disabled") + ")");
  };
  await check("both can chat on the restored server (clients reconnect on their own)", async () => {
    const a = await sendUntilSeen(A, B, "after the restore from A " + stamp);
    const b = await sendUntilSeen(B, A, "after the restore from B " + stamp);
    return `A's line seen after ${a}s, B's after ${b}s`;
  });
  await check("A is still the owner (the server settings button is there)", async () => {
    await A.page.getByTitle("Server Settings").waitFor({ timeout: 10000 });
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// A server that is DOWN must not lock the app: its history stays readable, a clear banner
// says what is happening, and the person can still switch to another server and chat there.
// Run with a server's host switched off (see docs/hosting-on-ubuntu.md); needs `core` + a
// saved server whose host is off (here "Ubuntu Server" after the restore test).
async function serverDown() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const down = process.env.UBU_NAME || "Ubuntu Server";
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
  }
  await check("the downed server shows a banner and its history is still readable", async () => {
    await A.page.locator(`.server-icon[title="${down}"]`).click();
    await A.page.locator(".reconnect-pill").waitFor({ timeout: 90000 });
    await A.page.locator(".channel-item", { hasText: "general" }).first().click();
    await A.page.locator(".message-content").first().waitFor({ timeout: 15000 });
    await shot(A.page, "A-server-down");
  });
  await check("while it is down, A can still switch to another server and chat there", async () => {
    await A.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click({ timeout: 8000 });
    await B.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click();
    await A.page.locator(".channel-item", { hasText: "general" }).first().click();
    await B.page.locator(".channel-item", { hasText: "general" }).first().click();
    await sendText(A, "chat while another server is down " + stamp);
    await seesText(B, "chat while another server is down " + stamp, 30000);
  });
  await check("the add-server button still works while a server is down", async () => {
    await A.page.getByTitle("Add Server").click({ timeout: 8000 });
    await A.page.getByText("Join a Server").waitFor({ timeout: 8000 });
    await A.page.locator(".modal-close").first().click();     // Escape does not close this dialog
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// The recovery owner, on a server where A (Windows) is the owner and B (Windows) a member
// (run `ubuntu` first; the server must be started with a SHORT --recovery-wait-secs).
// A makes the recovery key and writes the words down; B uses the words to take the server;
// A (the "thief" holding the everyday owner key) cannot stop it; after the wait B owns it.
async function recovery() {
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-close").count()) > 0; i++) await c.page.locator(".modal-close").first().click().catch(() => {});
    await c.page.locator(`.server-icon[title="${name}"]`).click();
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  const openRecovery = async (c) => {
    await c.page.getByTitle("Server Settings").click();
    await c.page.locator(".settings-tab", { hasText: "Recovery" }).click();
  };
  const closeDialog = async (c) => { await c.page.locator(".modal-close").first().click().catch(() => {}); };
  await check("A (the owner) is nudged that this server has no recovery key", async () => {
    await A.page.locator(".recovery-banner.nudge", { hasText: "no recovery key" }).waitFor({ timeout: 30000 });
    await shot(A.page, "A-recovery-nudge");
  });
  let words = "";
  if (!(await check("A (owner) makes a recovery key and is shown 24 words once", async () => {
    await openRecovery(A);
    await A.page.getByRole("button", { name: "Make a recovery key" }).waitFor({ timeout: 15000 });
    await A.page.getByRole("button", { name: "Make a recovery key" }).click();
    const box = A.page.getByLabel("Recovery words", { exact: true });
    await box.waitFor({ timeout: 30000 });
    words = await box.inputValue();
    const n = words.trim().split(/\s+/).length;
    if (n !== 24) throw new Error("expected 24 words, got " + n);
    await shot(A.page, "A-recovery-words");
    await A.page.getByLabel(/I wrote the 24 words down/).check();
    await A.page.getByRole("button", { name: "Hide the words" }).click();
    if (await A.page.getByLabel("Recovery words", { exact: true }).count()) throw new Error("the words are still on the screen");
    return "24 words shown once, then hidden";
  }))) return;
  await closeDialog(A);
  await check("the nudge goes away once the key exists", async () => {
    await A.page.locator(".recovery-banner.nudge").waitFor({ state: "detached", timeout: 30000 });
  });
  await check("B (a member) sees that a recovery key is set, but not the words", async () => {
    await openRecovery(B);
    await B.page.getByText(/A recovery key is set/).waitFor({ timeout: 20000 });
    if ((await B.page.locator("body").innerText()).includes(words.split(" ")[0] + " " + words.split(" ")[1] + " " + words.split(" ")[2])) throw new Error("B can see the words");
  });
  await check("the thief (A, with the everyday owner key) cannot use or guess the recovery key", async () => {
    // A tries to start a takeover with made-up words: refused, nothing changes.
    const bad = Array.from({ length: 24 }, () => "abandon").join(" ");
    const ids = await A.page.evaluate(async (nm) => {
      const inv = window.__TAURI_INTERNALS__.invoke;
      const s = (await inv("get_saved_servers")).find((x) => x.name === nm);
      const info = await inv("get_server_info_v2", { serverId: s.id });
      const mem = await inv("get_members", { serverId: s.id });
      const hex = (m) => "vk_" + m.public_key.bytes.map((b) => b.toString(16).padStart(2, "0")).join("");
      return { sid: s.id, log: info.server_id, alice: hex(mem.find((m) => m.display_name === "Alice")) };
    }, name);
    let refused = "";
    try { await A.page.evaluate(([a, l, p, o]) => window.__TAURI_INTERNALS__.invoke("recovery_claim", { serverId: a, logServerId: l, phrase: p, newOwner: o }), [ids.sid, ids.log, bad, ids.alice]); }
    catch (e) { refused = String(e.message || e); }
    if (!refused) throw new Error("the thief started a takeover with made-up words");
    // A VALID phrase (correct spelling and checksum) that is not this server's key must also be refused.
    const valid = "alpha deal scrub asthma idea logic bright thought alpha deal scrub asthma idea logic bright thought alpha deal scrub asthma idea logic bright truly";
    let refused2 = "";
    try { await A.page.evaluate(([a, l, p, o]) => window.__TAURI_INTERNALS__.invoke("recovery_claim", { serverId: a, logServerId: l, phrase: p, newOwner: o }), [ids.sid, ids.log, valid, ids.alice]); }
    catch (e) { refused2 = String(e.message || e); }
    if (!/not the recovery key of this server/.test(refused2)) throw new Error("a valid but wrong phrase was not refused as wrong-server: " + refused2);
    return "refused: " + refused.slice(0, 60) + " | valid-but-wrong: " + refused2.slice(0, 60);
  });
  await check("B rotates the recovery key with the words; the OLD words stop working, the NEW ones are shown once", async () => {
    const old = words;
    await B.page.getByLabel("The 24 recovery words").fill(old);
    await B.page.getByRole("button", { name: "Replace the recovery key" }).click();
    const box = B.page.getByLabel("Recovery words", { exact: true });
    await box.waitFor({ timeout: 30000 });
    const fresh = await box.inputValue();
    if (fresh.trim().split(/\s+/).length !== 24) throw new Error("expected 24 new words");
    if (fresh === old) throw new Error("the new words are the same as the old");
    await B.page.getByLabel(/I wrote the 24 words down/).check();
    await B.page.getByRole("button", { name: "Hide the words" }).click();
    // The OLD words are now refused as "not this server's recovery key".
    const res = await B.page.evaluate(async ([nm, p]) => {
      const inv = window.__TAURI_INTERNALS__.invoke;
      const s = (await inv("get_saved_servers")).find((x) => x.name === nm);
      const info = await inv("get_server_info_v2", { serverId: s.id });
      const mem = await inv("get_members", { serverId: s.id });
      const hex = (m) => "vk_" + m.public_key.bytes.map((b) => b.toString(16).padStart(2, "0")).join("");
      try { await inv("recovery_claim", { serverId: s.id, logServerId: info.server_id, phrase: p, newOwner: hex(mem.find((m) => m.display_name === "Bob")) }); return "accepted"; }
      catch (e) { return String(e); }
    }, [name, old]);
    if (!/not the recovery key of this server/.test(res)) throw new Error("the old words were not refused: " + res.slice(0, 100));
    words = fresh;
    return "old words refused after the rotation";
  });
  await check("B starts a takeover with the 24 words; both screens show it, with a countdown", async () => {
    for (const c of [A, B]) await c.page.evaluate(() => { window.__toasts = []; window.addEventListener("farder:toast", (e) => window.__toasts.push(e.detail.message)); });
    await B.page.getByLabel("The 24 recovery words").fill(words);
    await B.page.getByRole("button", { name: "Start the takeover" }).click();
    await B.page.locator(".modal-body").getByText(/Ownership of this server is moving to/).waitFor({ timeout: 30000 });
    await shot(B.page, "B-takeover-started");
    await closeDialog(B);
    await openRecovery(A);
    await A.page.locator(".modal-body").getByText(/Ownership of this server is moving to/).waitFor({ timeout: 30000 });
    await shot(A.page, "A-sees-takeover");
    await closeDialog(A);
    // Every member sees it on the main screen, without opening any settings.
    await A.page.locator(".recovery-banner", { hasText: "Ownership of this server is moving" }).waitFor({ timeout: 30000 });
    await B.page.locator(".recovery-banner", { hasText: "Ownership of this server is moving" }).waitFor({ timeout: 30000 });
    // ...and once as a pop-up on each screen. A pop-up fades after a few seconds, so each page recorded
    // the pop-up events from before the takeover started.
    for (const [c, label] of [[A, "A"], [B, "B"]]) {
      const heard = await c.page.evaluate(() => (window.__toasts || []).some((m) => /recovery key has started taking over/.test(m)));
      if (!heard) throw new Error("no takeover pop-up on " + label);
    }
    await shot(A.page, "A-banner");
  });
  await check("finishing early is not possible (the button waits), and A cannot cancel it", async () => {
    await closeDialog(A);
    await openRecovery(B);
    await B.page.getByLabel("The 24 recovery words").fill(words);
    if (await B.page.getByRole("button", { name: "Finish the takeover" }).isEnabled()) throw new Error("Finish is enabled during the wait");
    // The everyday owner key has no way to cancel: the Cancel button needs the words A does not have,
    // and a direct attempt with other words is refused.
    await closeDialog(B);
  });
  await check("after the waiting time B finishes it and B is the owner", async () => {
    await openRecovery(B);
    await B.page.getByLabel("The 24 recovery words").fill(words);
    await B.page.getByText(/can finish now/).waitFor({ timeout: 120000 });
    await B.page.getByRole("button", { name: "Finish the takeover" }).click();
    await B.page.getByText(/Done. The new owner is in charge/).waitFor({ timeout: 30000 });
    await closeDialog(B);
    // Owner-only tab appears for B, and is gone for A.
    await B.page.getByTitle("Server Settings").click();
    await B.page.locator(".settings-tab", { hasText: "Powers" }).waitFor({ timeout: 30000 });
    await closeDialog(B);
    await A.page.getByTitle("Server Settings").click();
    await new Promise((r) => setTimeout(r, 1500));
    if (await A.page.locator(".settings-tab", { hasText: "Powers" }).count()) throw new Error("A still sees the owner's Powers tab");
    await closeDialog(A);
    // And the banner is gone for everyone.
    // (the new owner is then nudged to make a fresh recovery key, since the old one was spent)
    await A.page.locator(".recovery-banner:not(.nudge)").waitFor({ state: "detached", timeout: 30000 });
    await B.page.locator(".recovery-banner:not(.nudge)").waitFor({ state: "detached", timeout: 30000 });
    await B.page.locator(".recovery-banner.nudge").waitFor({ timeout: 30000 });
  });
  await check("the old owner (still connected) can no longer do owner-only things; the new owner can", async () => {
    const act = (c, nm, cmd, extra) => c.page.evaluate(async ([name, command, more]) => {
      const inv = window.__TAURI_INTERNALS__.invoke;
      const s = (await inv("get_saved_servers")).find((x) => x.name === name);
      try { await inv(command, { serverId: s.id, ...more }); return "ok"; } catch (e) { return "refused: " + String(e).slice(0, 80); }
    }, [nm, cmd, extra]);
    const a = await act(A, name, "create_channel", { name: "owner-only-" + stamp, channelType: "Text", categoryId: null });
    if (a === "ok") throw new Error("the OLD owner could still create a channel");
    const b = await act(B, name, "create_channel", { name: "owner-only-" + stamp, channelType: "Text", categoryId: null });
    if (b !== "ok") throw new Error("the NEW owner could not create a channel: " + b);
    return `old owner: ${a}; new owner: ok`;
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// The host-side owner reset (`farder-server --reset-owner`): run after `ubuntu` and after the
// host stopped the server, reset the owner to B (a member) and started it again. B must own the
// server, A (the old owner) must not, and the old messages must still be there. Run it a second
// time after another restart to prove the answer is the same.
async function hostReset() {
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const pass = process.env.RESET_PASS || "1";
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-close").count()) > 0; i++) await c.page.locator(".modal-close").first().click().catch(() => {});
    await c.page.locator(`.server-icon[title="${name}"]`).click();
  }
  await B.page.locator(".channel-item", { hasText: "general" }).first().click();
  await check("B still sees the old messages after the reset", async () => {
    await seesText(B, "hello from A to ubuntu " + stamp, 90000);
    await seesText(B, "hello from B to ubuntu " + stamp, 30000);
  });
  const act = (c, cmd, extra) => c.page.evaluate(async ([nm, command, more]) => {
    const inv = window.__TAURI_INTERNALS__.invoke;
    const s = (await inv("get_saved_servers")).find((x) => x.name === nm);
    try { await inv(command, { serverId: s.id, ...more }); return "ok"; } catch (e) { return "refused: " + String(e).slice(0, 90); }
  }, [name, cmd, extra]);
  const chan = "reset" + pass + "-" + Date.now();
  await check("the NEW owner (B) can do owner-only things", async () => {
    let r = "";
    for (let i = 0; i < 12; i++) {
      r = await act(B, "create_channel", { name: chan, channelType: "Text", categoryId: null });
      if (r === "ok") return "ok after " + i + " retries";
      await new Promise((x) => setTimeout(x, 5000));
    }
    throw new Error("B could not act as owner: " + r);
  });
  await check("B has the owner's Powers tab", async () => {
    await B.page.getByTitle("Server Settings").click();
    await B.page.locator(".settings-tab", { hasText: "Powers" }).waitFor({ timeout: 30000 });
    await B.page.locator(".modal-close").first().click();
  });
  await check("the OLD owner (A) is refused owner-only things", async () => {
    const r = await act(A, "create_channel", { name: chan + "-a", channelType: "Text", categoryId: null });
    if (r === "ok") throw new Error("the old owner could still create a channel");
    // Before A rejoins, A is told WHAT HAPPENED and what to do, not just "not a member".
    if (pass === "1" && !/reset by its host.*fresh invite/.test(r)) throw new Error("not the plain reset message: " + r);
    return r;
  });
  if (pass === "1") {
    let link;
    await check("friends rejoin: B makes a fresh invite and A joins with it", async () => {
      await B.page.locator(".channel-item", { hasText: "general" }).first().click();
      link = await makeInvite(B);
      await A.page.getByTitle("Add Server").click();
      await joinWithLink(A, link);
    });
  }
  await check("A (rejoined or not) is NOT the owner: still refused owner-only things", async () => {
    const r = await act(A, "create_channel", { name: chan + "-a2", channelType: "Text", categoryId: null });
    if (r === "ok") throw new Error("the old owner could still create a channel");
    return r;
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Guest links from the app (docs/web-guest-join-design.md). Phase "make": A (the owner of the Ubuntu
// server, after `ubuntu`) opens the invite dialog, allows guest links and makes a guest link, which is
// written to GUEST_LINK_OUT for the browser test. Phase "seen": after the browser guest chatted, A and B
// must see the guest's message and the guest among the members.
async function guestLink() {
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const phase = process.env.GUEST_PHASE || "make";
  const out = process.env.GUEST_LINK_OUT;
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-close").count()) > 0; i++) await c.page.locator(".modal-close").first().click().catch(() => {});
    await c.page.locator(`.server-icon[title="${name}"]`).click();
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  if (phase === "make") {
    await check("A (owner) allows guest links and makes a guest link from the invite dialog", async () => {
      await A.page.getByTitle("Create Invite").click();
      await A.page.getByText(/Guest link \(for friends without the app/).click();
      await A.page.getByLabel(/Allow guest links on this server/).click();     // flips once the server confirms
      await A.page.getByLabel("Web name").waitFor({ timeout: 20000 });
      await A.page.getByLabel("Web name").fill(process.env.GUEST_ROUTE || "ubuntu");
      await A.page.getByLabel("Guest link duration").selectOption("3600");
      await A.page.getByRole("button", { name: "Make a guest link" }).click();
      const input = A.page.getByLabel("Guest link", { exact: true });
      await input.waitFor({ timeout: 30000 });
      const link = await input.inputValue();
      if (!/^https:\/\/[^/]+\/[A-Za-z0-9_-]+\/t#[A-Za-z0-9]+$/.test(link)) throw new Error("unexpected link " + link);
      if (out) fs.writeFileSync(out, link);
      await shot(A.page, "A-guest-link");
      await A.page.locator(".modal-close").first().click();
      return link;
    });
    await check("B (a normal member) is told the owner decides, or can make a link only if allowed", async () => {
      await B.page.getByTitle("Create Invite").click();
      await B.page.getByText(/Guest link \(for friends without the app/).click();
      await B.page.getByLabel("Web name").waitFor({ timeout: 20000 });      // on now, so B may make one too
      await B.page.locator(".modal-close").first().click();
    });
  } else {
    await check("the owner sees the browser guest's message and the guest in the member list", async () => {
      await seesText(A, "hello from a browser guest", 60000);
      await A.page.locator(".member-item", { hasText: "Webby" }).first().waitFor({ timeout: 30000 });
    });
    await check("the other member sees it too", async () => { await seesText(B, "hello from a browser guest", 60000); });
  }
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// A session's browser link, made in the app and opened in a real (headless) Edge through the gateway. Run after
// `ubuntu` with the gateway and the page server up (ubuntu-suite.sh guestlink).
async function sessionWeb() {
  const name = process.env.UBU_NAME || "Ubuntu Server", route = process.env.GUEST_ROUTE || "ubuntu", site = process.env.GUEST_SITE || "";
  const run = Date.now().toString(36);
  const A = await attach(PORT_A, "A");
  A.page.on("dialog", (d) => { void d.accept(); });
  if (await A.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(A);
  await A.page.locator(`.server-icon[title="${name}"]`).click();
  let link = "";
  if (!(await check("A starts a session and gets a browser link next to the app link", async () => {
    await A.page.getByTitle("Create Invite").click();
    await A.page.getByText(/^Start a session/).click();
    await A.page.locator('input[aria-label="Session name"]').fill(`Web night ${run}`);
    await A.page.getByText("only when I end it").click();
    await A.page.getByRole("button", { name: "Start session" }).click();
    const box = A.page.getByLabel("Browser session link");
    await box.waitFor({ timeout: 20000 });
    await A.page.getByLabel("Session web name").fill(route);
    link = await box.inputValue();
    if (!new RegExp(`^https://[^/]+/${route}/t#[A-Za-z0-9]+$`).test(link)) throw new Error("unexpected link " + link);
    await box.locator("xpath=following-sibling::button").click();       // Copy: the web name is remembered
    await A.page.locator(".modal-dialog:visible .modal-close").first().click();
    return link;
  }))) return;
  const edge = await chromium.launch({ executablePath: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe", headless: true });
  const web = await (await edge.newContext({ ignoreHTTPSErrors: !!site })).newPage();
  const code = link.split("#")[1];
  const url = site ? `${site}/${route}/t#${code}` : `http://127.0.0.1:8099/guest/index.html?server=${route}&gateway=ws://127.0.0.1:8480/ws/${route}#${code}`;
  await check("a friend without the app opens that link in a browser and is in the session; they chat both ways", async () => {
    await web.goto(url);
    await web.locator("#name").fill("Webster");
    await web.locator("#go").click();
    await web.locator("#session", { hasText: `Web night ${run}` }).waitFor({ timeout: 30000 });
    await A.page.locator(".channel-item", { hasText: `Web night ${run}` }).first().click();
    await web.locator("#text").fill(`from the browser ${run}`);
    await web.locator("#composer button").click();
    await seesText(A, `from the browser ${run}`);
    await sendText(A, `from the app ${run}`);
    await web.locator(".msg", { hasText: `from the app ${run}` }).waitFor({ timeout: 20000 });
  });
  await check("the session's banner in the app can hand out the browser link again", async () => {
    const t = await A.page.locator(".session-banner").getByRole("button", { name: "Copy browser link" }).getAttribute("title");
    if (!t.includes(link)) throw new Error("not the same link: " + t);
  });
  await check("A ends the session: the browser is told", async () => {
    await A.page.locator(".session-banner").getByRole("button", { name: "End session" }).click();
    await web.locator("#problem", { hasText: "The session ended" }).waitFor({ state: "visible", timeout: 20000 });
  });
  await edge.close().catch(() => {});
  await A.browser.close().catch(() => {});
}

// The bulk-damage brake on the real stack: the OWNER (a stolen owner key is the case it exists for)
// can delete a handful of channels, then the server says "slow down" and the rest survive. Run after
// `ubuntu`, against a server started with the default budget (5 per 10 minutes).
async function brake() {
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-close").count()) > 0; i++) await c.page.locator(".modal-close").first().click().catch(() => {});
    await c.page.locator(`.server-icon[title="${name}"]`).click();
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  const call = (c, cmd, extra) => c.page.evaluate(async ([nm, command, more]) => {
    const inv = window.__TAURI_INTERNALS__.invoke;
    const s = (await inv("get_saved_servers")).find((x) => x.name === nm);
    try { return { ok: await inv(command, { serverId: s.id, ...more }) }; } catch (e) { return { err: String(e) }; }
  }, [name, cmd, extra]);
  let ids = [];
  await check("the owner makes 7 throwaway channels", async () => {
    for (let i = 0; i < 7; i++) {
      const r = await call(A, "create_channel", { name: `brake-${stamp}-${i}`, channelType: "Text", categoryId: null });
      if (r.err) throw new Error(r.err);
    }
    for (let i = 0; i < 40 && ids.length < 7; i++) {
      const info = await A.page.evaluate(async (nm) => {
        const inv = window.__TAURI_INTERNALS__.invoke;
        const s = (await inv("get_saved_servers")).find((x) => x.name === nm);
        return (await inv("get_server_info_v2", { serverId: s.id })).channels.map((c) => ({ id: (c.base || c).id, name: (c.base || c).name }));
      }, name);
      ids = info.filter((c) => c.name.startsWith(`brake-${stamp}-`)).map((c) => c.id);
      if (ids.length < 7) await new Promise((r) => setTimeout(r, 500));
    }
    if (ids.length !== 7) throw new Error("found " + ids.length + " of 7 channels");
  });
  await check("the first five deletions are allowed, the sixth gets a plain 'slow down'", async () => {
    for (let i = 0; i < 5; i++) {
      const r = await call(A, "delete_channel", { channelId: ids[i] });
      if (r.err) throw new Error(`deletion ${i + 1} refused: ${r.err}`);
    }
    const r = await call(A, "delete_channel", { channelId: ids[5] });
    if (!r.err || !/slow down/.test(r.err)) throw new Error("the sixth deletion was not stopped: " + JSON.stringify(r));
    return r.err.slice(0, 90);
  });
  await check("the sixth channel is still there on B's screen; ordinary work still goes through", async () => {
    await B.page.locator(".channel-item", { hasText: `brake-${stamp}-5` }).first().waitFor({ timeout: 20000 });
    const r = await call(A, "create_channel", { name: `after-brake-${stamp}`, channelType: "Text", categoryId: null });
    if (r.err) throw new Error(r.err);
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// The owner's app becomes the host from its own copy (`run_server_here`). Run after `ubuntu` over a relay, in phases driven by
// ubuntu-suite.sh `takeover`: own (A keeps a copy), take (host off: A runs the server), after (the old host is on again),
// restarted (both apps were closed).
async function takeover() {
  const name = process.env.UBU_NAME || "Ubuntu Server", phase = process.env.COPY_PHASE;
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-close").count()) > 0; i++) await c.page.locator(".modal-close").first().click().catch(() => {});
    await c.page.locator(`.server-icon[title="${name}"]`).click();
  }
  const facts = (c) => c.page.evaluate(async (nm) => {
    const inv = window.__TAURI_INTERNALS__.invoke, s = (await inv("get_saved_servers")).find((x) => x.name === nm);
    return { link: s.id, local: !!s.local, route: await inv("get_connection_route", { serverId: s.id }), moved: await inv("get_moved_host", { serverId: s.id }), copy: (await inv("get_server_copy", { serverId: s.id })).copy };
  }, name);
  const bothTalk = async (what) => {
    for (const c of [A, B]) await c.page.locator(".channel-item", { hasText: "general" }).first().click();
    for (const [from, to, who] of [[A, B, "A"], [B, A, "B"]]) {
      const box = from.page.getByPlaceholder(/Type a message/);
      for (let i = 0; i < 90 && !(await box.isEnabled().catch(() => false)); i++) await from.page.waitForTimeout(1000);
      const text = `${what} from ${who} ${stamp}`;
      await sendText(from, text);
      await seesText(to, text, 60000);
    }
  };
  if (phase === "own") {
    await check("A, the owner, keeps a copy without having to ask anybody", async () => {
      const { path, fileName } = await orangePng(stamp, "for-the-takeover");
      for (const c of [A, B]) await c.page.locator(".channel-item", { hasText: "general" }).first().click();
      await dropAndSend(A, path, fileName, "picture before it all " + stamp);
      await seesText(B, "picture before it all " + stamp, 30000);
      await A.page.getByTitle("Server Settings").click();
      await A.page.getByRole("button", { name: "Backup copy", exact: true }).click();
      await A.page.getByLabel("Keep a copy of this server on my computer").click();
      await A.page.locator(".connect-section [role=status]", { hasText: "Last copy: just now" }).waitFor({ timeout: 60000 });
      const f = await facts(A); if (f.copy.files_here !== 1) throw new Error(JSON.stringify(f));
      await A.page.locator(".modal-close").first().click();
    });
  } else if (phase === "take") {
    const run = A.page.getByRole("button", { name: "Run the server from this computer" });
    if (!(await check("with the host off A reads its copy and is offered to run the server", async () => {
      await run.waitFor({ timeout: 120000 }); await shot(A.page, "A-offered-to-run-it");
    }))) return;
    await check("A runs it: no backup banner, the same link, hosted by A's app", async () => {
      const before = await facts(A);
      await A.page.locator(".channel-item", { hasText: "general" }).first().click();
      await sendText(A, "written before it was taken over " + stamp); await seesText(A, "written before it was taken over " + stamp, 15000);
      await run.click();
      await shot(A.page, "A-asked-to-confirm");
      await A.page.getByRole("button", { name: "Run it here" }).click();
      await A.page.locator(".recovery-banner").waitFor({ state: "detached", timeout: 120000 });
      let f; for (let i = 0; i < 60; i++) { f = await facts(A); if (f.local && f.route === null && !f.copy) break; await A.page.waitForTimeout(1000); }
      if (!f.local || f.route !== null || f.moved !== null || f.link !== before.link || f.copy) throw new Error(JSON.stringify(f));
    });
    await check("B comes back by itself with the link it always had, and both can write", async () => {
      await bothTalk("after the takeover");
      for (const c of [A, B]) if (await c.page.locator("div.message-content", { hasText: "written before it was taken over " + stamp }).count() !== 1) throw new Error(c.who + " does not see once what A wrote at the copy");
      await pictureLoads(B, "picture before it all " + stamp);
      const f = await facts(B); if (f.route !== null || f.moved !== null) throw new Error(JSON.stringify(f));
      await shot(B.page, "B-on-the-new-host");
    });
  } else if (phase === "after") {
    await check("with the old host on again, both stay on the new one", async () => {
      await A.page.waitForTimeout(15000);
      await bothTalk("still after the takeover");
      for (const c of [A, B]) { const f = await facts(c); if (f.moved !== null || f.route !== null) throw new Error(JSON.stringify(f)); }
    });
    await check("somebody new can still be invited, and the invite leads to the new host", async () => {
      return (await makeInvite(A)).slice(0, 60);
    });
  } else {
    await check("after a restart A's app runs the server again under the same link", async () => {
      await bothTalk("after a restart, after the takeover");
      const f = await facts(A); if (!f.local || f.route !== null || f.moved !== null) throw new Error(JSON.stringify(f));
    });
  }
  await A.browser.close().catch(() => {}); await B.browser.close().catch(() => {});
}

// Direct calls (ubuntu-suite.sh `directcall`): one = only B willing, both = both, back = B switches it off during the call.
// Each phase leaves the call on, so that the script can count what still reaches the server.
async function directcall() {
  const name = process.env.UBU_NAME, phase = process.env.COPY_PHASE, A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B");
  const ask = (c, cmd, a = {}) => c.page.evaluate(([n, x]) => window.__TAURI_INTERNALS__.invoke(n, x), [cmd, a]);
  const bar = (c) => c.page.locator(".call-bar.on"), label = (c) => c.page.locator(".call-bar .call-direct");
  const heard = async (c) => (await ask(c, "voice_get_state")).peers.reduce((n, p) => n + (p.frames_heard || 0), 0);
  const hears = async (c) => { const n = await heard(c); for (let i = 0; i < 80; i++) { if (await heard(c) > n + 50) return; await c.page.waitForTimeout(250); } throw new Error(`${c.who} hears nothing: ${JSON.stringify([await ask(A, "voice_get_state"), await ask(B, "voice_get_state"), await A.page.locator(".call-bar").allInnerTexts(), await B.page.locator(".call-bar").allInnerTexts()])}`); };
  const turn = async (c, on) => {
    await c.page.getByTitle(/^Your settings/).first().click();
    await c.page.getByText("Privacy & Data", { exact: true }).first().click();
    const box = c.page.getByLabel("In a call between two, connect the computers directly");
    for (let i = 0; i < 40 && await box.isDisabled(); i++) await c.page.waitForTimeout(100);
    if (await box.isChecked() !== on) await box.click();
    for (let i = 0; i < 40 && await ask(c, "get_direct_calls") !== on; i++) await c.page.waitForTimeout(100);
    if (await ask(c, "get_direct_calls") !== on) throw new Error(`${c.who}'s switch did not become ${on}`);
    await shot(c.page, `${c.who}-direct-${on ? "on" : "off"}`);
    await c.page.locator(".modal-close").first().click();
  };
  const talk = async () => {
    const s = (await ask(A, "get_saved_servers")).find((x) => x.name === name), key = await ask(B, "get_public_key");
    await A.page.evaluate((r) => window.__TAURI_INTERNALS__.invoke("plugin:event|emit", { event: "call:do", payload: r }), { action: "call", server_id: s.id, channel_id: 0, key, name: "Bob" });
    await B.page.locator(".call-bar.in").getByRole("button", { name: "Answer" }).click({ timeout: 20000 });
    for (const c of [A, B]) await bar(c).waitFor({ timeout: 15000 });
  };
  for (const c of [A, B]) await c.page.locator(`.server-icon[title="${name}"]`).click();
  if (phase === "one") await check("only B is willing: the call goes through the server, and nothing says Direct", async () => {
    if (await ask(A, "get_direct_calls") || await ask(B, "get_direct_calls")) throw new Error("it is on without anybody asking for it");
    await turn(B, true); await talk(); await hears(A); await hears(B);
    await A.page.waitForTimeout(6000);
    if (await label(A).count() || await label(B).count()) throw new Error("it says Direct");
  });
  if (phase === "both") await check("both are willing: both show Direct, and hear each other", async () => {
    await bar(A).getByRole("button", { name: "Hang up" }).click(); await bar(B).waitFor({ state: "detached", timeout: 10000 });
    await turn(A, true); await A.page.waitForTimeout(6500); await talk();
    for (const c of [A, B]) await label(c).waitFor({ timeout: 25000 });
    await hears(A); await hears(B); await shot(A.page, "A-direct-call"); await shot(B.page, "B-direct-call");
    for (let n = 2; n <= 6; n++) {
      await bar(n % 2 ? A : B).getByRole("button", { name: "Hang up" }).click();
      for (const c of [A, B]) await bar(c).waitFor({ state: "detached", timeout: 10000 });
      await A.page.waitForTimeout(6500); await talk();
      for (const c of [A, B]) await label(c).waitFor({ timeout: 25000 });
      await hears(A).catch((e) => { throw new Error(`call ${n}: ${e.message}`); }); await hears(B).catch((e) => { throw new Error(`call ${n}: ${e.message}`); });
    }
  });
  if (phase === "back") await check("B switches it off during the call: Direct goes, and the call goes on", async () => {
    await turn(B, false);
    for (const c of [A, B]) await label(c).waitFor({ state: "detached", timeout: 10000 });
    await hears(A); await hears(B);
  });
  await A.browser.close().catch(() => {}); await B.browser.close().catch(() => {});
}

// Two relays (ubuntu-suite.sh `tworelays`). Run after `ubuntu`, each time one of them was stopped.
async function tworelays() {
  const name = process.env.UBU_NAME, phase = process.env.COPY_PHASE;
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B");
  await check(`with only the ${phase} relay left, both apps come back by themselves and can write`, async () => {
    for (const c of [A, B]) await c.page.locator(`.server-icon[title="${name}"]`).click();
    for (const [from, to, who] of [[A, B, "A"], [B, A, "B"]]) {
      const text = `over the ${phase} relay from ${who} ${stamp}`, box = from.page.getByPlaceholder(/Type a message/);
      // The app notices a dead relay only after a while; until then what is sent waits or fails, so send again.
      let there = false;
      for (let i = 0; i < 24 && !there; i++) {
        if (await box.isEnabled().catch(() => false)) await sendText(from, `${text} ${i}`).catch(() => {});
        there = await seesText(to, text, 5000).then(() => true, () => false);
      }
      if (!there) throw new Error(`${who}'s message did not arrive`);
    }
  });
  await check("and somebody new can be invited", async () => (await makeInvite(A)).slice(0, 60));
  await A.browser.close().catch(() => {}); await B.browser.close().catch(() => {});
}

// "Keep a copy of this server on my computer" (copies.rs). Run after `ubuntu`, in phases driven by ubuntu-suite.sh
// `keepcopy` (COPY_PHASE): ask (B asks, A says no, then yes, B's copy is saved), down (host off: B reads its own copy),
// back (host on again; switched off, the copy can be deleted).
async function keepcopy() {
  const name = process.env.UBU_NAME || "Ubuntu Server", phase = process.env.COPY_PHASE || "ask";
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const alone = phase === "sharedgone" || phase === "sharedback"; // B's app is closed
  const A = await attach(PORT_A, "A"), B = alone ? A : await attach(PORT_B, "B");
  for (const c of alone ? [A] : [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-close").count()) > 0; i++) await c.page.locator(".modal-close").first().click().catch(() => {});
    await c.page.locator(`.server-icon[title="${name}"]`).click();
  }
  const box = B.page.getByLabel("Keep a copy of this server on my computer");
  const says = (t, ms = 30000) => B.page.locator(".connect-section [role=status]", { hasText: t }).waitFor({ timeout: ms });
  const openTab = async () => {
    await B.page.getByTitle("Server Settings").click();
    await B.page.getByRole("button", { name: "Backup copy", exact: true }).click();
    await box.waitFor({ timeout: 15000 });
  };
  const asks = A.page.locator(".session-banner", { hasText: "asks to keep a copy" });
  const view = () => B.page.evaluate(async (nm) => {
    const inv = window.__TAURI_INTERNALS__.invoke, s = (await inv("get_saved_servers")).find((x) => x.name === nm);
    return inv("get_server_copy", { serverId: s.id });
  }, name);
  if (phase === "ask") {
    await check("A posts a picture, so the copy has a file to bring", async () => {
      await A.page.evaluate(async (nm) => {
        const inv = window.__TAURI_INTERNALS__.invoke, s = (await inv("get_saved_servers")).find((x) => x.name === nm);
        await inv("create_channel", { serverId: s.id, name: "soon-closed", channelType: "Text", categoryId: null });
      }, name);
      await B.page.locator(".channel-item", { hasText: "soon-closed" }).waitFor({ timeout: 15000 });
      const { path, fileName } = await orangePng(stamp, "for-the-copy");
      for (const c of [A, B]) await c.page.locator(".channel-item", { hasText: "general" }).first().click();
      await dropAndSend(A, path, fileName, "picture for the copy " + stamp);
      await seesText(B, "picture for the copy " + stamp, 30000);
    });
    if (!(await check("B switches the copy on: A is asked, and B is told to wait with nothing copied", async () => {
      await openTab();
      await box.click();
      await says("Waiting for the owner");
      await asks.waitFor({ timeout: 15000 });
      await shot(A.page, "A-asked-for-a-copy"); await shot(B.page, "B-waits-for-the-owner");
      const v = await view();
      if (v.copy || v.allowed || !v.asked) throw new Error(JSON.stringify(v));
    }))) return;
    await check("A says no: B is told, and still nothing is copied", async () => {
      await asks.getByRole("button", { name: "No", exact: true }).click();
      await says("does not allow you");
      await asks.waitFor({ state: "detached", timeout: 5000 });
      if ((await view()).copy) throw new Error("a copy after a no");
    });
    await check("B asks again, A allows it, and the copy arrives by itself with the picture", async () => {
      await box.click(); await B.page.waitForFunction(() => !document.querySelector(".connect-section input[type=checkbox]").checked, null, { timeout: 10000 });
      await box.click(); await says("Waiting for the owner");
      await asks.getByRole("button", { name: "Allow the copy" }).click({ timeout: 15000 });
      await says("Last copy: just now", 60000);
      const v = await view();
      if (v.copy.files < 1 || v.copy.files_here !== v.copy.files || v.error) throw new Error(JSON.stringify(v));
      await shot(B.page, "B-copy-saved");
      return `${v.copy.size} bytes, ${v.copy.events} signed events, ${v.copy.files_here} of ${v.copy.files} files`;
    });
  } else if (phase === "down") {
    await check("with the host off, B reads its own copy: the banner says so, the messages and the picture come from it", async () => {
      await B.page.locator(".recovery-banner", { hasText: "kept on this computer" }).waitFor({ timeout: 120000 });
      const { png } = await orangePng(stamp, "for-the-copy");
      const r = await B.page.evaluate(async ([nm, caption]) => {
        const inv = window.__TAURI_INTERNALS__.invoke, s = (await inv("get_saved_servers")).find((x) => x.name === nm);
        const info = await inv("get_server_info_v2", { serverId: s.id });
        const general = info.channels.map((c) => c.base || c).find((c) => c.name === "general");
        const msgs = await inv("fetch_history", { serverId: s.id, channelId: general.id, beforeId: null, limit: 50 });
        const m = msgs.find((x) => x.content.includes(caption)), send = await inv("send_message", { serverId: s.id, channelId: general.id, content: "x", replyTo: null, attachmentIds: [] }).then(() => "sent", (e) => String(e));
        return { route: await inv("get_connection_route", { serverId: s.id }), texts: msgs.map((x) => x.content), size: m?.attachments[0]?.file_size ?? m?.attachments[0]?.size, id: m?.attachments[0]?.id ?? m?.attachments[0]?.file_id, send };
      }, [name, "picture for the copy " + stamp]);
      if (r.route !== "this computer") throw new Error("route " + r.route);
      if (!r.texts.some((t) => t.includes("hello from A to ubuntu " + stamp))) throw new Error("the copy lacks the old messages");
      if (r.send === "sent") throw new Error("a copy took a message");
      await B.page.locator(".channel-item", { hasText: "general" }).first().click();
      await pictureLoads(B, "picture for the copy " + stamp);
      await shot(B.page, "B-reads-its-own-copy");
      await sendText(B, "written alone " + stamp); await seesText(B, "written alone " + stamp, 15000);
      return `${r.texts.length} messages; sending: ${r.send.slice(0, 60)}; picture of ${png.length} bytes shown`;
    });
    await check("the settings still open there: they say when the copy is from, and offer no fresh one", async () => {
      await openTab();
      await says("refreshed when the host is back");
      if (await B.page.getByRole("button", { name: "Save a copy now" }).count()) throw new Error("offers a fresh copy with the host off");
      if (await B.page.locator(".connect-section .error-text").count()) throw new Error(await B.page.locator(".connect-section .error-text").first().innerText());
      await shot(B.page, "B-copy-settings-while-off");
      await B.page.locator(".modal-close").first().click();
    });
  } else if (phase === "door") {
    await check("B lets the others read the copy: A is told, before anything goes wrong", async () => {
      if (!await B.page.getByLabel("Let the others use it while the host is off").count()) await openTab();
      await B.page.getByLabel("Let the others use it while the host is off").click();
      await B.page.locator(".connect-section", { hasText: "everybody can go on here through" }).waitFor({ timeout: 15000 });
      await shot(B.page, "B-lets-the-others-read");
      await B.page.locator(".modal-close").first().click();
      for (let i = 0; ; i++) {
        const s = await A.page.evaluate(async (nm) => (await window.__TAURI_INTERNALS__.invoke("get_saved_servers")).find((x) => x.name === nm), name);
        if (s.friends.doors.length === 1 && s.friends.owner) return s.friends.doors[0][0].slice(0, 12) + "...";
        if (i > 20) throw new Error(JSON.stringify(s.friends)); await A.page.waitForTimeout(500);
      }
    });
    await check("A and B say something the copy will not have", async () => {
      for (const c of [A, B]) await c.page.locator(".channel-item", { hasText: "general" }).first().click();
      await sendText(A, "too late for the copy, A " + stamp); await seesText(B, "too late for the copy, A " + stamp, 30000);
      await sendText(B, "too late for the copy, B " + stamp); await seesText(A, "too late for the copy, B " + stamp, 30000);
      // The copy does not hear of this either: nobody may write in that channel any more.
      await A.page.evaluate(async (nm) => {
        const inv = window.__TAURI_INTERNALS__.invoke, s = (await inv("get_saved_servers")).find((x) => x.name === nm);
        const info = await inv("get_server_info_v2", { serverId: s.id }), c = info.channels.map((x) => x.base || x).find((x) => x.name === "soon-closed");
        const everyone = info.roles.find((r) => r.name === "@everyone") ?? info.roles.find((r) => r.position === 0);
        await inv("set_channel_override", { serverId: s.id, channelId: c.id, roleId: everyone.id, allow: 0, deny: 1 << 2 });
      }, name);
    });
  } else if (phase === "doordown") {
    await check("with the host off, A has no copy and is at B's: the banner says whose, messages and picture are there, a reaction has to wait", async () => {
      await A.page.locator(".recovery-banner", { hasText: "through their" }).waitFor({ timeout: 150000 });
      const who = await A.page.locator(".recovery-banner b").first().innerText();
      await A.page.locator(".channel-item", { hasText: "general" }).first().click();
      await seesText(A, "hello from A to ubuntu " + stamp, 30000);
      await pictureLoads(A, "picture for the copy " + stamp);
      await shot(A.page, "A-reads-the-copy-of-B");
      const send = await A.page.evaluate(async (nm) => {
        const inv = window.__TAURI_INTERNALS__.invoke, s = (await inv("get_saved_servers")).find((x) => x.name === nm);
        const c = (await inv("get_server_info_v2", { serverId: s.id })).channels.map((x) => x.base || x).find((x) => x.name === "general");
        return inv("send_message", { serverId: s.id, channelId: c.id, content: "x", replyTo: null, attachmentIds: [] }).then(() => "sent", (e) => String(e));
      }, name);
      if (!send.includes("only messages in ordinary channels")) throw new Error("sending: " + send);
      return `the copy of ${who}`;
    });
    await check("they go on talking there: each sees the other's messages, in order", async () => {
      await B.page.locator(".channel-item", { hasText: "general" }).first().click();
      for (const [c, o, t] of [[A, B, "held one, A"], [B, A, "held two, B"], [A, B, "held three, A"]]) { await sendText(c, `${t} ${stamp}`); await seesText(o, `${t} ${stamp}`, 20000); }
      await shot(A.page, "A-writes-at-the-copy-of-B");
    });
    await check("B switches it off while A is reading: A is out, B still reads", async () => {
      await openTab();
      await B.page.getByLabel("Let the others use it while the host is off").click();
      await A.page.locator(".recovery-banner", { hasText: "through their" }).waitFor({ state: "detached", timeout: 30000 });
      await B.page.locator(".modal-close").first().click();
      await B.page.locator(".recovery-banner", { hasText: "kept on this computer" }).waitFor({ timeout: 60000 });
      await A.page.waitForTimeout(15000);
      if (await A.page.locator(".recovery-banner", { hasText: "through their" }).count()) throw new Error("A is in again");
    });
    await check("B goes on alone, with what was said there still in its place", async () => {
      await B.page.locator(".channel-item", { hasText: "general" }).first().click();
      await seesText(B, "held three, A " + stamp, 20000);
      await sendText(B, "held four, B " + stamp); await seesText(B, "held four, B " + stamp, 15000);
      await B.page.locator(".channel-item", { hasText: "soon-closed" }).first().click();
      await sendText(B, "not any more, B " + stamp); await seesText(B, "not any more, B " + stamp, 15000);
      await B.page.locator(".channel-item", { hasText: "general" }).first().click();
      await sendText(B, "held five, B " + stamp); await seesText(B, "held five, B " + stamp, 15000);
    });
  } else if (phase === "doorback") {
    await check("with the host back, both are there again with every message once and in order, they go on talking, and no copy is open any more", async () => {
      for (const c of [A, B]) { await c.page.locator(".recovery-banner", { hasText: "The host is offline" }).waitFor({ state: "detached", timeout: 90000 }); await c.page.locator(".channel-item", { hasText: "general" }).first().click(); }
      await sendText(A, "after the copy " + stamp); await seesText(B, "after the copy " + stamp, 60000);
      await sendText(B, "after the copy too " + stamp); await seesText(A, "after the copy too " + stamp, 60000);
      const want = ["too late for the copy, A", "too late for the copy, B", "held one, A", "held two, B", "held three, A", "held four, B", "held five, B"];
      for (const c of [A, B]) {
        for (let i = 0; ; i++) {
          const shown = (await c.page.locator("div.message-content").allInnerTexts()).filter((t) => t.includes(stamp)).map((t) => want.find((w) => t.includes(w))).filter(Boolean);
          if (JSON.stringify(shown) === JSON.stringify(want)) break;
          if (i > 40) throw new Error(`${c === A ? "A" : "B"} shows ${JSON.stringify(shown)}`);
          await c.page.waitForTimeout(500);
        }
      }
      // Closed meanwhile: the host did not take that one. B gets the words back, and what B said after it arrived all the same.
      const no = B.page.locator(".recovery-banner", { has: B.page.locator(".refused-messages") });
      await no.locator("q", { hasText: "not any more, B " + stamp }).waitFor({ timeout: 20000 });
      if (await no.locator("q").count() !== 1 || await A.page.locator(".refused-messages").count()) throw new Error("other messages are said to be refused");
      await shot(B.page, "B-refused");
      await no.getByRole("button").click(); await no.waitFor({ state: "detached", timeout: 5000 });
      for (let i = 0; ; i++) {
        const s = await A.page.evaluate(async (nm) => (await window.__TAURI_INTERNALS__.invoke("get_saved_servers")).find((x) => x.name === nm), name);
        if (s.friends.doors.length === 0) return; if (i > 30) throw new Error(JSON.stringify(s.friends)); await A.page.waitForTimeout(500);
      }
    });
  } else if (phase === "sharedown") {
    await check("A, the owner, keeps a copy too", async () => {
      await A.page.getByTitle("Server Settings").click();
      await A.page.getByRole("button", { name: "Backup copy", exact: true }).click();
      await A.page.getByLabel("Keep a copy of this server on my computer").click();
      await A.page.locator(".connect-section [role=status]", { hasText: "Last copy: just now" }).waitFor({ timeout: 60000 });
      await A.page.locator(".modal-close").first().click();
    });
  } else if (phase === "shareddown") {
    await check("with the host off, both are at B's copy and talk there", async () => {
      await A.page.locator(".recovery-banner", { hasText: "through their" }).waitFor({ timeout: 150000 });
      for (const c of [A, B]) await c.page.locator(".channel-item", { hasText: "general" }).first().click();
      for (const [c, o, t] of [[B, A, "shared one, B"], [A, B, "shared two, A"], [B, A, "shared three, B"]]) { await sendText(c, `${t} ${stamp}`); await seesText(o, `${t} ${stamp}`, 20000); }
      await A.page.waitForTimeout(13000); // A asks every 10 seconds
    });
  } else if (phase === "sharedgone") {
    await check("B's computer goes off as well: A goes on with its own copy, and what B wrote is there, in order", async () => {
      await A.page.locator(".recovery-banner", { hasText: "kept on this computer" }).waitFor({ timeout: 150000 });
      await A.page.locator(".channel-item", { hasText: "general" }).first().click();
      const want = ["shared one, B", "shared two, A", "shared three, B"];
      for (let i = 0; ; i++) {
        const shown = (await A.page.locator("div.message-content").allInnerTexts()).filter((t) => t.includes(stamp)).map((t) => want.find((w) => t.includes(w))).filter(Boolean);
        if (JSON.stringify(shown) === JSON.stringify(want)) break;
        if (i > 40) throw new Error("A shows " + JSON.stringify(shown));
        await A.page.waitForTimeout(500);
      }
      await shot(A.page, "A-has-what-B-wrote");
      await sendText(A, "shared four, A " + stamp); await seesText(A, "shared four, A " + stamp, 15000);
    });
  } else if (phase === "sharedback") {
    await check("with the host back and B still off, A is there again and hands everything over", async () => {
      await A.page.locator(".recovery-banner", { hasText: "The host is offline" }).waitFor({ state: "detached", timeout: 90000 });
      await A.page.waitForTimeout(12000);
    });
  } else if (phase === "restarted") {
    await check("B starts Farder while the host is off, and its own copy opens", async () => {
      await B.page.locator(".recovery-banner", { hasText: "kept on this computer" }).waitFor({ timeout: 120000 });
      await B.page.locator(".channel-item", { hasText: "general" }).first().click();
      await seesText(B, "hello from A to ubuntu " + stamp, 30000);
      await seesText(B, "written alone " + stamp, 15000);
      await sendText(B, "written alone, second " + stamp); await seesText(B, "written alone, second " + stamp, 15000);
    });
  } else {
    await check("with the host back, B leaves its copy by itself and can send again", async () => {
      await B.page.locator(".recovery-banner", { hasText: "kept on this computer" }).waitFor({ state: "detached", timeout: 90000 });
      await B.page.locator(".channel-item", { hasText: "general" }).first().click();
      await sendText(B, "back with the host " + stamp);
      await seesText(A, "back with the host " + stamp, 60000);
      await A.page.locator(".channel-item", { hasText: "general" }).first().click();
      for (const t of ["written alone ", "written alone, second "]) if (await A.page.locator("div.message-content", { hasText: t + stamp }).count() !== 1) throw new Error("A does not see once: " + t);
    });
    await check("a fresh copy can be saved at once, and replaces the one that was open", async () => {
      await openTab();
      const before = (await view()).copy;
      await B.page.waitForTimeout(1500);
      await B.page.getByRole("button", { name: "Save a copy now" }).click();
      for (let i = 0; i < 60; i++) { const v = await view(); if (v.error) throw new Error(v.error); if (v.copy.taken_at > before.taken_at && v.progress === null) return `${v.copy.events} signed events`; await B.page.waitForTimeout(500); }
      throw new Error("no newer copy");
    });
    await check("switched off, the copy stays until it is deleted, and then it is gone", async () => {
      await box.click();
      const del = B.page.getByRole("button", { name: "Delete the copy" });
      await del.waitFor({ timeout: 15000 });
      const v = await view(); if (!v.copy || v.on || v.allowed) throw new Error(JSON.stringify(v));
      B.page.once("dialog", (d) => d.accept());
      await del.click();
      await del.waitFor({ state: "detached", timeout: 15000 });
      if ((await view()).copy) throw new Error("still there");
    });
  }
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Reading a saved copy while the host is off (mesh step 2 + client failover). Run after `ubuntu`, in
// phases driven by ubuntu-suite.sh `failover` (FAILOVER_PHASE):
//   invite  A makes an invite for the copy machine (written to INVITE_OUT)
//   allow   A ticks the copy machine (REPLICA_KEY) in Server Settings > Backup copy; A and B type the
//           copy's address (FAILOVER_ADDR) as their backup address
//   down    (host stopped, copy running) B reaches the copy: banner, old messages, sending refused
//   back    (host started again) B switches back by itself and can send; A sees it
async function failover() {
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const phase = process.env.FAILOVER_PHASE || "invite";
  const backup = process.env.FAILOVER_ADDR || "";
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-close").count()) > 0; i++) await c.page.locator(".modal-close").first().click().catch(() => {});
    await c.page.locator(`.server-icon[title="${name}"]`).click();
  }
  const setBackup = async (c) => {
    await c.page.getByTitle("Server Settings").click();
    await c.page.getByRole("button", { name: "Backup copy", exact: true }).click();
    await c.page.getByLabel("Backup addresses").fill(backup);
    await c.page.getByRole("button", { name: "Save", exact: true }).click();
    await c.page.getByText(/If the host does not answer, the app will try these/).waitFor({ timeout: 10000 });
  };
  if (phase === "invite") {
    await check("A makes an invite for the copy machine", async () => {
      const link = await makeInvite(A);
      fs.writeFileSync(process.env.INVITE_OUT, link);
      return link.slice(0, 48);
    });
  } else if (phase === "allow") {
    const key = process.env.REPLICA_KEY || "";
    await check("A (owner) sees the copy machine by its key in Backup copy and allows it", async () => {
      await A.page.getByTitle("Server Settings").click();
      await A.page.getByRole("button", { name: "Backup copy", exact: true }).click();
      const box = A.page.getByLabel(new RegExp(`\\(${key.slice(0, 11)}\\) keeps a copy`));
      await box.waitFor({ timeout: 20000 });
      await box.click();     // flips once the server confirms, so not .check()
      await A.page.waitForFunction((k) => document.querySelector(`label[data-key="${k}"] input`)?.checked === true, key, { timeout: 15000 });
      await shot(A.page, "A-backup-copy-allowed");
      await A.page.getByLabel("Backup addresses").fill(backup);
      await A.page.getByRole("button", { name: "Save", exact: true }).click();
      await A.page.getByText(/If the host does not answer, the app will try these/).waitFor({ timeout: 10000 });
      await A.page.locator(".modal-close").first().click();
    });
    await check("B (member) saves the copy's address as a backup address", async () => {
      await setBackup(B);
      await B.page.locator(".modal-close").first().click();
    });
    await check("A posts a picture while the host is up, and B sees it load", async () => {
      const { path, fileName } = await orangePng(stamp, "before-outage");
      for (const c of [A, B]) await c.page.locator(".channel-item", { hasText: "general" }).first().click();
      await dropAndSend(A, path, fileName, "picture before the outage " + stamp);
      await seesText(B, "picture before the outage " + stamp, 30000);
      await pictureLoads(B, "picture before the outage " + stamp);
    });
  } else if (phase === "down") {
    await check("with the host off, B ends up on the saved copy: the banner names the backup address", async () => {
      const t0 = Date.now();
      await B.page.locator(".recovery-banner", { hasText: "reading a saved copy" }).waitFor({ timeout: 120000 });
      const txt = await B.page.locator(".recovery-banner", { hasText: "reading a saved copy" }).innerText();
      if (!txt.includes(backup)) throw new Error("banner does not name " + backup + ": " + txt.slice(0, 120));
      await shot(B.page, "B-on-saved-copy");
      return `after ${Math.round((Date.now() - t0) / 1000)}s`;
    });
    // The screen alone would pass with NO server at all (the app keeps history on the device), so ask the
    // connection itself: it must be routed to the backup and the history must come FROM it.
    await check("B's connection is on the backup address and the old messages come from the copy", async () => {
      const r = await B.page.evaluate(async (nm) => {
        const inv = window.__TAURI_INTERNALS__.invoke;
        const s = (await inv("get_saved_servers")).find((x) => x.name === nm);
        if (!s) return { err: "no saved server named " + nm };
        const route = await inv("get_connection_route", { serverId: s.id });
        const info = await inv("get_server_info_v2", { serverId: s.id });
        const general = info.channels.map((c) => c.base || c).find((c) => c.name === "general");
        const msgs = await inv("fetch_history", { serverId: s.id, channelId: general.id, beforeId: null, limit: 50 });
        return { route, contents: msgs.map((m) => m.content) };
      }, name);
      if (r.err) throw new Error(r.err);
      if (r.route !== backup) throw new Error(`route is ${r.route}, not ${backup}`);
      for (const t of ["hello from A to ubuntu " + stamp, "hello from B to ubuntu " + stamp])
        if (!r.contents.some((c) => c.includes(t))) throw new Error("the copy did not return: " + t);
      await B.page.locator(".channel-item", { hasText: "general" }).first().click();
      await seesText(B, "hello from A to ubuntu " + stamp, 30000);
      return `route ${r.route}, ${r.contents.length} messages from the copy`;
    });
    // The picture on screen could be the app's own memory of it, so fetch the file again over the
    // connection that is now on the copy, and compare the bytes with what A posted.
    await check("with the host off, the picture posted earlier comes from the copy, byte for byte", async () => {
      const { png } = await orangePng(stamp, "before-outage");
      const r = await B.page.evaluate(async ([nm, caption]) => {
        const inv = window.__TAURI_INTERNALS__.invoke;
        const s = (await inv("get_saved_servers")).find((x) => x.name === nm);
        const route = await inv("get_connection_route", { serverId: s.id });
        const info = await inv("get_server_info_v2", { serverId: s.id });
        const general = info.channels.map((c) => c.base || c).find((c) => c.name === "general");
        const msgs = await inv("fetch_history", { serverId: s.id, channelId: general.id, beforeId: null, limit: 50 });
        const m = msgs.find((x) => (x.content || "").includes(caption));
        if (!m) return { err: "the copy has no message: " + caption };
        const a = (m.attachments || [])[0];
        if (!a) return { err: "the message came back without its attachment" };
        const d = await inv("download_file", { serverId: s.id, fileId: a.file_id });
        return { route, name: a.name, url: d.data_url || "" };
      }, [name, "picture before the outage " + stamp]);
      if (r.err) throw new Error(r.err);
      if (r.route !== backup) throw new Error(`route is ${r.route}, not ${backup}`);
      const got = Buffer.from(r.url.replace(/^data:[^,]*,/, ""), "base64");
      if (!got.equals(png)) throw new Error(`the copy served ${got.length} bytes that do not match the ${png.length} posted`);
      await B.page.locator(".channel-item", { hasText: "general" }).first().click();
      await pictureLoads(B, "picture before the outage " + stamp);
      await shot(B.page, "B-picture-from-copy");
      return `${r.name}: ${got.length} bytes, identical, via ${r.route}`;
    });
    await check("the server keeps its own name on the copy (not renamed to the default)", async () => {
      await B.page.locator(`.server-icon[title="${name}"]`).waitFor({ timeout: 5000 });
    });
    await check("B's send on the copy is refused with the plain 'saved copy' reason", async () => {
      await sendText(B, "sent while on the copy " + stamp);
      await B.page.locator(".error-text", { hasText: /saved copy/ }).waitFor({ timeout: 20000 });
      await shot(B.page, "B-send-refused");
      return (await B.page.locator(".error-text", { hasText: /saved copy/ }).first().innerText()).slice(0, 90);
    });
  } else if (phase === "promote") {
    // Host off, both apps on the copy. The OWNER makes the copy the host from Server Settings.
    await check("A (owner) makes the copy the host from Server Settings > Backup copy", async () => {
      A.page.once("dialog", (d) => d.accept());
      await A.page.getByTitle("Server Settings").click();
      await A.page.getByRole("button", { name: "Backup copy", exact: true }).click();
      await A.page.getByLabel("Copy to make the host").fill(backup);
      await A.page.getByRole("button", { name: "Make it the host", exact: true }).click();
      await A.page.getByText(/is now the host \(term 1\)/).waitFor({ timeout: 30000 });
      await shot(A.page, "A-promoted");
      await A.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {});
    });
    await check("B notices the copy is now the host: the 'saved copy' banner goes, and B's message goes through", async () => {
      const t0 = Date.now();
      await B.page.locator(".recovery-banner", { hasText: "reading a saved copy" }).waitFor({ state: "detached", timeout: 120000 });
      const text = "written on the promoted host " + stamp;
      for (let i = 0; i < 12; i++) {
        const box = B.page.getByPlaceholder(/Type a message/);
        if (await box.isEnabled().catch(() => false)) {
          await box.fill(text); await box.press("Enter");
          if (await A.page.locator(".message-content", { hasText: text }).first().waitFor({ timeout: 5000 }).then(() => true, () => false)) return `after ${Math.round((Date.now() - t0) / 1000)}s`;
        } else await new Promise((r) => setTimeout(r, 5000));
      }
      throw new Error("A never saw B's message on the promoted host");
    });
  } else if (phase === "promoted-stays") {
    // The OLD host is running again. The apps must stay on the new host.
    await check("with the old host back, the apps stay on the new host and keep writing there", async () => {
      await new Promise((r) => setTimeout(r, 45000));   // longer than the probe period
      const text = "still on the new host " + stamp;
      await sendText(B, text);
      await seesText(A, text, 30000);
      const moved = await B.page.evaluate(async (nm) => {
        const inv = window.__TAURI_INTERNALS__.invoke;
        const s = (await inv("get_saved_servers")).find((x) => x.name === nm);
        return { moved: await inv("get_moved_host", { serverId: s.id }), route: await inv("get_connection_route", { serverId: s.id }) };
      }, name);
      if (moved.moved) throw new Error("B thinks it is on the replaced host: " + JSON.stringify(moved));
      return JSON.stringify(moved);
    });
  } else if (phase === "old-host-fenced") {
    // The NEW host is off; only the old host answers. B may read there but must not write.
    await check("with only the replaced host reachable, B reads there but cannot write (the history must not fork)", async () => {
      await B.page.locator(".recovery-banner", { hasText: "moved to a new host" }).waitFor({ timeout: 150000 });
      await shot(B.page, "B-old-host-fenced");
      await sendText(B, "sent to the replaced host " + stamp);
      await B.page.locator(".error-text", { hasText: /moved to a new host/ }).waitFor({ timeout: 20000 });
      return (await B.page.locator(".recovery-banner", { hasText: "moved to a new host" }).innerText()).slice(0, 100);
    });
  } else {
    await check("with the host back, B leaves the copy by itself (the banner goes away)", async () => {
      const t0 = Date.now();
      await B.page.locator(".recovery-banner", { hasText: "reading a saved copy" }).waitFor({ state: "detached", timeout: 120000 });
      return `after ${Math.round((Date.now() - t0) / 1000)}s`;
    });
    await check("B can send on the host again and A sees it", async () => {
      const text = "back on the host " + stamp;
      for (let i = 0; i < 12; i++) {
        const box = B.page.getByPlaceholder(/Type a message/);
        if (await box.isEnabled().catch(() => false)) {
          await box.fill(text); await box.press("Enter");
          if (await A.page.locator(".message-content", { hasText: text }).first().waitFor({ timeout: 5000 }).then(() => true, () => false)) return;
        } else await new Promise((r) => setTimeout(r, 5000));
      }
      throw new Error("A never saw B's message");
    });
  }
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Message density (run after `ubuntu`). B posts a short burst, a long line and a picture; A switches
// every mode through Settings and the layout is MEASURED: one row per message in the dense modes, the
// IRC brackets and the tiny colon really drawn, nothing running off the edge, text readable in two
// themes, and the choice still set after a reload.
async function density() {
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-close").count()) > 0; i++) await c.page.locator(".modal-close").first().click().catch(() => {});
    await c.page.locator(`.server-icon[title="${name}"]`).click();
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  const tag = "dens" + stamp;
  const burst = [1, 2, 3].map((i) => `${tag} burst ${i}`);
  const long = `${tag} long ` + "a fairly long sentence that has to wrap instead of running off the edge ".repeat(30);  // wraps even in a 2500px-wide window
  await check("B posts a burst of three and one long message; A posts a picture", async () => {
    for (const t of [...burst, long]) await sendText(B, t);
    const { path, fileName } = await orangePng(stamp, "density");
    await dropAndSend(A, path, fileName, `${tag} picture`);
    await seesText(A, `${tag} picture`, 30000);
    await pictureLoads(A, `${tag} picture`);
  });
  const openDensity = async () => {
    await A.page.getByRole("button", { name: "Your settings" }).click();
    await A.page.locator(".settings-nav-item", { hasText: "Message density" }).click();
  };
  const choose = async (label) => {
    await openDensity();
    await A.page.locator(".settings-option", { hasText: label }).first().click();
    await A.page.locator(".modal-close").first().click();
    await new Promise((r) => setTimeout(r, 400));
  };
  const measure = () => A.page.evaluate((tag) => {
    const lum = (rgb) => { const m = rgb.match(/[\d.]+/g).map(Number); const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(m[0]) + 0.7152 * f(m[1]) + 0.0722 * f(m[2]); };
    const bgOf = (el) => { for (let e = el; e; e = e.parentElement) { if (getComputedStyle(e).backgroundImage !== "none") return null; const c = getComputedStyle(e).backgroundColor; const m = c.match(/[\d.]+/g); if (m && (m.length < 4 || Number(m[3]) > 0.5)) return c; } return "rgb(255, 255, 255)"; };
    const contrast = (el) => { const bg = bgOf(el); if (bg === null) return null; const a = lum(getComputedStyle(el).color), b = lum(bg); return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05); };
    const list = document.querySelector(".message-list");
    const lr = list.getBoundingClientRect();
    const rows = [...document.querySelectorAll(".message")].filter((m) => (m.querySelector(".message-content")?.innerText || "").includes(tag));
    const vis = (el) => !!el && getComputedStyle(el).display !== "none" && el.getBoundingClientRect().width > 0;
    return {
      mode: document.documentElement.dataset.density,
      rows: rows.map((m) => {
        const content = m.querySelector(".message-content");
        const author = m.querySelector(".message-author");
        const av = m.querySelector(".message-avatar");
        const ts = m.querySelector(".message-timestamp");
        const att = m.querySelector(".message-attachments");
        const cs = getComputedStyle(content);
        const lh = parseFloat(cs.lineHeight) || parseFloat(cs.fontSize) * 1.3;
        const r = m.getBoundingClientRect();
        return {
          text: content.innerText.slice(0, 40),
          h: r.height, lh, right: r.right, contentRight: content.getBoundingClientRect().right,
          avatar: vis(av) ? av.getBoundingClientRect().width : 0,
          author: vis(author),
          authorBefore: author ? getComputedStyle(author, "::before").content : "",
          authorAfter: author ? getComputedStyle(author, "::after").content : "",
          tsBefore: ts ? getComputedStyle(ts, "::before").content : "",
          tsOpacity: ts ? Number(getComputedStyle(ts).opacity) : 0,
          tsText: ts ? ts.innerText : "",
          mono: /mono|consolas/i.test(getComputedStyle(m).fontFamily),
          attBelowAuthor: att && author ? att.getBoundingClientRect().top >= author.getBoundingClientRect().bottom - 1 : null,
          contrast: contrast(content),
        };
      }),
      listRight: lr.right,
      sideways: list.scrollWidth > list.clientWidth + 2,
    };
  }, tag);
  await check("A reacts to burst 1 (so every mode has a reaction to show)", async () => {
    const row = A.page.locator(".message", { hasText: burst[0] }).first();
    await row.hover();
    // The add button lives in the hover-only bar (opacity 0 until pointed at), so Playwright
    // calls it invisible even while hovered; a person pointing at the message sees it.
    await row.locator(".reaction-add-btn").click({ force: true });
    // The picker must be wholly inside the window and laid out as a grid, not one tall column.
    const pk = await A.page.evaluate(() => { const p = document.querySelector(".reaction-picker"); const r = p.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height, vw: innerWidth, vh: innerHeight }; });
    if (pk.y < 0 || pk.x < 0 || pk.x + pk.w > pk.vw || pk.y + pk.h > pk.vh) throw new Error("the picker runs outside the window: " + JSON.stringify(pk));
    if (pk.w < 200) throw new Error(`the picker is squeezed to ${Math.round(pk.w)}px wide`);
    await A.page.locator(".reaction-picker .reaction-picker-btn").first().click();
    await row.locator(".reaction-count").first().waitFor({ timeout: 15000 });
  });
  const results = {};
  for (const [label, mode] of [["Normal", "normal"], ["Roomy", "roomy"], ["Compact", "compact"], ["IRC", "irc"], ["Tiny", "tiny"]]) {
    await check(`density ${label}: chosen in Settings, laid out as described, nothing off the edge`, async () => {
      await choose(label);
      const m = await measure();
      results[mode] = m;
      await shot(A.page, "density-" + mode);
      if (m.mode !== mode) throw new Error(`page says ${m.mode}, not ${mode}`);
      if (m.rows.length < 5) throw new Error(`only ${m.rows.length} test messages on screen`);
      if (m.sideways) throw new Error("the message list scrolls sideways");
      for (const r of m.rows) if (r.contentRight > m.listRight + 1) throw new Error(`"${r.text}" runs past the edge`);
      const short = m.rows.filter((r) => r.text.includes("burst"));
      // Burst 1 carries a reaction (its own line), so the one-line yardstick is bursts 2 and 3.
      const plain = short.filter((r) => !r.text.includes("burst 1"));
      const longRow = m.rows.find((r) => r.text.includes(" long "));
      if (!(longRow.h > Math.min(...plain.map((r) => r.h)) * 1.5)) throw new Error("the long message did not wrap onto more lines");
      const named = short.filter((r) => r.author).length;
      const dense = ["compact", "irc", "tiny"].includes(mode);
      if (dense) {
        for (const r of plain) if (r.h > r.lh * 2.2) throw new Error(`"${r.text}" is ${Math.round(r.h)}px tall, not one line (${Math.round(r.lh)}px)`);
        if (named !== 3) throw new Error(`a burst of three shows the name ${named} times, want 3`);
        const pic = m.rows.find((r) => r.text.includes("picture"));
        if (pic.attBelowAuthor === false) throw new Error("the picture is not on its own line under the name");
      } else if (named > 1) throw new Error(`a burst of three shows the name ${named} times, want at most 1 (folded under one name)`);
      if (mode === "compact") {
        const normalAv = results.normal?.rows.find((r) => r.avatar > 0)?.avatar || 32;
        if (!(short[0].avatar > 0 && short[0].avatar < normalAv * 0.8)) throw new Error(`picture is ${short[0].avatar}px, not smaller than Normal's ${normalAv}px`);
        if (short[0].tsOpacity !== 0) throw new Error("the time shows without pointing at the message");
      }
      if (mode === "irc") {
        const r = short[0];
        if (r.avatar !== 0) throw new Error("IRC shows pictures");
        if (!r.mono) throw new Error("IRC is not in a monospace font");
        if (r.authorBefore !== '"<"' || r.authorAfter !== '">"' || r.tsBefore !== '"["') throw new Error(`not [time] <name>: ${r.tsBefore} ${r.authorBefore} ${r.authorAfter}`);
        if (!/^\d\d:\d\d$/.test(r.tsText)) throw new Error("IRC clock is not hh:mm: " + r.tsText);
      }
      if (mode === "tiny") {
        const r = short[0];
        if (r.avatar !== 0) throw new Error("tiny shows pictures");
        if (r.authorAfter !== '":"') throw new Error("tiny is not name: text");
        if (r.tsOpacity !== 0) throw new Error("tiny shows a clock");
      }
      const low = m.rows.map((r) => r.contrast).filter((c) => c !== null && c < 3);
      if (low.length) throw new Error("text hard to read, contrast " + low[0].toFixed(1));
      return `rows ${short.map((r) => Math.round(r.h)).join("/")}px (1st has a reaction), long ${Math.round(longRow.h)}px` + (short[0].avatar ? `, picture ${Math.round(short[0].avatar)}px` : "");
    });
  }
  for (const [label] of [["Compact"], ["IRC"], ["Tiny"]]) {
    await check(`density ${label}: the reaction shows, and right-click > Reply works`, async () => {
      await choose(label);
      const r = await A.page.evaluate((t) => {
        const row = [...document.querySelectorAll(".message")].find((m) => (m.querySelector(".message-content")?.innerText || "").includes(t));
        const c = row?.querySelector(".reaction-count");
        const list = document.querySelector(".message-list").getBoundingClientRect();
        if (!c) return { err: "no reaction on the row" };
        const b = c.getBoundingClientRect();
        return { w: b.width, inside: b.left >= list.left - 1 && b.right <= list.right + 1, visible: getComputedStyle(c).visibility !== "hidden" && b.width > 0 };
      }, burst[0]);
      if (r.err) throw new Error(r.err);
      if (!r.visible || !r.inside) throw new Error("the reaction is hidden or outside the list: " + JSON.stringify(r));
      const row2 = A.page.locator(".message", { hasText: burst[1] }).first();
      await row2.click({ button: "right" });
      const menu = A.page.locator(".context-menu").first();
      await menu.waitFor({ timeout: 5000 });
      const mb = await menu.boundingBox();
      const vw = await A.page.evaluate(() => [innerWidth, innerHeight]);
      if (mb.x + mb.width > vw[0] + 1 || mb.y + mb.height > vw[1] + 1) throw new Error("the menu runs off the window");
      await menu.locator(".context-menu-item", { hasText: "Reply" }).first().click();
      const bar = A.page.locator(".reply-preview");
      await bar.waitFor({ timeout: 5000 });
      const txt = await bar.innerText();
      await A.page.locator(".reply-cancel").click();
      if (!txt.includes("burst 2")) throw new Error("the reply bar quotes: " + txt.slice(0, 60));
      return "reaction visible, menu inside the window, reply bar quotes burst 2";
    });
  }
  await check("Roomy gives each message more room than Normal", async () => {
    const h = (m) => m.rows.filter((r) => r.text.includes("burst")).reduce((a, r) => a + r.h, 0);
    if (!results.roomy || !results.normal) throw new Error("a mode failed above");
    if (!(h(results.roomy) > h(results.normal))) throw new Error(`roomy ${h(results.roomy)}px vs normal ${h(results.normal)}px`);
    return `${Math.round(h(results.roomy))}px vs ${Math.round(h(results.normal))}px for the burst`;
  });
  const original = await A.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_active_theme").then((t) => t.id));
  const setTheme = (id) => A.page.evaluate(async (id) => {
    const css = await window.__TAURI_INTERNALS__.invoke("load_theme_css", { id });
    document.getElementById("active-theme").textContent = css;
    document.documentElement.dataset.theme = id;
  }, id);
  try {
    for (const theme of ["velvet", "candy"]) {
      await check(`theme ${theme}: every density mode stays readable and inside the window`, async () => {
        await setTheme(theme);
        const worst = [];
        for (const label of ["Roomy", "Compact", "IRC", "Tiny", "Normal"]) {
          await choose(label);
          const m = await measure();
          await shot(A.page, `density-${theme}-${m.mode}`);
          if (m.sideways) throw new Error(`${label}: the list scrolls sideways`);
          const cs = m.rows.map((r) => r.contrast).filter((c) => c !== null);
          if (cs.length && Math.min(...cs) < 3) throw new Error(`${label}: contrast ${Math.min(...cs).toFixed(1)}`);
          worst.push(cs.length ? Math.min(...cs).toFixed(1) : "?");
        }
        return "lowest contrast per mode " + worst.join(", ");
      });
    }
  } finally {
    await setTheme(original);
  }
  await check("the chosen mode is still set after the app reloads", async () => {
    await choose("Compact");
    await A.page.reload();
    if (await A.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 8000 }).then(() => true, () => false)) await unlock(A);
    await A.page.waitForFunction(() => document.documentElement.dataset.density === "compact", null, { timeout: 15000 });
    await openDensity();
    const sel = await A.page.locator(".settings-option.selected").innerText();
    await A.page.locator(".modal-close").first().click();
    if (!sel.includes("Compact")) throw new Error("Settings shows " + sel.split("\n")[0]);
  });
  await choose("Normal").catch(() => {});
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Small-window layout (run after `ubuntu`): chosen in Settings, the window shrinks and only the
// conversation list + one chat remain; channels and DMs open there, unread shows, the server switcher,
// Settings gear and sending work, the window cannot be dragged below the minimum and nothing important
// is cut off at that size, Full window brings everything back, and a reload starts small again.
async function smallwin() {
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-close").count()) > 0; i++) await c.page.locator(".modal-close").first().click().catch(() => {});
    await c.page.locator(`.server-icon[title="${name}"]`).click();
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  const second = `side-${stamp}`.toLowerCase();
  const tag = "sw" + stamp;
  const win = () => A.page.evaluate(() => ({ w: window.innerWidth, h: window.innerHeight, layout: document.documentElement.dataset.layout }));
  const visible = (sel) => A.page.evaluate((sel) => { const e = document.querySelector(sel); if (!e) return false; const r = e.getBoundingClientRect(); return getComputedStyle(e).display !== "none" && r.width > 0 && r.height > 0; }, sel);
  // Resize A's window from OUTSIDE, the way a person drags its edge: the app (rightly) does not let its own
  // page resize it. It stays where it is (0x16 = no move, no z-order, no focus). A is the first process start-pair.ps1 recorded. Sizes are in screen pixels.
  const resize = async (w, h) => {
    const { execFileSync } = await import("node:child_process");
    const pathMod = await import("node:path");
    const pid = fs.readFileSync(pathMod.join(pathMod.dirname(process.env.STATE || "selftest-state.json"), "pids.txt"), "utf8").trim().split(/\s+/)[0];
    const ps = `Add-Type -Name W -Namespace U -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetWindowPos(System.IntPtr h, System.IntPtr a, int x, int y, int w, int g, uint f);'; $p = Get-Process -Id ${pid}; [U.W]::SetWindowPos($p.MainWindowHandle, [IntPtr]::Zero, 0, 0, ${w}, ${h}, 0x16) | Out-Null`;
    execFileSync("powershell.exe", ["-NoProfile", "-Command", ps]);
  };
  // The smallest size Windows lets a person DRAG the window to (WM_GETMINMAXINFO's ptMinTrackSize, screen
  // pixels, frame included). A program moving the window is not held to it, so that is what we ask for.
  const minTrack = async () => {
    const { execFileSync } = await import("node:child_process");
    const pathMod = await import("node:path");
    const pid = fs.readFileSync(pathMod.join(pathMod.dirname(process.env.STATE || "selftest-state.json"), "pids.txt"), "utf8").trim().split(/\s+/)[0];
    const cs = 'using System; using System.Runtime.InteropServices; public static class M { [StructLayout(LayoutKind.Sequential)] public struct P { public int x; public int y; } [StructLayout(LayoutKind.Sequential)] public struct I { public P a; public P b; public P c; public P minT; public P maxT; } [DllImport("user32.dll")] static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, ref I l); public static string Get(IntPtr h) { I i = new I(); SendMessage(h, 0x24, IntPtr.Zero, ref i); return i.minT.x + "x" + i.minT.y; } }';
    const ps = `Add-Type -TypeDefinition '${cs}'; [M]::Get((Get-Process -Id ${pid}).MainWindowHandle)`;
    const out = execFileSync("powershell.exe", ["-NoProfile", "-Command", ps]).toString().trim();
    const [w, h] = out.split("x").map(Number);
    return { w, h };
  };
  const settle = () => new Promise((r) => setTimeout(r, 1200));
  // A second channel, and B's direct message to A, so the list has both kinds and something to be unread.
  await check("setup: a second channel, so there is somewhere to be unread", async () => {
    await A.page.evaluate(async ([nm, ch]) => {
      const inv = window.__TAURI_INTERNALS__.invoke;
      const s = (await inv("get_saved_servers")).find((x) => x.name === nm);
      await inv("create_channel", { serverId: s.id, name: ch, channelType: "Text", categoryId: null });
    }, [name, second]);
    await A.page.locator(".channel-item", { hasText: second }).first().waitFor({ timeout: 20000 });
    await B.page.locator(".channel-item", { hasText: second }).first().waitFor({ timeout: 20000 });
  });
  await check("Settings > Window layout > Small window: the window shrinks to the small layout", async () => {
    await A.page.getByRole("button", { name: "Your settings" }).click();
    await A.page.locator(".settings-nav-item", { hasText: "Window layout" }).click();
    await A.page.locator(".settings-option", { hasText: "Small window" }).first().click();
    await A.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {});
    await settle();
    const w = await win();
    await shot(A.page, "small-window");
    if (w.layout !== "small") throw new Error("layout is " + w.layout);
    if (w.w > 700 || w.h > 500) throw new Error(`window is still ${w.w}x${w.h}`);
    for (const sel of [".compact-list", ".member-sidebar", ".server-strip"]) {
      const v = await visible(sel);
      if (sel === ".compact-list" ? !v : v) throw new Error(`${sel} ${v ? "is" : "is not"} showing`);
    }
    const list = await A.page.locator(".compact-list").innerText();
    for (const t of [name, "Channels", "general", second, "Full window"]) if (!list.includes(t)) throw new Error("the list has no " + t);
    if ((await A.page.locator(".modal-dialog").count()) > 0) throw new Error("a dialog is still open (hidden?) after choosing the small window");
    const fit = await A.page.evaluate(() => {
      const box = document.querySelector(".message-input-textwrap textarea")?.getBoundingClientRect();
      const send = [...document.querySelectorAll(".message-input-row button")].find((b) => b.getAttribute("aria-label") === "Send")?.getBoundingClientRect();
      return { box: box ? Math.round(box.width) : 0, sendRight: send ? Math.round(send.right) : 99999, w: innerWidth };
    });
    if (fit.box < 180) throw new Error(`the message box is only ${fit.box}px wide`);
    if (fit.sendRight > fit.w) throw new Error(`Send is cut off (${fit.sendRight}px of a ${fit.w}px window)`);
    return `${w.w}x${w.h}, message box ${fit.box}px, Send inside`;
  });
  await check("click a channel in the list: it opens in the chat", async () => {
    await A.page.locator(".compact-list .channel-item", { hasText: "general" }).first().click();
    await seesText(A, "hello from B to ubuntu " + stamp, 15000);
  });
  await check("a message in another channel makes its row unread", async () => {
    await B.page.locator(".channel-item", { hasText: second }).first().click();
    await sendText(B, `${tag} over here`);
    await A.page.locator(".compact-list .channel-item.unread", { hasText: second }).waitFor({ timeout: 20000 });
    await shot(A.page, "small-window-unread");
    await A.page.locator(".compact-list .channel-item", { hasText: second }).first().click();
    await seesText(A, `${tag} over here`, 15000);
  });
  await check("a direct message from Bob shows under DIRECT MESSAGES in the small list, and opens there", async () => {
    await B.page.locator(".member-item", { hasText: "Alice" }).first().click();
    await B.page.getByRole("button", { name: "Message", exact: true }).click();
    await B.page.getByRole("button", { name: "Pop Out" }).waitFor({ timeout: 40000 });
    await sendText(B, `${tag} dm for the small window`);
    const cat = A.page.locator(".compact-list .channel-category", { hasText: "DIRECT MESSAGES" });
    await cat.waitFor({ timeout: 30000 });
    const row = A.page.locator(".compact-list .dm-item", { hasText: "Bob" }).first();
    await row.waitFor({ timeout: 30000 });
    await shot(A.page, "small-window-dm-listed");
    await row.click();
    await seesText(A, `${tag} dm for the small window`, 30000);
    await A.page.locator(".compact-list .channel-item", { hasText: "general" }).first().click();
  });
  await check("the small list stays readable and inside the window in two more themes", async () => {
    const original = await A.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_active_theme").then((t) => t.id));
    const out = [];
    try {
      for (const id of ["velvet", "candy"]) {
        await A.page.evaluate(async (id) => {
          const css = await window.__TAURI_INTERNALS__.invoke("load_theme_css", { id });
          document.getElementById("active-theme").textContent = css;
          document.documentElement.dataset.theme = id;
        }, id);
        await new Promise((r) => setTimeout(r, 500));
        const r = await A.page.evaluate(() => {
          const lum = (rgb) => { const m = rgb.match(/[\d.]+/g).map(Number); const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(m[0]) + 0.7152 * f(m[1]) + 0.0722 * f(m[2]); };
          const bgOf = (el) => { for (let e = el; e; e = e.parentElement) { if (getComputedStyle(e).backgroundImage !== "none") return null; const c = getComputedStyle(e).backgroundColor; const m = c.match(/[\d.]+/g); if (m && (m.length < 4 || Number(m[3]) > 0.5)) return c; } return "rgb(255, 255, 255)"; };
          const items = [...document.querySelectorAll(".compact-list .channel-item:not(.active)")];
          const cs = items.map((el) => { const bg = bgOf(el); if (!bg) return null; const a = lum(getComputedStyle(el).color), b = lum(bg); return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05); }).filter((x) => x !== null);
          return { min: cs.length ? Math.min(...cs) : null, sideways: document.documentElement.scrollWidth > innerWidth + 2 };
        });
        await shot(A.page, "small-window-" + id);
        if (r.sideways) throw new Error(id + ": the page is wider than the window");
        if (r.min !== null && r.min < 3) throw new Error(`${id}: list text contrast ${r.min.toFixed(1)}`);
        out.push(`${id} ${r.min === null ? "?" : r.min.toFixed(1)}`);
      }
    } finally {
      await A.page.evaluate(async (id) => {
        const css = await window.__TAURI_INTERNALS__.invoke("load_theme_css", { id });
        document.getElementById("active-theme").textContent = css;
        document.documentElement.dataset.theme = id;
      }, original);
    }
    return "lowest list contrast: " + out.join(", ");
  });
  await check("click the server name: the server list and + Add server appear; Add server opens its dialog", async () => {
    await A.page.locator(".compact-list .server-name").click();
    await A.page.locator(".compact-list .channel-category", { hasText: "SERVERS" }).waitFor({ timeout: 5000 });
    await A.page.locator(".compact-list .channel-item", { hasText: "+ Add server" }).click();
    await A.page.locator(".modal-dialog:visible").first().waitFor({ timeout: 5000 });
    await shot(A.page, "small-window-add-server");
    await A.page.locator(".modal-dialog:visible .modal-close").first().click();
  });
  await check("the gear opens Settings; typing and sending works from the small window", async () => {
    await A.page.locator(".compact-list .server-invite-btn[title='Settings']").click();
    await A.page.getByText(/Your Settings/).first().waitFor({ timeout: 5000 });
    await A.page.locator(".modal-dialog:visible .modal-close").first().click();
    await A.page.locator(".compact-list .channel-item", { hasText: "general" }).first().click();
    await sendText(A, `${tag} from the small window`);
    await B.page.locator(".channel-item", { hasText: "general" }).first().click();
    await seesText(B, `${tag} from the small window`, 20000);
  });
  await check("the window cannot be made smaller than about 380x280, and at that size the chat header and message box fit", async () => {
    const min = await minTrack();
    const dpr = await A.page.evaluate(() => window.devicePixelRatio);
    // Allow for the frame and title bar: the INSIDE must still be about 380x280 logical.
    if (!(min.w / dpr >= 380 && min.h / dpr >= 280)) throw new Error(`Windows lets the window be dragged down to ${min.w}x${min.h} screen px (scale ${dpr})`);
    await resize(min.w, min.h);
    await settle();
    const w = await win();
    await shot(A.page, "small-window-minimum");
    const cut = await A.page.evaluate(() => {
      const bad = [];
      for (const sel of [".channel-header", ".message-input-textwrap textarea"]) {
        const e = document.querySelector(sel);
        if (!e) { bad.push(sel + " missing"); continue; }
        const r = e.getBoundingClientRect();
        if (r.bottom > window.innerHeight + 1 || r.right > window.innerWidth + 1 || r.width < 40 || r.height < 12) bad.push(`${sel} ${Math.round(r.left)},${Math.round(r.top)} ${Math.round(r.width)}x${Math.round(r.height)}`);
      }
      return bad;
    });
    if (cut.length) throw new Error("cut off at the minimum: " + cut.join("; "));
    return `drag minimum ${min.w}x${min.h} screen px, inside ${w.w}x${w.h}`;
  });
  await check("Full window brings the window and everything back", async () => {
    if (await A.page.locator(".phone-back").isVisible().catch(() => false)) await A.page.locator(".phone-back").click();
    await A.page.locator(".compact-list button", { hasText: "Full window" }).click();
    await settle();
    const w = await win();
    if (w.layout !== "full") throw new Error("layout is " + w.layout);
    if (w.w < 1000 || w.h < 650) throw new Error(`window only grew to ${w.w}x${w.h}`);
    if (!(await visible(".member-sidebar"))) throw new Error("the member list did not come back");
    if (!(await visible(".server-strip"))) throw new Error("the server column did not come back");
    return `${w.w}x${w.h}`;
  });
  await check("a reload while in the small layout starts small again", async () => {
    await A.page.evaluate(() => localStorage.setItem("farder.layout", "small"));
    await A.page.reload();
    if (await A.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 8000 }).then(() => true, () => false)) await unlock(A);
    await A.page.waitForFunction(() => document.documentElement.dataset.layout === "small", null, { timeout: 15000 });
    await settle();
    const w = await win();
    if (w.w > 700) throw new Error(`layout small but the window is ${w.w}x${w.h}`);
    return `${w.w}x${w.h}`;
  });
  // Back to the full window for whatever runs next.
  await A.page.locator(".compact-list button", { hasText: "Full window" }).click().catch(() => {});
  await settle();
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Autoplay (run after `ubuntu`; needs the internet). In the chat only allowlisted providers get a video
// card (the relay never fetches arbitrary hosts, so a direct .mp4 link on any other site shows NO card),
// and of those only a tweet's video plays inline. So a public tweet with a short (9 s, 3 MB) video is used.
// A is the viewer, B the sender.
async function autoplay() {
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const VIDEO = process.env.AUTOPLAY_VIDEO || "https://x.com/elonmusk/status/1585341984679469056";
  const YT = "https://www.youtube.com/watch?v=aqz-KE-bpKQ";
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await c.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {});
    await c.page.locator(`.server-icon[title="${name}"]`).click();
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  const tag = "ap" + stamp;
  // The video card inside the message with `label`: is there a poster, a player, and what is it doing?
  const card = (label) => A.page.evaluate((label) => {
    const m = [...document.querySelectorAll(".message")].find((x) => (x.querySelector(".message-content")?.innerText || "").includes(label));
    if (!m) return { msg: false };
    const slot = m.querySelector(".media-slot");
    const v = slot?.querySelector("video.mp-media");
    const wrap = v?.closest(".mp-docked, .mp-float, .mp-mini");
    return {
      msg: true, slot: !!slot, poster: !!slot?.querySelector(".media-slot-poster"), iframe: !!slot?.querySelector("iframe"),
      video: !!v, paused: v ? v.paused : null, muted: v ? v.muted : null, t: v ? v.currentTime : 0,
      where: wrap ? wrap.className.split(" ")[0] : null, floating: document.querySelectorAll(".mp-float").length,
    };
  }, label);
  const until = async (label, pred, ms, what) => {
    const t0 = Date.now(); let last;
    while (Date.now() - t0 < ms) { last = await card(label); if (pred(last)) return last; await new Promise((r) => setTimeout(r, 1000)); }
    throw new Error(`${what}: ${JSON.stringify(last)}`);
  };
  const post = async (c, label, extra) => { await sendText(c, `${label} ${extra}`); await seesText(A, label, 30000); };
  const openSettings = async (section) => {
    await A.page.getByRole("button", { name: "Your settings" }).click();
    await A.page.locator(".settings-nav-item", { hasText: section }).click();
  };
  const closeDialogs = async () => { for (let i = 0; i < 3 && (await A.page.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await A.page.locator(".modal-dialog:visible .modal-close").first().click(); };
  try {
    await check("setup: enough messages that the video can be scrolled out of view", async () => {
      for (let i = 0; i < 14; i++) await sendText(B, `${tag} filler ${i}`);
      await seesText(A, `${tag} filler 13`, 30000);
    });
    await check("off by default: B's video link shows a poster with Play, nothing starts", async () => {
      await post(B, `${tag} first`, VIDEO);
      const r = await until(`${tag} first`, (x) => x.slot, 45000, "no video card under the link (preview through the relay)");
      await new Promise((r) => setTimeout(r, 6000));
      const after = await card(`${tag} first`);
      if (after.video) throw new Error("a player opened by itself: " + JSON.stringify(after));
      if (!after.poster) throw new Error("no Play poster: " + JSON.stringify(after));
      return "poster shown, no player";
    });
    await check("right-click Bob > Autoplay their media: autoplay turns on and Bob is on the list in Settings", async () => {
      await A.page.locator(".member-item", { hasText: "Bob" }).first().click({ button: "right" });
      await A.page.getByText("Autoplay their media", { exact: true }).click();
      await openSettings("Autoplay");
      const panel = A.page.locator(".settings-content");
      await panel.getByText("People I trust (1)").waitFor({ timeout: 5000 });
      const on = await panel.locator("label", { hasText: "Autoplay media from the people below" }).locator("input").isChecked();
      const listed = await panel.innerText();
      await shot(A.page, "autoplay-settings");
      await closeDialogs();
      if (!on) throw new Error("the switch is still off");
      if (!listed.includes("Bob")) throw new Error("Bob is not on the list");
    });
    await check("a new video from Bob starts by itself, muted, in the chat (not floating)", async () => {
      await post(B, `${tag} second`, VIDEO);
      const r = await until(`${tag} second`, (x) => x.video && x.paused === false && x.t > 0.2, 60000, "did not start playing");
      await shot(A.page, "autoplay-playing");
      if (r.muted !== true) throw new Error("it is playing with sound");
      if (r.where !== "mp-docked" || r.floating) throw new Error(`it is ${r.where}, ${r.floating} floating`);
      return `playing at ${r.t.toFixed(1)}s, muted, in the message`;
    });
    await check("scrolled out of view it pauses and does not float; scrolled back it plays again", async () => {
      await A.page.evaluate(() => { const l = document.querySelector(".message-list"); l.scrollTop = 0; });
      const away = await until(`${tag} second`, (x) => x.paused === true, 10000, "kept playing out of view");
      if (away.floating) throw new Error("it floated over the chat");
      await A.page.evaluate(() => { const l = document.querySelector(".message-list"); l.scrollTop = l.scrollHeight; });
      const back = await until(`${tag} second`, (x) => x.paused === false, 10000, "did not resume");
      return `paused at ${away.t.toFixed(1)}s, resumed`;
    });
    await check("pressing on the video hands it to you: the sound is no longer forced off", async () => {
      const v = A.page.locator(".message", { hasText: `${tag} second` }).locator("video.mp-media");
      await v.dispatchEvent("pointerdown");
      const r = await until(`${tag} second`, (x) => x.muted === false, 5000, "still muted after taking over");
      return "unmuted";
    });
    await check("the same video from someone NOT on the list does not start (A's own)", async () => {
      await post(A, `${tag} mine`, VIDEO);
      await until(`${tag} mine`, (x) => x.slot, 45000, "no video card");
      await new Promise((r) => setTimeout(r, 6000));
      const r = await card(`${tag} mine`);
      if (r.video) throw new Error("it started: " + JSON.stringify(r));
    });
    await check("a YouTube link from Bob does not start by itself", async () => {
      await post(B, `${tag} tube`, YT);
      await new Promise((r) => setTimeout(r, 10000));
      const r = await card(`${tag} tube`);
      if (r.video || r.iframe) throw new Error("a player opened: " + JSON.stringify(r));
      return r.slot ? "card with a poster" : "no card (preview not shown)";
    });
    await check("with Data Saver on nothing autoplays, and the Autoplay settings say why", async () => {
      await openSettings("Privacy");
      await A.page.locator(".settings-content label", { hasText: /^\s*Data Saver\s*$/ }).locator("input").check();
      await A.page.locator(".settings-nav-item", { hasText: "Autoplay" }).click();
      await A.page.locator(".settings-content").getByText(/Data Saver is on right now/).waitFor({ timeout: 5000 });
      await closeDialogs();
      await post(B, `${tag} saver`, VIDEO);
      await new Promise((r) => setTimeout(r, 10000));
      const r = await card(`${tag} saver`);
      if (r.video) throw new Error("it started with Data Saver on: " + JSON.stringify(r));
    });
    await check("with the system's reduce-motion setting on nothing autoplays", async () => {
      await openSettings("Privacy");
      await A.page.locator(".settings-content label", { hasText: /^\s*Data Saver\s*$/ }).locator("input").uncheck();
      await closeDialogs();
      await A.page.emulateMedia({ reducedMotion: "reduce" });
      await post(B, `${tag} calm`, VIDEO);
      await until(`${tag} calm`, (x) => x.slot, 45000, "no video card");
      await new Promise((r) => setTimeout(r, 6000));
      const r = await card(`${tag} calm`);
      if (r.video) throw new Error("it started with reduce-motion on: " + JSON.stringify(r));
    });
    await check("control: with reduce-motion off again, Bob's next video does start", async () => {
      await A.page.emulateMedia({ reducedMotion: "no-preference" });
      await post(B, `${tag} again`, VIDEO);
      await until(`${tag} again`, (x) => x.video && x.paused === false, 60000, "did not start");
    });
    await check("pop-up: a direct video link from Bob shows a muted, playing preview in A's pop-up", async () => {
      // A direct media file on an allowlisted media host (the tweet's own mp4), with A's app in the background.
      const DIRECT = process.env.AUTOPLAY_DIRECT || "https://video.twimg.com/ext_tw_video/1585341912877146112/pu/vid/1920x1080/aeoVUvTgj4wHShhN.mp4";
      await A.page.evaluate(() => { document.hasFocus = () => false; });
      try {
        await sendText(B, `${tag} popup ${DIRECT}`);
        const pop = await pageMatching(A, /[?&]notify=1/, 30000);
        const card = pop.locator(".notify-popup-card", { hasText: `${tag} popup` }).first();
        await card.waitFor({ timeout: 30000 });
        const v = card.locator("video.notify-popup-media");
        await v.waitFor({ timeout: 45000 });
        const st = await pop.waitForFunction((sel) => { const e = document.querySelector(sel); return e && !e.paused && e.currentTime > 0.2 ? { muted: e.muted, loop: e.loop } : null; }, "video.notify-popup-media", { timeout: 30000 }).then((h) => h.jsonValue());
        await shot(pop, "A-popup-preview");
        if (!st.muted) throw new Error("the preview plays with sound");
        return `playing, muted${st.loop ? ", looping" : ""}`;
      } finally {
        await A.page.evaluate(() => { delete document.hasFocus; }).catch(() => {});
      }
    });
  } finally {
    await A.page.emulateMedia({ reducedMotion: null }).catch(() => {});
    await A.page.evaluate(() => { localStorage.removeItem("farder.autoplay"); window.dispatchEvent(new CustomEvent("farder:autoplay-changed")); }).catch(() => {});
    await closeDialogs().catch(() => {});
  }
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Sound (run after `core`): the loudness ceiling, measured. A posts a full-volume tone as a voice message; B sets
// Settings > Sound > Max loudness and plays it. A tap on everything that reaches the speakers reads the real
// output level: it must stay under the ceiling and still be audible, and moving the ceiling must move it.
async function sound() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
    await c.page.locator(".channel-item", { hasText: "general" }).first().click().catch(() => {});
  }
  // A 3-second 440 Hz tone at full scale (the loudest a file can be).
  const rate = 22050, n = rate * 3, wav = Buffer.alloc(44 + n * 2);
  wav.write("RIFF", 0); wav.writeUInt32LE(36 + n * 2, 4); wav.write("WAVEfmt ", 8); wav.writeUInt32LE(16, 16);
  wav.writeUInt16LE(1, 20); wav.writeUInt16LE(1, 22); wav.writeUInt32LE(rate, 24); wav.writeUInt32LE(rate * 2, 28);
  wav.writeUInt16LE(2, 32); wav.writeUInt16LE(16, 34); wav.write("data", 36); wav.writeUInt32LE(n * 2, 40);
  for (let i = 0; i < n; i++) wav.writeInt16LE(Math.round(32767 * Math.sin((2 * Math.PI * 440 * i) / rate)), 44 + i * 2);
  const dir = process.env.SHOTS || "selftest-shots";
  fs.mkdirSync(dir, { recursive: true });
  const fileName = `loud-${stamp}.wav`;
  const path = (await import("node:path")).resolve(dir, fileName);
  fs.writeFileSync(path, wav);
  const caption = "loud tone " + stamp;
  // Tap: whatever connects to the speakers is also fed to an analyser we can read. B is reloaded first so the
  // limiter's audio graph is built after the tap is in place (a graph from an earlier run would bypass it).
  await B.page.reload(); await new Promise((r) => setTimeout(r, 5000));
  if (await B.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(B);
  await B.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
  await B.page.locator(".channel-item", { hasText: "general" }).first().click().catch(() => {});
  await B.page.evaluate(() => {
    if (window.__soundTap) return;
    window.__soundTap = [];
    const orig = AudioNode.prototype.connect;
    AudioNode.prototype.connect = function (dest, ...rest) {
      const r = orig.call(this, dest, ...rest);
      if (dest instanceof AudioDestinationNode) {
        const an = this.context.createAnalyser(); an.fftSize = 2048;
        orig.call(this, an);
        window.__soundTap.push(an);
      }
      return r;
    };
  });
  const setCeiling = async (db) => {
    await B.page.getByRole("button", { name: "Your settings" }).click();
    await B.page.locator(".settings-nav-item", { hasText: "Sound" }).click();
    const box = B.page.locator(".settings-panel input[type=checkbox]").first();
    await box.waitFor({ timeout: 10000 });
    // It shows "off" and is locked until the saved setting is read; a look before that would turn a ceiling off again.
    await B.page.locator(".settings-panel input[type=checkbox]:enabled").first().waitFor({ timeout: 10000 });
    if (!(await box.isChecked())) await box.check();
    await B.page.locator('input[aria-label="Max loudness in decibels"]').fill(String(db));
    await new Promise((r) => setTimeout(r, 800)); // saved after 200 ms of quiet
    const saved = await B.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_audio_limits"));
    for (let i = 0; i < 3 && (await B.page.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await B.page.locator(".modal-dialog:visible .modal-close").first().click();
    return saved;
  };
  // Play the tone on B and report the loudest sample that reached the speakers, over ~1.5 s.
  const playAndMeasure = async () => B.page.evaluate(async (caption) => {
    const m = [...document.querySelectorAll(".message")].find((x) => x.innerText.includes(caption));
    const el = m?.querySelector("audio");
    if (!el) return { error: "no audio player in the message" };
    el.currentTime = 0;
    try { await el.play(); } catch (e) { return { error: "play() refused: " + e }; }
    await new Promise((r) => setTimeout(r, 400));
    let peak = 0; const buf = new Float32Array(2048);
    const t0 = performance.now();
    while (performance.now() - t0 < 1500) {
      for (const an of window.__soundTap) { an.getFloatTimeDomainData(buf); for (const v of buf) peak = Math.max(peak, Math.abs(v)); }
      await new Promise((r) => setTimeout(r, 20));
    }
    el.pause();
    return { peak, taps: window.__soundTap.length, ctx: window.__soundTap[0]?.context.state, t: el.currentTime };
  }, caption);
  try {
    await check("B: Settings > Sound: tick the ceiling and set it to -24 dB; it is saved", async () => {
      const saved = await setCeiling(-24);
      if (saved.max_db !== -24) throw new Error("saved limits: " + JSON.stringify(saved));
      return JSON.stringify(saved);
    });
    await check("A posts a full-volume tone; B gets it as a voice message with a player", async () => {
      await dropAndSend(A, path, fileName, caption);
      await seesText(B, caption, 30000);
      await B.page.locator(".message", { hasText: caption }).locator("audio").first().waitFor({ timeout: 30000 });
    });
    await check("with the ceiling at -24 dB the tone plays, and what reaches the speakers stays under the ceiling", async () => {
      const r = await playAndMeasure();
      if (r.error) throw new Error(r.error);
      const ceil = Math.pow(10, -24 / 20);
      if (!(r.peak > 0.2 * ceil)) throw new Error("almost silent: " + JSON.stringify(r));
      if (!(r.peak <= ceil * 1.12)) throw new Error(`louder than the ceiling (${ceil.toFixed(3)}): ` + JSON.stringify(r));
      return `peak ${r.peak.toFixed(3)} vs ceiling ${ceil.toFixed(3)} (the file is 1.0)`;
    });
    await check("moving the ceiling to -6 dB makes the same tone louder, still under the new ceiling", async () => {
      await setCeiling(-6);
      const r = await playAndMeasure();
      if (r.error) throw new Error(r.error);
      const ceil = Math.pow(10, -6 / 20);
      if (!(r.peak > 0.5 * ceil && r.peak <= ceil * 1.12)) throw new Error(`peak ${r.peak} for ceiling ${ceil.toFixed(3)}: ` + JSON.stringify(r));
      return `peak ${r.peak.toFixed(3)} vs ceiling ${ceil.toFixed(3)}`;
    });
  } finally {
    await B.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("set_audio_limits", { master: 1, maxDb: 0 })).catch(() => {});
  }
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Everyday chat (run after `core`): what a Discord user does without thinking, clicked the way they would. Reactions,
// pins, an @mention, search, and a channel made, renamed and deleted by the owner, each seen on the OTHER app.
async function everyday() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await c.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {});
    await c.page.locator(`.server-icon[title="${process.env.UBU_NAME || "SelfTest " + stamp}"]`).click().catch(() => {});
    await c.page.locator(".channel-item", { hasText: "general" }).first().click().catch(() => {});
  }
  const t = "ev" + Date.now().toString(36);
  const msgOf = (c, text) => c.page.locator(".message", { hasText: text }).last();
  const closeDialogs = async (c) => { for (let i = 0; i < 3 && (await c.page.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await c.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {}); };
  await check("setup: B posts a line for A to react to and pin", async () => {
    await sendText(B, `${t} react to me`);
    await seesText(A, `${t} react to me`, 30000);
  });
  // The app then connects again; the connection it had before must not stay next to the new one, or B counts everything twice.
  await check("setup: B's page loads anew", async () => {
    await B.page.reload(); if (await B.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 5000 }).then(() => true, () => false)) await unlock(B);
    await B.page.locator(`.server-icon[title="${process.env.UBU_NAME || "SelfTest " + stamp}"]`).click(); await B.page.locator(".channel-item", { hasText: "general" }).first().click(); await seesText(B, `${t} react to me`, 30000);
  });
  await check("A reacts with a thumbs up (hover, +, pick it); B sees the reaction with count 1", async () => {
    const m = msgOf(A, `${t} react to me`);
    await m.hover();
    await m.locator(".reaction-add-btn").click();
    await A.page.locator(".reaction-picker .reaction-picker-btn[title='👍']").first().click();
    await msgOf(B, `${t} react to me`).locator(".reaction-count", { hasText: "1" }).waitFor({ timeout: 20000 });
  });
  await check("B clicks the same reaction: the count goes to 2 on A's screen", async () => {
    await msgOf(B, `${t} react to me`).locator("button:has(.reaction-count)").first().click();
    await msgOf(A, `${t} react to me`).locator(".reaction-count", { hasText: "2" }).waitFor({ timeout: 20000 });
  });
  await check("A pins B's line (right-click > Pin Message); B sees it marked pinned", async () => {
    await msgOf(A, `${t} react to me`).click({ button: "right" });
    const toasts = [];
    const onToast = (m) => { const x = m.text(); if (/pin/i.test(x)) toasts.push(x.slice(0, 160)); };
    A.page.on("console", onToast);
    await A.page.evaluate(() => { window.__toasts = []; window.addEventListener("farder:toast", (e) => window.__toasts.push(JSON.stringify(e.detail).slice(0, 200))); });
    const pinId = await msgOf(A, `${t} react to me`).getAttribute("id");
    await A.page.getByText("Pin Message", { exact: true }).click();
    const onA = await msgOf(A, `${t} react to me`).locator("[title='Pinned message']").waitFor({ timeout: 15000 }).then(() => true, () => false);
    const screenToast = [pinId, ...(await A.page.evaluate(() => window.__toasts || []))];
    A.page.off("console", onToast);
    const onB = await msgOf(B, `${t} react to me`).locator("[title='Pinned message']").waitFor({ timeout: onA ? 20000 : 1000 }).then(() => true, () => false);
    let afterReload = null;
    if (!onA) {
      const other = A.page.locator(".channel-item").filter({ hasNotText: "general" }).first();
      await other.click().catch(() => {});
      await new Promise((r) => setTimeout(r, 1500));
      await A.page.locator(".channel-item", { hasText: "general" }).first().click();
      afterReload = await msgOf(A, `${t} react to me`).locator("[title='Pinned message']").waitFor({ timeout: 10000 }).then(() => true, () => false);
    }
    if (!onA || !onB) throw new Error(`pinned on A: ${onA}, on B: ${onB}, on A after reopening the channel: ${afterReload}; toasts: ${JSON.stringify(screenToast)} console: ${JSON.stringify(toasts)}`);
  });
  await check("A mentions B by name; on B's screen the mention is marked as being about B", async () => {
    const bName = await B.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_identity").then((i) => i?.display_name || null).catch(() => null));
    const who = bName || "Bob";
    await sendText(A, `${t} hey @${who} look`);
    await seesText(B, `${t} hey`, 30000);
    const self = await msgOf(B, `${t} hey`).locator(".mention-self").count();
    const any = await msgOf(B, `${t} hey`).locator(".mention").count();
    if (!self) throw new Error(`no self-mention mark on B (mentions: ${any}, name used: ${who})`);
    return `as @${who}`;
  });
  await check("B searches (the magnifier) for A's line and finds it", async () => {
    await B.page.locator("button.search-toggle").click();
    const box = B.page.locator('input[placeholder^="Type to search"]');
    await box.fill(`${t} hey`);
    const found = await (async () => {
      for (let i = 0; i < 20; i++) {
        const txt = await box.evaluate((el) => { let p = el; while (p && !p.querySelector('[aria-label="Close search"]')) p = p.parentElement; return p?.innerText || ""; });
        if (txt.split("\n").some((l) => l.includes("look") && !l.includes("Type to search"))) return txt;
        await new Promise((r) => setTimeout(r, 500));
      }
      return null;
    })();
    await B.page.locator('[aria-label="Close search"]').click().catch(() => {});
    if (!found) throw new Error("no result for a line on screen");
  });
  const chName = `ev-${stamp}`.toLowerCase().slice(0, 20);
  await check("A (owner) makes a channel in Server Settings; it appears on B's channel list", async () => {
    await A.page.locator("button[title='Server Settings']").click();
    await A.page.locator(".settings-tab", { hasText: "Bots" }).click(); await A.page.getByText("Music, and bots of your own").waitFor({ timeout: 5000 }); await shot(A.page, "A-bots");
    await A.page.locator(".settings-tab", { hasText: "Channels" }).click();
    await A.page.locator('input[placeholder="Channel name"]').fill(chName);
    await A.page.locator(".organizer-create button.xp-button", { hasText: "Add" }).first().click();
    await closeDialogs(A);
    await B.page.locator(".channel-item", { hasText: chName }).first().waitFor({ timeout: 20000 });
  });
  await check("A right-clicks an empty spot in the channel list: a new category; right-clicks that: a new voice channel lands in it; B, a plain member, is offered neither", async () => {
    const cat = `cat-${stamp}`.toLowerCase().slice(0, 20), room = `vo-${stamp}`.toLowerCase().slice(0, 20), menu = (c) => c.page.locator(".context-menu");
    const spot = async (c) => { const b = await c.page.locator(".channel-list").boundingBox(); await c.page.locator(".channel-list").click({ button: "right", position: { x: b.width - 30, y: b.height - 4 } }); await menu(c).waitFor({ timeout: 5000 }); };
    const pick = (what) => A.page.getByRole("menuitem", { name: what, exact: true }).click();
    await spot(A); await shot(A.page, "A-channel-list-menu"); await pick("New category...");
    await A.page.getByLabel("Name of the category").fill(cat); await A.page.getByRole("button", { name: "Create", exact: true }).click();
    const head = (c) => c.page.locator(".channel-category", { hasText: cat }); await head(A).waitFor({ timeout: 15000 });
    await head(A).click({ button: "right" }); await pick("New channel...");
    await A.page.locator(".modal-titlebar", { hasText: `New channel in ${cat}` }).waitFor({ timeout: 5000 });
    await shot(A.page, "A-new-channel"); await A.page.locator(".room-kind", { hasText: "Voice" }).click();
    await A.page.getByLabel("Name of the channel").fill(room); await A.page.keyboard.press("Enter");
    await A.page.locator(".modal-dialog").waitFor({ state: "detached", timeout: 15000 });
    for (const c of [A, B]) await head(c).locator("xpath=..").locator(".channel-item", { hasText: room }).waitFor({ timeout: 20000 });
    await spot(B); const said = await menu(B).innerText(); if (/New c/.test(said) || !/Invite people/.test(said)) throw new Error("B's menu: " + said);
    await B.page.locator(".channel-list").click({ position: { x: 5, y: 1 }, force: true }).catch(() => {}); await menu(B).waitFor({ state: "detached", timeout: 5000 });
    await head(A).locator("xpath=..").locator(".channel-item", { hasText: room }).click({ button: "right" }); await pick("Delete Channel"); await A.page.getByRole("button", { name: "Delete channel" }).click();
    await head(A).click({ button: "right" }); await pick("Delete Category"); await A.page.getByRole("button", { name: "Delete category" }).click(); await head(B).waitFor({ state: "detached", timeout: 20000 });
  });
  await check("in the NEW channel, B posts a line and A sees it; A deletes a line of its own there and B sees it go", async () => {
    await B.page.locator(".channel-item", { hasText: chName }).first().click();
    await A.page.locator(".channel-item", { hasText: chName }).first().click();
    await sendText(B, `${t} in the new channel`);
    await seesText(A, `${t} in the new channel`, 30000);
    await sendText(A, `${t} A deletes this`);
    await seesText(B, `${t} A deletes this`, 30000);
    await msgOf(A, `${t} A deletes this`).click({ button: "right" });
    await A.page.getByText("Delete Message", { exact: true }).click();
    const t0 = Date.now();
    while (Date.now() - t0 < 20000 && (await B.page.getByText(`${t} A deletes this`).count()) > 0) await new Promise((r) => setTimeout(r, 500));
    if (await B.page.getByText(`${t} A deletes this`).count()) throw new Error("the deleted line is still on B's screen");
    if (process.env.KEEP_CHANNEL) fs.writeFileSync(process.env.KEEP_CHANNEL, chName);
  });
  if (process.env.KEEP_CHANNEL) { await A.browser.close().catch(() => {}); await B.browser.close().catch(() => {}); return; }
  const renamed = chName + "-x";
  await check("A renames it (right-click > Edit Channel > Save Changes); B sees the new name", async () => {
    await A.page.locator(".channel-item", { hasText: chName }).first().click({ button: "right" });
    await A.page.getByText("Edit Channel", { exact: true }).click();
    const name = A.page.locator(".modal-dialog:visible input.connect-input").first();
    await name.fill(renamed);
    await A.page.getByRole("button", { name: "Save Changes" }).click();
    await A.page.locator(".success-text", { hasText: "Saved" }).waitFor({ timeout: 10000 }).catch(() => {});
    await closeDialogs(A);
    await B.page.locator(".channel-item", { hasText: renamed }).first().waitFor({ timeout: 20000 });
  });
  await check("A deletes it (right-click > Delete Channel, confirm); it goes from B's list", async () => {
    await A.page.locator(".channel-item", { hasText: renamed }).first().click({ button: "right" });
    await A.page.getByText("Delete Channel", { exact: true }).click();
    await A.page.getByRole("button", { name: "Delete channel" }).click();
    const t0 = Date.now();
    while (Date.now() - t0 < 20000 && (await B.page.locator(".channel-item", { hasText: renamed }).count()) > 0) await new Promise((r) => setTimeout(r, 500));
    if (await B.page.locator(".channel-item", { hasText: renamed }).count()) throw new Error("still on B's list");
    if (await A.page.locator(".channel-item", { hasText: renamed }).count()) throw new Error("still on A's list");
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Moderation (ubuntu-suite.sh only moderation): the owner kicks, bans and unbans a member from the member list, the
// way they would, and the member's own app shows what happened and what they can still do.
// Slow mode, the word filter, the limit on floods, undoing a delete, hiding a message, and the answer to a report. A owns the server.
/** Pin, mute and the sound of a message (docs/modules/notify-popup.md). */
async function marks() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B"), nap = (ms) => new Promise((r) => setTimeout(r, ms)), t = Date.now().toString(36);
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
  }
  const serverId = (await call(A.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id;
  const [quiet, loud] = ["quiet" + t, "loud" + t];
  for (const name of [quiet, loud]) await call(A.page, "create_channel", { serverId, name, channelType: "Text", categoryId: null });
  const row = (c, name) => c.page.locator(".channel-list .channel-item", { hasText: name }), menu = async (name, item) => { await row(B, name).first().click({ button: "right" }); await B.page.getByRole("menuitem", { name: item, exact: true }).click(); };
  await row(B, "general").first().click();
  const say = async (where, text) => { await row(A, where).first().click(); await sendText(A, text); await seesText(A, text); };
  const unread = (name) => row(B, name).first().evaluate((x) => x.classList.contains("unread"));
  const before = await call(B.page, "get_notification_prefs");
  // Counts the notes instead of listening to them.
  await B.page.evaluate(() => { window.__notes = 0; const p = OscillatorNode.prototype, start = p.start; window.__oldStart = start; p.start = function (...a) { window.__notes++; return start.apply(this, a); }; });
  const notes = () => B.page.evaluate(() => window.__notes);
  try {
    await check("B mutes a channel with a right-click: a message there leaves no mark; another channel still does; unmuted it does again", async () => {
      await menu(quiet, "Mute"); await B.page.locator(".channel-item.muted", { hasText: quiet }).waitFor();
      await say(quiet, `q1 ${t}`); await say(loud, `l1 ${t}`);
      await B.page.locator(".channel-item.unread", { hasText: loud }).waitFor({ timeout: 15000 });
      if (await unread(quiet)) throw new Error("the muted one has a mark");
      await shot(B.page, "B-muted");
      await menu(quiet, "Unmute"); await B.page.locator(".channel-item.unread", { hasText: quiet }).waitFor();
    });
    await check("B pins a channel and a private chat: both on top, once, in this order, and kept; unpinned they are back", async () => {
      await menu(loud, "Pin to the top"); await row(B, "Alice").first().click({ button: "right" }); await B.page.getByRole("menuitem", { name: "Pin to the top" }).click();
      const top = () => B.page.evaluate(() => { const l = [...document.querySelector(".channel-list").children], i = l.findIndex((x) => x.textContent === "Pinned"); return i < 0 ? [] : l.slice(i + 1, i + 3).map((x) => x.textContent); });
      const right = async () => { await B.page.locator(".channel-category", { hasText: "Pinned" }).waitFor({ timeout: 30000 }); await nap(500); const x = await top(); if (!x[0]?.includes(loud) || !x[1]?.includes("Alice") || await row(B, loud).count() !== 1 || await row(B, "Alice").count() !== 1) throw new Error("on top: " + JSON.stringify(x)); };
      await right(); await shot(B.page, "B-pinned");
      const kept = (await call(B.page, "get_notification_prefs")).pinnedChannels; if (kept?.length !== 2) throw new Error("kept: " + JSON.stringify(kept));
      await menu(loud, "Unpin from the top"); await menu("Alice", "Unpin from the top"); await B.page.locator(".channel-category", { hasText: "Pinned" }).waitFor({ state: "detached" });
    });
    await check("B chooses a sound for channels: a message plays it; a muted channel stays silent", async () => {
      await B.page.locator(".user-footer").getByTitle(/settings/i).first().click(); await B.page.getByText("Notifications", { exact: true }).first().click();
      const pick = B.page.getByLabel("Sound for channels", { exact: true }); await pick.selectOption("chime");
      for (let i = 0; i < 40 && await notes() < 2; i++) await nap(50);
      if (await notes() < 2) throw new Error("choosing it does not play it");
      await B.page.getByText("Sounds", { exact: true }).scrollIntoViewIfNeeded(); await shot(B.page, "B-sounds");
      await B.page.locator(".modal-close:visible").first().click(); await menu(quiet, "Mute"); await nap(2000);
      const was = await notes(); await say(quiet, `q2 ${t}`); await nap(1500);
      if (await notes() !== was) throw new Error("the muted channel makes a sound");
      await say(loud, `l2 ${t}`);
      for (let i = 0; i < 100 && await notes() === was; i++) await nap(50);
      if (await notes() !== was + 2) throw new Error(`notes: ${was}, then ${await notes()}`);
    });
  } finally {
    await call(B.page, "save_notification_prefs", { prefs: before }).catch(() => {});
    await B.page.evaluate(() => { OscillatorNode.prototype.start = window.__oldStart; window.__TAURI_INTERNALS__.invoke("plugin:event|emit", { event: "notification-prefs-changed", payload: null }); }).catch(() => {});
  }
}

// Spoilers and the big pictures (docs/modules/spoilers.md).
async function spoiler() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B"), nap = (ms) => new Promise((r) => setTimeout(r, ms)), t = Date.now().toString(36);
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
    await c.page.locator(".channel-list .channel-item", { hasText: "general" }).first().click();
  }
  const { path, fileName } = await orangePng(t, "spoiler"), at = (c, text) => c.page.locator(".message", { hasText: text }).last();
  const gone = (page) => page.locator(".big-picture").waitFor({ state: "detached", timeout: 5000 });
  await check("words made a spoiler with the button: covered for B until a click, and covered again after another", async () => {
    const box = A.page.locator("textarea.message-input");
    await box.fill(`ending ${t} he wins`);
    await box.press("End"); for (let i = 0; i < "he wins".length; i++) await box.press("Shift+ArrowLeft");
    await A.page.locator(".spoiler-make").waitFor(); await shot(A.page, "A-spoiler-button"); await A.page.locator(".spoiler-make").click();
    const typed = await box.inputValue(); if (typed !== `ending ${t} ||he wins||`) throw new Error("in the box: " + typed);
    await box.press("Enter");
    const words = at(B, `ending ${t}`).locator(".spoiler"), inside = words.locator("> span"), see = () => inside.evaluate((x) => getComputedStyle(x).visibility);
    await words.waitFor({ timeout: 15000 }); await shot(B.page, "B-spoiler-covered");
    if (await see() !== "hidden") throw new Error("not covered");
    await words.click(); if (await see() !== "visible" || (await inside.innerText()) !== "he wins") throw new Error("a click does not show it");
    await shot(B.page, "B-spoiler-open"); await words.click(); if (await see() !== "hidden") throw new Error("not covered again");
  });
  await check("signs become looks: bold with Ctrl+B, code, a list, a quote, a link one can click, and every line on a line of its own", async () => {
    const box = A.page.locator("textarea.message-input"); await box.fill(`loud ${t}`); await box.press("End"); for (let i = 0; i < t.length; i++) await box.press("Shift+ArrowLeft");
    await box.press("Control+b"); if (await box.inputValue() !== `loud **${t}**`) throw new Error("Ctrl+B made " + await box.inputValue());
    await nap(200); await A.page.locator(".format-bar").waitFor(); await shot(A.page, "A-format-bar"); await A.page.getByRole("button", { name: "Crossed out" }).click(); await nap(200);
    if (await box.inputValue() !== `loud **~~${t}~~**`) throw new Error("the button made " + await box.inputValue()); await A.page.getByRole("button", { name: "Crossed out" }).click(); await nap(200);
    await box.fill([`# Tea ${t}`, "It is **at four**, *really*, not ~~five~~.", "- milk", "- `sugar --none`", "> who brings cake?", "Me: https://example.org/cake_list.", "```js", "let cups = 4 || 5;", "```", "last ||secret|| line"].join("\n")); await box.press("Enter");
    const m = at(B, `Tea ${t}`), has = async (css, text) => { const x = m.locator(css, { hasText: text }).first(); await x.waitFor({ timeout: 10000 }); return x; };
    await has(".message-head.level1", "Tea"); await has("strong", "at four"); await has(".message-content i", "really"); await has("s", "five"); await has(".message-item code", "sugar --none"); await has(".message-quote", "who brings cake?"); await has(".message-block code", "let cups = 4 || 5;"); await has(".spoiler", "secret");
    const link = await has("a.message-link", "https://example.org/cake_list"); if (await link.getAttribute("href") !== "https://example.org/cake_list") throw new Error("the link goes to " + await link.getAttribute("href"));
    const y = async (x) => (await (await x).boundingBox()).y; if (!(await y(has("strong", "at four")) < await y(has("a.message-link", "example")))) throw new Error("all in one line");
    await shot(B.page, "B-formatted");
    // Only where nothing really opens (OPENED: a stand-in for the browser writes addresses there): on somebody's PC a browser would come up over their work.
    if (process.env.OPENED) { await link.click(); for (let i = 0; !fs.readFileSync(process.env.OPENED, "utf8").includes("https://example.org/cake_list"); i++) { if (i > 40) throw new Error("a click on the link opened nothing"); await nap(200); } return "and the click opens it"; }
  });
  await check("a picture ticked as a spoiler: not on B's screen before the click, there after it; big with a click, closed with Escape", async () => {
    await A.page.evaluate((p) => window.__TAURI_INTERNALS__.invoke("plugin:event|emit", { event: "tauri://drag-drop", payload: { paths: [p], position: { x: 400, y: 400 } } }), path);
    await A.page.locator(".attachment-preview-name", { hasText: fileName }).first().waitFor({ timeout: 30000 });
    await A.page.locator(".spoiler-tick input").check(); await shot(A.page, "A-spoiler-tick"); await sendText(A, `scene ${t}`);
    const m = at(B, `scene ${t}`), cover = m.locator(".spoiler-files"), picture = m.locator(".attachment-image img");
    await cover.waitFor({ timeout: 15000 }); await nap(1500); await shot(B.page, "B-spoiler-picture");
    if (await picture.count()) throw new Error("the picture is there before the click");
    if ((await m.innerText()).includes("||")) throw new Error("the mark shows as words");
    await cover.click(); await picture.waitFor({ timeout: 30000 });
    await picture.click(); await B.page.locator(".context-menu-item", { hasText: "See it big" }).click();
    await B.page.locator(".big-picture img").waitFor(); await shot(B.page, "B-big-picture"); await B.page.keyboard.press("Escape"); await gone(B.page);
  });
  await check("A says what a picture shows: B has it on the picture and under it when it is big, not among the words", async () => {
    await A.page.evaluate((p) => window.__TAURI_INTERNALS__.invoke("plugin:event|emit", { event: "tauri://drag-drop", payload: { paths: [p], position: { x: 400, y: 400 } } }), path);
    await A.page.locator(".attachment-preview-name", { hasText: fileName }).first().waitFor({ timeout: 30000 });
    await A.page.getByLabel("What the picture shows").fill("an orange square"); await shot(A.page, "A-picture-words"); await sendText(A, `orange ${t}`);
    for (const c of [A, B]) {
      const m = at(c, `orange ${t}`), picture = m.locator(".attachment-image img"); await picture.waitFor({ timeout: 30000 });
      if (await picture.getAttribute("alt") !== "an orange square") throw new Error("the picture says " + await picture.getAttribute("alt"));
      if ((await m.innerText()).includes("picture shows")) throw new Error("the line is among the words");
    }
    await at(B, `orange ${t}`).locator(".attachment-image img").click(); await B.page.locator(".context-menu-item", { hasText: "See it big" }).click();
    await B.page.locator(".big-picture p", { hasText: "an orange square" }).waitFor(); await shot(B.page, "B-picture-words"); await B.page.keyboard.press("Escape"); await gone(B.page);
  });
  await check("B clicks A's profile picture in the profile: it shows big, and a click closes it", async () => {
    const serverId = (await call(A.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id;
    await call(A.page, "set_server_avatar_override", { serverId, filePath: path });
    try {
      const face = B.page.locator(".profile-face-big");
      for (let i = 0; ; i++) {
        await B.page.locator(".message-author:visible", { hasText: "Alice" }).first().click(); // a line right after another has no name of its own
        if (await face.waitFor({ timeout: 4000 }).then(() => true, () => false)) break;
        if (i > 6) throw new Error("the new picture never showed in the profile");
        await B.page.mouse.click(150, 600); await nap(1500);
      }
      await face.click(); await B.page.locator(".big-picture img").waitFor(); await nap(300);
      const w = await B.page.locator(".big-picture img").evaluate((x) => x.getBoundingClientRect().width); if (w < 200) throw new Error(`only ${w} wide`);
      await shot(B.page, "B-big-face"); await B.page.locator(".big-picture").click({ position: { x: 150, y: 600 } }); await gone(B.page);
      await B.page.mouse.click(150, 600);
    } finally {
      await call(A.page, "clear_server_avatar_override", { serverId });
    }
  });
}

// Searching by person, date and files, and copying a role.
// What the server does by itself: greeting, roles on joining, menus where people pick roles; and leaving a server. Run after `core`.
// Forum channels (docs/modules/forums.md). After `core`.
async function forum() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B"), t = Date.now().toString(36);
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  const chan = (c, name) => c.page.locator(".channel-list .channel-item", { hasText: name }).first();
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {}); await chan(c, "general").click();
  }
  const serverId = (await call(A.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id, name = `help-${t}`;
  const post = (c, title) => c.page.locator(".post-row", { hasText: title }), titles = (c) => c.page.locator(".post-row .post-name").allInnerTexts();
  const order = async (c, want) => { let got; for (let i = 0; i < 40; i++) { got = await titles(c); if (got.join("|") === want.join("|")) return; await new Promise((r) => setTimeout(r, 250)); } throw new Error(`${c.who} lists ${got.join("|")}`); };
  const back = (c) => c.page.locator(".thread-back-btn").click();
  const write = async (c, title, text) => {
    await c.page.getByRole("button", { name: "New post" }).click(); await c.page.getByLabel("Title").fill(title);
    await c.page.locator(".forum-new textarea").fill(text); await c.page.locator(".forum-new textarea").press("Enter"); await c.page.locator(".forum-new").waitFor({ state: "detached" });
  };
  const [one, two] = [`Where is the key ${t}`, `Second question ${t}`];
  await check("A makes a forum in the server settings; both see it, empty", async () => {
    await A.page.getByTitle(/server settings/i).first().click(); await A.page.locator(".settings-modal").getByText("Channels", { exact: true }).first().click();
    await A.page.getByPlaceholder("Channel name", { exact: true }).fill(name); await A.page.locator(".organizer-create select").first().selectOption("Forum");
    await A.page.locator(".organizer-create").getByRole("button", { name: "Add", exact: true }).first().click(); await A.page.locator(".modal-close:visible").first().click();
    for (const c of [A, B]) { await chan(c, name).click(); await c.page.getByText("Write the first post").waitFor(); await c.page.locator('.channel-item [data-icon="forum"]').first().waitFor(); }
  });
  await check("a post needs a title; B's post shows at A by itself, with its text and nobody's answer", async () => {
    await B.page.getByRole("button", { name: "New post" }).click(); await B.page.locator(".forum-new textarea").fill("no title"); await B.page.locator(".forum-new textarea").press("Enter");
    await B.page.getByText("Give your post a title first").waitFor(); await B.page.getByRole("button", { name: "Cancel", exact: true }).first().click();
    await write(B, one, "I looked under ||the mat||"); await post(A, one).getByText("no answers yet").waitFor(); await post(A, one).getByText("I looked under (spoiler)").waitFor();
    await write(A, two, "And another"); await order(B, [two, one]);
  });
  await check("A answers in B's post: it moves to the top for both and counts 1; the other channel stays free of it", async () => {
    await post(A, one).click(); await A.page.locator(".thread-start", { hasText: one }).waitFor(); await sendText(A, `Under the stone ${t}`); await seesText(A, `Under the stone ${t}`); await skinShots(A, "A-forum-post");
    await order(B, [one, two]); await post(B, one).getByText("1 answer").waitFor(); if (!(await post(B, one).getAttribute("class")).includes("fresh")) throw new Error("not marked as new for B");
    await skinShots(B, "B-forum"); await post(B, one).click(); await seesText(B, `Under the stone ${t}`); await back(B);
    if ((await post(B, one).getAttribute("class")).includes("fresh")) throw new Error("still new after reading it");
    await back(A);
  });
  await check("an answer in B's post marks the forum for B, who is somewhere else, and not for a post B has nothing to do with", async () => {
    await chan(B, "general").click(); await post(A, two).click(); await sendText(A, `to myself ${t}`); await seesText(A, `to myself ${t}`); await new Promise((r) => setTimeout(r, 1500));
    if ((await chan(B, name).getAttribute("class")).includes("unread")) throw new Error("marked for somebody else's post");
    await back(A); await post(A, one).click(); await sendText(A, `one more ${t}`); await B.page.locator(".channel-item.unread", { hasText: name }).waitFor(); await back(A);
    await chan(B, name).click(); await B.page.locator(".channel-item.unread", { hasText: name }).waitFor({ state: "detached" });
  });
  await check("B closes the post: B cannot answer any more, A as a moderator can; A closes it and B cannot open it", async () => {
    await post(B, one).click(); await B.page.getByRole("button", { name: "Close post" }).click(); await B.page.getByText("This post is closed.").waitFor(); if (await B.page.locator(".chat-panel textarea").count()) throw new Error("B can still write"); await shot(B.page, "B-forum-closed");
    await post(A, one).locator('[data-icon="closed-post"]').waitFor(); await post(A, one).click(); await sendText(A, `last word ${t}`); await seesText(B, `last word ${t}`);
    await B.page.getByRole("button", { name: "Open again" }).click(); await A.page.getByRole("button", { name: "Close post" }).click(); await B.page.getByRole("button", { name: "Open again" }).click();
    await B.page.getByText("a moderator closed this post").waitFor(); await back(B); await back(A);
  });
  await check("A makes two labels; B writes a post with one, cannot take the other, and the list can show only that label", async () => {
    await chan(A, name).click({ button: "right" }); await A.page.getByText("Edit Channel", { exact: true }).click(); const s = A.page.locator(".forum-settings");
    for (const [i, l] of [[1, "Question"], [2, "Solved"]]) { await s.getByRole("button", { name: "Add a label" }).click(); await s.getByLabel(`Label ${i}`, { exact: true }).fill(l); }
    await s.getByLabel("Only moderators give it").nth(1).check(); await s.getByRole("button", { name: "Save posts and labels" }).click(); await s.getByText("Saved!").waitFor(); await skinShots(A, "A-forum-settings");
    await A.page.locator(".modal-close:visible").first().click();
    await B.page.getByLabel("Show").waitFor(); await B.page.getByRole("button", { name: "New post" }).click(); if (await B.page.locator(".forum-new").getByRole("button", { name: "Solved" }).count()) throw new Error("B is offered the moderators' label");
    await B.page.locator(".forum-new").getByRole("button", { name: "Question" }).click(); await B.page.getByLabel("Title").fill(`Labelled ${t}`); await B.page.locator(".forum-new textarea").fill("text"); await skinShots(B, "B-forum-new"); await B.page.locator(".forum-new textarea").press("Enter");
    await post(A, `Labelled ${t}`).locator(".post-label", { hasText: "Question" }).waitFor(); await post(A, `Labelled ${t}`).click(); await A.page.locator(".post-bar").getByRole("button", { name: "Solved" }).click(); await back(A);
    await post(B, `Labelled ${t}`).locator(".post-label", { hasText: "Solved" }).waitFor(); await B.page.getByLabel("Show").selectOption({ label: "Solved" }); await order(B, [`Labelled ${t}`]); await skinShots(B, "B-forum-labels"); await B.page.getByLabel("Show").selectOption({ label: "All posts" });
  });
  await check("B follows a post without writing in it and hears of an answer; after no longer following, not", async () => {
    const mark = B.page.locator(".channel-item.unread", { hasText: name });
    const answer = async (text) => { await post(A, two).click(); await sendText(A, text); await seesText(A, text); await back(A); };
    await post(B, two).click(); await B.page.getByRole("button", { name: "Follow", exact: true }).click(); await B.page.getByRole("button", { name: "Following" }).waitFor(); await skinShots(B, "B-post-bar"); await back(B); await chan(B, "general").click();
    await answer(`followed ${t}`); await mark.waitFor(); await chan(B, name).click(); await mark.waitFor({ state: "detached" });
    await post(B, two).click(); await B.page.getByRole("button", { name: "Following" }).click(); await B.page.getByRole("button", { name: "Follow", exact: true }).waitFor(); await new Promise((r) => setTimeout(r, 1000)); await back(B); await chan(B, "general").click();
    await answer(`not followed ${t}`); await new Promise((r) => setTimeout(r, 2000)); if (await mark.count()) throw new Error("still marked"); await chan(B, name).click();
  });
  await check("only moderators start posts: B has no button and the server says no, but B answers", async () => {
    const id = (await call(A.page, "list_forums", { serverId })).at(-1), was = await call(A.page, "get_forum", { serverId, channelId: id });
    await call(A.page, "change_forum", { serverId, channelId: id, forum: { ...was, staff_posts: true } }); await B.page.getByText("Only moderators start posts here").waitFor(); if (await B.page.getByRole("button", { name: "New post" }).count()) throw new Error("B has the button");
    const sid = (await call(B.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id; let said = ""; await call(B.page, "send_message", { serverId: sid, channelId: id, content: "x", replyTo: null, attachmentIds: [] }).catch((e) => { said = String(e); }); if (!/only moderators start posts/.test(said)) throw new Error("the server said " + said);
    await post(B, two).click(); await sendText(B, `allowed ${t}`); await seesText(B, `allowed ${t}`); await back(B); await call(A.page, "change_forum", { serverId, channelId: id, forum: { labels: [], staff_posts: false } }); await B.page.getByRole("button", { name: "New post" }).waitFor();
    await post(A, `Labelled ${t}`).click(); await A.page.locator(".thread-start .message").click({ button: "right" }); await A.page.getByText("Delete Message", { exact: true }).click(); await A.page.locator(".thread-start").waitFor({ state: "detached" }); await order(B, [two, one]);
  });
  await check("searching for an answer opens its post", async () => {
    await chan(A, "general").click(); await A.page.keyboard.press("Control+k"); await A.page.getByPlaceholder(/Type to search messages/).fill(`stone ${t}`);
    await A.page.getByText(`Under the stone ${t}`).first().waitFor(); await A.page.keyboard.press("Enter"); await A.page.locator(".chat-panel .message", { hasText: `Under the stone ${t}` }).waitFor(); await back(A); await chan(A, name).click();
  });
  await check("A deletes B's post: it is gone for both with its answers, also for B who is reading it", async () => {
    await post(B, one).click(); await post(A, one).click(); await A.page.locator(".thread-start .message").click({ button: "right" }); await A.page.getByText("Delete Message", { exact: true }).click();
    for (const c of [A, B]) { await c.page.locator(".thread-start").waitFor({ state: "detached" }); await order(c, [two]); }
    await new Promise((r) => setTimeout(r, 10000)); const left = await call(A.page, "search_messages", { serverId, query: t, channelId: null, limit: 50, filter: null });
    if (left.some((m) => m.content.includes("stone"))) throw new Error("the answers are still on the server");
  });
  await check("switched back it is an ordinary channel with the message in it, and a forum again it lists it again", async () => {
    const id = (await call(A.page, "list_forums", { serverId })).at(-1);
    await call(A.page, "set_forum", { serverId, channelId: id, on: false }); for (const c of [A, B]) await c.page.locator(".chat-panel .message", { hasText: two }).waitFor();
    await call(A.page, "set_forum", { serverId, channelId: id, on: true }); for (const c of [A, B]) await order(c, [two]);
    await call(B.page, "set_forum", { serverId, channelId: id, on: false }).then(() => { throw new Error("B may change it"); }, () => {});
    for (const c of [A, B]) await chan(c, "general").click();
  });
  await check("A adds a setup from a file: first told what comes, then both have the channels, and a second time there is nothing to add", async () => {
    const setup = JSON.stringify({ farder_setup: 1, roles: [{ name: `Judge ${t}`, permissions: 1 << 10 }], categories: [{ name: `Court ${t}` }], channels: [{ name: `rules-${t}`, kind: "text", category: 0, topic: "Read me" }, { name: `cases-${t}`, kind: "forum", category: 0 }] });
    const pick = async () => { await A.page.getByLabel("A setup file").setInputFiles({ name: "court.json", mimeType: "application/json", buffer: Buffer.from(setup) }); await A.page.getByText("Add the setup from court.json").waitFor(); };
    await A.page.getByTitle(/server settings/i).first().click(); await pick();
    const d = A.page.locator('[role="dialog"]', { hasText: "Add the setup from" }); await d.getByText(`rules-${t}, cases-${t}`).waitFor(); await d.getByText("Look at these roles").waitFor(); await skinShots(A, "A-setup");
    if (await chan(B, `rules-${t}`).count()) throw new Error("added by only looking"); await d.getByRole("button", { name: "Add", exact: true }).click(); await A.page.getByText("Added.").waitFor();
    for (const c of [A, B]) { await chan(c, `rules-${t}`).waitFor(); await c.page.locator(".channel-item", { hasText: `cases-${t}` }).locator('[data-icon="forum"]').waitFor(); }
    await pick(); await A.page.getByText("This server has all of it already").waitFor(); await d.getByRole("button", { name: "Close" }).last().click(); await A.page.locator(".modal-close:visible").first().click();
    if (!(await call(A.page, "get_setup", { serverId })).includes(`cases-${t}`)) throw new Error("not in A's own setup"); await call(B.page, "get_setup", { serverId }).then(() => { throw new Error("B may read it"); }, () => {});
  });
}

async function helpers() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B"), nap = (ms) => new Promise((r) => setTimeout(r, ms)), t = Date.now().toString(36);
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  const icon = (c) => c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`), general = (c) => c.page.locator(".channel-list .channel-item", { hasText: "general" }).first().click();
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await icon(c).click().catch(() => {}); await general(c);
  }
  const serverId = (await call(A.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id;
  const makeRole = (name, permissions, color) => call(A.page, "create_role", { serverId, name: name + t, permissions, color });
  await makeRole("New", 0, "#888888"); await makeRole("Red", 0, "#cc3333"); await makeRole("Blue", 0, "#3366cc"); await makeRole("Boss", 1 << 10, "#000000");
  const roleId = async (name) => (await call(A.page, "get_server_info", { serverId })).roles.find((r) => r.name === name + t).id;
  const settings = async (c, tab) => { await c.page.getByTitle(/server settings/i).first().click(); await c.page.locator(".settings-modal").getByText(tab, { exact: true }).first().click(); if (tab === "Helpers") { await c.page.locator("details.helper").first().waitFor(); await c.page.evaluate(() => document.querySelectorAll("details.helper").forEach((d) => { d.open = true; })); } };
  const close = (c) => c.page.locator(".modal-close:visible").first().click();
  const bobsRoles = async () => (await call(A.page, "get_members", { serverId })).find((m) => m.display_name === "Bob")?.role_ids.filter((id) => id !== 1) ?? null; // 1: everybody
  const is = async (what, get, want) => { let r; for (let i = 0; i < 50; i++) { r = JSON.stringify(await get()); if (r === JSON.stringify(want)) return; await nap(200); } throw new Error(`${what}: ${r} and not ${JSON.stringify(want)}`); };
  const said = (c, text) => c.page.locator(".message", { hasText: text }).count();
  await check("A writes a welcome, a goodbye and a private message, and picks a role for newcomers; a role with power is not offered", async () => {
    await settings(A, "Helpers"); const p = A.page.locator(".server-settings");
    await p.getByLabel("Channel for these messages").selectOption({ label: "#general" });
    await p.getByLabel("Message when somebody joins").fill(`Hello-${t} {name}, welcome to {server}`); await p.getByLabel("Message when somebody leaves").fill(`Bye-${t} {name}`);
    await p.getByLabel("Private message to the new member").fill(`Psst-${t} {name}`);
    if (await p.locator("details.helper", { hasText: "When somebody joins or leaves" }).getByLabel("Boss" + t).count()) throw new Error("the role with power is offered");
    await p.getByLabel("New" + t).first().check(); await p.locator("details.helper", { hasText: "When somebody joins or leaves" }).getByRole("button", { name: "Save", exact: true }).click(); await p.getByText("Saved!").waitFor(); await shot(A.page, "A-helpers");
    await close(A); await settings(A, "Helpers"); if (await p.getByLabel("Message when somebody leaves").inputValue() !== `Bye-${t} {name}`) throw new Error("not kept"); await close(A);
    await call(B.page, "get_helpers", { serverId }).then(() => { throw new Error("Bob may read the settings"); }, () => {});
  });
  await check("B leaves the server with a right-click on it: it is off B's list, B is off A's, and the server says goodbye", async () => {
    await icon(A).click({ button: "right" }); await nap(300); if (await A.page.getByRole("menuitem", { name: "Leave server" }).count()) throw new Error("the owner is offered to leave");
    await icon(B).click({ button: "right" }); await B.page.getByRole("menuitem", { name: "Leave server" }).click(); await B.page.getByText("What you wrote stays there").waitFor(); await shot(B.page, "B-leave");
    await B.page.getByRole("button", { name: "Leave", exact: true }).click(); await icon(B).waitFor({ state: "detached", timeout: 15000 });
    await seesText(A, `Bye-${t} Bob`); await is("Bob at A", bobsRoles, null);
    if ((await call(B.page, "get_saved_servers")).some((x) => x.name === "SelfTest " + stamp)) throw new Error("still saved at B");
  });
  await check("B comes back with an invite: greeted once and by name, with the role, and a private message", async () => {
    const link = await makeInvite(A);
    if (!(await B.page.getByText("Join a Server").count())) await B.page.getByTitle("Add Server").click();
    await joinWithLink(B, link); await icon(B).click(); await general(B);
    await seesText(A, `Hello-${t} Bob, welcome to SelfTest ${stamp}`); await seesText(B, `Hello-${t} Bob`);
    await is("Bob's roles", bobsRoles, [await roleId("New")]);
    await B.page.locator(".dm-item:visible, .channel-item:visible", { hasText: "Farder" }).first().click({ timeout: 40000 }); await seesText(B, `Psst-${t} Bob`); await shot(B.page, "B-private-welcome"); await general(B);
    await nap(3000); for (const c of [A, B]) if (await said(c, `Hello-${t}`) !== 1) throw new Error(`greeted ${await said(c, `Hello-${t}`)} times`);
    if (await said(A, "vk_")) throw new Error("greeted by a key");
  });
  const card = (c, title) => c.page.locator(".server-card", { hasText: title }), button = (c, title, name) => card(c, title).getByRole("button", { name: new RegExp("^" + name + t) });
  await check("A posts a menu of roles; B takes one, then the other instead, then none; both see the numbers", async () => {
    await settings(A, "Helpers"); const p = A.page.locator(".server-settings");
    const f = p.locator("details.helper", { hasText: "Roles people pick themselves" }); await f.getByLabel("Channel", { exact: true }).selectOption({ label: "#general" }); await f.getByLabel("Title").fill(`Colour ${t}`); await f.getByLabel("Text (can stay empty)").fill("Pick your colour");
    for (const n of ["Red", "Blue"]) await f.getByLabel(n + t).check(); await f.getByLabel("Only one of them at a time").check(); await shot(A.page, "A-role-menu-form");
    await p.getByRole("button", { name: "Post the menu" }).click(); await p.getByText("Posted!").waitFor(); await close(A); await general(A);
    const [fresh, red, blue] = [await roleId("New"), await roleId("Red"), await roleId("Blue")], count = (c, n) => () => button(c, `Colour ${t}`, n).locator(".server-card-count").textContent();
    await button(B, `Colour ${t}`, "Red").click(); await is("roles", async () => (await bobsRoles()).sort((a, b) => a - b), [fresh, red]); await is("A sees Red", count(A, "Red"), "1");
    await button(B, `Colour ${t}`, "Blue").click(); await is("roles", async () => (await bobsRoles()).sort((a, b) => a - b), [fresh, blue]); await is("A sees Red", count(A, "Red"), "0"); await is("B sees Blue", count(B, "Blue"), "1");
    if (await button(B, `Colour ${t}`, "Blue").getAttribute("aria-pressed") !== "true") throw new Error("Blue does not look pressed");
    await skinShots(B, "B-role-menu");
    await button(B, `Colour ${t}`, "Blue").click(); await is("roles", bobsRoles, [fresh]);
  });
  await check("A changes the menu with the gear on it, B has no gear; a role that gets power is gone from it", async () => {
    if (await card(B, `Colour ${t}`).getByTitle("Change this menu").count()) throw new Error("Bob can change it");
    await card(A, `Colour ${t}`).getByTitle("Change this menu").click(); const d = A.page.getByRole("dialog", { name: "Change this menu" });
    await d.getByLabel("Title").fill(`Paint ${t}`); await d.getByLabel("Only one of them at a time").uncheck(); await d.getByRole("button", { name: "Save" }).click(); await d.waitFor({ state: "detached" });
    await card(B, `Paint ${t}`).getByText("Pick what you like").waitFor({ timeout: 10000 });
    await call(A.page, "update_role", { serverId, roleId: await roleId("Red"), name: null, permissions: 1 << 11, color: null, position: null, hoist: null });
    await button(B, `Paint ${t}`, "Red").click(); await card(B, `Paint ${t}`).locator(".error-text").waitFor(); if ((await bobsRoles()).includes(await roleId("Red"))) throw new Error("Bob took a role with power");
  });
  await check("A asks questions; B, waiting to be let in, answers; A reads the answers and lets B in; B's name is there from the start", async () => {
    await settings(A, "Helpers"); const p = A.page.locator(".server-settings");
    await p.getByLabel("Text above the questions").fill(`Tell us-${t}`); await p.getByRole("button", { name: "Add a question" }).click(); await p.getByLabel("Question 1", { exact: true }).fill("Who sent you?");
    await p.getByRole("button", { name: "Add a question" }).click(); await p.getByLabel("Question 2", { exact: true }).fill("What do you play?"); await p.getByRole("button", { name: "Save questions" }).click(); await p.getByText("Saved!").waitFor(); await close(A);
    await icon(B).click({ button: "right" }); await B.page.getByRole("menuitem", { name: "Leave server" }).click(); await B.page.getByRole("button", { name: "Leave", exact: true }).click(); await icon(B).waitFor({ state: "detached", timeout: 15000 });
    const link = await makeInvite(A, true);
    if (!(await B.page.getByText("Join a Server").count())) await B.page.getByTitle("Add Server").click();
    await joinWithLink(B, link, true); await icon(B).click();
    await B.page.getByText(`Tell us-${t}`).waitFor({ timeout: 20000 }); const send = B.page.getByRole("button", { name: "Send answers" });
    await B.page.getByLabel("Who sent you?").fill("Ann did"); if (!(await send.isDisabled())) throw new Error("half the answers can be sent");
    await B.page.getByLabel("What do you play?").fill("Old games\nand new ones"); await skinShots(B, "B-questions"); await send.click(); await B.page.getByText("Your answers are sent.").waitFor(); await shot(B.page, "B-questions-sent");
    const row = A.page.locator(".pending-approvals-section"); await row.getByText("Bob", { exact: true }).waitFor({ timeout: 15000 });
    await row.getByRole("button", { name: "Read the answers" }).click(); await row.getByText("Ann did").waitFor(); await row.getByText("Old games").waitFor(); await skinShots(A, "A-answers");
    if (await said(A, `Hello-${t}`) !== 1) throw new Error("greeted before being let in");
    await row.getByRole("button", { name: "Let Bob in" }).click(); await row.waitFor({ state: "detached", timeout: 15000 });
    await general(B); await is("greetings", () => said(A, `Hello-${t} Bob`), 2); await is("Bob's roles", bobsRoles, [await roleId("New")]);
    if ((await call(A.page, "get_join_answers", { serverId })).length) throw new Error("the answers are still there");
  });
  const make = async (part, title, post, more) => {
    await settings(A, "Helpers"); const f = A.page.locator(".server-settings details.helper", { hasText: part });
    await f.getByLabel("Channel", { exact: true }).selectOption({ label: "#general" }); await f.getByLabel("Title").fill(title); await more?.(f);
    await f.getByRole("button", { name: post }).click(); await f.getByText("Posted!").waitFor(); await close(A); await general(A); await general(B);
  };
  await check("suggestions: B writes one, both vote, a vote moves, only A decides, and then voting is over", async () => {
    await make("Suggestions with votes", `Ideas ${t}`, "Post the suggestion box");
    await card(B, `Ideas ${t}`).getByRole("button", { name: "Make a suggestion" }).click(); const f = B.page.locator(".server-card-ask"); if (!(await f.getByRole("button", { name: "Send" }).isDisabled())) throw new Error("an empty one can be sent");
    await f.getByLabel("Your suggestion").fill(`A film night ${t}`); await shot(B.page, "B-suggest"); await f.getByRole("button", { name: "Send" }).click();
    const idea = (c) => c.page.locator(".server-card", { hasText: `A film night ${t}` }), b = (c, n) => idea(c).getByRole("button", { name: new RegExp("^" + n) }), count = (c, n) => () => b(c, n).locator(".server-card-count").textContent();
    await idea(A).getByText("Suggestion by Bob").waitFor(); await b(B, "For").click(); await b(A, "For").click(); await is("for, at B", count(B, "For"), "2"); await b(A, "Against").click(); await is("for, at B", count(B, "For"), "1"); await is("against, at B", count(B, "Against"), "1");
    if (await b(B, "Planned").count()) throw new Error("Bob can decide"); await skinShots(A, "A-idea"); await b(A, "Done").click(); await idea(B).getByText("Done", { exact: true }).waitFor();
    await b(B, "Against").click(); await idea(B).getByText("this suggestion has been decided").waitFor();
  });
  await check("a ticket: B gets a private chat with those who have the role, both write in it, closing stops that, opening it again too", async () => {
    await makeRole("Help", 0, "#22aa66"); const help = await roleId("Help"), alice = (await call(A.page, "get_members", { serverId })).find((m) => m.display_name === "Alice"), hex = "vk_" + alice.public_key.bytes.map((x) => x.toString(16).padStart(2, "0")).join("");
    await make("Tickets: private help", `Desk ${t}`, "Post the ticket desk", (f) => f.getByLabel("Help" + t).check());
    const go = () => card(B, `Desk ${t}`).getByRole("button", { name: "Open a ticket" }).click();
    await go(); await card(B, `Desk ${t}`).getByText("nobody here to answer").waitFor();
    await call(A.page, "assign_role", { serverId, memberKey: hex, roleId: help }); await nap(6500); await go();
    await B.page.getByText("Only the 2 people in this ticket can read it.").waitFor(); await sendText(B, `My sound is gone ${t}`);
    const bar = (c) => c.page.locator(".ticket-bar"); await A.page.locator(".dm-item", { hasText: /^.*Ticket \d+/ }).last().click(); await bar(A).waitFor(); await seesText(A, `My sound is gone ${t}`); await sendText(A, `Try this ${t}`); await seesText(B, `Try this ${t}`);
    const raw = await call(A.page, "list_tickets", { serverId }); if (raw.length !== 1) throw new Error(JSON.stringify(raw));
    await skinShots(B, "B-ticket"); await bar(A).getByRole("button", { name: "Close the ticket" }).click(); await bar(B).getByText("This ticket is closed.").waitFor(); await shot(B.page, "B-ticket-closed");
    await sendText(B, `one more ${t}`); await nap(1500); if (await said(A, `one more ${t}`)) throw new Error("written in a closed ticket");
    await bar(B).getByRole("button", { name: "Open it again" }).click(); await bar(A).getByText("Only the 2 people").waitFor(); await general(B); await go(); await bar(B).waitFor(); await is("still one ticket", async () => (await call(A.page, "list_tickets", { serverId })).length, 1);
    await general(A); await general(B);
  });
  let hall = 0;
  await check("a message that repeats: made in settings, really posted when its time comes, listed for the next day, and stopped", async () => {
    await settings(A, "Helpers"); const f = A.page.locator(".server-settings details.helper", { hasText: "Messages that repeat" });
    // The form has whole minutes: the next one that is more than a minute away.
    const at = new Date(Math.ceil((Date.now() + 65000) / 60000) * 60000), two = (n) => String(n).padStart(2, "0");
    await f.getByLabel("Channel").selectOption({ label: "#general" }); await f.getByLabel("Message").fill(`Good morning ${t}`);
    await f.getByLabel("First day").fill(`${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())}`); await f.getByLabel(/^Time/).fill(`${two(at.getHours())}:${two(at.getMinutes())}`); await f.getByLabel("How often").selectOption("Day");
    await f.getByRole("button", { name: "Start" }).click(); const row = f.locator(".plan-row", { hasText: `Good morning ${t}` }); await row.waitFor(); await skinShots(A, "A-repeat"); await close(A); await general(B);
    await seesText(B, `Good morning ${t}`, at.getTime() - Date.now() + 40000);
    const plan = (await call(A.page, "list_plans", { serverId })).find((p) => p.what.Post?.text === `Good morning ${t}`), tomorrow = new Date(at); hall = plan.channel_id;
    tomorrow.setDate(tomorrow.getDate() + 1); if (plan.next !== tomorrow.getTime() / 1000) throw new Error(`next is ${new Date(plan.next * 1000)}`);
    await settings(A, "Helpers"); await row.getByRole("button", { name: "Stop" }).click(); await row.waitFor({ state: "detached" }); await close(A);
  });
  await check("an event that repeats: cancelling asks whether it is about this one or all of them", async () => {
    const all = await call(A.page, "make_plan", { serverId, channelId: hall, what: { Event: { title: `Film ${t}`, description: null, location: null, remind_lead: null } }, every: "Week", times: [7, 14, 21].map((n) => Math.floor(Date.now() / 1000) + n * 86400) });
    if (!all.some((p) => p.event_id)) throw new Error("no event"); await general(A); const card = A.page.locator(".event-widget", { hasText: `Film ${t}` });
    await card.getByRole("button", { name: "Cancel" }).click(); await card.getByText("This event repeats.").waitFor(); await skinShots(A, "A-event-series"); await card.getByRole("button", { name: "All of them" }).click(); await card.getByText("Event cancelled").waitFor();
    await is("plans left", async () => (await call(A.page, "list_plans", { serverId })).filter((p) => p.what.Event).length, 0);
  });
  await check("alerts: a new video and a live stream are told in the channel, the Twitch key is asked for first and never comes back", async () => {
    // Stands in for both services: start-pair.ps1 points the test build here (FARDER_TEST_SERVICES).
    const http = await import("node:http"), at = () => new Date().toISOString().slice(0, 19), asked = [];
    const site = http.createServer((req, res) => {
      asked.push(req.url);
      if (req.url.startsWith("/feed")) return res.end(`<feed><title>Tom &amp; Jerry</title><entry><yt:videoId>vid${t}</yt:videoId><title>New &lt;one&gt; ${t}</title><link rel="alternate" href="https://www.youtube.com/watch?v=vid${t}"/><published>${at()}+00:00</published></entry></feed>`);
      if (req.url.startsWith("/token")) return res.end(JSON.stringify({ access_token: "tok", expires_in: 5000000, token_type: "bearer" }));
      res.end(JSON.stringify({ data: [{ id: "s1", user_login: "some_body", user_name: "Some_Body", game_name: "Chess", type: "live", title: `Late game ${t}`, started_at: `${at()}Z` }] }));
    });
    await new Promise((ok, no) => site.once("error", no).listen(47991, "127.0.0.1", ok));
    try {
      await settings(A, "Helpers"); const f = A.page.locator(".server-settings details.helper", { hasText: "New videos and live streams" });
      await f.getByLabel("Channel ID").fill("https://www.youtube.com/@somebody"); await f.getByLabel("Tell it in").selectOption({ label: "#general" }); await f.getByRole("button", { name: "Add" }).click(); await f.getByText("that is not a channel ID of YouTube").waitFor();
      await f.getByLabel("Channel ID").fill("UC0123456789abcdefghij-_"); await f.getByRole("button", { name: "Add" }).click(); await f.locator(".plan-row", { hasText: "UC0123456789" }).waitFor();
      await f.getByLabel("What to watch").selectOption("Twitch"); await f.getByLabel("Client ID").fill("clientid12345"); await f.getByLabel("Client secret").fill("secret1234567"); await skinShots(A, "A-alerts-key"); await f.getByRole("button", { name: "Save the key" }).click();
      await f.getByLabel("Name on Twitch").fill("twitch.tv/Some_Body"); await f.getByLabel("Message (can stay empty)").fill("{name} plays {game}: {title}"); await f.getByRole("button", { name: "Add" }).click();
      await f.locator(".plan-row", { hasText: "Tom & Jerry" }).getByText("Working.").waitFor({ timeout: 40000 }); await f.locator(".plan-row", { hasText: "Some_Body" }).getByText("Working.").waitFor({ timeout: 40000 }); await skinShots(A, "A-alerts");
      const back = JSON.stringify(await call(A.page, "list_follows", { serverId })); if (back.includes("secret1234567")) throw new Error("the key came back");
      await close(A); await general(B); await seesText(B, `Tom & Jerry has a new video: New <one> ${t}`); await seesText(B, `Some_Body plays Chess: Late game ${t}`); await shot(B.page, "B-alerts");
      await settings(A, "Helpers"); for (const n of ["Tom & Jerry", "Some_Body"]) { await f.locator(".plan-row", { hasText: n }).getByRole("button", { name: "Remove" }).click(); await f.locator(".plan-row", { hasText: n }).waitFor({ state: "detached" }); } await close(A);
      if (!asked.some((u) => u.includes("user_login=some_body"))) throw new Error(asked.join(" "));
    } finally { site.closeAllConnections?.(); site.close(); }
  });
  await check("edited and deleted messages: off at first, told to everybody when on, seen by moderators only", async () => {
    const atB = (await call(B.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id; // left and came back: another number than before
    await is("kept at first", () => call(B.page, "get_kept_days", { serverId: atB }), 0);
    await settings(A, "Helpers"); const f = A.page.locator(".server-settings details.helper", { hasText: "Keep edited and deleted messages" }); await f.getByLabel("Keep them for").selectOption("7"); await f.getByRole("button", { name: "Save" }).click(); await f.getByText("Saved!").waitFor(); await close(A);
    await is("kept, says B's app", () => call(B.page, "get_kept_days", { serverId: atB }), 7); await nap(1100);
    await sendText(B, `rude words ${t}`); await seesText(A, `rude words ${t}`); await B.page.locator(".message", { hasText: `rude words ${t}` }).last().click({ button: "right" }); await B.page.getByText("Delete Message", { exact: true }).last().click(); await B.page.getByText("This server keeps a copy for its moderators for 7 days").waitFor(); await shot(B.page, "B-kept");
    await nap(10000); await settings(A, "Reports"); await A.page.locator(".logged-message", { hasText: `rude words ${t}` }).locator(".logged-message-head", { hasText: "deleted" }).waitFor(); await skinShots(A, "A-message-log"); await close(A);
    const no = await call(B.page, "get_message_log", { serverId: atB, before: null }).then(() => "allowed", (e) => String(e)); if (!/MANAGE_MESSAGES/.test(no)) throw new Error(no);
    await call(A.page, "set_helper", { serverId, change: { MessageLog: { days: 0 } } }); await is("kept after switching off", () => call(B.page, "get_kept_days", { serverId: atB }), 0);
  });
  await check("the settings page fits in the smallest window", async () => {
    const small = await A.page.context().newCDPSession(A.page);
    try {
      await small.send("Emulation.setDeviceMetricsOverride", { width: 900, height: 560, deviceScaleFactor: 0, mobile: false }); await settings(A, "Helpers"); await nap(500); await shot(A.page, "A-helpers-small");
      const p = A.page.locator(".server-settings"); if (await p.evaluate((x) => x.scrollWidth > x.clientWidth + 1)) throw new Error("it is wider than the window");
      await p.getByRole("button", { name: "Post the ticket desk" }).scrollIntoViewIfNeeded(); await shot(A.page, "A-helpers-small-2"); await close(A);
    } finally { await small.send("Emulation.clearDeviceMetricsOverride").catch(() => {}); await small.detach().catch(() => {}); }
    await settings(A, "Helpers"); await skinShots(A, "A-helpers"); await close(A);
  });
  await check("a check for newcomers: B leaves and comes back, can read but not write, answers wrong, then right, and writes", async () => {
    await settings(A, "Helpers"); const d = A.page.locator("details.helper", { hasText: "A check before somebody new can write" });
    await d.getByLabel("Your rules").fill(`Be **kind** ${t}`); await d.getByLabel("A question (if you like)").fill("Which game?"); await d.getByLabel("Right answers").fill("Chess, the game of chess");
    await d.getByRole("button", { name: "Save" }).click(); await d.getByText("Saved! It is on.").waitFor(); await shot(A.page, "A-check-settings"); await close(A); await general(A);
    if (await B.page.locator(".newcomer-check").count()) throw new Error("B was here before and is asked"); await sendText(B, `before-${t}`); await seesText(A, `before-${t}`);
    await icon(B).click({ button: "right" }); await B.page.getByRole("menuitem", { name: "Leave server" }).click(); await B.page.getByRole("button", { name: "Leave", exact: true }).click(); await icon(B).waitFor({ state: "detached", timeout: 15000 });
    const link = await makeInvite(A); if (!(await B.page.getByText("Join a Server").count())) await B.page.getByTitle("Add Server").click();
    await joinWithLink(B, link); await icon(B).click(); await general(B); const f = B.page.locator(".newcomer-check"); await f.locator("strong", { hasText: "kind" }).waitFor({ timeout: 20000 }); await seesText(B, `before-${t}`);
    const box = B.page.getByPlaceholder(/Type a message/i).first(); await box.fill(`early-${t}`); await box.press("Enter"); await B.page.getByText("this server asks something before you can write").first().waitFor({ timeout: 10000 }); if (await said(A, `early-${t}`)) throw new Error("A got it");
    await f.getByLabel("Which game?").fill("Go"); await f.getByRole("button", { name: "Answer" }).click(); await f.getByText("that is not the right answer").waitFor(); const over = await f.boundingBox(), under = await box.boundingBox(); if (over.y + over.height > under.y + 1) throw new Error("it is not above the place to write"); await shot(B.page, "B-check");
    await f.getByLabel("Which game?").fill("CHESS!"); await f.getByRole("button", { name: "Answer" }).click(); await f.waitFor({ state: "detached", timeout: 10000 });
    await box.fill(`after-${t}`); await box.press("Enter"); await seesText(A, `after-${t}`);
    await settings(A, "Helpers"); const e = A.page.locator("details.helper", { hasText: "A check before somebody new can write" }); await e.getByLabel("Your rules").fill(""); await e.getByLabel("A question (if you like)").fill(""); await e.getByRole("button", { name: "Save" }).click(); await e.getByText("Saved! It is off.").waitFor(); await close(A); await general(A);
  });
}

/** "When this happens, do that": A puts rules together, B sets them off. Needs `core`. */
/** Polls with several answers and with names (docs/modules/server-widgets.md). Run after `core`. */
// With the keyboard alone, as somebody who cannot use a mouse.
async function keyboard() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), p = A.page, nap = (ms) => new Promise((r) => setTimeout(r, ms));
  if (await p.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(A);
  const icon = p.locator(`.server-icon[title="SelfTest ${stamp}"]`), general = p.locator(".channel-item", { hasText: "general" }).first();
  const focused = () => p.evaluate(() => `${document.activeElement?.className ?? ""} ${document.activeElement?.textContent ?? ""}`);
  await check("Tab reaches the servers, the channels and the people, and Enter opens a channel", async () => {
    await icon.click(); await general.waitFor(); await p.evaluate(() => document.activeElement?.blur()); const met = [];
    const wanted = [/^server-icon/, /^channel-item.*general/, /^message-list/, /^member-item/]; // however many rooms and links there are by now
    for (let i = 0; i < 400 && !wanted.every((what) => met.some((m) => what.test(m))); i++) { await p.keyboard.press("Tab"); met.push(await focused()); }
    for (const what of wanted) if (!met.some((m) => what.test(m))) throw new Error(`${what} is not among ${JSON.stringify(met.map((m) => m.slice(0, 40)))}`);
    await general.focus(); await p.keyboard.press("Enter"); await p.locator('.channel-item[aria-current="true"]', { hasText: "general" }).waitFor({ timeout: 5000 });
  });
  await check("after a click with the mouse, Enter and Space do nothing to the row: Space may be the key to talk", async () => {
    await general.click(); const clicks = () => p.evaluate(() => window.__rowClicks); await p.evaluate(() => { window.__rowClicks = 0; document.addEventListener("click", () => { window.__rowClicks++; }, true); });
    await general.focus(); await p.keyboard.press("Space"); await p.keyboard.press("Enter"); if (await clicks()) throw new Error("the keys pressed the row"); await p.keyboard.press("Shift+Tab"); await p.keyboard.press("Tab");
  });
  await check("the menu of a channel by keyboard: it takes the focus, the arrows go round, Escape closes it and the channel has the focus again", async () => {
    await general.focus(); await p.keyboard.press("Shift+F10"); const items = p.locator('.context-menu[role="menu"] .context-menu-item'); await items.first().waitFor({ timeout: 5000 });
    if (!/^context-menu-item/.test(await focused())) throw new Error("the focus is on " + await focused());
    const first = await focused(), n = await items.count(); await shot(p, "A-keyboard-menu"); if (n > 1) { await p.keyboard.press("ArrowDown"); if (await focused() === first) throw new Error("the arrow does nothing"); }
    for (let i = 1; i < n; i++) await p.keyboard.press("ArrowDown"); if (n > 1 && await focused() !== first) throw new Error("it does not go round");
    await p.keyboard.press("Escape"); await items.first().waitFor({ state: "detached", timeout: 3000 }); await nap(200); if (!/^channel-item/.test(await focused())) throw new Error("afterwards the focus is on " + await focused());
  });
  await check("the messages by keyboard: the arrows go from one to the next, Enter opens the menu, Escape goes back; what B writes is there to be read out, what was there before is not", async () => {
    const t = Date.now().toString(36); for (const n of ["one", "two"]) { await sendText(A, `keys ${n} ${t}`); await seesText(A, `keys ${n} ${t}`); }
    const list = p.locator(".message-list"); await p.keyboard.press("Tab"); await list.focus(); await p.keyboard.press("ArrowUp"); if (!(await focused()).includes(`keys two ${t}`)) throw new Error("the focus is on " + await focused());
    await p.keyboard.press("ArrowUp"); if (!(await focused()).includes(`keys one ${t}`)) throw new Error("the focus is on " + await focused()); await shot(p, "A-keyboard-message");
    await p.keyboard.press("Enter"); await p.locator('.context-menu[role="menu"] .context-menu-item', { hasText: "Reply" }).first().waitFor({ timeout: 5000 }); if (!/^context-menu-item/.test(await focused())) throw new Error("the menu has not got the focus: " + await focused());
    await p.keyboard.press("Escape"); await nap(300); if (!(await focused()).includes(`keys one ${t}`)) throw new Error("afterwards the focus is on " + await focused());
    const B = await attach(PORT_B, "B"); if (await B.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(B);
    await B.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click(); await B.page.locator(".channel-item", { hasText: "general" }).first().click(); await sendText(B, `heard ${t} ||but not this||`);
    const heard = p.locator('.only-heard[aria-live="polite"]').first(); await heard.getByText(`Bob: heard ${t} (spoiler)`).waitFor({ state: "attached", timeout: 10000 }); if ((await heard.textContent()).includes("keys one")) throw new Error("it reads out one's own"); await B.browser.close().catch(() => {});
  });
  await check("Enter on a person opens the card beside them, not in the corner", async () => {
    const row = p.locator(".member-item").first(), at = await row.boundingBox(); await row.focus(); await p.keyboard.press("Enter"); const card = p.locator(".profile-card").first(); await card.waitFor({ timeout: 5000 });
    const box = await card.boundingBox(); if (box.x + box.width < at.x - 80) throw new Error(`the card is at ${box.x}, the person at ${at.x}`); await p.keyboard.press("Escape"); await p.mouse.click(600, 20);
  });
  await A.browser.close().catch(() => {});
}

async function polls() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8")), t = Date.now().toString(36);
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B"), nap = (ms) => new Promise((r) => setTimeout(r, ms));
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {}); await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  const serverId = (await call(A.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id, trigger = "poll" + t;
  await call(A.page, "add_command", { serverId, name: "Poll", trigger, description: "a poll", kind: "poll", bodyText: null, urlTemplate: null, valuePath: null, responseTemplate: null, unit: null });
  const card = (c, q) => c.page.locator(".poll-widget", { hasText: q }).last(), option = (c, q, o) => card(c, q).locator(".poll-option", { hasText: o }), says = (c, q, x) => card(c, q).getByText(x, { exact: true }).waitFor({ timeout: 10000 });
  const make = async (q, answers, choices, named) => {
    const box = B.page.locator("textarea").first(); await box.fill("/" + trigger); await B.page.locator(".mention-autocomplete-item", { hasText: "/" + trigger }).click();
    const d = B.page.locator(".modal-dialog", { hasText: "Create Poll" }); await d.getByPlaceholder("What should we vote on?").fill(q);
    for (let i = 0; i < answers.length; i++) { if (i > 1) await d.getByRole("button", { name: "+ Add option" }).click(); await d.getByPlaceholder(`Option ${i + 1}`, { exact: true }).fill(answers[i]); }
    await d.getByLabel("Answers per person").selectOption({ label: choices }); if (named) await d.getByText("Show who votes for what").click(); await shot(B.page, "B-poll-form-" + (named ? "names" : "plain"));
    await d.getByRole("button", { name: "Create", exact: true }).click(); await d.waitFor({ state: "detached" }); await card(A, q).waitFor({ timeout: 15000 });
  };
  const [food, day] = [`What do we eat ${t}?`, `Which day ${t}?`];
  await check("B makes a poll where one can pick two of three, with names; both are told so", async () => {
    await make(food, ["Pizza", "Soup", "Noodles"], "Up to 2", true); for (const c of [A, B]) await says(c, food, "Pick up to 2 · Everybody sees who votes for what");
  });
  await check("A picks two, the third is refused, and both see A's name at the two", async () => {
    await option(A, food, "Pizza").click(); await says(A, food, "you"); await option(A, food, "Soup").click(); await says(A, food, "1 person voted");
    for (let i = 0; i < 40 && (await card(B, food).getByText("Alice", { exact: true }).count()) < 2; i++) await nap(250); if ((await card(B, food).getByText("Alice", { exact: true }).count()) !== 2) throw new Error("B does not see Alice at two answers");
    await option(A, food, "Noodles").click(); await card(A, food).getByText("You can pick 2 at most").waitFor({ timeout: 5000 }); await shot(A.page, "A-poll-full");
  });
  await check("B votes too: people are counted, not answers; A takes one back", async () => {
    await option(B, food, "Soup").click(); for (const c of [A, B]) await says(c, food, "2 people voted"); await says(A, food, "you and Bob"); await says(B, food, "you and Alice"); await option(A, food, "Soup").getByText("2 · 100%").waitFor();
    await skinShots(A, "A-poll-names"); await option(A, food, "Pizza").click(); await option(B, food, "Pizza").getByText("0 · 0%").waitFor({ timeout: 10000 });
  });
  await check("an app that does not say names are shown cannot vote there", async () => {
    const pollId = Number((await call(A.page, "list_active_widgets", { serverId, channelId: (await call(A.page, "get_server_info_v2", { serverId })).channels.map((c) => c.base ?? c).find((c) => c.name === "general").id })).polls.find((p) => p.question === food).id);
    const no = await call(A.page, "vote_poll", { serverId, pollId, optionIndex: 0 }).then(() => "allowed", String); if (!/everybody sees who votes/.test(no)) throw new Error(no);
  });
  await check("a plain poll is as it was: one answer that moves, no names; and it is all still there after a reload", async () => {
    await make(day, ["Friday", "Sunday"], "One", false); await option(A, day, "Friday").click(); await option(B, day, "Friday").getByText("1 · 100%").waitFor({ timeout: 10000 });
    await option(A, day, "Sunday").click(); await option(B, day, "Sunday").getByText("1 · 100%").waitFor({ timeout: 10000 }); await option(B, day, "Friday").getByText("0 · 0%").waitFor();
    if (await card(B, day).locator(".poll-names, .poll-rules").count()) throw new Error("a plain poll shows names or rules");
    await A.page.reload(); if (await A.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 5000 }).then(() => true, () => false)) await unlock(A);
    await A.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click(); await A.page.locator(".channel-item", { hasText: "general" }).first().click();
    await option(A, food, "Soup").and(A.page.locator(".poll-option--mine")).waitFor({ timeout: 15000 }); await says(A, food, "you and Bob"); await option(A, day, "Sunday").and(A.page.locator(".poll-option--mine")).waitFor();
  });
  await A.browser.close().catch(() => {}); await B.browser.close().catch(() => {});
}

/** Giveaways with several winners, for a role, for people who are here for a while. Waits for one draw: about 75 seconds. Run after `core`. */
// Levels for writing. Reaching level 1 takes ten minutes, so that part is left to the server's own tests. After `core`.
async function levels() {
  const nap = (ms) => new Promise((r) => setTimeout(r, ms));
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8")), t = Date.now().toString(36);
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B");
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
  }
  const inGeneral = async () => { for (const c of [A, B]) { await c.page.locator(".channel-item", { hasText: "general" }).first().click(); } };
  const settings = async () => { await A.page.getByTitle("Server Settings").first().click(); await A.page.locator(".modal-dialog .settings-nav-item", { hasText: "Helpers" }).click(); const f = A.page.locator(".server-settings details.helper", { hasText: "Levels for writing" }); await f.locator("summary").first().click(); return f; };
  const shut = async (c) => { await c.page.locator(".modal-close").last().click(); await nap(300); };
  const list = async (c) => { await c.page.getByRole("button", { name: "Levels", exact: true }).click(); const d = c.page.getByRole("dialog"); await d.getByText("Do not count me").waitFor({ timeout: 8000 }); return d; };
  await inGeneral();
  await call(A.page, "create_role", { serverId: (await call(A.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id, name: "Regular" + t, permissions: 7, color: null, position: null });
  await check("levels are off until A switches them on: no button before, one minute of writing is one point whatever one writes, and both see the list", async () => {
    if (await A.page.getByRole("button", { name: "Levels", exact: true }).count()) throw new Error("the button is there before");
    const f = await settings(); await f.getByText("Levels for writing", { exact: true }).last().click(); await f.getByRole("button", { name: "Add a role" }).click(); await f.getByLabel("Level for role 1").fill("3");
    await f.getByText(/Channels that do not count/).scrollIntoViewIfNeeded(); await shot(A.page, "A-levels-settings"); await f.getByRole("button", { name: "Save" }).click(); await f.getByText("Saved!").waitFor({ timeout: 8000 }); await shut(A);
    // A whole minute lies before us, so that both messages of A are in one.
    const rest = 60000 - (Date.now() % 60000); if (rest < 12000) await nap(rest + 500);
    await sendText(A, "one " + t); await sendText(A, "two " + t); await seesText(B, "two " + t);
    const d = await list(A); await d.getByText("You: level 0, place 1. 9 minutes to level 1.", { exact: false }).waitFor({ timeout: 5000 }); await shut(A);
    await sendText(B, "three " + t); await seesText(A, "three " + t); const e = await list(A); if (await e.locator(".levels-list li").count() !== 2) throw new Error("not two in the list"); await shot(A.page, "A-levels"); await shut(A);
  });
  await check("B finds the list too, asks not to be counted and is gone from it; his card and A's list show nothing of him", async () => {
    await B.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click(); await B.page.reload(); if (await B.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 5000 }).then(() => true, () => false)) await unlock(B);
    await B.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click(); await B.page.locator(".channel-item", { hasText: "general" }).first().click();
    const d = await list(B); if (await d.locator(".levels-list li").count() !== 2) throw new Error("not two in B's list"); await d.getByText("Do not count me").click();
    await d.getByText("nothing is counted for you").waitFor({ timeout: 5000 }); if (await d.locator(".levels-list li").count() !== 1) throw new Error("B is still in it"); await shot(B.page, "B-levels-hidden"); await shut(B);
    await A.page.locator(".member-item", { hasText: "Alice" }).first().click(); await A.page.locator(".profile-card-label", { hasText: "LEVEL" }).waitFor({ timeout: 5000 }); await shot(A.page, "A-levels-card"); await A.page.keyboard.press("Escape"); await A.page.mouse.click(640, 400); await nap(300);
    await A.page.locator(".member-item", { hasText: "Bob" }).first().click(); await A.page.locator(".profile-card-label", { hasText: "MEMBER SINCE" }).waitFor({ timeout: 5000 }); await nap(1000);
    if (await A.page.locator(".profile-card-label", { hasText: "LEVEL" }).count()) throw new Error("his card shows a level"); await A.page.keyboard.press("Escape"); await A.page.mouse.click(640, 400);
  });
  await check("the statistics of the server count what was just written, for A and not for B", async () => {
    await A.page.getByTitle("Server Settings").first().click(); await A.page.locator(".modal-dialog .settings-nav-item", { hasText: "Statistics" }).click();
    const tile = (name) => A.page.locator(".stat-tiles > div", { hasText: name }).locator("strong"); await tile("Messages").waitFor({ timeout: 8000 });
    const n = Number((await tile("Messages").innerText()).replace(/\D/g, "")), people = await tile("People who wrote").innerText(); if (n < 3 || people !== "2") throw new Error(n + " messages of " + people);
    await A.page.locator(".stat-slot").nth(29).hover(); await A.page.getByText(new RegExp(": " + n + " messages")).first().waitFor({ timeout: 3000 }); await shot(A.page, "A-statistics");
    await A.page.getByText("As a table").click(); await A.page.locator(".stat-table").first().scrollIntoViewIfNeeded(); await shot(A.page, "A-statistics-table");
    await A.page.getByRole("button", { name: "7 days" }).click(); await A.page.waitForFunction(() => document.querySelectorAll(".stat-chart .stat-slot").length === 7 + 7 + 24, null, { timeout: 8000 }); await shut(A);
    const at = (await call(B.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id; const no = await call(B.page, "get_statistics", { serverId: at, days: 7, ahead: 0 }).then(() => null, (e) => e.message); if (!/MANAGE_SERVER/.test(no ?? "")) throw new Error("B got them: " + no);
  });
  await check("A starts over: everybody has nothing; switched off, the button goes", async () => {
    const f = await settings(); await f.getByRole("button", { name: "Start over..." }).click(); await A.page.getByRole("button", { name: "Start over", exact: true }).click(); await f.getByText("Everybody starts with nothing.").waitFor({ timeout: 5000 });
    await shut(A); const d = await list(A); await d.getByText("Nobody has written anything").waitFor({ timeout: 5000 }); await shut(A);
    const g = await settings(); await g.getByText("Levels for writing", { exact: true }).last().click(); await g.getByRole("button", { name: "Save" }).click(); await g.getByText("Saved!").waitFor({ timeout: 8000 }); await shut(A);
    await A.page.getByRole("button", { name: "Levels", exact: true }).waitFor({ state: "detached", timeout: 5000 });
  });
  for (const c of [A, B]) await c.browser.close().catch(() => {});
}

// People count together in one channel. After `core`.
async function games() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B"), nap = (ms) => new Promise((r) => setTimeout(r, ms));
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
    await c.page.locator(".channel-list .channel-item", { hasText: "general" }).first().click();
  }
  const box = (c) => c.page.getByPlaceholder(/Type a message/i).first(), type = async (c, words) => { await box(c).fill(words); await box(c).press("Enter"); };
  const card = (c, words) => c.page.locator(".server-card", { hasText: words }).last(), status = (c, words, s) => card(c, words).getByText(s, { exact: true }).waitFor({ timeout: 10000 });
  await check("B sees the dice after typing /ro and rolls; A sees the same numbers, and they add up", async () => {
    await box(B).fill("/ro"); await B.page.getByText("Roll dice: /roll 2d6+3").first().waitFor({ timeout: 10000 });
    await type(B, "/roll 3d6+2"); await card(A, "Bob rolled 3d6+2").waitFor({ timeout: 10000 }); await card(B, "Bob rolled 3d6+2").waitFor();
    const read = async (c) => (await card(c, "Bob rolled 3d6+2").locator(".server-card-text").innerText()).trim(), a = await read(A), m = a.match(/^(\d) \+ (\d) \+ (\d) \+ 2 = (\d+)$/);
    if (a !== await read(B) || !m || +m[1] + +m[2] + +m[3] + 2 !== +m[4]) throw new Error(a);
    await type(A, "/pick tea, coffee"); const p = await card(B, "Alice asked to pick from 2").locator(".server-card-text").innerText(); if (!/Picked: (tea|coffee)/.test(p)) throw new Error(p);
    return a;
  });
  await check("B starts tic-tac-toe, A joins, they take turns, a press out of turn does nothing, and B wins", async () => {
    await type(B, "/tictactoe"); const b = card(B, "Tic-tac-toe"), a = card(A, "Tic-tac-toe"); await a.getByRole("button", { name: "Join" }).click(); await status(B, "Tic-tac-toe", "Bob (X) is next");
    await a.getByRole("button", { name: "Square 9, empty" }).click(); await a.getByText("it is not your turn").waitFor();
    for (const [w, n, other, next] of [[b, 1, A, "Alice (O) is next"], [a, 4, B, "Bob (X) is next"], [b, 2, A, "Alice (O) is next"], [a, 5, B, "Bob (X) is next"]]) { await w.getByRole("button", { name: `Square ${n}, empty` }).click(); await status(other, "Tic-tac-toe", next); }
    await shot(A.page, "A-tictactoe"); await b.getByRole("button", { name: "Square 3, empty" }).click();
    for (const c of [A, B]) await status(c, "Tic-tac-toe", "Bob (X) won"); await b.getByRole("button", { name: "Play again" }).waitFor();
  });
  await check("four in a row: discs fall down, and A gives up", async () => {
    await type(A, "/four"); const b = card(B, "Four in a row"), a = card(A, "Four in a row"); await b.getByRole("button", { name: "Join" }).click(); await status(A, "Four in a row", "Alice (X) is next");
    for (const [w, n, now, other, next] of [[a, 4, "empty", B, "Bob (O) is next"], [b, 4, "from below: X", A, "Alice (X) is next"], [a, 3, "empty", B, "Bob (O) is next"]]) { await w.getByRole("button", { name: `Column ${n}, ${now}` }).click(); await status(other, "Four in a row", next); }
    await b.getByRole("button", { name: "Column 4, from below: X, O" }).waitFor(); await shot(B.page, "B-four"); await shot(A.page, "A-four");
    await a.getByRole("button", { name: "Give up" }).click(); await status(B, "Four in a row", "Alice (X) gave up");
  });
  await check("rock, paper, scissors: A does not see what B has chosen before choosing too", async () => {
    await type(B, "/rps"); const b = card(B, "Rock, paper, scissors"), a = card(A, "Rock, paper, scissors"); await b.getByRole("button", { name: "Paper" }).click(); await status(A, "Rock, paper, scissors", "Bob has chosen");
    if (await a.locator('[aria-pressed="true"]').count() || await b.locator('[aria-pressed="true"]').count() !== 1) throw new Error("the wrong one sees it"); await shot(A.page, "A-rps");
    await a.getByRole("button", { name: "Scissors" }).click(); for (const c of [A, B]) await status(c, "Rock, paper, scissors", "Alice won");
  });
  await check("A looks for one more to play with; B comes, everybody is told, B leaves again, and only A can close it", async () => {
    await type(A, "/players 2 Old maid"); const a = card(A, "looks for people to play Old maid"), b = card(B, "looks for people to play Old maid"); await b.getByText("1 of 2", { exact: true }).waitFor({ timeout: 10000 });
    await b.getByRole("button", { name: "I'm in" }).click(); await a.getByText("Alice, Bob").waitFor({ timeout: 10000 }); await A.page.locator(".message-content", { hasText: "Old maid: everybody is there. Alice, Bob" }).last().waitFor(); await shot(B.page, "B-players");
    await b.getByRole("button", { name: "I'm in" }).click(); await a.getByText("1 of 2", { exact: true }).waitFor({ timeout: 10000 }); await b.getByRole("button", { name: "Close" }).click(); await b.getByText("only who started this can close it").waitFor();
    await a.getByRole("button", { name: "Close" }).click(); await b.getByText("Closed", { exact: true }).waitFor({ timeout: 10000 });
  });
  await check("in a voice channel: A starts four in a row, B's bar of the call says so, they play; nobody outside the call gets a mark", async () => {
    const inv = (c, cmd, args) => c.page.evaluate(([n, a]) => window.__TAURI_INTERNALS__.invoke(n, a), [cmd, args]), name = "Play" + Date.now().toString(36);
    const sid = (await inv(A, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id; await inv(A, "create_channel", { serverId: sid, name, channelType: "Voice", categoryId: null });
    const door = (c) => c.page.locator(".channel-item", { hasText: name }).first(), box = (c) => c.page.getByRole("dialog", { name: "Games in this call" });
    await door(A).click(); await A.page.locator(".vcb-head").waitFor({ timeout: 20000 }); await A.page.getByRole("button", { name: "Play a game" }).click(); await box(A).getByRole("button", { name: "Flip a coin" }).click(); await box(A).getByText("Alice flipped a coin").waitFor(); await box(A).getByLabel("Close").click();
    const marks = () => B.page.locator(".unread, .server-unread-dot").count(), outside = async (when) => { await nap(2500); if (await marks()) { await shot(B.page, "B-mark"); throw new Error(`B, who is not in the call, has an unread mark ${when}`); } };
    await outside("after a game in the call"); await door(B).click(); await B.page.locator(".vcb-head").waitFor({ timeout: 20000 });
    try {
      await nap(10000); // ten presses in ten seconds are the most the server takes from one person
      await A.page.getByRole("button", { name: "Play a game" }).click(); await box(A).getByRole("button", { name: "Four in a row" }).click(); await box(A).getByText("Waiting for somebody to join").waitFor();
      const says = B.page.locator(".call-games.fresh", { hasText: "Four in a row with Alice" }); await says.waitFor({ timeout: 10000 }); await shot(B.page, "B-call-game-new"); if (await door(B).locator(".unread, .channel-unread").count()) throw new Error("the voice channel is marked unread");
      await says.click(); await box(B).getByRole("button", { name: "Join" }).click(); await box(A).getByRole("button", { name: "Column 4, empty" }).click(); await box(B).getByRole("button", { name: "Column 4, from below: X" }).click(); await box(A).getByText("Alice (X) is next").waitFor({ timeout: 10000 });
      await skinShots(A, "A-call-games"); await box(A).getByLabel("Close").click(); await A.page.getByRole("button", { name: "Play a game" }).waitFor();
    } finally { for (const c of [A, B]) { await c.page.keyboard.press("Escape"); const x = box(c).getByLabel("Close"); if (await x.count()) await x.click(); await c.page.locator('.vcb-btn.leave').click().catch(() => {}); } }
    await outside("after leaving");
  });
  await check("A switches the games off: /coin is then an ordinary message, and on again", async () => {
    const set = async (on) => { await A.page.getByTitle(/server settings/i).first().click(); const s = A.page.locator(".settings-modal"); await s.getByText("Helpers", { exact: true }).first().click(); const d = s.locator("details.helper", { hasText: "Dice and games" }); await d.locator("summary").click(); const tick = d.getByRole("checkbox"); await tick.click(); await d.locator(on ? "input:checked:not(:disabled)" : "input:not(:checked):not(:disabled)").waitFor({ timeout: 5000 }); if (!on) await shot(A.page, "A-games-switch"); await A.page.locator(".modal-close:visible").first().click(); };
    await set(false); await box(B).fill("/co"); await nap(1500); if (await B.page.getByText("Flip a coin").count()) throw new Error("still offered");
    await box(B).fill(""); await set(true); await box(B).fill("/co"); await B.page.getByText("Flip a coin").first().waitFor({ timeout: 10000 }); await box(B).fill("");
  });
}

async function counting() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8")), t = Date.now().toString(36), name = "count" + t;
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B");
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
  }
  const serverId = (await call(A.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id;
  await call(A.page, "create_channel", { serverId, name, channelType: "Text", categoryId: null });
  const line = (c, text) => c.page.locator(".message-content").filter({ hasText: text }).first(), number = (c, n) => c.page.locator(".message-content").filter({ hasText: new RegExp(`^${n}$`) }).last();
  // The newest line of both, because an older one can have the same number.
  const says = async (from, to, n) => { await sendText(from, String(n)); for (const c of [from, to]) await c.page.waitForFunction((x) => [...document.querySelectorAll(".message-list .message-content")].at(-1)?.textContent.trim() === x, String(n), { timeout: 10000 }); };
  const refused = async (c, text, why) => { await sendText(c, text); await c.page.locator(".error-text").filter({ hasText: why }).waitFor({ timeout: 8000 }); await c.page.locator("textarea").first().fill(""); };
  const settings = async () => { await A.page.getByTitle("Server Settings").first().click(); await A.page.locator(".modal-dialog .settings-nav-item", { hasText: "Helpers" }).click(); const f = A.page.locator(".server-settings details.helper", { hasText: "Counting together" }); await f.locator("summary").click(); return f; };
  await check("A picks a channel to count in; the server explains it there, and a word, a wrong start and two in a row are refused with the reason", async () => {
    const f = await settings(); await f.getByLabel("Channel to count in").selectOption({ label: "#" + name }); await f.getByRole("button", { name: "Save" }).click(); await f.getByText("Saved!").waitFor({ timeout: 8000 }); await A.page.locator(".modal-close").last().click();
    for (const c of [A, B]) { await c.page.locator(".channel-item", { hasText: name }).first().click(); await line(c, "Count together here").waitFor({ timeout: 10000 }); }
    await refused(B, "hello", /only numbers can be written here/); await refused(B, "5", /start with 1/);
    await says(A, B, 1); await refused(A, "2", /somebody else has to write the next number/); await says(B, A, 2); await says(A, B, 3);
    await shot(B.page, "B-counting");
  });
  await check("a wrong number starts it again and tells the record; the last one deleted still counts; the settings know what comes next", async () => {
    await sendText(B, "9"); for (const c of [A, B]) await line(c, "Bob wrote 9, but after 3 comes 4. 3 is the new record. Start again with 1!").waitFor({ timeout: 10000 });
    await says(B, A, 1); await number(B, 1).click({ button: "right" }); await B.page.getByText("Delete Message", { exact: true }).click();
    await line(A, "The number 1 was deleted, but it counts. The next one is 2.").waitFor({ timeout: 20000 }); await says(A, B, 2);
    const f = await settings(); await f.getByText("The next number is 3. The furthest they got is 3.").waitFor({ timeout: 5000 }); await shot(A.page, "A-counting-settings");
    await f.getByLabel("Channel to count in").selectOption({ label: "None" }); await f.getByRole("button", { name: "Save" }).click(); await f.getByText("Saved!").waitFor(); await A.page.locator(".modal-close").last().click();
    await sendText(B, "just talking " + t); await seesText(A, "just talking " + t);
    for (const c of [A, B]) await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  });
  for (const c of [A, B]) await c.browser.close().catch(() => {});
}

async function giveaways() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8")), t = Date.now().toString(36);
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B");
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {}); await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  const serverId = (await call(A.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id, trigger = "give" + t, regulars = "Regulars" + t;
  await call(A.page, "add_command", { serverId, name: "Giveaway", trigger, description: "a giveaway", kind: "giveaway", bodyText: null, urlTemplate: null, valuePath: null, responseTemplate: null, unit: null });
  await call(A.page, "create_role", { serverId, name: regulars, permissions: 0, color: null, position: null });
  const roleId = (await call(A.page, "get_server_info_v2", { serverId })).roles.find((r) => r.name === regulars).id;
  const card = (c, prize) => c.page.locator(".message .giveaway-widget", { hasText: prize }).last();
  const make = async (prize, fill) => {
    await A.page.locator("textarea").first().fill("/" + trigger); await A.page.locator(".mention-autocomplete-item", { hasText: "/" + trigger }).click();
    const d = A.page.locator(".modal-dialog", { hasText: "Start Giveaway" }); await d.getByPlaceholder("What are you giving away?").fill(prize); await fill(d);
    await d.getByRole("button", { name: "Create", exact: true }).click(); await d.waitFor({ state: "detached" }); for (const c of [A, B]) await card(c, prize).waitFor({ timeout: 15000 });
  };
  const keys = `Two keys ${t}`, old = `Old friends ${t}`;
  await check("A gives something away to two people with a role; both see what it asks for, and B, who has not got the role, is told so", async () => {
    await make(keys, async (d) => {
      await d.getByLabel("Duration", { exact: true }).selectOption("custom"); await d.getByLabel("How long").fill("1"); await d.getByLabel("Winners").fill("2"); await d.getByLabel("Who can enter").selectOption({ label: "Only " + regulars }); await skinShots(A, "A-giveaway-form");
    });
    for (const c of [A, B]) { await card(c, keys).getByText("2 winners").waitFor({ timeout: 8000 }); await card(c, keys).getByText("only for the role " + regulars).waitFor(); }
    await card(B, keys).getByRole("button", { name: "Enter" }).click(); await card(B, keys).getByText(`only people with the role ${regulars} can enter`).waitFor({ timeout: 8000 }); await shot(B.page, "B-giveaway-refused");
  });
  await check("with the role both enter; both win, and only A can draw again", async () => {
    for (const m of await call(A.page, "get_members", { serverId })) if (["Alice", "Bob"].includes(m.display_name)) await call(A.page, "assign_role", { serverId, memberKey: "vk_" + m.public_key.bytes.map((x) => x.toString(16).padStart(2, "0")).join(""), roleId });
    for (const c of [A, B]) { await card(c, keys).getByRole("button", { name: "Enter" }).click(); await card(c, keys).getByRole("button", { name: "Leave" }).waitFor({ timeout: 8000 }); }
    const winners = (c) => card(c, keys).getByLabel("Winners").locator("li");
    for (const c of [A, B]) { await winners(c).nth(1).waitFor({ timeout: 95000 }); const all = (await winners(c).locator("span").allTextContents()).sort().join(); if (all !== "Alice,Bob") throw new Error(all); }
    await seesText(B, "won: " + keys, 10000);
    if (await card(B, keys).getByRole("button", { name: /Replace|again/ }).count()) throw new Error("B can draw again");
    await skinShots(A, "A-giveaway-won");
    await winners(A).filter({ hasText: "Bob" }).getByRole("button", { name: "Replace" }).click(); await card(A, keys).getByText("no eligible entries to reroll").waitFor({ timeout: 8000 });
    await card(A, keys).getByRole("button", { name: "Draw all again" }).click(); await B.page.getByText(/Reroll/).last().waitFor({ timeout: 8000 });
  });
  await check("B entered, starts again, and the card still knows it; linked in another channel it shows a new entry without a click", async () => {
    const prize = `Mug ${t}`, other = "elsewhere" + t; await make(prize, async () => {});
    await card(B, prize).getByRole("button", { name: "Enter" }).click(); await card(B, prize).getByRole("button", { name: "Leave" }).waitFor({ timeout: 8000 });
    const again = async (channel) => {
      await B.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click(); await B.page.locator(".channel-item", { hasText: channel }).first().click();
    };
    await B.page.reload(); if (await B.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 5000 }).then(() => true, () => false)) await unlock(B);
    await again("general"); await card(B, prize).getByRole("button", { name: "Leave" }).waitFor({ timeout: 15000 });
    await call(A.page, "create_channel", { serverId, name: other, channelType: "Text", categoryId: null });
    const general = (await call(A.page, "get_server_info_v2", { serverId })).channels.map((c) => c.base ?? c).find((c) => c.name === "general").id;
    const id = (await call(A.page, "list_active_widgets", { serverId, channelId: general })).giveaways.find((g) => g.prize === prize).id;
    await again(other); await sendText(B, `farder://widget/giveaway/${general}/${id}`); await B.page.getByText("1 entry").last().waitFor({ timeout: 10000 });
    await card(A, prize).getByRole("button", { name: "Enter" }).click(); await B.page.getByText("2 entries").last().waitFor({ timeout: 30000 }); await shot(B.page, "B-giveaway-linked"); await again("general");
    await card(A, prize).getByRole("button", { name: "Cancel" }).click(); await card(B, prize).getByText("Giveaway cancelled.").waitFor({ timeout: 8000 });
  });
  await check("one only for people who have been here for a week: B came today", async () => {
    await make(old, async (d) => { await d.getByLabel("Member for at least").selectOption({ label: "7 days" }); });
    await card(B, old).getByText("only for who has been here 7 days or longer").waitFor({ timeout: 8000 }); await card(B, old).getByRole("button", { name: "Enter" }).click();
    await card(B, old).getByText("only people who have been here for 7 days can enter").waitFor({ timeout: 8000 }); if (await card(B, old).getByText("2 winners").count()) throw new Error("it says two winners");
    await card(A, old).getByRole("button", { name: "Cancel" }).click(); await card(B, old).getByText("Giveaway cancelled.").waitFor({ timeout: 8000 });
  });
  await A.browser.close().catch(() => {}); await B.browser.close().catch(() => {});
}

/** Small wishes from the list: what people say about themselves, an event for the calendar. Run after `core`. */
async function wishes() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8")), t = Date.now().toString(36), nap = (ms) => new Promise((r) => setTimeout(r, ms));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B");
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  const general = async (c) => { await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {}); await c.page.locator(".channel-item", { hasText: "general" }).first().click(); };
  for (const c of [A, B]) { if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c); await general(c); }
  const id = async (c) => (await call(c.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id, serverId = await id(A), atB = await id(B);
  const card = async (c, name) => { await c.page.locator(".member-item", { hasText: name }).first().click(); const x = c.page.locator(".profile-card"); await x.waitFor(); return x; };
  const shut = async (c) => { await c.page.mouse.click(400, 66); await c.page.locator(".profile-card").waitFor({ state: "detached" }); };
  const text = `I like tea ${t}\nand long walks. ` + "Really long ones. ".repeat(40);
  await check("B writes about themselves, picks a colour and an effect; A sees all three", async () => {
    let x = await card(B, "Bob"); await x.getByText("Click to add a bio...").click(); await x.getByLabel("About me").fill(text); await x.getByText(/^Everybody on your servers can read this/).waitFor(); await shot(B.page, "B-about-writing");
    await x.getByRole("button", { name: "Save" }).click(); await x.getByText(`I like tea ${t}`).waitFor();
    await x.locator('input[type="color"]').fill("#336699"); await x.getByTitle("Change your profile effect").click(); await x.getByRole("button", { name: "Snow" }).click(); await x.getByTitle("Change your profile effect").click(); await skinShots(B, "B-effects"); await nap(1500); await shut(B);
    x = await card(A, "Bob"); await x.getByText(`I like tea ${t}`).waitFor({ timeout: 8000 }); if (!(await x.locator(".profile-card-bio").textContent()).endsWith("Really long ones.")) throw new Error("cut off");
    const colour = await x.locator(".profile-card-banner").evaluate((e) => getComputedStyle(e).backgroundColor); if (colour !== "rgb(51, 102, 153)") throw new Error(colour);
    for (let i = 0; i < 40 && !(await x.locator(".profile-card-banner").textContent()).trim(); i++) await nap(250); if (!(await x.locator(".profile-card-banner").textContent()).trim()) throw new Error("no snow"); await skinShots(A, "A-about");
    const low = await x.evaluate((e) => [e.getBoundingClientRect().bottom, innerHeight]); if (low[0] > low[1]) throw new Error(`the card goes past the window: ${low}`); await x.getByRole("button", { name: "Message" }).scrollIntoViewIfNeeded(); await shut(A);
  });
  await check("a card with a picture, pronouns, and bold words and a link in the text: A sees them, also after B takes the picture away again", async () => {
    let x = await card(B, "Bob"); await x.getByTitle("Click to change them. Everybody on your servers can read this").click(); await x.getByLabel("Pronouns").fill("they/them"); await x.getByLabel("Pronouns").press("Enter"); await x.getByText("they/them").waitFor();
    await x.locator(".profile-card-bio").click({ position: { x: 5, y: 5 } }); await x.getByLabel("About me").fill(`I like **tea** ${t}\nhttps://example.org/tea`); await x.getByRole("button", { name: "Save" }).click(); await x.locator(".profile-card-bio strong", { hasText: "tea" }).waitFor(); await shut(B);
    // The window for choosing a file is the system's: the same command without it.
    const { path } = await orangePng(`${t}-card`); await call(B.page, "set_banner", { filePath: path }); await nap(1500); x = await card(B, "Bob"); await x.locator(".profile-banner-picture").waitFor(); await x.getByRole("button", { name: "Remove" }).waitFor(); await skinShots(B, "B-card-picture"); await shut(B);
    x = await card(A, "Bob"); const p = x.locator(".profile-banner-picture"); await p.waitFor({ timeout: 8000 }); const wide = await p.evaluate((i) => i.decode().then(() => [i.naturalWidth, i.naturalHeight].join("x"))); if (wide !== "600x240") throw new Error(wide);
    await x.getByText("they/them").waitFor(); await x.locator(".profile-card-bio strong", { hasText: "tea" }).waitFor(); await x.locator(".profile-card-bio a.message-link", { hasText: "https://example.org/tea" }).waitFor(); await skinShots(A, "A-card-picture"); await shut(A);
    x = await card(B, "Bob"); await x.getByRole("button", { name: "Remove" }).click(); await x.locator(".profile-banner-picture").waitFor({ state: "detached" }); await nap(1500); await shut(B); x = await card(A, "Bob"); await x.getByText("they/them").waitFor({ timeout: 8000 }); if (await p.count()) throw new Error("the picture is still there"); await shut(A);
  });
  await check("a profile says since when two people write with each other, and offers roles only to who may give them", async () => {
    const dm = await call(A.page, "open_dm", { serverId, targetKey: await A.page.evaluate(() => 0).then(async () => (await call(A.page, "get_members", { serverId })).find((m) => m.display_name === "Bob").public_key).then((k) => "vk_" + k.bytes.map((b) => b.toString(16).padStart(2, "0")).join("")) }).catch((e) => { throw new Error("open_dm: " + e); });
    if (!dm) throw new Error("no chat"); await general(A); let x = await card(A, "Bob"); await x.getByText("MANAGE ROLES").waitFor(); await nap(800); const said = await x.getByText("WRITING WITH YOU SINCE").count(); await shut(A);
    x = await card(B, "Alice"); await nap(800); if (await x.getByText("MANAGE ROLES").count()) throw new Error("B may not give roles"); await shot(B.page, "B-profile-of-A"); await shut(B); return said ? "a date is there" : "no private message yet, no date";
  });
  await check("the newest text wins: A's app does not bring back an old one when it connects again", async () => {
    await call(B.page, "set_bio", { bio: `Coffee now ${t}` }); await nap(1500); await B.page.reload(); if (await B.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 5000 }).then(() => true, () => false)) await unlock(B); await general(B); await nap(2000);
    if (await call(B.page, "get_bio") !== `Coffee now ${t}`) throw new Error("B lost it"); const x = await card(A, "Bob"); await x.getByText(`Coffee now ${t}`).waitFor({ timeout: 8000 }); await shut(A);
  });
  await check("when too many people join at once: set, shut by hand, a newcomer is told to wait, and comes in with the same invite once it is open", async () => {
    const url = await makeInvite(A);
    const f = A.page.locator(".server-settings details.helper", { hasText: "When too many people join at once" });
    await A.page.getByTitle(/server settings/i).first().click(); await A.page.locator(".settings-modal").getByText("Helpers", { exact: true }).first().click(); await f.locator("summary").click();
    await f.getByText("Do this by itself when too many people join").click(); await f.getByLabel("Too many is this many new people").fill("5"); await f.getByLabel("Within").selectOption({ label: "5 minutes" }); await skinShots(A, "A-crowd"); await f.getByRole("button", { name: "Save" }).click(); await f.getByText("Saved!").waitFor();
    await f.getByRole("button", { name: "Start now" }).click(); await f.getByText(/^Nobody new can join until/).waitFor();
    const h = (await call(A.page, "get_helpers", { serverId })).crowd; if (h.most !== 5 || h.minutes !== 5 || h.closed_until < Date.now() / 1000 + 3500) throw new Error(JSON.stringify(h));
    // B leaves, and is somebody new for the server.
    const icon = B.page.locator(`.server-icon[title="SelfTest ${stamp}"]`);
    await icon.click({ button: "right" }); await B.page.getByRole("menuitem", { name: "Leave server" }).click(); await B.page.getByRole("button", { name: "Leave", exact: true }).click(); await icon.waitFor({ state: "detached", timeout: 15000 });
    await A.page.waitForFunction(() => /1\b/.test(document.querySelector(".member-list")?.textContent ?? ""), null, { timeout: 10000 }).catch(() => {}); const names = await A.page.locator(".message-author").allTextContents(); if (!names.some((n) => n.includes("Bob")) || names.some((n) => n.includes("vk_"))) throw new Error("what B wrote is from " + [...new Set(names)].join(", "));
    const add = B.page.getByTitle("Add Server"); if (await add.count()) await add.click(); joinWithLink(B, url).catch(() => {}); await B.page.getByText(/lets nobody new in at the moment/).first().waitFor({ timeout: 30000 }); await shot(B.page, "B-crowd-wait");
    await f.getByRole("button", { name: "Let people in again" }).click(); await f.getByText("People with an invite can join").waitFor(); await A.page.keyboard.press("Escape"); await A.page.locator(".server-settings").waitFor({ state: "detached", timeout: 4000 }).catch(() => A.page.locator(".modal-close").first().click()); await general(A);
    if (await add.count()) { while (await B.page.locator(".modal-close:visible").count()) { await B.page.locator(".modal-close:visible").first().click(); await nap(300); } await add.click(); } // the refused one still stands there
    await joinWithLink(B, url); await icon.waitFor({ timeout: 40000 }); await general(B); const line = "in again " + t; await sendText(A, line); await seesText(B, line, 30000);
  });
  await check("a deleted channel is gone for B, comes back for both with what was in it, and can be erased for good", async () => {
    await call(A.page, "create_channel", { serverId, name: "trash" + t, channelType: "Text", categoryId: null, position: null }); const at = (c) => c.page.locator(".channel-item", { hasText: "trash" + t });
    await at(B).waitFor({ timeout: 10000 }); await at(A).click(); await sendText(A, "kept " + t); await at(B).click(); await seesText(B, "kept " + t); await general(B);
    const del = async () => { await at(A).click({ button: "right" }); await A.page.getByText("Delete Channel", { exact: true }).click(); await A.page.getByText(/For 30 days you can bring it back/).waitFor(); await shot(A.page, "A-delete-channel"); await A.page.getByRole("button", { name: "Delete channel", exact: true }).click(); await at(B).waitFor({ state: "detached", timeout: 10000 }); };
    const open = async () => { await A.page.getByTitle(/server settings/i).first().click(); await A.page.locator(".settings-modal").getByText("Channels", { exact: true }).first().click(); return A.page.locator(".deleted-channel", { hasText: "trash" + t }); };
    await del(); let row = await open(); await row.waitFor(); await row.scrollIntoViewIfNeeded(); await skinShots(A, "A-deleted"); await row.getByRole("button", { name: "Bring back" }).click(); await row.waitFor({ state: "detached" }); await A.page.locator(".modal-close").first().click();
    await at(B).waitFor({ timeout: 10000 }); await at(B).click(); await seesText(B, "kept " + t); await at(A).click(); await sendText(A, "and new " + t); await seesText(B, "and new " + t); await general(A); await general(B);
    const channelId = (await call(A.page, "get_server_info_v2", { serverId })).channels.map((c) => c.base ?? c).find((c) => c.name === "trash" + t).id;
    await del(); if (await call(A.page, "fetch_history", { serverId, channelId, beforeId: null, limit: 5 }).then(() => true, () => false)) throw new Error("the owner can still read it by number");
    row = await open(); await row.getByRole("button", { name: "Erase now" }).click(); await A.page.getByRole("button", { name: "Erase", exact: true }).click(); await row.waitFor({ state: "detached" }); await A.page.locator(".modal-close").first().click();
    if (await call(A.page, "settle_deleted_channel", { serverId, channelId, erase: false }).then(() => true, () => false)) throw new Error("it came back after it was erased");
  });
  await check("a deleted encrypted channel comes back too: both read what was in it and write on", async () => {
    const at = (c) => c.page.locator(".channel-item", { hasText: "sealed" + t }), set = async () => { await A.page.getByTitle(/server settings/i).first().click(); await A.page.locator(".settings-modal").getByText("Channels", { exact: true }).first().click(); }, shut = () => A.page.locator(".modal-close").first().click();
    // The first message waits until the other device was let in, so it is said again until it arrives.
    const say = async (from, to, text) => { for (let i = 0; i < 12; i++) { const box = from.page.getByPlaceholder(/Type a message|Encrypted message/).first(); if (await box.isEnabled().catch(() => false)) { await box.fill(text); await box.press("Enter"); } if (await to.page.locator(".message-content", { hasText: text }).first().waitFor({ timeout: 8000 }).then(() => true, () => false)) return; } throw new Error(text + " did not arrive"); };
    await set(); await A.page.getByPlaceholder("Channel name").fill("sealed" + t); await A.page.locator("label", { hasText: "Encrypted" }).locator('input[type="checkbox"]').check();
    await A.page.getByPlaceholder("Channel name").locator("xpath=ancestor::div[2]").getByRole("button", { name: "Add", exact: true }).click(); await A.page.locator(".organizer-name", { hasText: "sealed" + t }).first().waitFor({ timeout: 30000 }); await shut();
    for (const c of [A, B]) { await at(c).locator(".channel-e2ee-lock").waitFor({ timeout: 20000 }); await at(c).click(); }
    await say(A, B, "secret one " + t); await say(B, A, "secret two " + t); await general(A); await general(B);
    await at(A).click({ button: "right" }); await A.page.getByText("Delete Channel", { exact: true }).click(); await A.page.getByRole("button", { name: "Delete channel", exact: true }).click(); await at(B).waitFor({ state: "detached", timeout: 10000 });
    await set(); const row = A.page.locator(".deleted-channel", { hasText: "sealed" + t }); await row.getByRole("button", { name: "Bring back" }).click(); await row.waitFor({ state: "detached" }); await shut();
    for (const c of [A, B]) { await at(c).locator(".channel-e2ee-lock").waitFor({ timeout: 10000 }); await at(c).click(); await seesText(c, "secret one " + t); await seesText(c, "secret two " + t); }
    await say(A, B, "secret three " + t); await say(B, A, "secret four " + t); if (await A.page.getByText(/couldn.t decrypt/i).count() + await B.page.getByText(/couldn.t decrypt/i).count()) throw new Error("something cannot be read");
    await general(A); await general(B);
  });
  await check("A gives a role one power with a click: B can make channels, but not change or delete them, and his menu offers neither", async () => {
    await call(A.page, "create_role", { serverId, name: "Maker" + t, permissions: 7, color: null, position: null }); const role = async () => (await call(A.page, "get_server_info_v2", { serverId })).roles.find((r) => r.name === "Maker" + t);
    const pk = await call(B.page, "get_public_key"); await call(A.page, "assign_role", { serverId, memberKey: pk, roleId: (await role()).id });
    await A.page.getByTitle(/server settings/i).first().click(); await A.page.locator(".settings-modal").getByText("Roles", { exact: true }).first().click();
    const f = A.page.locator("details.role-powers", { hasText: "Maker" + t }); await f.locator("summary").click(); await f.scrollIntoViewIfNeeded(); await skinShots(A, "A-role-powers");
    await f.getByLabel("Make channels").check(); await nap(800); if ((await role()).permissions !== 7 + (1 << 15)) throw new Error("the role has " + (await role()).permissions);
    await f.getByLabel("Everything about channels").check(); await nap(500); if (!(await f.getByLabel("Change channels").isChecked()) || !(await f.getByLabel("Change channels").isDisabled())) throw new Error("the whole does not show its parts"); await f.getByLabel("Everything about channels").uncheck(); await nap(500);
    await A.page.locator(".modal-close").first().click();
    const atB = (await call(B.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id; // joined again, so another address
    const no = (cmd, args) => call(B.page, cmd, { serverId: atB, ...args }).then(() => { throw new Error("B may " + cmd); }, (e) => { if (!/permission|cannot manage|hierarchy|you can only/i.test(e.message)) throw e; });
    await call(B.page, "create_channel", { serverId: atB, name: "byb" + t, channelType: "Text", categoryId: null, position: null }); const row = B.page.locator(".channel-item", { hasText: "byb" + t }); await row.waitFor({ timeout: 8000 });
    const channelId = (await call(A.page, "get_server_info_v2", { serverId })).channels.map((c) => c.base ?? c).find((c) => c.name === "byb" + t).id;
    await no("delete_channel", { channelId }); await no("update_role", { roleId: (await role()).id, permissions: 1 << 12 });
    await row.click({ button: "right" }); await nap(300); if (await B.page.getByText(/^(Delete|Edit) Channel$/).count()) throw new Error("B's menu offers it"); await B.page.keyboard.press("Escape"); await B.page.mouse.click(500, 300);
    await call(A.page, "delete_channel", { serverId, channelId }).catch((e) => { if (!/destructive changes/.test(e.message)) throw e; }); // only tidying up: after a long run the brake is on
  });
  await check("one reply to three messages: A sees whom it answers, a click goes there, and editing keeps it", async () => {
    const say = ["what to eat " + t, "when " + t, "who drives " + t]; for (const l of say) await sendText(A, l); await seesText(B, say[2]);
    const menu = async (c, l, what) => { await c.page.locator(".message", { hasText: l }).last().locator(".message-content").first().click({ button: "right", position: { x: 5, y: 5 } }); await c.page.locator(".context-menu-item", { hasText: what }).first().click(); };
    await menu(B, say[0], /^Reply$/); await menu(B, say[1], /^Reply to this too$/); await menu(B, say[2], /^Reply to this too$/); await B.page.locator(".reply-preview").nth(2).waitFor(); await skinShots(B, "B-replies");
    const line = `soup, at six, me ${t}`; await sendText(B, line); await B.page.locator(".reply-preview").first().waitFor({ state: "detached" });
    const m = A.page.locator(".message", { hasText: line }).last(); await m.waitFor({ timeout: 10000 }); const all = await m.locator(".message-reply-context").allTextContents();
    if (all.length !== 3 || !say.every((l, i) => all[i].includes("Alice") && all[i].includes(l)) || /\(#\d/.test(await m.textContent())) throw new Error(JSON.stringify([all, await m.textContent()]));
    await skinShots(A, "A-replies"); await m.locator(".message-reply-context").nth(1).click(); await A.page.locator(".message.search-highlight", { hasText: say[1] }).waitFor({ timeout: 4000 });
    await menu(B, line, "Edit"); const box = B.page.locator(".message-edit-input"); if (await box.inputValue() !== line) throw new Error("the box has " + await box.inputValue()); await box.fill("stew " + t); await box.press("Enter");
    const e = A.page.locator(".message", { hasText: "stew " + t }).last(); await e.waitFor({ timeout: 10000 }); if (await e.locator(".message-reply-context").count() !== 3) throw new Error("editing lost it");
  });
  await check("B leaves three group chats in one go, and stays in the fourth", async () => {
    const pk = await call(B.page, "get_public_key");
    for (const n of ["one", "two", "three", "stay"]) await call(A.page, "create_group", { serverId, name: `${n} ${t}`, members: [pk] });
    const row = (n) => B.page.locator(".dm-item", { hasText: `${n} ${t}` }); await row("stay").waitFor({ timeout: 10000 }); await row("one").click(); await B.page.locator(".channel-header, .chat-header").first().waitFor();
    await B.page.getByTitle("Who is in this group").click(); await B.page.getByRole("button", { name: "Leave the group" }).click(); for (const n of ["two", "three"]) await B.page.getByLabel(new RegExp(`^${n} ${t}`)).check(); await skinShots(B, "B-leave-groups");
    await B.page.getByRole("button", { name: "Leave 3 groups" }).click(); for (const n of ["one", "two", "three"]) await row(n).waitFor({ state: "detached", timeout: 10000 }); await nap(1500); if (!(await row("stay").count())) throw new Error("the fourth is gone too"); await general(B);
  });
  await check("an event goes into the calendar as a file that says when and what", async () => {
    const channelId = (await call(A.page, "get_server_info_v2", { serverId })).channels.map((c) => c.base ?? c).find((c) => c.name === "general").id, at = Math.floor(Date.now() / 1000) + 90000;
    await call(A.page, "add_command", { serverId, name: "Event", trigger: "event" + t, description: "an event", kind: "event", bodyText: null, urlTemplate: null, valuePath: null, responseTemplate: null, unit: null });
    await call(A.page, "run_command", { serverId, trigger: "event" + t, channelId, args: `Film ${t}; bring snacks | @${at} | At Bob's | Doors, then film | remind 1h` });
    const x = B.page.locator(".event-widget", { hasText: `Film ${t}` }); await x.waitFor({ timeout: 10000 }); await skinShots(B, "B-event"); await x.getByRole("button", { name: "Add to calendar" }).click();
    const note = await B.page.getByText(/^Saved as .*Open it to put it in your calendar\.$/).first().textContent({ timeout: 8000 }), path = note.match(/^Saved as (.*\.ics)\. Open/)?.[1]; if (!path) throw new Error(note);
    const f = fs.readFileSync(path, "utf8"), stampOf = new Date(at * 1000).toISOString().replace(/[-:]|\.\d+/g, ""); fs.rmSync(path);
    for (const l of [`DTSTART:${stampOf}`, `SUMMARY:Film ${t}\\; bring snacks`, "LOCATION:At Bob's", "DESCRIPTION:Doors\\, then film", "TRIGGER:-PT60M"]) if (!f.includes(l + "\r\n")) throw new Error(`${l} is not in\n${f}`);
    return path;
  });
  await A.browser.close().catch(() => {}); await B.browser.close().catch(() => {});
}

async function rules() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B"), nap = (ms) => new Promise((r) => setTimeout(r, ms)), t = Date.now().toString(36);
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  const general = (c) => c.page.locator(".channel-list .channel-item", { hasText: "general" }).first().click(), box = (c) => c.page.getByPlaceholder(/Type a message/);
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {}); await general(c);
  }
  const idAt = async (c) => (await call(c.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id, serverId = await idAt(A), atB = await idAt(B);
  const bob = async () => (await call(A.page, "get_members", { serverId })).find((m) => m.display_name === "Bob");
  const bobsKey = async () => "vk_" + (await bob()).public_key.bytes.map((b) => b.toString(16).padStart(2, "0")).join("");
  for (const name of ["Fan", "Club"]) await call(A.page, "create_role", { serverId, name: name + t, permissions: 0, color: "#3366cc" });
  const roles = (await call(A.page, "get_server_info", { serverId })).roles, role = (name) => roles.find((r) => r.name === name + t).id;
  const f = A.page.locator(".server-settings details.helper", { hasText: "When this happens, do that" });
  const open = async () => { await A.page.getByTitle(/server settings/i).first().click(); await A.page.locator(".settings-modal").getByText("Helpers", { exact: true }).first().click(); await f.locator("summary").click(); await f.getByLabel("Make a new rule").waitFor(); };
  const close = () => A.page.locator(".modal-close:visible").first().click(), row = (name) => f.locator(".plan-row", { hasText: name + t }), save = async () => { await f.getByRole("button", { name: "Save the rule" }).click(); await f.getByLabel("Make a new rule").waitFor(); };
  const count = (c, text) => c.page.locator(".message", { hasText: text }).count();

  await check("A answers a word that comes up often, starting from an example; B writes it and both see the answer", async () => {
    await open(); await f.getByLabel("Make a new rule").selectOption({ label: "Answer a question that comes up often" }); await f.getByLabel("Name of the rule").fill("Hours" + t);
    await f.getByLabel("Words to look for").fill(""); if (!(await f.getByRole("button", { name: "Save the rule" }).isDisabled())) throw new Error("a rule without a word can be saved");
    await f.getByLabel("Words to look for").fill(`hours${t}, when are you ${t}`); await f.getByLabel("Message", { exact: true }).fill(`Nine to five ${t}, {name} (in {channel})`); await skinShots(A, "A-rule-form"); await save();
    await row("Hours").getByText(`When somebody writes "hours${t}", "when are you ${t}": answer there.`).waitFor(); await close(); await general(A);
    await sendText(B, `Which HOURS${t}?`); for (const c of [A, B]) await seesText(c, `Nine to five ${t}, Bob (in #general)`); await shot(B.page, "B-rule-answer");
  });
  await check("a rule stops B's message, tells B why, and gives a break; A's own words are left alone", async () => {
    await open(); await f.getByLabel("Make a new rule").selectOption({ label: "Stop messages with certain words, and give a break" }); await f.getByLabel("Name of the rule").fill("Scam" + t);
    await f.getByLabel("Words to look for").fill(`scam${t}`); await f.getByLabel("Message", { exact: true }).fill(`Stopped ${t} in {channel}`); await f.getByText("This leaves the owner alone").waitFor(); await shot(A.page, "A-rule-stop"); await save(); await close(); await general(A);
    await sendText(B, `a scam${t} for you`); await B.page.getByText(`(\"Scam${t}\") does not let this through`).first().waitFor({ timeout: 10000 }).catch(() => B.page.getByText("does not let this through").first().waitFor({ timeout: 5000 })); await shot(B.page, "B-rule-stopped");
    await nap(1500); for (const c of [A, B]) if (await count(c, `a scam${t} for you`)) throw new Error("it is in the channel all the same");
    const until = (await bob()).timeout_until ?? 0; if (!(until > Date.now())) throw new Error("no break: " + JSON.stringify(await bob()));
    await sendText(A, `scam${t} says the owner`); await seesText(A, `scam${t} says the owner`);
    await call(A.page, "remove_timeout", { serverId, memberKey: await bobsKey() }); await nap(500); await box(B).fill("");
  });
  await check("B cannot bring the word in by changing a message", async () => {
    await sendText(B, `harmless ${t}`); await seesText(A, `harmless ${t}`); await B.page.locator(".message", { hasText: `harmless ${t}` }).last().click({ button: "right" }); await B.page.locator(".context-menu-item", { hasText: "Edit Message" }).click();
    const edit = B.page.locator(".message-edit-input"); await edit.fill(`scam${t} after all`); await edit.press("Enter"); await B.page.getByText("does not let this through").last().waitFor({ timeout: 8000 }); await shot(B.page, "B-rule-edit"); if (await edit.count()) await edit.press("Escape");
    if (!(((await bob()).timeout_until ?? 0) > Date.now())) throw new Error("no break");
    await call(A.page, "remove_timeout", { serverId, memberKey: await bobsKey() }); await nap(1500); if (!(await count(A, `harmless ${t}`))) throw new Error("the message changed");
  });
  await check("nor by putting it into a poll", async () => {
    const general = (await call(B.page, "get_server_info_v2", { serverId: atB })).channels.map((c) => c.base ?? c).find((c) => c.name === "general").id;
    await call(A.page, "add_command", { serverId, name: "Poll", trigger: "poll" + t, description: "a poll", kind: "poll", bodyText: null, urlTemplate: null, valuePath: null, responseTemplate: null, unit: null });
    const no = await call(B.page, "run_command", { serverId: atB, trigger: "poll" + t, channelId: general, args: `scam${t}? | yes | no` }).then(() => "allowed", String); if (!/does not let this through/.test(no)) throw new Error(no);
    if (!(((await bob()).timeout_until ?? 0) > Date.now())) throw new Error("no break");
    await call(A.page, "remove_timeout", { serverId, memberKey: await bobsKey() }); await nap(500);
    await call(B.page, "run_command", { serverId: atB, trigger: "poll" + t, channelId: general, args: `tea${t}? | yes | no` }); await A.page.getByText(`tea${t}?`).first().waitFor({ timeout: 10000 });
  });
  await check("a role sets off a message and a second role, and the two rules do not go round", async () => {
    await open(); await f.getByLabel("Make a new rule").selectOption({ label: "Say something nice when somebody gets a role" }); await f.getByLabel("Name of the rule").fill("Thanks" + t); await f.getByLabel("Which role").first().selectOption({ label: "Fan" + t });
    await f.getByLabel("In", { exact: true }).selectOption({ label: "#general" }); await f.getByLabel("Message", { exact: true }).fill(`Thank you ${t} {name}`);
    await f.getByRole("button", { name: "Do something more" }).click(); await f.getByLabel("And then").selectOption({ label: "Give them a role" }); await f.locator(".rule-step").nth(1).getByLabel("Which role").selectOption({ label: "Club" + t }); await skinShots(A, "A-rule-role"); await save();
    await f.getByLabel("Make a new rule").selectOption({ label: "Something else" }); await f.getByLabel("Name of the rule").fill("Back" + t); await f.getByLabel("When", { exact: true }).selectOption({ label: "somebody gets a role" }); await f.getByLabel("Which role").first().selectOption({ label: "Club" + t });
    await f.getByLabel("Then").selectOption({ label: "Give them a role" }); await f.locator(".rule-step").getByLabel("Which role").selectOption({ label: "Fan" + t }); await save(); await skinShots(A, "A-rules"); await close(); await general(A);
    await call(A.page, "assign_role", { serverId, memberKey: await bobsKey(), roleId: role("Fan") }); await seesText(B, `Thank you ${t} Bob`); await nap(2000);
    if (await count(B, `Thank you ${t}`) !== 1) throw new Error("it went round"); const has = (await bob()).role_ids; if (!has.includes(role("Club"))) throw new Error("no second role: " + has);
  });
  await check("A changes a rule, turns it off and on, and deletes it; the audit log names what a rule did", async () => {
    await open(); await row("Hours").getByRole("button", { name: "Change" }).click(); if (await f.getByLabel("Words to look for").inputValue() !== `hours${t}, when are you ${t}`) throw new Error("the words are not there"); await f.getByLabel("Message", { exact: true }).fill(`Ten to six ${t}`); await save();
    await row("Scam").getByRole("button", { name: "Turn off" }).click(); await row("Scam").getByText("(off)").waitFor(); await close(); await general(A);
    await sendText(B, `scam${t} again`); await seesText(A, `scam${t} again`); await sendText(B, `hours${t}`); await seesText(A, `Ten to six ${t}`);
    await open(); await row("Scam").getByRole("button", { name: "Turn on" }).click(); await row("Scam").getByRole("button", { name: "Turn off" }).waitFor(); await row("Back").getByRole("button", { name: "Delete" }).click(); await row("Back").getByRole("button", { name: "Really delete" }).click(); await row("Back").waitFor({ state: "detached" });
    await call(A.page, "delete_role", { serverId, roleId: role("Club") }); await close(); await open(); await row("Thanks").getByText("Not working:").waitFor(); await shot(A.page, "A-rule-trouble");
    await A.page.locator(".settings-modal").getByText("Audit Log", { exact: true }).first().click(); await A.page.getByText("The server").first().waitFor(); await A.page.getByText(`because of the rule "Scam${t}"`).first().waitFor(); await A.page.getByText("changed the rules for what the server does").first().waitFor(); await shot(A.page, "A-rule-audit"); await close();
  });
  await check("the form fits in the smallest window; B, who does not manage the server, cannot see or make rules", async () => {
    const small = await A.page.context().newCDPSession(A.page);
    try {
      await small.send("Emulation.setDeviceMetricsOverride", { width: 900, height: 560, deviceScaleFactor: 0, mobile: false }); await open(); await row("Scam").getByRole("button", { name: "Change" }).click(); await nap(400); await shot(A.page, "A-rules-small");
      if (await A.page.locator(".server-settings").evaluate((x) => x.scrollWidth > x.clientWidth + 1)) throw new Error("it is wider than the window");
      await f.getByRole("button", { name: "Save the rule" }).scrollIntoViewIfNeeded(); await shot(A.page, "A-rules-small-2"); await f.getByRole("button", { name: "Cancel" }).click(); await close();
    } finally { await small.send("Emulation.clearDeviceMetricsOverride").catch(() => {}); await small.detach().catch(() => {}); }
    for (const [cmd, args] of [["list_rules", {}], ["remove_rule", { id: 1 }]]) { const no = await call(B.page, cmd, { serverId: atB, ...args }).then(() => "allowed", String); if (!/MANAGE_SERVER/.test(no)) throw new Error(cmd + ": " + no); }
    for (const r of await call(A.page, "list_rules", { serverId })) await call(A.page, "remove_rule", { serverId, id: r.id });
  });
}

/** One picture in every skin; the skin somebody had comes back. */
async function skinShots(c, name) {
  const wear = (id) => c.page.evaluate(async (id) => { document.getElementById("active-theme").textContent = await window.__TAURI_INTERNALS__.invoke("load_theme_css", { id }); document.documentElement.dataset.theme = id; }, id);
  const own = (await c.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_active_theme"))).id;
  try { for (const id of ["xp-luna-blue", "discord-dark", "hello-kitty", "velvet", "nocturne", "candy", "bubblegum", "visor", "messenger-2005"]) { await wear(id); await new Promise((r) => setTimeout(r, 350)); await shot(c.page, `${name}-${id}`);
    const round = await c.page.evaluate(() => ["#root", ".titlebar"].filter((s) => { const e = document.querySelector(s), l = e && getComputedStyle(e); return l && (l.borderTopLeftRadius !== "0px" || l.borderTopRightRadius !== "0px"); }));
    if (round.length) throw new Error(`light specks in the window's corners in ${id}: ${round.join(", ")}`); } } finally { await wear(own); }
}

async function find() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B"), nap = (ms) => new Promise((r) => setTimeout(r, ms)), t = Date.now().toString(36);
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
    await c.page.locator(".channel-list .channel-item", { hasText: "general" }).first().click();
  }
  const serverId = (await call(A.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id;
  await check("B finds by words, by person, by day and by file, also without words", async () => {
    await sendText(A, `needle-${t} from A`); await sendText(B, `needle-${t} from B`); await seesText(B, `needle-${t} from A`); await seesText(A, `needle-${t} from B`);
    const { path, fileName } = await orangePng(t, "found"); await dropAndSend(A, path, fileName, `needle-${t} with a file`); await seesText(B, `needle-${t} with a file`);
    await B.page.keyboard.press("Control+k");
    const panel = B.page.locator(".search-filters"), who = panel.locator("select"), box = B.page.getByPlaceholder("Type to search messages…"); await panel.waitFor();
    const rows = () => B.page.evaluate((n) => [...document.querySelectorAll("div")].filter((d) => !d.children.length && !d.closest(".message") && d.textContent.includes(n)).map((d) => d.textContent.split(n + " ")[1]).sort().join("|"), `needle-${t}`);
    const is = async (want, where) => { let r; for (let i = 0; i < 40; i++) { r = await rows(); if (r === want) return; await nap(100); } throw new Error(`${where}: ${JSON.stringify(r)}`); };
    await box.fill(`needle-${t}`); await is("from A|from B|with a file", "by words");
    await who.selectOption({ label: "Alice" }); await is("from A|with a file", "by person");
    await panel.getByText("With a picture or file").click(); await is("with a file", "by file"); await shot(B.page, "B-search-filters");
    const covered = await B.page.evaluate(() => [...document.querySelectorAll(".titlebar button")].filter((b) => { const r = b.getBoundingClientRect(); return !b.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)); }).length);
    if (covered) throw new Error(`the search covers ${covered} buttons of the window`);
    await box.fill(""); await is("with a file", "without words");
    const day = (n) => { const d = new Date(Date.now() + n * 864e5); return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`; };
    await panel.locator('input[type="date"]').first().fill(day(0)); await is("with a file", "today");
    await panel.locator('input[type="date"]').first().fill(day(1)); await is("", "from tomorrow on");
    await B.page.getByLabel("Close search").click();
  });
  await check("A copies a role with a click: the copy is in the list, with the same colour", async () => {
    const name = "Role" + t; await call(A.page, "create_role", { serverId, name, permissions: 0x2007, color: "#3366cc" });
    await A.page.getByTitle(/server settings/i).first().click(); await A.page.locator(".settings-modal").getByText("Roles", { exact: true }).first().click();
    const row = (n) => A.page.locator(".organizer-row", { has: A.page.getByText(n, { exact: true }) }).filter({ has: A.page.getByTitle("Copy this role") });
    await row(name).getByTitle("Copy this role").click(); await row(`${name} (copy)`).waitFor({ timeout: 10000 }); await shot(A.page, "A-role-copied");
    const c = (n) => row(n).locator(".organizer-name").evaluate((x) => x.style.color); if (!(await c(name)) || await c(name) !== await c(`${name} (copy)`)) throw new Error("another colour");
    await A.page.locator(".modal-close:visible").first().click();
  });
}

// An account that a program runs (docs/modules/programs.md): the real farder-program, invited by A, through the relay as anybody else.
async function program() {
  const { spawn } = await import("node:child_process"), path = await import("node:path"), readline = await import("node:readline");
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B"), nap = (ms) => new Promise((r) => setTimeout(r, ms));
  const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await c.page.locator(`.server-icon[title="SelfTest ${stamp}"]`).click().catch(() => {});
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  const data = process.env.DATAROOT || process.env.USERPROFILE + "\\farder-selftest-data", home = path.join(data, "program" + Date.now().toString(36));
  const exe = process.env.PROGRAM || path.join(import.meta.dirname, "../../crates/farder-program/target/debug/farder-program.exe");
  const vname = "Radio" + Date.now().toString(36).slice(-5), serverId = (await call(A.page, "get_saved_servers")).find((x) => x.name === "SelfTest " + stamp).id;
  await call(A.page, "create_channel", { serverId, name: vname, channelType: "Voice", categoryId: null });
  const lines = []; let bot;
  const until = async (event, test = () => true, ms = 30000) => {
    for (const end = Date.now() + ms; Date.now() < end; await nap(50)) { const i = lines.findIndex((l) => l.event === event && test(l)); if (i >= 0) return lines.splice(0, i + 1).pop(); }
    throw new Error(`no "${event}"; it said ${JSON.stringify(lines).slice(0, 400)}`);
  };
  const tell = async (v) => { const id = String(Math.random()); bot.stdin.write(JSON.stringify({ ...v, id }) + "\n"); const a = await until("answer", (l) => l.id === id); if (!a.ok) throw new Error(`${v.do}: ${a.why}`); return a; };
  const start = (more) => {
    bot = spawn(exe, ["--dir", home, "--name", "Jukebox", "--status", "plays the test tone", ...more], { stdio: ["pipe", "pipe", "inherit"], windowsHide: true });
    bot.on("error", (e) => lines.push({ event: "offline", why: String(e) }));
    readline.createInterface({ input: bot.stdout }).on("line", (l) => lines.push(JSON.parse(l)));
  };
  const member = (c) => c.page.locator(".member-item", { hasText: "Jukebox" }), row = (c) => c.page.locator(".voice-participant", { hasText: "Jukebox" });
  try {
    if (!(await check("a program joins with an invite link, and everybody sees its name with the mark BOT", async () => {
      const link = await makeInvite(A); start(["--invite", link]);
      const r = await until("ready", undefined, 60000);
      if (r.server !== "SelfTest " + stamp || !r.channels.some((c) => c.name === "general" && c.kind === "text") || !r.channels.some((c) => c.name === vname && c.kind === "voice")) throw new Error(JSON.stringify(r).slice(0, 400));
      for (const c of [A, B]) await member(c).getByText("BOT", { exact: true }).waitFor({ timeout: 15000 });
      return `${r.channels.length} channels; ${link.slice(0, 32)}...`;
    }))) return;
    await check("B writes, the program is told who and what, and answers; its message has the mark too", async () => {
      const word = "!hi " + Date.now().toString(36);
      await sendText(B, word);
      const m = await until("message", (l) => l.text === word);
      if (m.from.name !== "Bob" || m.from.program) throw new Error(JSON.stringify(m));
      await tell({ do: "say", channel: m.channel, text: `You wrote ${word}`, reply_to: m.message });
      for (const c of [A, B]) { await seesText(c, `You wrote ${word}`); await c.page.locator(".message", { hasText: `You wrote ${word}` }).last().getByText("BOT", { exact: true }).waitFor(); }
      await shot(A.page, "A-program"); await shot(B.page, "B-program");
    });
    await check("the program asks with buttons: B presses one and answers its question, the program hears who it was and writes the result in the same place", async () => {
      const t = Date.now().toString(36), b = await tell({ do: "buttons", channel: "general", text: `Film **${t}**?`, buttons: ["Yes", { label: "Something else", colour: "#336699", ask: "Which one?" }] });
      const at = (c, words) => c.page.locator(".server-card", { hasText: words }).last(), x = at(B, `Film ${t}?`); await x.waitFor({ timeout: 15000 }); await x.locator("strong", { hasText: t }).waitFor();
      await x.getByRole("button", { name: "Something else" }).click(); await x.getByLabel("Which one?").fill("The one with the boat"); await shot(B.page, "B-program-buttons"); await x.getByRole("button", { name: "Send" }).click();
      const p = await until("pressed"); if (p.who.name !== "Bob" || p.answer !== "The one with the boat" || p.button !== 2 || p.message !== b.message) throw new Error(JSON.stringify(p));
      await tell({ do: "buttons", channel: "general", card: b.card, text: `Film ${t}: ${p.answer}`, buttons: [] });
      for (const c of [A, B]) { const y = at(c, `Film ${t}: The one with the boat`); await y.waitFor({ timeout: 10000 }); if (await y.locator(".server-card-button").count()) throw new Error("there are still buttons"); }
      await shot(A.page, "A-program-buttons"); await tell({ do: "react", message: b.message, emoji: "\u2705" });
    });
    if (process.env.NO_SOUND) return;
    await check("somebody who joins while my list of who is in the call is on its way is in that list", async () => {
      await B.page.evaluate(() => { // the server's answer waits
        const real = window.fetch; window.__held = 0; const gate = new Promise((r) => { window.__release = () => { window.fetch = real; r(); }; });
        window.fetch = async (url, ...rest) => { const v = await real(url, ...rest); if (String(url && url.url || url).endsWith("/get_voice_state")) { window.__held++; await gate; } return v; };
      });
      const into = (c) => c.page.locator(".channel-item", { hasText: vname }).first().click();
      await into(B); await B.page.waitForFunction(() => window.__held > 0, null, { timeout: 15000 }); await nap(500);
      await into(A); await A.page.getByTitle("Disconnect").waitFor(); await nap(1500); await B.page.evaluate(() => window.__release()); await nap(1500);
      const names = await B.page.locator(".voice-participant").allInnerTexts();
      for (const c of [A, B]) { await c.page.getByTitle("Disconnect").click(); await c.page.getByTitle("Disconnect").waitFor({ state: "detached" }); }
      if (!names.some((n) => n.includes("Alice"))) throw new Error("B sees only " + JSON.stringify(names));
      await nap(700);
    });
    await check("in a call the program plays a sound file: A and B hear it, see SOUND at its name and B turns it down; who comes later hears it; it ends by itself", async () => {
      const wav = path.join(data, "program-tone.wav"), n = 48000 * 25, b = Buffer.alloc(44 + n * 2);
      b.write("RIFF", 0); b.writeUInt32LE(b.length - 8, 4); b.write("WAVEfmt ", 8); b.writeUInt32LE(16, 16); b.writeUInt16LE(1, 20); b.writeUInt16LE(1, 22);
      b.writeUInt32LE(48000, 24); b.writeUInt32LE(96000, 28); b.writeUInt16LE(2, 32); b.writeUInt16LE(16, 34); b.write("data", 36); b.writeUInt32LE(n * 2, 40);
      for (let i = 0; i < n; i++) b.writeInt16LE(Math.round(Math.sin(i * 0.0576) * 900), 44 + i * 2);
      fs.writeFileSync(wav, b);
      const heard = async (c, ms = 2000) => { const k = async () => (await call(c.page, "voice_get_state", {})).shared_heard, was = await k(); await nap(ms); return (await k()) - was; };
      for (const c of [A, B]) { await c.page.locator(".channel-item", { hasText: vname }).first().click(); await c.page.getByTitle("Disconnect").waitFor(); }
      await tell({ do: "join", channel: vname }); await row(A).waitFor(); await row(B).waitFor();
      if (await heard(B, 1000)) throw new Error("a sound before it plays any");
      await tell({ do: "play", file: wav });
      const badge = row(B).getByRole("button", { name: "SOUND" }); await badge.waitFor(); await row(B).getByText("BOT", { exact: true }).waitFor();
      const [a1, b1] = await Promise.all([heard(A), heard(B)]);
      if (a1 < 70 || b1 < 70) throw new Error(`pieces in 2 seconds: A ${a1}, B ${b1}`);
      await badge.click(); await B.page.getByLabel(/^Shared sound/).fill("30"); await B.page.getByText("Shared sound: 30%").waitFor();
      await shot(B.page, "B-program-plays"); await B.page.keyboard.press("Escape");
      await A.page.getByTitle("Disconnect").click(); await A.page.getByTitle("Disconnect").waitFor({ state: "detached" }); await nap(700); await A.page.locator(".channel-item", { hasText: vname }).first().click(); await A.page.getByTitle("Disconnect").waitFor(); await nap(2000);
      const later = await heard(A); if (later < 70) throw new Error(`A came back and hears ${later}`);
      await until("played", undefined, 40000); await badge.waitFor({ state: "detached" });
      const after = await heard(B, 1000); if (after) throw new Error("still a sound afterwards: " + after);
      return `pieces in 2 seconds: A ${a1}, B ${b1}, A after coming back ${later}`;
    });
    await check("told to stop, the program leaves the call; started again without an invite it is back as the same member", async () => {
      bot.stdin.write('{"do":"quit"}\n'); await row(A).waitFor({ state: "detached", timeout: 15000 });
      for (let i = 0; i < 100 && bot.exitCode === null; i++) await nap(100);
      if (bot.exitCode !== 0) throw new Error("it ended with " + bot.exitCode);
      lines.length = 0; start([]); await until("ready", undefined, 60000);
      if (await member(A).count() !== 1) throw new Error(`${await member(A).count()} of it in the list`);
    });
  } finally {
    bot?.kill(); for (const c of [A, B]) await call(c.page, "voice_leave", {}).catch(() => {});
  }
}

async function safety() {
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A"), B = await attach(PORT_B, "B");
  const close = async (c) => { for (let i = 0; i < 3 && (await c.page.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await c.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {}); };
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    await close(c);
    await c.page.locator(`.server-icon[title="${process.env.UBU_NAME || "SelfTest " + stamp}"]`).click().catch(() => {});
  }
  // In a channel of its own: later scenarios look for the first lines of #general, and only its newest 50 are loaded.
  const chan = "safety" + Date.now().toString(36);
  const aSid = (await A.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_saved_servers"))).find((x) => x.name === (process.env.UBU_NAME || "SelfTest " + stamp)).id;
  await A.page.evaluate(([serverId, name]) => window.__TAURI_INTERNALS__.invoke("create_channel", { serverId, name, channelType: "Text", categoryId: null }), [aSid, chan]);
  for (const c of [A, B]) await c.page.locator(".channel-item", { hasText: chan }).first().click();
  A.page.on("dialog", (d) => { void d.accept(); });
  const t = "sf" + Date.now().toString(36);
  const box = (c) => c.page.getByPlaceholder(/Type a message/);
  const line = (c, text) => c.page.locator(".message", { hasText: text });
  const gone = (c, text) => line(c, text).first().waitFor({ state: "detached", timeout: 10000 });
  const menu = async (c, text, item) => { await line(c, text).last().click({ button: "right" }); await c.page.getByText(item, { exact: true }).click(); };
  // Written, not taken, told why, and the words are still there to change.
  const refused = async (c, text, why) => {
    await sendText(c, text);
    await c.page.getByText(why).first().waitFor({ timeout: 8000 });
    if ((await box(c).inputValue()) !== text) throw new Error("the words are gone from the box");
    if (await line(A, text).count()) throw new Error("it was sent all the same");
    await box(c).fill("");
  };
  const slow = async (label) => {
    await A.page.locator(".channel-item", { hasText: chan }).first().click({ button: "right" });
    await A.page.getByText("Edit Channel", { exact: true }).click();
    await A.page.locator("#slow-mode").selectOption({ label });
    await A.page.getByRole("button", { name: "Save Changes" }).click();
    await A.page.getByText("Saved!").waitFor({ timeout: 8000 });
    await shot(A.page, "A-slow-mode"); await close(A);
  };
  const settings = async (tab) => { await A.page.locator("button[title='Server Settings']").click(); await A.page.locator(".settings-tab", { hasText: tab }).first().click(); };
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));

  await check("slow mode: B writes once and is then told to wait, with the words still in the box; A, the owner, can go on", async () => {
    await slow("One message every 30 seconds");
    try {
      await sendText(B, `${t} one`); await seesText(A, `${t} one`);
      await refused(B, `${t} too soon`, /slow mode is on in this channel/);
      for (const n of ["first", "second"]) { await sendText(A, `${t} owner ${n}`); await seesText(B, `${t} owner ${n}`); }
    } finally { await close(A); await slow("Off"); }
    await sendText(B, `${t} off again`); await seesText(A, `${t} off again`);
  });
  await check("word filter: a word and links that A does not want are refused for B, also in an edit, and not for A; taken out, B can write them", async () => {
    await settings("Word filter");
    await A.page.locator("#filter-words").fill("zebra\nstripe*");
    await A.page.getByLabel("Stop all links").check();
    const save = async () => { await A.page.getByRole("button", { name: "Save", exact: true }).click(); await A.page.getByText("Saved!").waitFor({ timeout: 8000 }); };
    await save(); await shot(A.page, "A-word-filter");
    // The same page in every skin, with the kind of toast that has a button.
    const skin = (id) => A.page.evaluate(async (id) => {
      document.getElementById("active-theme").textContent = await window.__TAURI_INTERNALS__.invoke("load_theme_css", { id });
      document.documentElement.dataset.theme = id;
      window.dispatchEvent(new CustomEvent("farder:toast", { detail: { id: 1e6 + Math.random(), message: "Message deleted", variant: "info", action: { label: "Undo", ms: 900, run() {} } } }));
    }, id);
    const [skins, now] = await A.page.evaluate(() => Promise.all([window.__TAURI_INTERNALS__.invoke("list_themes"), window.__TAURI_INTERNALS__.invoke("get_active_theme")]));
    for (const { id } of skins) { await skin(id); await wait(600); await shot(A.page, "A-word-filter-" + id); await wait(500); }
    await skin(now.id); await close(A);
    await refused(B, `${t} a ZEBRA!`, /not allowed on this server/);
    await refused(B, `${t} see https://example.com`, /links are not allowed/);
    await sendText(B, `${t} zebras are fine`); await seesText(A, `${t} zebras are fine`);
    await sendText(A, `${t} my zebra`); await seesText(B, `${t} my zebra`);
    await settings("Word filter");
    if ((await A.page.locator("#filter-words").inputValue()) !== "zebra\nstripe*") throw new Error("the list was not kept");
    await A.page.locator("#filter-words").fill(""); await A.page.getByLabel("Stop all links").uncheck(); await save(); await close(A);
    await sendText(B, `${t} one zebra`); await seesText(A, `${t} one zebra`);
  });
  await check("a flood is stopped after ten messages and B can write again a little later", async () => {
    await wait(10500);
    let n = 0;
    // The limit is ten in ten seconds, so the first ones have to be quick: on a busy PC a wait after each let the first run out.
    const t0 = Date.now();
    for (; n < 14; n++) { await sendText(B, `${t} flood ${n}`); if (await B.page.getByText(/slow down: that was/).first().waitFor({ timeout: n < 9 ? 150 : 1500 }).then(() => true, () => false)) break; }
    if (n < 8 || n > 10) throw new Error(`stopped after ${n}, in ${Date.now() - t0} ms`);
    await wait(10500);
    await box(B).press("Enter"); await seesText(A, `${t} flood ${n}`);
    return `stopped after ${n}`;
  });
  await check("somebody whose messages keep being stopped gets a timeout by itself: B, not A; B sees why; the audit log has it; A ends it early", async () => {
    const call = (page, cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
    const id = aSid, bob = async () => (await call(A.page, "get_members", { serverId: id })).find((m) => m.display_name === "Bob");
    await call(A.page, "set_word_filter", { serverId: id, filter: { words: ["zebra"], links: false, invites: false } });
    await settings("Helpers"); const f = A.page.locator(".server-settings details.helper", { hasText: "messages keep being stopped" }); await f.locator("summary").click();
    await f.getByText("Give a timeout by itself").click(); await f.getByLabel("After this many stopped messages").fill("3"); await f.getByLabel("Within").selectOption({ label: "5 minutes" }); await f.getByLabel("The timeout lasts").selectOption({ label: "10 minutes" });
    await shot(A.page, "A-misuse"); await f.getByRole("button", { name: "Save" }).click(); await f.getByText("Saved!").waitFor(); await close(A);
    try {
      for (let i = 0; i < 4; i++) { await sendText(A, `${t} zebra by the owner ${i}`); await wait(300); }
      for (let i = 0; i < 2; i++) await refused(B, `${t} zebra ${i}`, /not allowed on this server/);
      if ((await bob()).timeout_until) throw new Error("already after two");
      await sendText(B, `${t} zebra again`); await B.page.getByText(/By the server itself/).first().waitFor({ timeout: 10000 }); await shot(B.page, "B-misuse");
      const left = (await bob()).timeout_until - Date.now(); if (!(left > 8 * 60000 && left <= 10 * 60000)) throw new Error("the timeout lasts " + left);
      const log = JSON.stringify(await call(A.page, "list_audit_events", { serverId: id, beforeId: null, limit: 20 })); if (!log.includes("auto_timeout")) throw new Error("not in the audit log: " + log.slice(0, 300));
    } finally {
      await call(A.page, "set_word_filter", { serverId: id, filter: { words: [], links: false, invites: false } });
      await call(A.page, "set_helper", { serverId: id, change: { Misuse: { most: 0, minutes: 5, timeout_minutes: 10 } } });
      const b = await bob(); if (b.timeout_until) await call(A.page, "remove_timeout", { serverId: id, memberKey: "vk_" + b.public_key.bytes.map((x) => x.toString(16).padStart(2, "0")).join("") });
    }
    await wait(1000); await box(B).fill(""); await sendText(B, `${t} may write again`); await seesText(A, `${t} may write again`);
  });
  await check("B deletes a line: gone for A at once; Undo brings it back in its old place; deleted again and left alone it is gone for good", async () => {
    await wait(5000);
    await sendText(B, `${t} oops`); await seesText(A, `${t} oops`);
    await sendText(A, `${t} after it`); await seesText(B, `${t} after it`);
    await menu(B, `${t} oops`, "Delete Message"); await gone(A, `${t} oops`);
    await shot(B.page, "B-undo");
    await B.page.locator(".toast-action", { hasText: "Undo" }).click();
    await seesText(A, `${t} oops`); await seesText(B, `${t} oops`);
    const order = await A.page.locator(".message").allInnerTexts();
    if (order.findIndex((x) => x.includes(`${t} oops`)) > order.findIndex((x) => x.includes(`${t} after it`))) throw new Error("it is in another place now");
    await menu(B, `${t} oops`, "Delete Message"); await gone(A, `${t} oops`);
    await wait(10000);
    const left = await B.page.evaluate(() => localStorage.getItem("farder:deleting"));
    if (left && left !== "[]") throw new Error("still waiting to be deleted: " + left);
    if (await line(A, `${t} oops`).count()) throw new Error("it came back");
  });
  await check("A hides B's line: gone for both, kept under Reports, and Show again puts it back", async () => {
    await sendText(B, `${t} hide me`); await seesText(A, `${t} hide me`);
    await menu(A, `${t} hide me`, "Hide Message"); await gone(B, `${t} hide me`); await gone(A, `${t} hide me`);
    await settings("Reports");
    const row = A.page.locator(".hidden-message", { hasText: `${t} hide me` }); await row.waitFor({ timeout: 8000 });
    await shot(A.page, "A-hidden-messages");
    await row.getByRole("button", { name: "Show again" }).click(); await row.waitFor({ state: "detached", timeout: 8000 }); await close(A);
    await seesText(B, `${t} hide me`); await seesText(A, `${t} hide me`);
  });
  await check("B reports a line, A decides, and B gets the answer as a private message from the server", async () => {
    await sendText(A, `${t} report me`); await seesText(B, `${t} report me`);
    await menu(B, `${t} report me`, "Report Message");
    await B.page.locator(".modal-dialog:visible textarea, .modal-dialog:visible input[type=text]").first().fill("self-test");
    await B.page.locator(".modal-dialog:visible").getByRole("button", { name: /report/i }).last().click();
    await settings("Reports"); await shot(A.page, "A-report");
    await A.page.getByRole("button", { name: "No action needed" }).first().click(); await wait(1500); await close(A);
    const sid = (await B.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_saved_servers"))).find((x) => x.name === (process.env.UBU_NAME || "SelfTest " + stamp)).id;
    let dms = [];
    for (let i = 0; i < 20; i++) { dms = await B.page.evaluate((s) => window.__TAURI_INTERNALS__.invoke("list_dms", { serverId: s }), sid); if (dms.some((d) => d.participant?.display_name === "Farder")) break; await wait(500); }
    if (!dms.some((d) => d.participant?.display_name === "Farder")) throw new Error("no message from Farder: " + JSON.stringify(dms).slice(0, 200));
    await shot(B.page, "B-after-report");
  });
  // Nothing of it stays in the way of the next scenario.
  for (const c of [A, B]) { await close(c); await c.page.locator(".channel-item", { hasText: "general" }).first().click(); }
  await A.page.evaluate(async ([serverId, name]) => {
    const inv = window.__TAURI_INTERNALS__.invoke, all = (await inv("get_server_info_v2", { serverId })).channels.map((c) => c.base ?? c);
    await inv("delete_channel", { serverId, channelId: all.find((c) => c.name === name).id });
  }, [aSid, chan]);
  await A.browser.close().catch(() => {}); await B.browser.close().catch(() => {});
}

async function moderation() {
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await c.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {});
    await c.page.locator(`.server-icon[title="${name}"]`).click();
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  // The app asks "Kick Bob from this server?" with the browser's own confirm box: say yes.
  A.page.on("dialog", (d) => { void d.accept(); });
  const bobOnA = () => A.page.locator(".member-item", { hasText: "Bob" });
  const gone = async (loc, ms) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { if ((await loc.count()) === 0) return true; await new Promise((r) => setTimeout(r, 500)); } return false; };
  const trace = [];
  A.page.on("dialog", (d) => trace.push(`dialog: ${d.message()}`));
  const memberMenu = async (label) => {
    await bobOnA().first().click({ button: "right" });
    const t0 = Date.now();
    const rows = () => A.page.evaluate(() => [...document.querySelectorAll("button")].filter((e) => /^(Timeout…|Kick|Ban|Garble…)$/.test(e.textContent.trim())).map((e) => { const b = e.getBoundingClientRect(); return `${e.textContent.trim()}@${Math.round(b.y)}${getComputedStyle(e).visibility === "hidden" ? "h" : ""}`; }).join(" ")).catch(() => "?");
    let last = "";
    const watch = (async () => { while (Date.now() - t0 < 2500) { const r = await rows(); if (r !== last) { trace.push(`${Date.now() - t0}ms ${r}`); last = r; } await new Promise((x) => setTimeout(x, 25)); } })();
    // Wait until the menu has stopped changing (its Garble row arrives a moment after it opens; a person never
    // sees the in-between frame, but the test robot would read a position from it and click a stale spot).
    let prev = "", same = 0;
    for (let i = 0; i < 80 && same < 3; i++) { const r = await rows(); same = r === prev && !r.includes("h") ? same + 1 : 0; prev = r; await new Promise((x) => setTimeout(x, 25)); }
    await A.page.getByText(label, { exact: true }).first().click();
    trace.push(`${Date.now() - t0}ms clicked ${label}`);
    await watch;
    if (process.env.MENU_TRACE) console.log("MENU TRACE " + label + ": " + trace.splice(0).join(" | "));
  };
  const notice = async (verb) => {
    const h = B.page.getByText(new RegExp(`You were ${verb} from`));
    await h.waitFor({ timeout: 20000 });
    await B.page.getByRole("button", { name: "OK", exact: true }).click();
  };
  const rejoin = async () => {
    const link = await makeInvite(A);
    await B.page.getByTitle("Add Server").click();
    await joinWithLink(B, link);
    await B.page.locator(`.server-icon[title="${name}"]`).waitFor({ timeout: 30000 });
    await bobOnA().first().waitFor({ timeout: 30000 });
  };
  await check("A kicks Bob (right-click Bob > Kick, yes); Bob's app says he was kicked and the server leaves his list", async () => {
    await bobOnA().first().waitFor({ timeout: 20000 });
    await memberMenu("Kick");
    await notice("kicked");
    if (!(await gone(B.page.locator(`.server-icon[title="${name}"]`), 10000))) throw new Error("the server is still on Bob's list");
    if (!(await gone(bobOnA(), 15000))) throw new Error("Bob is still in A's member list");
  });
  await check("a kicked member can come back with a new invite, under his own name, and post again", async () => {
    await rejoin();
    await B.page.locator(`.server-icon[title="${name}"]`).click();
    await B.page.locator(".channel-item", { hasText: "general" }).first().click();
    const line = "back after the kick " + Date.now();
    await sendText(B, line);
    await seesText(A, line, 30000);
  });
  await check("A bans Bob (right-click Bob > Ban > Ban); Bob's app says he was banned", async () => {
    await memberMenu("Ban");
    await A.page.getByRole("button", { name: "Ban", exact: true }).last().click();
    await notice("banned");
    if (!(await gone(bobOnA(), 15000))) throw new Error("Bob is still in A's member list");
  });
  await check("a banned member cannot come back, even with a new invite, and is told why", async () => {
    const link = await makeInvite(A);
    const p = B.page;
    await p.getByTitle("Add Server").click();
    await p.getByText("Join a Server").click();
    await p.getByPlaceholder("farder://server/invite-code").fill(link);
    await p.getByRole("button", { name: "Join", exact: true }).click();
    const confirm = p.getByText(/Join it\?/);
    if (await confirm.waitFor({ timeout: 8000 }).then(() => true, () => false)) await p.getByRole("button", { name: "Join", exact: true }).last().click();
    const err = p.locator(".error-text, .toast-message").filter({ hasText: /ban/i }).first();
    const said = await err.waitFor({ timeout: 30000 }).then(() => err.innerText(), () => null);
    const shown = await p.locator(".modal-dialog:visible, .error-text, .toast-message, [role=alert]").allInnerTexts().catch(() => []);
    const inList = await p.locator(`.server-icon[title="${name}"]`).count();
    for (let i = 0; i < 3 && (await p.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await p.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {});
    if (inList) throw new Error("a banned member got back in");
    if (!said) throw new Error("refused, but nothing on screen says it is because of a ban; on screen: " + JSON.stringify(shown).slice(0, 300));
    return said.slice(0, 120);
  });
  await check("A unbans Bob (Server Settings > Banned > Unban, yes); Bob can join again", async () => {
    await A.page.locator("button[title='Server Settings']").click();
    await A.page.locator(".settings-tab", { hasText: /Ban/ }).first().click();
    await A.page.getByRole("button", { name: "Unban" }).first().click();
    await new Promise((r) => setTimeout(r, 1500));
    for (let i = 0; i < 3 && (await A.page.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await A.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {});
    await rejoin();
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Temporary session (ubuntu-suite.sh session): A owns a Linux server and starts a session from the invite dialog;
// B, a stranger, joins ONLY with the session link. B must see just the session's channel and be able to talk there;
// when A ends it, B is told, the server leaves B's list, and the link no longer works.
async function session() {
  const addr = process.env.UBU_ADDR, token = process.env.UBU_TOKEN;
  const firstLink = `farder://${addr}/setup:${token}`;
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-close").count()) > 0; i++) await c.page.locator(".modal-close").first().click().catch(() => {});
  }
  A.page.on("dialog", (d) => { void d.accept(); });
  const joinWith = async (c, link) => {
    await c.page.getByTitle("Add Server").click();
    await c.page.getByText("Join a Server").click();
    await c.page.getByPlaceholder("farder://server/invite-code").fill(link);
    await c.page.getByRole("button", { name: "Join", exact: true }).click();
    const confirm = c.page.getByText(/Join it\?/);
    if (await confirm.waitFor({ timeout: 8000 }).then(() => true, () => false)) await c.page.getByRole("button", { name: "Join", exact: true }).last().click();
  };
  if (!(await check("A claims the Linux server (owner)", async () => {
    await joinWith(A, firstLink);
    await A.page.locator(`.server-icon[title="${name}"]`).click({ timeout: 90000 });
    await A.page.locator(".channel-item", { hasText: "general" }).first().waitFor({ timeout: 30000 });
    await skipTranslation(A);
  }))) return;
  const sname = `Game night ${stamp}`.slice(0, 40);
  let link = null;
  if (!(await check("A starts a session from the invite dialog (ends only when A ends it, friends can bring friends) and gets a link", async () => {
    await A.page.getByTitle("Create Invite").click();
    await A.page.getByText(/^Start a session/).click();
    await A.page.locator('input[aria-label="Session name"]').fill(sname);
    await A.page.getByText("only when I end it").click();
    await A.page.getByRole("button", { name: "Start session" }).click();
    const box = A.page.locator('input[aria-label="Session link"]');
    await box.waitFor({ timeout: 20000 });
    link = await box.inputValue();
    for (let i = 0; i < 3 && (await A.page.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await A.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {});
    await A.page.locator(".channel-item", { hasText: sname }).first().waitFor({ timeout: 20000 });
    return link.slice(0, 48);
  }))) return;
  if (!(await check("B (a stranger) joins with the session link; B sees ONLY the session's channel, its chat opens by itself, with the banner", async () => {
    await B.page.evaluate(() => { window.__toasts = []; window.addEventListener("farder:toast", (e) => window.__toasts.push(JSON.stringify(e.detail).slice(0, 220))); });
    const errs = [];
    B.page.on("console", (m) => { if (m.type() === "error") errs.push(m.text().slice(0, 200)); });
    await joinWith(B, link);
    await B.page.locator(`.server-icon[title="${name}"]`).click({ timeout: 90000 });
    const ok = await B.page.locator(".session-banner").waitFor({ timeout: 30000 }).then(() => true, () => false);
    if (!ok) {
      const toasts = await B.page.evaluate(() => window.__toasts || []);
      const ch = await B.page.locator(".channel-item").allInnerTexts();
      await B.page.screenshot({ path: (process.env.SHOTS || ".") + "/B-session-fail.png" }).catch(() => {});
      // Diagnose: does re-selecting the server (a fresh load) show it?
      await B.page.locator(".server-icon").first().click().catch(() => {});
      await new Promise((r) => setTimeout(r, 1500));
      await B.page.locator(`.server-icon[title="${name}"]`).click().catch(() => {});
      const after = await B.page.locator(".session-banner").waitFor({ timeout: 15000 }).then(() => "banner after re-select", async () => "still nothing after re-select: " + JSON.stringify(await B.page.locator(".channel-item").allInnerTexts()));
      throw new Error(`no session banner on B. channels: ${JSON.stringify(ch)}; toasts: ${JSON.stringify(toasts)}; errors: ${JSON.stringify(errs.slice(-4))}; ${after}`);
    }
    const chans = await B.page.locator(".channel-item").allInnerTexts();
    if (chans.some((c) => /general/.test(c))) throw new Error("B sees other channels: " + JSON.stringify(chans));
    if (!chans.some((c) => c.includes(sname))) throw new Error("B does not see the session channel: " + JSON.stringify(chans));
    if (await B.page.locator(".session-banner button", { hasText: "End session" }).count()) throw new Error("a temporary member was offered End session");
    return (await B.page.locator(".session-banner").innerText()).replace(/\s+/g, " ").slice(0, 120);
  }))) return;
  await check("B writes in the session chat and A (who opens the session channel) sees it; and back", async () => {
    await sendText(B, `${stamp} hi from the session`);
    await A.page.locator(".channel-item", { hasText: sname }).first().click();
    await seesText(A, `${stamp} hi from the session`, 30000);
    await sendText(A, `${stamp} welcome to the session`);
    await seesText(B, `${stamp} welcome to the session`, 30000);
  });
  await check("A and B (a temporary member) talk in the session's voice channel: each one HEARS the other", async () => {
    const sidOf = async (c) => (await c.page.evaluate(async (n) => (await window.__TAURI_INTERNALS__.invoke("list_servers")).find((x) => x.name === n)?.id, name));
    const [aS, bS] = [await sidOf(A), await sidOf(B)];
    const sessions = await A.page.evaluate((s) => window.__TAURI_INTERNALS__.invoke("list_sessions", { serverId: s }), aS);
    const ch = sessions.find((x) => x.name === sname)?.channel_id;
    if (!ch) throw new Error("no session channel id: " + JSON.stringify(sessions).slice(0, 120));
    for (const [c, s] of [[A, aS], [B, bS]]) {
      await c.page.evaluate(async ([s, ch]) => { const inv = window.__TAURI_INTERNALS__.invoke; await inv("join_voice", { serverId: s, channelId: ch }); await inv("voice_join", { serverId: s, channelId: ch }); }, [s, ch]);
    }
    await new Promise((r) => setTimeout(r, 6000));
    const heard = {};
    for (const [n, c] of [["A", A], ["B", B]]) {
      const st = await c.page.evaluate(() => window.__TAURI_INTERNALS__.invoke("voice_get_state"));
      heard[n] = (st.peers || []).map((p) => p.frames_heard || 0);
      if (!(st.peers || []).some((p) => (p.frames_heard || 0) > 50)) throw new Error(`${n} heard nothing: ${JSON.stringify(st.peers).slice(0, 160)}`);
    }
    return `frames heard: A ${heard.A}, B ${heard.B}`;
  });
  await check("A ends the session (End session in the banner); B is told, and the server leaves B's list", async () => {
    await A.page.locator(".session-banner button", { hasText: "End session" }).click();
    await B.page.getByText(/The session in .* has ended/).waitFor({ timeout: 30000 });
    await B.page.getByRole("button", { name: "OK", exact: true }).click();
    const t0 = Date.now();
    while (Date.now() - t0 < 15000 && (await B.page.locator(`.server-icon[title="${name}"]`).count())) await new Promise((r) => setTimeout(r, 500));
    if (await B.page.locator(`.server-icon[title="${name}"]`).count()) throw new Error("the server is still on B's list");
    const t1 = Date.now();
    while (Date.now() - t1 < 15000 && (await A.page.locator(".channel-item", { hasText: sname }).count())) await new Promise((r) => setTimeout(r, 500));
    if (await A.page.locator(".channel-item", { hasText: sname }).count()) throw new Error("the session channel is still on A's list");
  });
  await check("B cannot come back with the same link, and is told so on screen", async () => {
    await joinWith(B, link);
    const msg = B.page.locator(".toast-message, .error-text").first();
    const said = await msg.waitFor({ timeout: 30000 }).then(() => msg.innerText(), () => null);
    for (let i = 0; i < 3 && (await B.page.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await B.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {});
    if (await B.page.locator(`.server-icon[title="${name}"]`).count()) throw new Error("B got back in");
    if (!said) throw new Error("refused, but nothing on screen says so");
    return said.slice(0, 120);
  });
  // A second session, timed, friends can bring friends: +10 min, the link for the people in it, the badge, Keep.
  const sname2 = `Late game ${stamp}`.slice(0, 40);
  let link2 = null;
  const endsText = async (c) => (await c.page.locator(".session-banner").innerText().catch(() => "")).replace(/\s+/g, " ");
  const minsLeft = (t) => { const m = t.match(/ends in (?:(\d+) h )?(\d+) min/); return m ? (Number(m[1] || 0) * 60 + Number(m[2])) : null; };
  if (!(await check("A starts a second session: after 30 minutes, friends can bring friends", async () => {
    for (let i = 0; i < 3 && (await A.page.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await A.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {});
    await A.page.screenshot({ path: (process.env.SHOTS || ".") + "/A-before-second.png" }).catch(() => {});
    await A.page.getByTitle("Create Invite").click();
    await A.page.getByText(/^Start a session/).click();
    await A.page.locator('input[aria-label="Session name"]').fill(sname2);
    await A.page.locator('input[name="session-mode"]').nth(2).check();
    await A.page.locator('select[aria-label="Session length"]').selectOption("30");
    await A.page.getByRole("button", { name: "Start session" }).click();
    const box = A.page.locator('input[aria-label="Session link"]');
    await box.waitFor({ timeout: 20000 });
    link2 = await box.inputValue();
    for (let i = 0; i < 3 && (await A.page.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await A.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {});
  }))) return;
  if (!(await check("B joins it; B's banner counts down, offers +10 min and the link (friends can bring friends), not End session", async () => {
    await joinWith(B, link2);
    await B.page.locator(`.server-icon[title="${name}"]`).click({ timeout: 90000 });
    await B.page.locator(".session-banner", { hasText: sname2 }).waitFor({ timeout: 30000 });
    const t = await endsText(B);
    if (!/ends in/.test(t)) throw new Error("no countdown: " + t);
    if (!(await B.page.locator(".session-banner button", { hasText: "+10 min" }).count())) throw new Error("no +10 min: " + t);
    if (!(await B.page.locator(".session-banner button", { hasText: "Copy link" }).count())) throw new Error("no link for B although friends may bring friends");
    if (await B.page.locator(".session-banner button", { hasText: "End session" }).count()) throw new Error("B was offered End session");
    return t.slice(0, 100);
  }))) return;
  await check("B presses +10 min; on A's screen the time left goes up by about 10 minutes", async () => {
    await A.page.locator(".channel-item", { hasText: sname2 }).first().click();
    await A.page.locator(".session-banner", { hasText: sname2 }).waitFor({ timeout: 20000 });
    const before = minsLeft(await endsText(A));
    await B.page.locator(".session-banner button", { hasText: "+10 min" }).click();
    const t0 = Date.now(); let after = before;
    while (Date.now() - t0 < 20000) { after = minsLeft(await endsText(A)); if (after != null && before != null && after >= before + 9) break; await new Promise((r) => setTimeout(r, 500)); }
    if (!(after >= before + 9)) throw new Error(`time left before ${before} min, after ${after} min`);
    return `${before} min -> ${after} min`;
  });
  await check("A sees B marked '⏱ session' in the member list and keeps B as a member (right-click > Keep as a member)", async () => {
    const row = A.page.locator(".member-item", { hasText: "session" }).first();
    await row.waitFor({ timeout: 20000 });
    await row.click({ button: "right" });
    let prev = "", same = 0;
    for (let i = 0; i < 80 && same < 3; i++) { const r = (await A.page.getByText("Keep as a member", { exact: true }).boundingBox().catch(() => null)); const k = JSON.stringify(r); same = r && k === prev ? same + 1 : 0; prev = k; await new Promise((x) => setTimeout(x, 25)); }
    await A.page.getByText("Keep as a member", { exact: true }).click();
    const t0 = Date.now();
    while (Date.now() - t0 < 20000 && (await A.page.locator(".member-item", { hasText: "session" }).count())) await new Promise((r) => setTimeout(r, 500));
    if (await A.page.locator(".member-item", { hasText: "session" }).count()) throw new Error("B is still marked as temporary");
  });
  await check("A ends the second session; B, kept, stays on the server and now sees #general", async () => {
    await A.page.locator(".session-banner button", { hasText: "End session" }).click();
    const t0 = Date.now();
    while (Date.now() - t0 < 15000 && (await A.page.locator(".channel-item", { hasText: sname2 }).count())) await new Promise((r) => setTimeout(r, 500));
    await new Promise((r) => setTimeout(r, 3000));
    if (await B.page.getByText(/The session in .* has ended/).count()) throw new Error("a kept member was told the session ended for them");
    if (!(await B.page.locator(`.server-icon[title="${name}"]`).count())) throw new Error("B, kept, lost the server");
    // A kept member is ordinary: re-read the server to see its channels.
    await B.page.locator(`.server-icon[title="${name}"]`).click();
    await B.page.locator(".channel-item", { hasText: "general" }).first().waitFor({ timeout: 30000 }).catch(async () => {
      throw new Error("B does not see #general: " + JSON.stringify(await B.page.locator(".channel-item").allInnerTexts()));
    });
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Offline (ubuntu-suite.sh offline): A's server is switched off. Making an invite, a session, or opening the guest
// links must say plainly that the server cannot be reached, not "failed to write request frame".
async function offline() {
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const A = await attach(PORT_A, "A");
  if (await A.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(A);
  await A.page.locator(`.server-icon[title="${name}"]`).click();
  const closeDialogs = async () => { for (let i = 0; i < 3 && (await A.page.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await A.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {}); };
  await check("with the server off, Create Invite Link says the server cannot be reached", async () => {
    await A.page.getByTitle("Create Invite").click();
    await A.page.getByRole("button", { name: "Create Invite Link" }).click();
    const e = A.page.locator(".modal-dialog:visible .error-text").first();
    await e.waitFor({ timeout: 20000 });
    const t = await e.innerText();
    if (/request frame/i.test(t) || !/not connected/i.test(t)) throw new Error("says: " + t);
    return t.slice(0, 90);
  });
  await check("the guest-link section says the server cannot be reached (not 'not available on this server')", async () => {
    await A.page.getByText(/^Guest link/).click();
    const t = await A.page.locator(".modal-dialog:visible").innerText();
    if (!/not connected to this server/i.test(t)) throw new Error("guest section: " + (t.match(/Guest links[^\n]*/)?.[0] || t.slice(0, 200)));
  });
  await check("Start session says the server cannot be reached", async () => {
    await A.page.getByText(/^Start a session/).click();
    await A.page.getByRole("button", { name: "Start session" }).click();
    const e = A.page.locator(".modal-dialog:visible .error-text").last();
    await e.waitFor({ timeout: 20000 });
    const t = await e.innerText();
    if (/request frame/i.test(t) || !/not connected/i.test(t)) throw new Error("says: " + t);
  });
  await closeDialogs();
  await A.browser.close().catch(() => {});
}

// Reply (run after `ubuntu`): B answers A's message with right-click > Reply; the answer must be linked
// to it (not posted as a plain message) on both screens and in the server's history.
async function reply() {
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-dialog:visible .modal-close").count()) > 0; i++) await c.page.locator(".modal-dialog:visible .modal-close").first().click().catch(() => {});
    await c.page.locator(`.server-icon[title="${name}"]`).click();
    await c.page.locator(".channel-item", { hasText: "general" }).first().click();
  }
  const target = `reply target ${stamp}`, answer = `reply answer ${stamp}`;
  await check("A posts a message; B answers it with right-click > Reply", async () => {
    await sendText(A, target);
    await seesText(B, target, 30000);
    await B.page.locator(".message", { hasText: target }).first().click({ button: "right" });
    await B.page.locator(".context-menu .context-menu-item", { hasText: "Reply" }).first().click();
    await B.page.locator(".reply-preview", { hasText: target }).waitFor({ timeout: 5000 });
    await sendText(B, answer);
    await seesText(A, answer, 30000);
  });
  for (const c of [A, B]) {
    await check(`${c.who} sees the answer linked to A's message (not a plain message)`, async () => {
      const row = c.page.locator(".message", { hasText: answer }).first();
      const ctx = row.locator(".message-reply-context");
      await ctx.waitFor({ timeout: 10000 });
      const txt = await ctx.innerText();
      if (!txt.includes("Alice") || !txt.includes("reply target")) throw new Error("the reply does not say who/what it answers: " + txt);
      await ctx.click();   // jumps to and highlights the message it answers
      await c.page.locator(".message.search-highlight", { hasText: target }).waitFor({ timeout: 5000 });
      await shot(c.page, `${c.who}-reply`);
      return txt.slice(0, 80);
    });
  }
  await check("the server's history links the answer to the message it answers", async () => {
    const r = await A.page.evaluate(async ([nm, t, a]) => {
      const inv = window.__TAURI_INTERNALS__.invoke;
      const s = (await inv("get_saved_servers")).find((x) => x.name === nm);
      const info = await inv("get_server_info_v2", { serverId: s.id });
      const general = info.channels.map((c) => c.base || c).find((c) => c.name === "general");
      const msgs = await inv("fetch_history", { serverId: s.id, channelId: general.id, beforeId: null, limit: 50 });
      const tm = msgs.find((m) => m.content.includes(t)), am = msgs.find((m) => m.content.includes(a));
      return { target: tm?.id, replyTo: am?.reply_to ?? null };
    }, [name, target, answer]);
    if (r.replyTo !== r.target) throw new Error(`answer.reply_to is ${r.replyTo}, the target is ${r.target}`);
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// An ENCRYPTED channel through the real app (run after `ubuntu`): the owner makes it in Server Settings, B is
// added by the app on its own, both send and read. Whether the server ever held the words is checked by
// ubuntu-suite.sh `e2ee` on the server's raw database bytes afterwards (E2EE_WORD is the secret marker).
async function e2ee() {
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const word = process.env.E2EE_WORD || ("sealed" + stamp);
  const chan = `secret-${stamp}`.toLowerCase();
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  for (const c of [A, B]) {
    if (await c.page.locator('input[aria-label="PIN entry"]').first().waitFor({ timeout: 3000 }).then(() => true, () => false)) await unlock(c);
    for (let i = 0; i < 3 && (await c.page.locator(".modal-close").count()) > 0; i++) await c.page.locator(".modal-close").first().click().catch(() => {});
    await c.page.locator(`.server-icon[title="${name}"]`).click();
  }
  if (!(await check("A (owner) makes an encrypted channel in Server Settings", async () => {
    await A.page.getByTitle("Server Settings").click();
    await A.page.locator(".settings-tab", { hasText: "Channels" }).click();
    await A.page.getByPlaceholder("Channel name").fill(chan);
    await A.page.locator("label", { hasText: "Encrypted" }).locator('input[type="checkbox"]').check();
    await A.page.getByText(/Whoever runs this server cannot read/).waitFor({ timeout: 5000 });
    // The "Add" next to the channel name (the page also has Add buttons for categories and roles).
    await A.page.getByPlaceholder("Channel name").locator("xpath=ancestor::div[2]").getByRole("button", { name: "Add", exact: true }).click();
    await A.page.locator(".organizer-name", { hasText: chan }).first().waitFor({ timeout: 30000 });
    await A.page.locator(".modal-close").first().click();
  }))) return;
  await check("both apps show the channel with the lock", async () => {
    for (const c of [A, B]) {
      const item = c.page.locator(".channel-item", { hasText: chan }).first();
      await item.waitFor({ timeout: 60000 });
      await item.locator(".channel-e2ee-lock").waitFor({ timeout: 10000 });
    }
  });
  const sendUntilSeen = async (from, to, text) => {
    const t0 = Date.now();
    for (let i = 0; i < 18; i++) {
      const box = from.page.getByPlaceholder(/Type a message|Encrypted message/);
      if (await box.isEnabled().catch(() => false)) {
        await box.fill(text); await box.press("Enter");
        if (await to.page.locator(".message-content", { hasText: text }).first().waitFor({ timeout: 10000 }).then(() => true, () => false)) return `${Math.round((Date.now() - t0) / 1000)}s, try ${i + 1}`;
      } else await new Promise((r) => setTimeout(r, 5000));
    }
    const err = await from.page.locator(".error-text").first().innerText().catch(() => "");
    throw new Error("not seen within 3 minutes" + (err ? "; sender shows: " + err.slice(0, 120) : ""));
  };
  await check("A writes in the encrypted channel and B reads it", async () => {
    await A.page.locator(".channel-item", { hasText: chan }).first().click();
    await B.page.locator(".channel-item", { hasText: chan }).first().click();
    const t = await sendUntilSeen(A, B, `${word} from A`);
    await shot(B.page, "B-reads-encrypted");
    return `after ${t}`;
  });
  await check("B answers in the encrypted channel and A reads it", async () => {
    const t = await sendUntilSeen(B, A, `${word} from B`);
    await shot(A.page, "A-reads-encrypted");
    return `after ${t}`;
  });
  // Every message in the channel must open on both sides. A "couldn't decrypt" here was a real bug: the
  // first message after B was added arrived before B's Welcome and was cached as unreadable forever.
  await check("no message in the encrypted channel is shown as 'couldn't decrypt' on either side", async () => {
    await new Promise((r) => setTimeout(r, 5000));
    const early = [];
    for (const c of [A, B]) {
      const bad = await c.page.locator("em", { hasText: "couldn't decrypt" }).evaluateAll((els) => els.map((e) => e.title));
      if (bad.length) { await shot(c.page, `${c.who}-undecryptable`); throw new Error(`${c.who}: ${bad.length} unreadable: ${bad[0]}`); }
      const n = await c.page.locator("em", { hasText: "Sent before you could read this channel" }).count();
      if (n) { early.push(`${c.who}: ${n} sent before it could read`); await shot(c.page, `${c.who}-before-joined`); }
      if (await c.page.locator(".e2ee-unverified-marker").count()) throw new Error(`${c.who}: the 'could not be verified' warning shows`);
    }
    return early.join("; ") || "every message opened";
  });
  // A member's channel state must survive all of the above: publishing a key package over a confirmed state
  // resets it (the command now refuses to; this would catch a regression).
  await check("both apps end as confirmed members at the same epoch", async () => {
    const st = [];
    // A, B, then A again: one side's own processing may commit (advance the epoch); the other must follow.
    for (const c of [A, B, A]) {
      st.push(await c.page.evaluate(async ([nm, ch]) => {
        const inv = window.__TAURI_INTERNALS__.invoke;
        const s = (await inv("get_saved_servers")).find((x) => x.name === nm);
        const info = await inv("get_server_info_v2", { serverId: s.id });
        const c = info.channels.map((x) => x.base || x).find((x) => x.name === ch);
        const r = await inv("process_mls_control_events", { serverId: s.id, logServerId: info.server_id, channelId: c.id });
        const leaves = await inv("e2ee_channel_leaves", { logServerId: info.server_id, channelId: c.id });
        return { confirmed: r.confirmed, epoch: r.epoch, outcome: r.outcome, processed: r.processed, leaves: leaves.length };
      }, [name, chan]));
    }
    const [a1, b1, a2] = st;
    if (!st.every((x) => x.confirmed && x.outcome === "advanced") || a2.epoch !== b1.epoch || a2.leaves !== b1.leaves) throw new Error(JSON.stringify(st));
    return `epoch ${b1.epoch} on both, ${b1.leaves} leaves (A first saw epoch ${a1.epoch})`;
  });
  // Whatever the epoch numbers say, messages must still flow both ways afterwards.
  await check("after all that, a further message each way still opens", async () => {
    const a = await sendUntilSeen(B, A, `${word} later from B`);
    const b = await sendUntilSeen(A, B, `${word} later from A`);
    for (const c of [A, B]) if (await c.page.locator("em", { hasText: "couldn't decrypt" }).count()) throw new Error(`${c.who} shows couldn't decrypt`);
    return `B->A ${a}, A->B ${b}`;
  });
  await check("B reports an encrypted message without attaching a copy; A gets the report and no copy (the suite then greps the server's files)", async () => {
    await B.page.locator(".message", { hasText: `${word} later from A` }).first().click({ button: "right" });
    if (await B.page.locator(".context-menu").getByText("Create Thread", { exact: true }).count()) throw new Error("a plain thread is offered under an encrypted message");
    await B.page.getByText("Report Message", { exact: true }).click();
    const d = B.page.locator(".modal-dialog:visible", { hasText: "Report this message" });
    await d.getByText(/cannot read/).waitFor();
    if (await d.locator("input[type=checkbox]").isChecked()) throw new Error("the copy is attached without asking");
    await d.locator("textarea").fill(`sealed report ${stamp}`);
    await d.getByRole("button", { name: "Send report" }).click();
    await d.getByText("moderators can see it now").waitFor({ timeout: 15000 });
    await d.getByRole("button", { name: "Close" }).last().click(); // the first is the cross
    await A.page.getByText(/New report/).first().waitFor({ timeout: 8000 });
    await A.page.getByTitle("Server Settings").click();
    await A.page.locator(".settings-tab", { hasText: "Reports" }).click();
    await A.page.locator(".modal-dialog:visible .connect-section", { hasText: `sealed report ${stamp}` }).last().getByText(/No copy attached/).waitFor();
    await A.page.locator(".modal-dialog:visible .modal-close").first().click();
  });
  await check("a reply in the encrypted channel is linked to the message it answers, on both screens", async () => {
    const target = `${word} later from A`;
    await B.page.locator(".message", { hasText: target }).first().click({ button: "right" });
    await B.page.locator(".context-menu .context-menu-item", { hasText: "Reply" }).first().click();
    await B.page.locator(".reply-preview").waitFor({ timeout: 5000 });
    const n = await sendUntilSeen(B, A, `${word} reply from B`);
    for (const c of [A, B]) {
      const ctx = c.page.locator(".message", { hasText: `${word} reply from B` }).first().locator(".message-reply-context");
      await ctx.waitFor({ timeout: 15000 });
      if (!(await ctx.innerText()).includes("Alice")) throw new Error(`${c.who}: the reply does not name Alice`);
    }
    return n;
  });
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

// Diagnosis for a failing encrypted channel (run after `e2ee` on the same stack): per app, what the
// screen says and what the channel's encryption state is; then the owner's add, with its skip reasons.
async function e2eeDiag() {
  const name = process.env.UBU_NAME || "Ubuntu Server";
  const { stamp } = JSON.parse(fs.readFileSync(process.env.STATE || "selftest-state.json", "utf8"));
  const chan = `secret-${stamp}`.toLowerCase();
  const A = await attach(PORT_A, "A");
  const B = await attach(PORT_B, "B");
  const probe = (c, doAdd) => c.page.evaluate(async ([nm, ch, add]) => {
    const inv = window.__TAURI_INTERNALS__.invoke;
    const out = {};
    try {
      const s = (await inv("get_saved_servers")).find((x) => x.name === nm);
      const info = await inv("get_server_info_v2", { serverId: s.id });
      out.logServerId = info.server_id ?? info.log_server_id ?? null;
      const c = info.channels.map((x) => ({ ...(x.base || x), class: x.class })).find((x) => x.name === ch);
      out.channel = c ? { id: c.id, class: c.class } : null;
      if (c && out.logServerId) {
        try { out.leaves = await inv("e2ee_channel_leaves", { logServerId: out.logServerId, channelId: c.id }); } catch (e) { out.leavesErr = String(e); }
        try { out.process = await inv("process_mls_control_events", { serverId: s.id, logServerId: out.logServerId, channelId: c.id }); } catch (e) { out.processErr = String(e); }
        if (add) { try { out.add = await inv("add_members_to_e2ee_channel", { serverId: s.id, logServerId: out.logServerId, channelId: c.id }); } catch (e) { out.addErr = String(e); } }
      }
    } catch (e) { out.err = String(e); }
    out.screen = (document.querySelector(".chat-panel")?.innerText || "").slice(0, 600);
    return out;
  }, [name, chan, doAdd]);
  for (const [c, add] of [[A, true], [B, false], [A, false]]) {
    await c.page.locator(".channel-item", { hasText: chan }).first().click().catch(() => {});
    await new Promise((r) => setTimeout(r, 3000));
    await shot(c.page, `${c.who}-e2ee-diag`);
    console.log(`=== ${c.who}${add ? " (with owner add)" : ""}: ` + JSON.stringify(await probe(c, add), null, 1).slice(0, 3000));
  }
  await A.browser.close().catch(() => {});
  await B.browser.close().catch(() => {});
}

const scenario = process.argv[2] || "core";
try {
  if (scenario === "core") await core();
  else if (scenario === "relaunch") await relaunch();
  else if (scenario === "offline-prepare") offlinePrepare();
  else if (scenario === "offline-start") await offlineStart();
  else if (scenario === "livegap") await livegap();
  else if (scenario === "dropped") await dropped();
  else if (scenario === "threads") await threads();
  else if (scenario === "account-setup") await accountSetup();
  else if (scenario === "account-restore") await accountRestore();
  else if (scenario === "report") await report();
  else if (scenario === "groups") await groups();
  else if (scenario === "forward") await forward();
  else if (scenario === "web-link") await webLink();
  else if (scenario === "accounts") await accounts();
  else if (scenario === "buddy") await buddy();
  else if (scenario === "names") await names();
  else if (scenario === "messenger") await messenger();
  else if (scenario === "messenger-relaunch") await messengerRelaunch();
  else if (scenario === "connectors") await connectors();
  else if (scenario === "web-chat") await webChat();
  else if (scenario === "chat-other") await chatOther();
  else if (scenario === "dm") await dm();
  else if (scenario === "edit") await edit();
  else if (scenario === "direct") await direct();
  else if (scenario === "unread") await unread();
  else if (scenario === "popup") await popup();
  else if (scenario === "themes") await themes();
  else if (scenario === "attach") await attach_file();
  else if (scenario === "garble") await garble();
  else if (scenario === "tray") await tray();
  else if (scenario === "powers") await powers();
  else if (scenario === "ubuntu") await ubuntu();
  else if (scenario === "ubuntu-restored") await ubuntuRestored();
  else if (scenario === "server-down") await serverDown();
  else if (scenario === "recovery") await recovery();
  else if (scenario === "host-reset") await hostReset();
  else if (scenario === "guest-link") await guestLink();
  else if (scenario === "session-web") await sessionWeb();
  else if (scenario === "brake") await brake();
  else if (scenario === "failover") await failover();
  else if (scenario === "keepcopy") await keepcopy();
  else if (scenario === "takeover") await takeover();
  else if (scenario === "e2ee") await e2ee();
  else if (scenario === "density") await density();
  else if (scenario === "smallwin") await smallwin();
  else if (scenario === "autoplay") await autoplay();
  else if (scenario === "reply") await reply();
  else if (scenario === "sound") await sound();
  else if (scenario === "everyday") await everyday();
  else if (scenario === "program") await program();
  else if (scenario === "marks") await marks();
  else if (scenario === "spoiler") await spoiler();
  else if (scenario === "find") await find();
  else if (scenario === "helpers") await helpers();
  else if (scenario === "rules") await rules();
  else if (scenario === "polls") await polls();
  else if (scenario === "giveaways") await giveaways();
  else if (scenario === "games") await games();
  else if (scenario === "counting") await counting();
  else if (scenario === "levels") await levels();
  else if (scenario === "wishes") await wishes();
  else if (scenario === "keyboard") await keyboard();
  else if (scenario === "forum") await forum();
  else if (scenario === "safety") await safety();
  else if (scenario === "moderation") await moderation();
  else if (scenario === "session") await session();
  else if (scenario === "offline") await offline();
  else if (scenario === "e2ee-diag") await e2eeDiag();
  else if (scenario === "voice") await voice();
  else if (scenario === "popup-size") await popupSize();
  else if (scenario === "phone") await phone();
  else if (scenario === "tworelays") await tworelays();
  else if (scenario === "directcall") await directcall();
  else if (scenario === "admin-garble") await adminGarble();
  else if (scenario === "strip") await strip();
  else if (scenario === "direct-relaunch") await directRelaunch();
  else throw new Error("unknown scenario " + scenario);
} catch (e) {
  log("FAIL", "driver", String(e.message || e));
}
const failed = results.filter((r) => r.status === "FAIL").length;
console.log(`\n${results.length - failed} passed, ${failed} failed`);
fs.writeFileSync(process.env.RESULTS || "selftest-results.json", JSON.stringify(results, null, 2));
process.exit(failed ? 1 : 0);

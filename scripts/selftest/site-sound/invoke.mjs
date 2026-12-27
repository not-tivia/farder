// invoke.mjs <port> <times>: switches the limit off and on that often, in the running app.
import { chromium } from "playwright-core";
const b = await chromium.connectOverCDP(`http://127.0.0.1:${process.argv[2]}`);
const p = b.contexts().flatMap((c) => c.pages()).find((p) => /tauri\.localhost\/(index\.html)?$/.test(p.url()));
for (let i = 0; i < Number(process.argv[3]); i++) for (const db of [0, -40]) {
  await p.evaluate((db) => window.__TAURI_INTERNALS__.invoke("set_audio_limits", { master: 1, maxDb: db }), db);
  await new Promise((r) => setTimeout(r, 2500));
}
process.exit(0);

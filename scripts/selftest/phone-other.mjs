// Somebody else for the phone to talk to: the Linux app on a screen nobody sees, which hosts "Tea room" and does what it is told.
// Runs inside the container of linux-app.sh, with port 4499 published. POST a piece of JS to it: `c` is the app, `L` linux-lib.mjs, `link` the invitation.
//   docker run -d --init -u 1000:1000 -p 127.0.0.1:4499:4499 --shm-size 512m -e HOME=/tmp/h -e APP=/bin2/farder-client -e OUT=/out --tmpfs /tmp/h:uid=1000 \
//     -v <folder with farder-client and farder-server>:/bin2:ro -v <empty folder>:/out -v "$PWD/scripts/selftest":/kit:ro -v <node folder>:/node:ro farder-linux-try /node/node /kit/phone-other.mjs
import http from "node:http"; import * as L from "./linux-lib.mjs";
const c = new L.App("B", 0); await L.sound("B"); await c.start(); await L.person(c, "Dora");
await c.click(L.text("Create a Server")); await c.type('//input[@placeholder="My Awesome Server"]', "Tea room"); await c.click(L.button("Next")); await c.click(L.button("Create Server")); await c.sees("general", 60000); await L.skip(c);
await c.click('//*[@title="Create Invite"]'); await c.click(L.button("Create Invite Link")); await L.wait(4000);
const link = await c.js("return document.querySelector('.invite-link-display input').value"); await c.click('//*[contains(@class,"modal-close")]');
const F = Object.getPrototypeOf(async () => {}).constructor;
http.createServer((q, r) => { let b = ""; q.on("data", (d) => (b += d)); q.on("end", async () => { try { r.end(JSON.stringify(await new F("c", "L", "link", b)(c, L, link)) ?? "null"); } catch (e) { r.statusCode = 500; r.end(String(e)); } }); }).listen(4499, "0.0.0.0", () => console.log("READY", link));

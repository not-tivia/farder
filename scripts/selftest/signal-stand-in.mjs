// Stands in for signal-cli (its jsonRpc mode) in the self-test: `FARDER_TEST_SIGNAL=<this file>`. Nobody is asked, nothing leaves this computer.
// Linking works by itself after 1.5 s, unless the file "never" lies in its folder. Afterwards ann writes, and answers whatever is sent to her.
import fs from "node:fs"; import path from "node:path"; import readline from "node:readline";
const dir = process.argv[process.argv.indexOf("--config") + 1], mark = path.join(dir, "linked");
const ME = "eeeeeeee-0000-4000-8000-000000000009", ANN = "aaaaaaaa-0000-4000-8000-000000000001", LILY = "aaaaaaaa-0000-4000-8000-000000000002";
const out = (o) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...o }) + "\n");
let stamp = Date.now();
const from = (message, more = {}) => out({ method: "receive", params: { envelope: { sourceUuid: ANN, sourceNumber: "+15550001", sourceName: "Ann Signal", timestamp: ++stamp, dataMessage: { timestamp: stamp, message, ...more } }, account: "+15550009" } });
const people = [{ uuid: ANN, name: "Ann Signal" }, { uuid: LILY, name: "", profile: { givenName: "Lily", familyName: "Quiet" } }, { uuid: ME, name: "me" }];
process.stderr.write("INFO  a line of its own log\n");
if (fs.existsSync(mark)) setTimeout(() => from("hello from signal"), 2000);
readline.createInterface({ input: process.stdin }).on("line", (l) => {
  const { id, method, params: p = {} } = JSON.parse(l), ok = (result) => out({ id, result }), no = (message) => out({ id, error: { code: -1, message, data: null } });
  if (method === "listAccounts") ok(fs.existsSync(mark) ? [{ number: "+15550009", aci: ME }] : []);
  else if (method === "startLink") ok({ deviceLinkUri: "sgnl://linkdevice?uuid=stand-in&pub_key=stand-in" });
  else if (method === "finishLink") { if (!fs.existsSync(path.join(dir, "never"))) setTimeout(() => { fs.writeFileSync(mark, p.deviceName); ok({ number: "+15550009", aci: ME }); }, 1500); }
  else if (method === "listContacts") ok(people);
  else if (method === "listGroups") ok([{ id: "R1==", name: "Hikers", isMember: true }]);
  else if (method === "send") {
    if (p.message === "refuse") return no("Failed to send message due to untrusted identities");
    ok({ timestamp: ++stamp, results: [{ type: "SUCCESS" }] });
    if (p.recipient?.[0] === ANN) setTimeout(() => from("you said " + p.message), 500);
  } else no("Method not implemented");
}).on("close", () => process.exit(0));

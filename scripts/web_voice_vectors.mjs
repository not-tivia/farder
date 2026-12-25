// Runs the REAL WebAssembly (website/guest/pkg, built by scripts/build_guest_web.sh) in Node:
// opens the fixed cross vectors, does a sender-to-receiver round trip, checks the refusals, and checks
// that the voice objects expose no key and no counter. Run through scripts/web_voice_vectors.sh.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const pkg = join(root, "website/guest/pkg");
const wasm = await import(join(pkg, "farder_web.js"));
const bytes = readFileSync(join(pkg, "farder_web_bg.wasm"));
wasm.initSync({ module: bytes });
const { GuestKey, VoiceSender, VoiceReceiver } = wasm;
const vec = JSON.parse(readFileSync(join(root, "crates/farder-web/tests/voice_vectors.json"), "utf8"));

let failed = 0;
const hex = (s) => Uint8Array.from(s.match(/../g) ?? [], (h) => parseInt(h, 16));
const eq = (a, b) => a.length === b.length && a.every((x, i) => x === b[i]);
function check(name, ok, extra = "") {
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${extra ? "  " + extra : ""}`);
  if (!ok) failed++;
}
function throws(f) { try { f(); return null; } catch (e) { return String(e?.message ?? e); } }

const sid = hex(vec.session_id);
const sender = GuestKey.from_secret(hex(vec.sender_secret));
const receiver = GuestKey.from_secret(hex(vec.receiver_secret));
check("the guest keys are the vectors' keys", eq(hex(vec.sender_public), hex(sender.public_key().slice(3))) && eq(hex(vec.receiver_public), hex(receiver.public_key().slice(3))));

// 1. Fixed vectors, each frame's datagrams delivered in reverse order.
{
  const rx = new VoiceReceiver(receiver, sid, hex(vec.sender_public), hex(vec.wrapped_key));
  for (const f of vec.frames) {
    let got;
    for (const d of [...f.datagrams].reverse()) got = rx.open(hex(d)) ?? got;
    check(`vector "${f.name}" opens (${f.datagrams.length} datagram(s), reversed)`,
      got && got.seq === BigInt(f.seq) && eq(got.opus, hex(f.opus)), got ? `seq=${got.seq} (${typeof got.seq}) ${got.opus.length} bytes` : "nothing");
  }
}

// 2. Round trip: web sender -> web receiver (with a skip and a frame split over datagrams).
{
  const tx = new VoiceSender(sender, sid);
  const wrapped = tx.wrap_for(hex(vec.receiver_public));
  const rx = new VoiceReceiver(receiver, sid, hex(vec.sender_public), wrapped);
  const small = Uint8Array.from({ length: 60 }, (_, i) => i);
  const large = Uint8Array.from({ length: 3000 }, (_, i) => i % 251);
  const a = tx.seal(small);
  tx.skip();
  const b = tx.seal(large);
  check("a frame that fits is one datagram, a large one is several", a.length === 1 && b.length >= 3, `${a.length} and ${b.length}`);
  const ra = rx.open(a.get(0));
  check("round trip, small", ra && ra.seq === 0n && eq(ra.opus, small));
  let rb; const order = [...Array(b.length).keys()].reverse();
  const partial = order.slice(0, -1).map((i) => rx.open(b.get(i)));
  rb = rx.open(b.get(order[order.length - 1]));
  check("round trip, large, out of order (nothing until complete; seq skipped one)", partial.every((p) => p === undefined) && rb && rb.seq === 2n && eq(rb.opus, large), `seq=${rb?.seq}`);
  check("a replayed frame is refused", throws(() => rx.open(a.get(0))) !== null);
  const bad = a.get(0).slice(); bad[bad.length - 1] ^= 1;
  const next = tx.seal(small);
  check("a tampered datagram is refused", throws(() => rx.open(bad)) !== null);
  const rn = rx.open(next.get(0));
  check("... and the next good one still opens", rn && rn.seq === 3n);
  const e = throws(() => new VoiceReceiver(sender, sid, hex(vec.sender_public), wrapped));
  check("a key wrapped for someone else is refused", e !== null, e ?? "");
  const e2 = throws(() => new VoiceSender(sender, new Uint8Array(15)));
  check("a session id of the wrong length is refused", e2 !== null, e2 ?? "");
  const other = new VoiceReceiver(receiver, new Uint8Array(16), hex(vec.sender_public), wrapped);
  check("a datagram for another media session is refused", throws(() => other.open(a.get(0))) !== null);
  const notAudio = a.get(0).slice(); notAudio[1] = 2;
  check("a datagram that is not audio is refused", throws(() => rx.open(notAudio)) !== null);
}

// 3. No key and no counter reachable from JavaScript.
{
  const forbidden = /key|seq|frame_?id|counter|nonce|secret|state|core/i;
  const tx = new VoiceSender(sender, sid);
  const rx = new VoiceReceiver(receiver, sid, hex(vec.sender_public), tx.wrap_for(hex(vec.receiver_public)));
  const d = tx.seal(new Uint8Array(10));
  const names = (o) => {
    const out = new Set(Reflect.ownKeys(o).map(String));
    for (let p = Object.getPrototypeOf(o); p && p !== Object.prototype; p = Object.getPrototypeOf(p)) Reflect.ownKeys(p).forEach((k) => out.add(String(k)));
    return [...out].filter((n) => n !== "constructor");
  };
  const allowed = { VoiceSender: ["wrap_for", "seal", "skip"], VoiceReceiver: ["open"], Datagrams: ["length", "get"] };
  for (const [label, obj] of [["VoiceSender", tx], ["VoiceReceiver", rx], ["Datagrams", d]]) {
    const got = names(obj).filter((n) => !["__wbg_ptr", "__destroy_into_raw", "free", "Symbol(Symbol.dispose)"].includes(n));
    const bad = got.filter((n) => forbidden.test(n) && !(label === "VoiceSender" && n === "wrap_for"));
    check(`${label} exposes only ${allowed[label].join(", ")}`, bad.length === 0 && eq(got.sort(), [...allowed[label]].sort()), `[${got.join(", ")}]`);
  }
  const exports = WebAssembly.Module.exports(new WebAssembly.Module(bytes)).map((x) => x.name);
  const voiceExports = exports.filter((n) => /^(voicesender|voicereceiver)_/.test(n));
  check("the wasm module exports no getter or setter for a key or counter", !voiceExports.some((n) => /(seq|key|frame|counter|nonce|secret)/i.test(n.replace(/^(voicesender|voicereceiver)_/, "").replace(/^wrap_for$/, ""))), voiceExports.join(", "));
}

console.log(failed ? `\n${failed} FAILED` : "\nall passed");
process.exit(failed ? 1 : 0);

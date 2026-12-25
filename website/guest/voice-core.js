// Pure pieces of the guest page's voice: no DOM, no audio, no network, so Node can test them
// (scripts/selftest/voice-core.test.mjs). guest.js and voice.js put them to work.

export const VOICE_PROTOCOL = "farder-voice-1";   // the WebSocket subprotocol (docs/modules/gateway.md)
export const FRAME_SAMPLES = 960;                 // 20 ms at 48 kHz, mono: what the app's Opus codec uses
export const FRAME_MS = 20;
export const SAMPLE_RATE = 48000;
export const SPEAK_THRESHOLD = 0.008;             // the app's default (voice/mod.rs DEFAULT_SPEAK_THRESHOLD)
export const SPEAK_HANGOVER_FRAMES = 15;          // ~300 ms, as send.rs

// ----- where am I? -------------------------------------------------------------------------------------
// /<server name>/t#<code>; the name is a word or a server's 64-hex id (servers behind a relay).
export function parseRoute(pathname, search, hash) {
  const params = new URLSearchParams(search);
  const m = pathname.match(/^\/([A-Za-z0-9_-]+)\/t\/?$/);
  let code = "";
  try { code = decodeURIComponent((hash || "").replace(/^#/, "")); } catch { code = (hash || "").replace(/^#/, ""); }
  return { name: params.get("server") || (m && m[1]) || "", code, gateway: params.get("gateway") || "" };
}

// ----- the one-byte tag on a voice-subprotocol WebSocket message ------------------------------------------
export const TAG_FRAME = 0, TAG_DATAGRAM = 1;
export function tag(kind, bytes) {
  const out = new Uint8Array(bytes.length + 1);
  out[0] = kind; out.set(bytes, 1);
  return out;
}
/** `{kind, bytes}`, or null for an empty message or a tag that is not 0 or 1 (the gateway closes on those). */
export function untag(message) {
  if (!message || message.length < 1 || (message[0] !== TAG_FRAME && message[0] !== TAG_DATAGRAM)) return null;
  return { kind: message[0], bytes: message.subarray(1) };
}

/** The sender's media session id out of a datagram (bytes 2..18 of the 26-byte outer header), as hex; "" if too short. */
export function datagramSession(dg) {
  if (!dg || dg.length < 26) return "";
  let s = "";
  for (let i = 2; i < 18; i++) s += dg[i].toString(16).padStart(2, "0");
  return s;
}
export const sessionHex = (u8) => Array.from(u8, (b) => b.toString(16).padStart(2, "0")).join("");

// ----- cutting a stream of samples into 20 ms frames -----------------------------------------------------------
export class FrameCutter {
  constructor(size = FRAME_SAMPLES) { this.size = size; this.buf = new Float32Array(size); this.fill = 0; }
  /** Feed any number of samples; returns the complete frames (each a new Float32Array of `size`). */
  push(samples) {
    const out = [];
    let i = 0;
    while (i < samples.length) {
      const n = Math.min(this.size - this.fill, samples.length - i);
      this.buf.set(samples.subarray(i, i + n), this.fill);
      this.fill += n; i += n;
      if (this.fill === this.size) { out.push(this.buf); this.buf = new Float32Array(this.size); this.fill = 0; }
    }
    return out;
  }
}

export function rms(pcm) {
  let s = 0;
  for (let i = 0; i < pcm.length; i++) s += pcm[i] * pcm[i];
  return Math.sqrt(s / (pcm.length || 1));
}

/** Whether to send a frame, as send.rs: not when muted; and not after ~300 ms of quiet. State lives in the object. */
export class SendGate {
  constructor(threshold = SPEAK_THRESHOLD) { this.threshold = threshold; this.quiet = SPEAK_HANGOVER_FRAMES; this.muted = false; }
  /** Returns {send, speaking} for one frame's level. */
  next(level) {
    if (this.muted) { this.quiet = SPEAK_HANGOVER_FRAMES; return { send: false, speaking: false }; }
    if (level > this.threshold) this.quiet = 0; else this.quiet = Math.min(this.quiet + 1, SPEAK_HANGOVER_FRAMES);
    const speaking = this.quiet < SPEAK_HANGOVER_FRAMES;
    return { send: speaking, speaking };
  }
}

// ----- the jitter buffer --------------------------------------------------------------------------------------
// One per person. The playback clock calls tick() every 20 ms; tick says what to play for that slot:
//   {frame: <opus bytes>}  the next frame, in order
//   {gap: true}            nothing for this slot (lost, late, or the sender was quiet): play silence
//   null                   not started yet (collecting the first ~60 ms)
// A frame older than the slot already played is dropped, never played late. Delay: `target` frames (3 = 60 ms),
// up to `max` = 10 = 200 ms. When a frame comes late the NEXT slot waits (one silent slot per 20 ms of lateness, however
// many late frames come in that time): without that, a line that becomes slower, or a sender whose clock runs slower than
// ours, would make every later frame "late" and that person silent for the rest of the call. It is lowered only by
// the catch-up rule: more than `max` frames waiting (the sender's clock runs faster than ours) skips ahead to
// `target` frames, so the delay cannot grow during a long call.
export class JitterBuffer {
  constructor({ target = 3, max = 10 } = {}) {
    this.target = target; this.max = max; this.minTarget = target;
    this.frames = new Map();       // seq (Number) -> opus bytes
    this.next = null;              // the seq the next slot plays
    this.newest = -1;
    this.started = false;
    this.wait = false;             // a frame came late since the last slot: hold the next slot once
    this.stats = { late: 0, duplicate: 0, lost: 0, skipped: 0, played: 0 };
  }
  /** `seq` may be a BigInt (what OpenedFrame.seq is). */
  insert(seq, opus) {
    seq = Number(seq);
    if (this.next === null) { this.next = seq; }
    if (this.started && seq < this.next) {
      this.stats.late++;
      this.wait = true;
      if (this.target < this.max) this.target++;      // the line is slower than we allowed for: wait a little longer
      return false;
    }
    if (this.frames.has(seq)) { this.stats.duplicate++; return false; }
    if (!this.started && seq < this.next) this.next = seq;       // before the first slot: nothing played yet
    this.frames.set(seq, opus);
    if (seq > this.newest) this.newest = seq;
    return true;
  }
  /** Frames waiting, counted from the next slot to the newest: the delay in frames. */
  get depth() { return this.next === null || this.newest < this.next ? 0 : this.newest - this.next + 1; }
  tick() {
    if (this.next === null) return null;
    if (!this.started) {
      if (this.depth < this.target) return null;
      this.started = true;
    }
    if (this.wait) { this.wait = false; return { gap: true }; }
    if (this.depth > this.max) {                       // too far behind the sender: jump ahead, drop what we skip
      const to = this.newest - this.target + 1;
      for (const s of this.frames.keys()) if (s < to) { this.frames.delete(s); this.stats.skipped++; }
      this.next = to;
    }
    const f = this.frames.get(this.next);
    this.frames.delete(this.next);
    this.next++;
    if (f === undefined) { this.stats.lost++; return { gap: true }; }
    this.stats.played++;
    return { frame: f };
  }
}

// ----- who is talking -------------------------------------------------------------------------------------------
/** Marks a person as talking while frames are loud, and for ~300 ms after. */
export class Speaking {
  constructor(hangover = SPEAK_HANGOVER_FRAMES) { this.hangover = hangover; this.quiet = hangover; }
  next(level) { if (level > SPEAK_THRESHOLD) this.quiet = 0; else this.quiet = Math.min(this.quiet + 1, this.hangover); return this.quiet < this.hangover; }
}

// ----- the call's roster ---------------------------------------------------------------------------------------
export function describeCallError(kind) {
  return ({
    left: "You left the call.",
    ended: "The session ended, so the call ended.",
    lost: "The connection to the server was lost, so the call ended and your microphone is off.",
    removed: "You were removed from the call.",
    kicked: "You were removed from this server, so the call ended.",
    failed: "The call could not start.",
  })[kind] || "The call ended.";
}

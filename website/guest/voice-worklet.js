// AudioWorklet processors for the guest page's voice (run on the audio thread; no imports, no DOM).
// "capture": the microphone in, 20 ms frames (960 samples at 48 kHz, mono) out to the page.
// "playback": the page hands it decoded 20 ms frames per person; it mixes them out and, every 20 ms of sound
// played, tells the page "tick" so the page's jitter buffers advance on the AUDIO clock (a background tab's
// timers are slowed down, the audio clock is not, and the page's delay cannot drift against the speaker's).

class Capture extends AudioWorkletProcessor {
  constructor() { super(); this.buf = new Float32Array(960); this.fill = 0; }
  process(inputs) {
    const ch = inputs[0] && inputs[0][0];
    if (!ch) return true;
    let i = 0;
    while (i < ch.length) {
      const n = Math.min(960 - this.fill, ch.length - i);
      this.buf.set(ch.subarray(i, i + n), this.fill);
      this.fill += n; i += n;
      if (this.fill === 960) { const out = this.buf; this.buf = new Float32Array(960); this.fill = 0; this.port.postMessage(out, [out.buffer]); }
    }
    return true;
  }
}

const MAX_QUEUED_FRAMES = 6;   // per person: more than this is a clock-drift or stall backlog, and the oldest is dropped
const PRIME_FRAMES = 2;        // a person's sound starts once this much is queued (and again after running dry)

class Playback extends AudioWorkletProcessor {
  constructor() {
    super();
    this.peers = new Map();   // id -> {q: [Float32Array], pos, playing}
    this.sinceTick = 0;
    this.port.onmessage = (e) => {
      const m = e.data;
      if (m.add) this.peers.set(m.add, { q: [], pos: 0, playing: false });
      else if (m.remove) this.peers.delete(m.remove);
      else if (m.frame) {
        const p = this.peers.get(m.id);
        if (!p) return;
        p.q.push(m.frame);
        while (p.q.length > MAX_QUEUED_FRAMES) { p.q.shift(); p.pos = 0; }
      }
    };
  }
  process(_inputs, outputs) {
    const out = outputs[0][0];
    out.fill(0);
    for (const p of this.peers.values()) {
      if (!p.playing && p.q.length >= PRIME_FRAMES) p.playing = true;
      if (!p.playing) continue;
      let o = 0;
      while (o < out.length) {
        const f = p.q[0];
        if (!f) { p.playing = false; break; }                       // ran dry: wait to be primed again
        const n = Math.min(out.length - o, f.length - p.pos);
        for (let i = 0; i < n; i++) out[o + i] += f[p.pos + i];
        o += n; p.pos += n;
        if (p.pos >= f.length) { p.q.shift(); p.pos = 0; }
      }
    }
    for (let i = 0; i < out.length; i++) { const v = out[i]; out[i] = v > 1 ? 1 : v < -1 ? -1 : v; }
    this.sinceTick += out.length;
    while (this.sinceTick >= 960) { this.sinceTick -= 960; this.port.postMessage({ tick: true }); }
    return true;
  }
}

registerProcessor("farder-capture", Capture);
registerProcessor("farder-playback", Playback);

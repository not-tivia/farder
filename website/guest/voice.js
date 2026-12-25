// The guest page's side of a call: microphone -> Opus -> sealed datagrams, and the other people's datagrams ->
// opened -> jitter buffer -> Opus -> speakers. Every byte of audio is sealed/opened by the SAME Rust as the app
// (VoiceSender / VoiceReceiver in WebAssembly). The pure parts are in voice-core.js (tested by Node).
import {
  FRAME_SAMPLES, FRAME_MS, SAMPLE_RATE, FrameCutter, SendGate, Speaking, JitterBuffer, rms, datagramSession, sessionHex,
} from "./voice-core.js";

// What the app's receiver decodes (opus_codec.rs): 48 kHz, mono, 20 ms, voice mode, 24 kbit/s, in-band FEC.
const ENCODER_CONFIG = {
  codec: "opus", sampleRate: SAMPLE_RATE, numberOfChannels: 1, bitrate: 24000,
  opus: { application: "voip", signal: "voice", frameDuration: FRAME_MS * 1000, useinbandfec: true, usedtx: false },
};
const DECODER_CONFIG = { codec: "opus", sampleRate: SAMPLE_RATE, numberOfChannels: 1 };
const MAX_BUFFERED = 8 * 1024;       // bytes waiting in the socket: beyond this audio is dropped, never queued

/** Can this browser do Opus with WebCodecs (and play through a worklet)? Nothing is asked of the user here. */
export async function voiceSupported() {
  try {
    if (!window.isSecureContext || !window.AudioEncoder || !window.AudioDecoder || !window.AudioData || !window.EncodedAudioChunk
      || !window.AudioWorkletNode || !navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) return false;
    const [e, d] = await Promise.all([AudioEncoder.isConfigSupported(ENCODER_CONFIG), AudioDecoder.isConfigSupported(DECODER_CONFIG)]);
    return !!(e.supported && d.supported);
  } catch { return false; }
}

const pkBytes = (pk) => Uint8Array.from(Array.isArray(pk) ? pk : pk.bytes);
const pkKey = (pk) => (Array.isArray(pk) ? pk : pk.bytes).join(",");
const sidBytes = (s) => Uint8Array.from(s);

/**
 * env: {
 *   wasm: {VoiceSender, VoiceReceiver}, guest (GuestKey), myKey (the same "1,2,3" form as keyOf),
 *   channelId, ask(json) -> response body (throws on an Error response), sendDatagram(u8) , buffered() -> bytes,
 *   nameOf(pk), learnName(pk) (looks a stranger up), onChange(), onEnd(kind, detail), debug (bool)
 * }
 */
export class Call {
  constructor(env) {
    this.env = env;
    this.peers = new Map();        // session hex -> {pk, key, receiver, jitter, decoder, out, speaking, talking, id}
    this.offers = new Map();       // session hex -> {pk, wrapped}
    this.muted = false; this.hasMic = false; this.talking = false; this.over = false;
    this.mySession = ""; this.sender = null;
    this.gate = new SendGate(); this.localSpeaking = new Speaking();
    this.cutter = new FrameCutter();
    this.order = [];               // frames in the order they were cut: {skip} or {chunk?, done}
    this.frameNo = 0; this.nextPeerId = 1; this.dropped = 0; this.sent = 0;
    this.ac = null; this.stream = null; this.encoder = null; this.playback = null; this.analyser = null;
  }

  // ----- start --------------------------------------------------------------------------------------------------
  async start() {
    const env = this.env;
    // Everything below happens only after the person clicked "Join call" (this is called from that click).
    this.ac = new AudioContext({ sampleRate: SAMPLE_RATE, latencyHint: "interactive" });
    try {
      await this.ac.audioWorklet.addModule(new URL("./voice-worklet.js", import.meta.url));
      this.playback = new AudioWorkletNode(this.ac, "farder-playback", { numberOfInputs: 0, numberOfOutputs: 1, outputChannelCount: [1] });
      this.playback.port.onmessage = (e) => { if (e.data && e.data.tick) this.tick(); };
      this.analyser = this.ac.createAnalyser(); this.analyser.fftSize = 2048;
      this.playback.connect(this.analyser); this.analyser.connect(this.ac.destination);
      await this.ac.resume();
      await this.openMicrophone();            // a refusal is not an error: this person listens only
      if (this.over) return;                  // "Leave" while the browser was asking: never enter the call
      env.ask(JSON.stringify({ JoinChannelMedia: { channel_id: env.channelId } })).catch(() => {});
      const sid = (await env.ask(JSON.stringify({ JoinStream: { channel_id: env.channelId } }))).StreamSessionStarted?.session_id;
      if (this.over) return;                  // left meanwhile: stop() asked LeaveStream after our JoinStream, in that order
      if (!sid) throw new Error("the server did not start the call");
      this.mySession = sessionHex(sid);
      this.sender = new env.wasm.VoiceSender(env.guest, sidBytes(sid));      // a new call, a new key
      const state = await env.ask(JSON.stringify({ GetMediaState: { channel_id: env.channelId } }));
      for (const m of state.MediaStateResp?.participants || []) { if (pkKey(m.public_key) !== env.myKey) env.learnName(m.public_key, m.display_name); }
      if (this.over) return;
      const others = (state.MediaStateResp?.participants || []).filter((m) => pkKey(m.public_key) !== env.myKey);
      await this.offerTo(others.map((m) => m.public_key));
      if (this.over) return;
      if (this.hasMic) this.startEncoder();
      await env.ask(JSON.stringify({ EnableTrack: { kind: "Audio" } }));
      if (this.over) return;
      if (env.debug) window.__farderVoice = this.debugHandle();
      env.onChange();
    } catch (err) {
      if (this.over) return;
      this.stop("failed", String(err && err.message || err));
      throw err;
    }
  }

  async openMicrophone() {
    try {
      this.stream = await navigator.mediaDevices.getUserMedia({
        audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1, sampleRate: SAMPLE_RATE },
      });
    } catch { this.stream = null; this.hasMic = false; return; }
    if (this.over) { this.releaseMicrophone(); return; }
    const src = this.ac.createMediaStreamSource(this.stream);
    this.capture = new AudioWorkletNode(this.ac, "farder-capture", { numberOfInputs: 1, numberOfOutputs: 1, outputChannelCount: [1] });
    this.capture.port.onmessage = (e) => this.onCaptured(e.data);
    const mute = this.ac.createGain(); mute.gain.value = 0;               // keeps the node running; nothing is played back
    src.connect(this.capture); this.capture.connect(mute); mute.connect(this.ac.destination);
    this.hasMic = true;
    for (const t of this.stream.getAudioTracks()) t.addEventListener("ended", () => { if (!this.over) { this.hasMic = false; this.env.onChange(); } });
  }
  releaseMicrophone() {
    if (this.stream) for (const t of this.stream.getTracks()) { try { t.stop(); } catch { /* already ended */ } }
  }

  // ----- sending ------------------------------------------------------------------------------------------------
  startEncoder() {
    this.encoder = new AudioEncoder({
      output: (chunk) => { const b = new Uint8Array(chunk.byteLength); chunk.copyTo(b); const e = this.order.find((x) => x.pending); if (e) { e.pending = false; e.opus = b; } this.flush(); },
      error: () => { if (!this.over) { this.encoder = null; this.env.onChange(); } },
    });
    this.encoder.configure(ENCODER_CONFIG);
  }
  onCaptured(samples) {
    if (this.over || !this.sender) return;
    for (const frame of this.cutter.push(samples)) this.onFrame(frame);
  }
  onFrame(frame) {
    const level = rms(frame);
    const g = this.gate.next(level);
    if (g.speaking !== this.talking) { this.talking = g.speaking; this.env.onChange(); }
    const behind = this.env.buffered() > MAX_BUFFERED || !this.encoder || this.encoder.encodeQueueSize > 5;
    if (!g.send || behind) {
      if (g.send && behind) this.dropped++;           // behind: drop, never queue (and never a delay that grows)
      this.order.push({ skip: true }); this.flush(); return;
    }
    const entry = { pending: true };
    this.order.push(entry);
    const data = new AudioData({ format: "f32-planar", sampleRate: SAMPLE_RATE, numberOfFrames: FRAME_SAMPLES, numberOfChannels: 1, timestamp: this.frameNo * FRAME_MS * 1000, data: frame });
    this.frameNo++;
    try { this.encoder.encode(data); } catch { entry.pending = false; entry.skip = true; }
    data.close();
    this.flush();
  }
  /** Seal and send in the order the frames were cut, so `seq` follows the clock even though encoding is asynchronous. */
  flush() {
    while (this.order.length && !this.order[0].pending) {
      const e = this.order.shift();
      if (!this.sender) continue;
      try {
        if (e.skip || !e.opus) { this.sender.skip(); continue; }
        const dgs = this.sender.seal(e.opus);
        for (let i = 0; i < dgs.length; i++) this.env.sendDatagram(dgs.get(i));
        dgs.free();
        this.sent++;
      } catch (err) { this.stop("failed", String(err && err.message || err)); return; }
    }
  }
  setMuted(muted) {
    this.muted = muted; this.gate.muted = muted;
    if (this.stream) for (const t of this.stream.getAudioTracks()) t.enabled = !muted;
    if (muted && this.talking) this.talking = false;
    this.env.ask(JSON.stringify({ SetMute: { muted } })).catch(() => {});
    this.env.onChange();
  }

  // ----- keys ---------------------------------------------------------------------------------------------------
  async offerTo(pks) {
    if (!pks.length || !this.sender) return;
    const wrapped = pks.map((pk) => [pk, Array.from(this.sender.wrap_for(pkBytes(pk)))]);
    await this.env.ask(JSON.stringify({ OfferStreamKey: { kind: "Audio", wrapped_keys: wrapped } }));
  }

  // ----- what the server tells us -------------------------------------------------------------------------------
  onEvent(kind, ev) {
    if (this.over) return;
    if (kind === "StreamKeyOffer") this.onOffer(ev);
    else if (kind === "StreamJoined" && ev.channel_id === this.env.channelId) {
      const pk = ev.public_key;
      if (pkKey(pk) === this.env.myKey) return;
      this.env.learnName(pk, ev.display_name);
      // The newcomer needs our key, and the server does not replay tracks to a late joiner (voice/mod.rs does the same).
      this.offerTo([pk]).then(() => this.env.ask(JSON.stringify({ EnableTrack: { kind: "Audio" } }))).catch(() => {});
    } else if (kind === "StreamLeft") {
      const id = sessionHex(ev.session_id);
      if (id === this.mySession) this.stop("removed");
      else this.removePeer(id);
    } else if (kind === "MediaLeft" && ev.channel_id === this.env.channelId && pkKey(ev.public_key) === this.env.myKey) this.stop("removed");
  }
  onOffer(ev) {
    if (ev.channel_id !== this.env.channelId || (ev.kind && ev.kind !== "Audio")) return;
    const id = sessionHex(ev.session_id);
    if (id === this.mySession || pkKey(ev.sender) === this.env.myKey) return;
    const wrapped = Uint8Array.from(ev.wrapped_key);
    const had = this.peers.get(id);
    if (had && had.wrappedHex === sessionHex(wrapped)) return;     // the same key again: keep the receiver (and its replay window)
    if (had) this.removePeer(id);
    try {
      const receiver = new this.env.wasm.VoiceReceiver(this.env.guest, sidBytes(ev.session_id), pkBytes(ev.sender), wrapped);
      this.addPeer(id, ev.sender, receiver, sessionHex(wrapped));
    } catch { /* a key that is not for us, or not valid: that person stays silent */ }
  }

  // ----- receiving ----------------------------------------------------------------------------------------------
  addPeer(id, pk, receiver, wrappedHex) {
    const peer = { id, pk, receiver, wrappedHex, jitter: new JitterBuffer(), out: [], speaking: new Speaking(), talking: false, n: 0, playerId: "p" + this.nextPeerId++ };
    this.makeDecoder(peer);
    this.peers.set(id, peer);
    this.playback.port.postMessage({ add: peer.playerId });
    if (!this.env.nameKnown(pk)) this.env.learnName(pk);
    this.env.onChange();
  }
  makeDecoder(peer) {
    if (peer.decoder && peer.decoder.state !== "closed") { try { peer.decoder.close(); } catch { /* gone */ } }
    peer.decoder = new AudioDecoder({
      output: (audio) => {
        const pcm = new Float32Array(audio.numberOfFrames);
        try { audio.copyTo(pcm, { planeIndex: 0, format: "f32-planar" }); } catch { pcm.fill(0); }
        audio.close();
        const e = peer.out.find((x) => x.pending);
        if (e) { e.pending = false; e.pcm = pcm.length === FRAME_SAMPLES ? pcm : fit(pcm); }
        this.release(peer);
      },
      error: () => {      // a bad packet closes a WebCodecs decoder: silence for what was in it, then a fresh one
        for (const e of peer.out) if (e.pending) { e.pending = false; e.pcm = new Float32Array(FRAME_SAMPLES); }
        this.release(peer);
        if (!this.over && this.peers.get(peer.id) === peer) this.makeDecoder(peer);
      },
    });
    peer.decoder.configure(DECODER_CONFIG);
  }
  onDatagram(dg) {
    if (this.over) return;
    const peer = this.peers.get(datagramSession(dg));
    if (!peer) return;
    let opened;
    try { opened = peer.receiver.open(dg); } catch { return; }       // not audio, tampered, a replay: only that datagram is lost
    if (!opened) return;
    const seq = opened.seq, opus = opened.opus.slice();
    opened.free();
    peer.jitter.insert(seq, opus);
  }
  /** The playback worklet says 20 ms of sound went out: each person's next slot is due. */
  tick() {
    if (this.over) return;
    for (const peer of this.peers.values()) {
      const slot = peer.jitter.tick();
      if (!slot) continue;
      if (slot.gap) { peer.out.push({ pcm: new Float32Array(FRAME_SAMPLES) }); this.release(peer); continue; }
      const entry = { pending: true };
      peer.out.push(entry);
      try {
        peer.decoder.decode(new EncodedAudioChunk({ type: "key", timestamp: peer.n * FRAME_MS * 1000, data: slot.frame }));
        peer.n++;
      } catch { entry.pending = false; entry.pcm = new Float32Array(FRAME_SAMPLES); this.release(peer); }
    }
  }
  release(peer) {
    while (peer.out.length && !peer.out[0].pending) {
      const e = peer.out.shift();
      if (this.over || this.peers.get(peer.id) !== peer) continue;
      const talking = peer.speaking.next(rms(e.pcm));
      if (talking !== peer.talking) { peer.talking = talking; this.env.onChange(); }
      this.playback.port.postMessage({ id: peer.playerId, frame: e.pcm }, [e.pcm.buffer]);
    }
  }
  removePeer(id) {
    const peer = this.peers.get(id);
    if (!peer) return;
    this.peers.delete(id);
    try { this.playback.port.postMessage({ remove: peer.playerId }); } catch { /* closed */ }
    try { peer.decoder.close(); } catch { /* closed */ }
    try { peer.receiver.free(); } catch { /* freed */ }
    this.env.onChange();
  }

  /** Who is in the call besides me: [{key, talking}] */
  roster() { return [...this.peers.values()].map((p) => ({ key: pkKey(p.pk), pk: p.pk, talking: p.talking })); }

  // ----- the end ------------------------------------------------------------------------------------------------
  /** Leaving, the session ending, being removed or a lost connection all end here, and the microphone stops FIRST. */
  stop(kind, detail) {
    if (this.over) return;
    this.over = true;
    this.releaseMicrophone();                    // the browser's recording mark goes away now, before anything else
    try { if (this.capture) { this.capture.port.onmessage = null; this.capture.disconnect(); } } catch { /* gone */ }
    try { if (this.encoder && this.encoder.state !== "closed") this.encoder.close(); } catch { /* closed */ }
    for (const id of [...this.peers.keys()]) this.removePeer(id);
    if (kind === "left") {                       // a courtesy to the server; a lost connection cannot say it
      this.env.ask('"LeaveStream"').catch(() => {});
      this.env.ask(JSON.stringify({ LeaveChannelMedia: { channel_id: this.env.channelId } })).catch(() => {});
    }
    try { if (this.sender) this.sender.free(); } catch { /* freed */ }
    this.sender = null;
    const ac = this.ac;
    setTimeout(() => { try { if (ac && ac.state !== "closed") ac.close(); } catch { /* closed */ } }, 100);
    this.env.onEnd(kind, detail);
  }

  debugHandle() {
    const call = this;
    return {
      analyser: this.analyser, sampleRate: SAMPLE_RATE,
      tracks: () => (call.stream ? call.stream.getTracks() : []),
      get track() { return call.stream ? call.stream.getAudioTracks()[0] : null; },
      /** Who the SERVER has in the call. */
      inCall: async () => ((await call.env.ask(JSON.stringify({ GetMediaState: { channel_id: call.env.channelId } }))).MediaStateResp?.participants || []).map((m) => m.display_name),
      stats: () => ({ sent: call.sent, dropped: call.dropped, peers: [...call.peers.values()].map((p) => ({ ...p.jitter.stats, target: p.jitter.target, depth: p.jitter.depth })) }),
    };
  }
}

function fit(pcm) { const o = new Float32Array(FRAME_SAMPLES); o.set(pcm.subarray(0, FRAME_SAMPLES)); return o; }

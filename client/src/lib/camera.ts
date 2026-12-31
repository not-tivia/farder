// The own camera: opened, recorded and compressed here in the page (Chromium knows every camera and its formats), locked and sent by
// the engine (`voice/mod.rs`, `send_camera`). Nothing here runs before somebody clicks a camera button.

import { SYSTEM } from "./system";

const CHOSEN = "farder-camera";
/** Which camera; null: whichever the computer offers first. The numbers are this computer's own, so it is kept in this window's storage. */
export const chosenCamera = (): string | null => { try { return localStorage.getItem(CHOSEN); } catch { return null; } };
export function chooseCamera(id: string | null): void { try { if (id) localStorage.setItem(CHOSEN, id); else localStorage.removeItem(CHOSEN); } catch { /* not kept, then */ } }

/** What went wrong, in words for a person. */
export function cameraTrouble(e: unknown): string {
  switch ((e as { name?: string } | null)?.name) {
    case "NotFoundError": return "No camera was found. Is it plugged in?";
    case "NotReadableError": case "AbortError": return "The camera did not start. Another program may be using it.";
    case "NotAllowedError": case "SecurityError": return SYSTEM === "Windows" ? "Windows does not let Farder use the camera. Look in Windows Settings > Privacy & security > Camera." : "This computer does not let Farder use the camera.";
    default: return e instanceof Error ? e.message : String(e);
  }
}

export async function openCamera(): Promise<MediaStream> {
  if (!navigator.mediaDevices?.getUserMedia) throw new Error("Cameras do not work on this computer yet.");
  const wish = { width: { ideal: 960 }, height: { ideal: 540 }, frameRate: { ideal: 24, max: 30 } }, id = chosenCamera();
  const open = (video: MediaTrackConstraints) => navigator.mediaDevices.getUserMedia({ video, audio: false });
  if (!id) return open(wish);
  // The chosen one is not plugged in: any other is better than none.
  return open({ ...wish, deviceId: { exact: id } }).catch((e) => { if (["OverconstrainedError", "NotFoundError"].includes(e?.name)) return open(wish); throw e; });
}

export const closeCamera = (s: MediaStream | null | undefined): void => s?.getTracks().forEach((t) => t.stop());

function bytesToB64(b: Uint8Array): string {
  let s = "";
  for (let i = 0; i < b.length; i += 0x8000) s += String.fromCharCode(...b.subarray(i, i + 0x8000));
  return btoa(s);
}

/** A whole picture this often, for whoever lost one on the way. */
const WHOLE_EVERY_MS = 2000;
/** More pictures than this on their way to the engine: leave some out instead of falling behind. */
const WAITING_MAX = 12;

/** Compresses until `stop`. `ended` is called when the camera stops by itself (unplugged, or taken by another program). */
export async function recordCamera(stream: MediaStream, send: (data: string, key: boolean) => Promise<void>, ended: (why: string) => void): Promise<{ stop: () => void; whole: () => void }> {
  const track = stream.getVideoTracks()[0], Processor = (window as unknown as { MediaStreamTrackProcessor?: new (o: { track: MediaStreamTrack }) => { readable: ReadableStream<VideoFrame> } }).MediaStreamTrackProcessor;
  const cannot = new Error("This computer cannot send a camera picture.");
  if (!Processor || typeof VideoEncoder === "undefined" || !track) throw cannot;
  const config = (width: number, height: number): VideoEncoderConfig => ({ codec: "avc1.42E01F", width, height, bitrate: 1_000_000, framerate: 24, latencyMode: "realtime", avc: { format: "annexb" } });
  if (!(await VideoEncoder.isConfigSupported(config(960, 540))).supported) throw cannot;

  let running = true, waiting = 0, whole = true, lastWhole = -Infinity, size = "", chain = Promise.resolve();
  const reader = new Processor({ track }).readable.getReader();
  const stop = () => {
    if (!running) return;
    running = false;
    void reader.cancel().catch(() => {});
    try { encoder.close(); } catch { /* closed already */ }
  };
  const fail = (why: string) => { if (!running) return; stop(); ended(why); };
  const encoder = new VideoEncoder({
    // One after the other: pictures that overtake each other cannot be shown.
    output: (chunk) => {
      const b = new Uint8Array(chunk.byteLength); chunk.copyTo(b);
      const data = bytesToB64(b), key = chunk.type === "key";
      waiting++;
      chain = chain.then(() => (running ? send(data, key) : undefined)).catch(() => {}).finally(() => { waiting--; });
    },
    error: (e) => fail(`The camera picture could not be compressed: ${e.message}`),
  });
  track.addEventListener("ended", () => fail("The camera stopped. It was unplugged, or another program took it."));
  void (async () => {
    while (running) {
      const { value: frame, done } = await reader.read();
      if (done || !frame) return;
      try {
        if (!running) return;
        // Even sizes only, and no more than this level of H.264 takes.
        const shrink = Math.min(1, 1280 / frame.displayWidth, 720 / frame.displayHeight), even = (n: number) => Math.max(2, Math.round(n * shrink) & ~1);
        const w = even(frame.displayWidth), h = even(frame.displayHeight);
        if (size !== `${w}x${h}`) { size = `${w}x${h}`; encoder.configure(config(w, h)); whole = true; }
        if (waiting > WAITING_MAX || encoder.encodeQueueSize > 3) { whole = true; continue; }
        const now = performance.now(), keyFrame = whole || now - lastWhole >= WHOLE_EVERY_MS;
        if (keyFrame) { whole = false; lastWhole = now; }
        encoder.encode(frame, { keyFrame });
      } finally { frame.close(); }
    }
  })().catch((e) => fail(cameraTrouble(e)));
  return { stop, whole: () => { whole = true; } };
}

// H.264 pictures from the engine, shown on a canvas: shared screens and cameras.
import { withLengths } from "./avc";
import { SYSTEM } from "./system";

export interface PictureFrame { pubkey?: string; data: string; key: boolean; seq?: number }

// Constrained Baseline Level 5.1: takes everything up to 4K at 30. (Level 3.0 refused anything above ~720p and left the canvas empty.)
const H264_CODEC = "avc1.42E033";

function b64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64); const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

// Chromium (Windows, Android) takes the pictures as they are.
const LENGTHS = typeof navigator !== "undefined" && /AppleWebKit/.test(navigator.userAgent) && !/Chrome/.test(navigator.userAgent);
const same = (a: Uint8Array | null, b: Uint8Array) => a?.length === b.length && a.every((x, i) => x === b[i]);

let able: Promise<boolean> | null = null;
/** Whether this computer can show such pictures at all: some Linux systems come without the part for it. */
export const canShowPictures = (): Promise<boolean> => (able ??= typeof VideoDecoder === "undefined" ? Promise.resolve(false)
  : VideoDecoder.isConfigSupported({ codec: H264_CODEC, optimizeForLatency: true }).then((r) => r.supported !== false, () => false));

export const CANNOT = "This computer lacks the part that shows shared screens and cameras (H.264 video).";
export const howToGetIt = (system: string) => (system === "Linux" ? "Ubuntu, Debian: install gstreamer1.0-libav. Fedora: gstreamer1-plugin-openh264. Then start Farder again." : "");

/** Instead of a black field. */
function sayWhy(c: HTMLCanvasElement) {
  const lines = [CANNOT, howToGetIt(SYSTEM)].filter(Boolean).flatMap((l) => l.match(/.{1,48}(\s|$)/g) ?? [l]), ctx = c.getContext("2d")!;
  c.width = 640; c.height = 360; c.setAttribute("aria-label", `${CANNOT} ${howToGetIt(SYSTEM)}`);
  ctx.fillStyle = "#e8e8e8"; ctx.font = "22px sans-serif"; ctx.textAlign = "center";
  lines.forEach((l, i) => ctx.fillText(l.trim(), 320, 190 + (i - (lines.length - 1) / 2) * 32));
}

/** Starts at the first whole picture, and again at the next one after an error. */
export function picturePlayer(canvas: () => HTMLCanvasElement | null): { show: (p: PictureFrame) => void; close: () => void } {
  let decoder: VideoDecoder | null = null, gotKey = false, told = false, no = false, head: Uint8Array | null = null;
  void canShowPictures().then((ok) => { no = !ok; });
  const drop = () => { try { decoder?.close(); } catch { /* closed already */ } decoder = null; gotKey = false; head = null; };
  const show = (p: PictureFrame) => {
    const c = canvas();
    if (c && no) { if (!told) { told = true; sayWhy(c); } return; }
    if (!c || (!gotKey && !p.key)) return;
    if (!decoder) {
      const ctx = c.getContext("2d")!;
      decoder = new VideoDecoder({
        output: (frame) => {
          if (c.width !== frame.displayWidth || c.height !== frame.displayHeight) { c.width = frame.displayWidth; c.height = frame.displayHeight; }
          ctx.drawImage(frame, 0, 0, c.width, c.height); frame.close();
        },
        error: (err) => { console.warn("[picture] decoder error, starting over:", err); drop(); },
      });
      if (!LENGTHS) decoder.configure({ codec: H264_CODEC, optimizeForLatency: true });
    }
    let data = b64ToBytes(p.data);
    try {
      if (LENGTHS) {
        const w = withLengths(data);
        // Another size brings other settings.
        if (w.head && w.codec && !same(head, w.head)) { head = w.head; decoder.configure({ codec: w.codec, description: w.head, optimizeForLatency: true }); }
        if (!head) return;
        data = w.data;
      }
      if (p.key) gotKey = true;
      decoder.decode(new EncodedVideoChunk({ type: p.key ? "key" : "delta", timestamp: p.seq ?? 0, data }));
    } catch { /* one picture less */ }
  };
  return { show, close: drop };
}

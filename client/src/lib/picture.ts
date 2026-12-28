// H.264 pictures from the engine, shown on a canvas: shared screens and cameras.

export interface PictureFrame { pubkey?: string; data: string; key: boolean; seq?: number }

// Constrained Baseline Level 5.1: takes everything up to 4K at 30. (Level 3.0 refused anything above ~720p and left the canvas empty.)
const H264_CODEC = "avc1.42E033";

function b64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64); const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

/** Starts at the first whole picture, and again at the next one after an error. */
export function picturePlayer(canvas: () => HTMLCanvasElement | null): { show: (p: PictureFrame) => void; close: () => void } {
  let decoder: VideoDecoder | null = null, gotKey = false;
  const drop = () => { try { decoder?.close(); } catch { /* closed already */ } decoder = null; gotKey = false; };
  const show = (p: PictureFrame) => {
    const c = canvas();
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
      decoder.configure({ codec: H264_CODEC, optimizeForLatency: true });
    }
    if (p.key) gotKey = true;
    try { decoder.decode(new EncodedVideoChunk({ type: p.key ? "key" : "delta", timestamp: p.seq ?? 0, data: b64ToBytes(p.data) })); } catch { /* one picture less */ }
  };
  return { show, close: drop };
}

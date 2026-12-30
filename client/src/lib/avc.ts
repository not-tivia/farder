// The two ways to write H.264. Farder's encoders put a start code before each part ("Annex B"). WebKit (Linux) wants the length before each part
// and the settings of the stream apart from it; some of its decoders take the other way too, some give nothing but errors.

/** The parts between the start codes. */
export function parts(b: Uint8Array): Uint8Array[] {
  const out: Uint8Array[] = []; let from = -1;
  for (let i = 0; i + 2 < b.length; i++) {
    if (b[i] !== 0 || b[i + 1] !== 0 || b[i + 2] !== 1) continue;
    if (from >= 0) out.push(b.subarray(from, i > from && b[i - 1] === 0 ? i - 1 : i));
    from = i + 3; i += 2;
  }
  if (from >= 0 && from < b.length) out.push(b.subarray(from));
  return out;
}

/** `head`: what the decoder is set up with, there when the picture brings the settings (each whole picture does). */
export function withLengths(b: Uint8Array): { data: Uint8Array; head: Uint8Array | null; codec: string | null } {
  const all = parts(b), sps = all.find((p) => (p[0] & 31) === 7), pps = all.find((p) => (p[0] & 31) === 8);
  const rest = all.filter((p) => ![7, 8, 9].includes(p[0] & 31));
  const data = new Uint8Array(rest.reduce((n, p) => n + 4 + p.length, 0)), view = new DataView(data.buffer);
  let at = 0;
  for (const p of rest) { view.setUint32(at, p.length); data.set(p, at + 4); at += 4 + p.length; }
  if (!sps || !pps) return { data, head: null, codec: null };
  const head = new Uint8Array([1, sps[1], sps[2], sps[3], 0xff, 0xe1, sps.length >> 8, sps.length & 255, ...sps, 1, pps.length >> 8, pps.length & 255, ...pps]);
  return { data, head, codec: "avc1." + [sps[1], sps[2], sps[3]].map((x) => x.toString(16).padStart(2, "0")).join("") };
}

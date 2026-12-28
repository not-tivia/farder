// A file becomes a sound for the soundboard: 48 kHz mono, at most ten seconds (docs/modules/soundboard.md). The web view reads
// every format it can play, also the sound of a video.

const RATE = 48000, LONGEST = 10, BIGGEST = 50 * 1024 * 1024;

/** The file's name without its ending. */
export const soundName = (file: string): string => file.replace(/\.[^.]*$/, "").replace(/[_-]+/g, " ").trim().slice(0, 30) || "Sound";

/** Every channel together, 16 bits, and faded out when it had to be cut. */
export function toMono(channels: Float32Array[], cut: boolean): Int16Array {
  const n = Math.min(channels[0]?.length ?? 0, RATE * LONGEST), out = new Int16Array(n), fade = RATE / 5;
  for (let i = 0; i < n; i++) {
    let s = 0;
    for (const c of channels) s += c[i];
    s = (s / channels.length) * (cut ? Math.min(1, (n - i) / fade) : 1);
    out[i] = Math.round(Math.max(-1, Math.min(1, s)) * 32767);
  }
  return out;
}

export async function readSound(file: File): Promise<{ name: string; pcm: string; cut: boolean }> {
  if (file.size > BIGGEST) throw new Error("This file is too big (at most 50 MB).");
  let audio: AudioBuffer;
  try { audio = await new OfflineAudioContext(1, 1, RATE).decodeAudioData(await file.arrayBuffer()); } catch { throw new Error("Farder cannot read a sound from this file."); }
  const cut = audio.length > RATE * LONGEST;
  const bytes = new Uint8Array(toMono(Array.from({ length: audio.numberOfChannels }, (_, i) => audio.getChannelData(i)), cut).buffer);
  let text = "";
  for (let i = 0; i < bytes.length; i += 0x8000) text += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return { name: soundName(file.name), pcm: btoa(text), cut };
}

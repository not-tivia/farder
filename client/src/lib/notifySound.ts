import * as api from "./tauri-bridge";

// The sound of a message. Built in: a few soft notes made on the spot. Or one of the person's own, from the soundboard ("board:<id>").

/** [note in Hz, seconds from the start] */
export const NOTES: Record<string, { name: string; notes: [number, number][]; long: number }> = {
  chime: { name: "Chime", notes: [[784, 0], [1047, 0.12]], long: 0.6 },
  drop: { name: "Drop", notes: [[880, 0], [587, 0.08]], long: 0.25 },
  knock: { name: "Knock", notes: [[196, 0], [196, 0.14]], long: 0.12 },
  bell: { name: "Bell", notes: [[1319, 0], [1976, 0.01]], long: 1.2 },
};
/** Somebody who writes ten lines in a row is not ten sounds. */
const APART = 1500;
let last = 0;

export async function playNotifySound(sound: string | undefined, loud: number, always = false): Promise<void> {
  if (!sound || sound === "none") return;
  const now = Date.now();
  if (!always && now - last < APART) return;
  last = now;
  const volume = Math.max(0, Math.min(1, loud));
  if (sound.startsWith("board:")) {
    const a = new Audio(`data:audio/wav;base64,${await api.getSound(sound.slice(6))}`);
    a.volume = volume;
    return a.play();
  }
  const s = NOTES[sound];
  if (!s) return;
  const ctx = new AudioContext();
  for (const [f, at] of s.notes) {
    const o = ctx.createOscillator(), g = ctx.createGain(), t = ctx.currentTime + 0.02 + at;
    o.frequency.value = f;
    g.gain.setValueAtTime(0, t); g.gain.linearRampToValueAtTime(volume * 0.3, t + 0.01); g.gain.exponentialRampToValueAtTime(0.0001, t + s.long);
    o.connect(g).connect(ctx.destination); o.start(t); o.stop(t + s.long + 0.05);
  }
  window.setTimeout(() => void ctx.close().catch(() => {}), (s.long + 1) * 1000);
}

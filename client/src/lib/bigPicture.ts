/** Where a shared picture goes when it fills the window, so that the buttons of the call stay in reach: beside, above or below them, wherever a 16:9 picture gets largest. */
export interface Box { left: number; top: number; right: number; bottom: number }

const GAP = 8, HEAD = 32;

/** Both in the same pixels. `under`: how far down the title bar goes. The answer is the free part of the window. */
export function roomBeside(win: { width: number; height: number }, bar: Box | null, under: number): Box {
  const all: Box = { left: GAP, top: under + GAP, right: win.width - GAP, bottom: win.height - GAP };
  if (!bar) return all;
  const large = (b: Box) => Math.min((b.right - b.left) / 16, (b.bottom - b.top - HEAD) / 9);
  return [
    { ...all, left: bar.right + GAP },
    { ...all, right: bar.left - GAP },
    { ...all, bottom: bar.top - GAP },
    { ...all, top: Math.max(all.top, bar.bottom + GAP) },
  ].reduce((best, b) => (large(b) > large(best) ? b : best));
}

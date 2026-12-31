// How sharp a shared screen is sent.
export type ShareRes = "720" | "1080" | "source";
export interface ShareQuality { res: ShareRes; fps: number }

const KEY = "farder.shareQuality", USUAL: ShareQuality = { res: "1080", fps: 30 };

/** What was chosen the last time; 1080p and 30 pictures a second before that. */
export function savedQuality(): ShareQuality {
  try {
    const q = JSON.parse(localStorage.getItem(KEY) ?? "null") as Partial<ShareQuality> | null;
    return { res: q?.res === "720" || q?.res === "source" ? q.res : USUAL.res, fps: [30, 60, 120].includes(q?.fps as number) ? q!.fps! : USUAL.fps };
  } catch { return USUAL; }
}

export function saveQuality(q: ShareQuality): ShareQuality {
  try { localStorage.setItem(KEY, JSON.stringify(q)); } catch { /* only for this time, then */ }
  return q;
}

/** The longer and the shorter side at most. "1080p" is the shorter one: a very wide screen keeps its height, instead of 1280x360. 4096 is the most a graphics card takes. */
export const largest = (res: ShareRes): [number, number] => res === "source" ? [7680, 4320] : [4096, Number(res)];

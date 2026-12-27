// People's own pictures in place of Farder's icons (docs/modules/skins.md). One choice per icon for every skin, kept on this
// computer only, and shared by all of Farder's windows.
import { useSyncExternalStore } from "react";

const KEY = "farder.icons";
const listeners = new Set<() => void>();
let now: Record<string, string> = read();

function read(): Record<string, string> {
  try {
    const all = JSON.parse(localStorage.getItem(KEY) ?? "{}") as Record<string, unknown>;
    return Object.fromEntries(Object.entries(all).filter((e): e is [string, string] => typeof e[1] === "string" && /^data:image\/(png|jpeg|webp|gif);base64,/.test(e[1])));
  } catch { return {}; }
}
function changed() { now = read(); listeners.forEach((f) => f()); }
if (typeof window !== "undefined") window.addEventListener("storage", (e) => { if (e.key === KEY || e.key === null) changed(); });

const subscribe = (f: () => void) => { listeners.add(f); return () => { listeners.delete(f); }; };
export function useIconPicture(name: string): string | undefined { return useSyncExternalStore(subscribe, () => now[name]); }
export function useHasIconPictures(): boolean { return useSyncExternalStore(subscribe, () => Object.keys(now).length > 0); }

/** `null` puts Farder's own icon back; no name puts all of them back. Throws when the browser storage is full. */
export function setIconPicture(name: string | null, picture: string | null): void {
  const all = name === null ? {} : { ...now };
  if (name !== null) { if (picture) all[name] = picture; else delete all[name]; }
  try { localStorage.setItem(KEY, JSON.stringify(all)); } catch { throw new Error("There is no room for more pictures. Put some icons back first."); }
  changed();
}

/** Small enough to keep: at most 128 pixels, its shape unchanged. A small GIF stays as it is, so that it still moves. */
export async function shrinkPicture(data: string): Promise<string> {
  if (data.startsWith("data:image/gif") && data.length < 400_000) return data;
  const img = new Image();
  img.src = data;
  try { await img.decode(); } catch { throw new Error("This picture cannot be opened."); }
  const k = Math.min(1, 128 / Math.max(img.naturalWidth, img.naturalHeight));
  const c = document.createElement("canvas");
  c.width = Math.max(1, Math.round(img.naturalWidth * k)); c.height = Math.max(1, Math.round(img.naturalHeight * k));
  c.getContext("2d")!.drawImage(img, 0, 0, c.width, c.height);
  return c.toDataURL("image/webp", 0.9);
}

/** Icons can be changed right now: clicks and dropped files belong to IconEditor. */
export const EDIT_ICONS_EVENT = "farder:edit-icons";
export function editIcons(): void { window.dispatchEvent(new CustomEvent(EDIT_ICONS_EVENT)); }
export function editingIcons(): boolean { return document.documentElement.dataset.editIcons === "on"; }

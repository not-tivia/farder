import { useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import * as api from "../lib/tauri-bridge";
import { EDIT_ICONS_EVENT, setIconPicture, shrinkPicture, useHasIconPictures } from "../lib/iconPictures";

/** The icon under a point: also when only its button was hit. */
function iconAt(e: Element | null): HTMLElement | null {
  return e?.closest<HTMLElement>("[data-icon]") ?? e?.closest("button, .server-icon, .channel-item")?.querySelector<HTMLElement>("[data-icon]") ?? null;
}

/** "Change icons": while it is on, every icon takes a dropped picture, and a click on one picks a file instead of doing its job. */
export default function IconEditor() {
  const [on, setOn] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const bar = useRef<HTMLDivElement>(null);
  const some = useHasIconPictures();

  useEffect(() => {
    const start = () => { setNote(null); setOn(true); };
    window.addEventListener(EDIT_ICONS_EVENT, start);
    return () => window.removeEventListener(EDIT_ICONS_EVENT, start);
  }, []);

  useEffect(() => {
    if (!on) return;
    document.documentElement.dataset.editIcons = "on";
    let alive = true, unlisten: (() => void) | undefined;
    const light = (e: HTMLElement | null) => {
      document.querySelectorAll(".ico.drop-here").forEach((o) => { if (o !== e) o.classList.remove("drop-here"); });
      e?.classList.add("drop-here");
    };
    const put = async (icon: HTMLElement, path: string) => {
      try { setIconPicture(icon.dataset.icon!, await shrinkPicture(await api.readIconPicture(path))); setNote(null); }
      catch (e) { setNote(e instanceof Error ? e.message : String(e)); }
    };
    // Every click but those on the bar: before the app's own buttons hear of it.
    const own = (e: Event) => bar.current?.contains(e.target as Node);
    const swallow = (e: Event) => { if (!own(e)) { e.preventDefault(); e.stopPropagation(); } };
    const click = async (e: MouseEvent) => {
      if (own(e)) return;
      swallow(e);
      const icon = iconAt(e.target as Element);
      if (!icon) return;
      if (e.type === "contextmenu") { setIconPicture(icon.dataset.icon!, null); return; }
      const path = await api.pickFile().catch(() => null);
      if (path && alive) await put(icon, path);
    };
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); setOn(false); } };
    const quiet = ["mousedown", "mouseup", "pointerdown", "pointerup", "dblclick"] as const;
    quiet.forEach((t) => document.addEventListener(t, swallow, true));
    document.addEventListener("click", click, true);
    document.addEventListener("contextmenu", click, true);
    document.addEventListener("keydown", key, true);
    void getCurrentWindow().onDragDropEvent(({ payload: p }) => {
      if (!alive) return;
      if (p.type === "leave") { light(null); return; }
      const icon = iconAt(document.elementFromPoint(p.position.x / devicePixelRatio, p.position.y / devicePixelRatio));
      light(p.type === "drop" ? null : icon);
      if (p.type !== "drop") return;
      if (!icon) setNote("Drop the picture right on an icon.");
      else if (p.paths[0]) void put(icon, p.paths[0]);
    }).then((f) => { if (alive) unlisten = f; else f(); }).catch(() => { /* no drop outside the app's own window; clicking works */ });
    return () => {
      alive = false; unlisten?.(); light(null);
      delete document.documentElement.dataset.editIcons;
      quiet.forEach((t) => document.removeEventListener(t, swallow, true));
      document.removeEventListener("click", click, true);
      document.removeEventListener("contextmenu", click, true);
      document.removeEventListener("keydown", key, true);
    };
  }, [on]);

  if (!on) return null;
  return (
    <div className="icon-editor" role="dialog" aria-label="Change icons" ref={bar}>
      <span role="status">{note ?? "Drop a picture on an icon, or click one to choose a file. Right-click puts it back."}</span>
      {some && <button className="settings-btn" onClick={() => setIconPicture(null, null)}>Put all back</button>}
      <button className="settings-btn" onClick={() => setOn(false)}>Done</button>
    </div>
  );
}

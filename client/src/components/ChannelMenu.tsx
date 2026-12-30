import { useEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { setMark, usePrefs } from "../lib/channelMarks";
import { isMuted, isPinned } from "../lib/notifyRules";
import { useClickAnchoredPosition } from "../lib/useClickAnchoredPosition";
import { toast } from "../lib/toast";
import { menuItem } from "../lib/pressable";

/** Pin and mute, for a channel or a private chat. Only for you: nobody is told, and the server does not know. */
export function MarkItems({ serverId, channelId, onDone }: { serverId: string; channelId: number; onDone: () => void }) {
  const prefs = usePrefs(), muted = isMuted(prefs, serverId, channelId), pinned = isPinned(prefs, serverId, channelId);
  const set = (what: "mute" | "pin", on: boolean) => { onDone(); void setMark(what, serverId, channelId, on).catch((e) => toast.error(`That was not saved: ${e}`)); };
  return (
    <>
      <button {...menuItem} className="context-menu-item" onClick={() => set("pin", !pinned)}>{pinned ? "Unpin from the top" : "Pin to the top"}</button>
      <button {...menuItem} className="context-menu-item" title={muted ? undefined : "No pop-ups, no sound and no bright mark for new messages"} onClick={() => set("mute", !muted)}>{muted ? "Unmute" : "Mute"}</button>
    </>
  );
}

export interface MenuAt { x: number; y: number; serverId: string; channelId: number }

/** A menu where the mouse is. It closes on Escape and on a click outside it. */
export function PointMenu({ at, label, onClose, children }: { at: { x: number; y: number }; label: string; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const style = useClickAnchoredPosition(ref, at);
  useEffect(() => {
    const away = (e: MouseEvent) => { if (!ref.current?.contains(e.target as Node)) onClose(); };
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") onClose(); };
    document.addEventListener("mousedown", away); document.addEventListener("keydown", key);
    return () => { document.removeEventListener("mousedown", away); document.removeEventListener("keydown", key); };
  }, [onClose]);
  return createPortal(<div ref={ref} className="context-menu" role="menu" aria-label={label} style={style} onClick={(e) => e.stopPropagation()} onDoubleClick={(e) => e.stopPropagation()}>{children}</div>, document.body);
}

/** The menu of a conversation, where it was clicked. */
export default function ChannelMenu({ at, onClose }: { at: MenuAt; onClose: () => void }) {
  return <PointMenu at={at} label="This conversation" onClose={onClose}><MarkItems serverId={at.serverId} channelId={at.channelId} onDone={onClose} /></PointMenu>;
}

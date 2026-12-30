import { useEffect, useRef, useState } from "react";
import { emit } from "@tauri-apps/api/event";
import { listen } from "../lib/events";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useApp } from "../context/ServerContext";
import type { UseCamera } from "../hooks/useCamera";
import { picturePlayer, type PictureFrame } from "../lib/picture";
import { memberDisplayName, publicKeyToString } from "../lib/types";

/** Window event: show the cameras in their own window (asked for in a chat window or the buddy list). */
export const CAMERAS_APART = "farder:cameras-apart";
const LABEL = "cameras-popout";
/** Stands for yourself. */
const ME = "me";

function Tile({ who, name }: { who: string; name: string }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const player = picturePlayer(() => canvas.current);
    const un = who === ME
      ? listen<PictureFrame>("voice://self-camera-frame", (e) => player.show(e.payload))
      : listen<PictureFrame>("voice://peer-camera-frame", (e) => { if (e.payload.pubkey === who) player.show(e.payload); });
    return () => { void un.then((u) => u()); player.close(); };
  }, [who]);
  // Yourself as in a mirror, as everybody expects; the others see it the right way round.
  return <div className={`camera-tile${who === ME ? " me" : ""}`} data-who={who}><canvas ref={canvas} /><span className="camera-name">{name}</span></div>;
}

/** Everybody's camera, in the main window or in a small one of its own. */
export default function CameraStage({ camera }: { camera: UseCamera }) {
  const { state } = useApp();
  const [hidden, setHidden] = useState(false), [apart, setApart] = useState(false);
  const [pos, setPos] = useState<{ x: number; y: number } | null>(null);
  const names: Record<string, string> = camera.on ? { [ME]: "You" } : {};
  for (const pk of camera.peers) {
    const m = Object.values(state.servers).flatMap((s) => s.members).find((x) => publicKeyToString(x.public_key) === pk);
    names[pk] = m ? memberDisplayName(m.display_name) : "Your friend";
  }
  const said = JSON.stringify(names), any = said !== "{}";
  const latest = useRef(said); latest.current = said;

  useEffect(() => { if (!any) setHidden(false); }, [any]);
  // The small window only knows what it is told.
  useEffect(() => { if (apart) void emit("cameras:names", said); }, [said, apart]);
  useEffect(() => {
    const ready = listen("cameras:ready", () => void emit("cameras:names", latest.current));
    const closed = listen("cameras:closed", () => setApart(false));
    const open = () => void popOut();
    window.addEventListener(CAMERAS_APART, open);
    return () => { void ready.then((u) => u()); void closed.then((u) => u()); window.removeEventListener(CAMERAS_APART, open); };
  }, []);
  useEffect(() => { if (!any && apart) void bringBack(); }, [any, apart]);

  const popOut = async () => {
    try {
      const there = await WebviewWindow.getByLabel(LABEL);
      if (there) { await there.setFocus(); setApart(true); return; }
      const main = getCurrentWindow(), at = (await main.outerPosition()).toLogical(await main.scaleFactor());
      const w = new WebviewWindow(LABEL, {
        ...(at.x > -30000 /* minimised: it has no place */ ? { x: at.x + 60, y: at.y + 80 } : {}),
        url: "index.html?popout=cameras", title: "Farder - Cameras", width: 480, height: 300, minWidth: 220, minHeight: 150, alwaysOnTop: true,
      });
      void w.once("tauri://created", () => setApart(true));
      void w.once("tauri://error", (e) => console.error("[cameras] window:", e));
    } catch (e) { console.error("[cameras] window:", e); }
  };
  const bringBack = async () => { try { await (await WebviewWindow.getByLabel(LABEL))?.close(); } catch { /* gone already */ } setApart(false); };

  if (!any) return null;
  const drag = (e: React.MouseEvent<HTMLElement>) => {
    if ((e.target as HTMLElement).closest("button")) return;
    const r = e.currentTarget.closest(".camera-stage")!.getBoundingClientRect(), dx = e.clientX - r.left, dy = e.clientY - r.top;
    const move = (ev: MouseEvent) => setPos({ x: Math.max(0, ev.clientX - dx), y: Math.max(0, ev.clientY - dy) });
    const up = () => { window.removeEventListener("mousemove", move); window.removeEventListener("mouseup", up); };
    window.addEventListener("mousemove", move); window.addEventListener("mouseup", up);
  };
  const count = Object.keys(names).length, away = apart || hidden;
  return (
    <div className={`camera-stage${away ? " away" : ""}${count > 1 ? " many" : ""}`} style={pos ? { left: pos.x, top: pos.y, right: "auto" } : undefined}>
      <div className="camera-head" onMouseDown={drag}>
        <span className="camera-title">{count > 1 ? `${count} cameras` : "Camera"}</span>
        {away
          ? <button className="call-btn" onClick={() => { setHidden(false); void bringBack(); }}>Show</button>
          : <>
              <button className="call-btn" title="Show the cameras in a window of their own" onClick={() => void popOut()}>Own window</button>
              <button className="call-btn" title="Hide the pictures. Your camera stays as it is." onClick={() => setHidden(true)}>Hide</button>
            </>}
      </div>
      {!away && <div className="camera-tiles">{Object.entries(names).map(([who, name]) => <Tile key={who} who={who} name={name} />)}</div>}
    </div>
  );
}

/** The small window (`main.tsx`, ?popout=cameras). */
export function CamerasWindow() {
  const [names, setNames] = useState<Record<string, string>>({});
  useEffect(() => {
    const un = listen<string>("cameras:names", (e) => setNames(JSON.parse(e.payload)));
    void un.then(() => emit("cameras:ready"));
    const bye = () => void emit("cameras:closed");
    window.addEventListener("beforeunload", bye);
    return () => { void un.then((u) => u()); window.removeEventListener("beforeunload", bye); };
  }, []);
  return <div className={`camera-tiles window${Object.keys(names).length > 1 ? " many" : ""}`}>{Object.entries(names).map(([who, name]) => <Tile key={who} who={who} name={name} />)}</div>;
}

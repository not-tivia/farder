import { roomBeside } from "../lib/bigPicture";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { listen } from "../lib/events";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useApp } from "../context/ServerContext";
import { memberDisplayName, publicKeyToString } from "../lib/types";
import { voiceRequestKeyframe } from "../lib/tauri-bridge";
import { picturePlayer, type PictureFrame } from "../lib/picture";
import type { UseVoice } from "../hooks/useVoice";
import Icon from "./Icon";

/** Window event: show what is being watched in its own window, and stop watching when that is closed. */
export const WATCH_APART = "farder:watch-apart";

// A single-canvas H.264 player: listens to `eventName`, decodes payloads that
// pass `match`, draws to the canvas. Key-gated; self-heals on decoder error.
// Only runs while `active`.
function useStreamPlayer(
  canvasRef: React.RefObject<HTMLCanvasElement>,
  eventName: string,
  match: (p: PictureFrame) => boolean,
  active: boolean,
) {
  useEffect(() => {
    if (!active) return;
    const player = picturePlayer(() => canvasRef.current);
    const un = listen<PictureFrame>(eventName, (e) => { if (match(e.payload)) player.show(e.payload); });
    return () => { un.then((u) => u()); player.close(); };
  }, [eventName, active]); // eslint-disable-line react-hooks/exhaustive-deps
}

export default function ScreenShareStage({ voice }: { voice: UseVoice }) {
  const { state } = useApp();
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const dragRef = useRef<{ dx: number; dy: number } | null>(null);
  /** Whose picture is only wanted in its own window. */
  const apartRef = useRef<string | null>(null);
  const voiceRef = useRef(voice);
  voiceRef.current = voice;
  const [minimized, setMinimized] = useState(false);
  const [poppedOut, setPoppedOut] = useState(false);
  const [big, setBig] = useState(false);
  const [room, setRoom] = useState<React.CSSProperties>();
  const [pos, setPos] = useState<{ x: number; y: number } | null>(null);

  // One sharer per channel: show your self-preview when sharing, else the peer you joined.
  const watchedPubkey = [...voice.watching][0] ?? null;
  const showSelf = voice.isSharing && !voice.soundOnly;
  const showPeer = !showSelf && watchedPubkey != null;
  const visible = showSelf || showPeer;

  // Decode in-app only while visible, not minimized, and not popped out
  // (when popped out, the detached window decodes instead). Minimize/pop-out
  // never stop the share — the encoder keeps running independently.
  useStreamPlayer(canvasRef, "voice://self-video-frame", () => true, showSelf && !minimized && !poppedOut);
  useStreamPlayer(canvasRef, "voice://peer-video-frame", (p) => p.pubkey === watchedPubkey, showPeer && !minimized && !poppedOut);

  // Reset transient panel state when the stream goes away entirely.
  useEffect(() => { if (!visible) { setMinimized(false); setBig(false); } }, [visible]);

  // As big as the window allows beside the buttons of the call.
  const shown = big && visible && !minimized && !poppedOut;
  useLayoutEffect(() => {
    if (!shown) return;
    const place = () => {
      const el = panelRef.current; if (!el) return;
      const scale = el.getBoundingClientRect().width / (el.offsetWidth || 1) || 1; // the page may be enlarged
      const bar = document.querySelector(".voice-control-bar, .call-bar")?.getBoundingClientRect();
      const under = document.querySelector(".titlebar")?.getBoundingClientRect().bottom ?? 0;
      const b = roomBeside({ width: innerWidth, height: innerHeight }, bar?.width ? bar : null, under);
      setRoom({ left: b.left / scale, top: b.top / scale, width: (b.right - b.left) / scale, height: (b.bottom - b.top) / scale });
    };
    place(); window.addEventListener("resize", place);
    return () => window.removeEventListener("resize", place);
  }, [shown]);

  // The detached popout window tells us when it closes → restore the in-app panel.
  useEffect(() => {
    const un = listen("voice://popout-closed", () => {
      setPoppedOut(false);
      const who = apartRef.current;
      apartRef.current = null;
      if (who && voiceRef.current.watching.has(who)) voiceRef.current.toggleWatch(who);
    });
    return () => { un.then((u) => u()); };
  }, []);

  // Asked for in a chat window or the buddy list: this window may not be on screen at all.
  const [apart, setApart] = useState(0);
  useEffect(() => {
    const on = () => setApart((n) => n + 1);
    window.addEventListener(WATCH_APART, on);
    return () => window.removeEventListener(WATCH_APART, on);
  }, []);
  const apartDone = useRef(0);
  // Once per wish, as soon as there is a picture to look at: the wish may be here before it.
  useEffect(() => {
    if (apart === apartDone.current || !showPeer) return;
    apartDone.current = apart; apartRef.current = watchedPubkey; void openPopout();
  }, [apart, showPeer]); // eslint-disable-line react-hooks/exhaustive-deps

  // When the popout (or a re-shown in-app panel) signals it's listening, force a
  // keyframe so it paints immediately instead of waiting for the periodic one.
  useEffect(() => {
    const un = listen("voice://popout-ready", () => { void voiceRequestKeyframe(); });
    return () => { un.then((u) => u()); };
  }, []);

  // Open the detached always-on-top preview window (one at a time).
  const openPopout = async () => {
    try {
      const existing = await WebviewWindow.getByLabel("screenshare-popout");
      console.info(existing ? "[popout] there is one already" : "[popout] opening");
      if (existing) { await existing.setFocus(); setPoppedOut(true); return; }
      // On the screen this window is on.
      const main = getCurrentWindow(), at = (await main.outerPosition()).toLogical(await main.scaleFactor());
      const w = new WebviewWindow("screenshare-popout", {
        ...(at.x > -30000 /* minimised: it has no place */ ? { x: at.x + 40, y: at.y + 60 } : {}),
        url: "index.html?popout=screenshare",
        title: "Farder — Screen share",
        width: Math.min(1120, Math.round(window.screen.availWidth * 0.7)), height: Math.min(660, Math.round(window.screen.availHeight * 0.7)), minWidth: 320, minHeight: 200,
        decorations: true, alwaysOnTop: true, resizable: true,
      });
      w.once("tauri://created", () => { console.info("[popout] open"); setPoppedOut(true); });
      w.once("tauri://error", (e) => { console.error("[popout] create failed:", e); });
    } catch (e) {
      console.error("[popout] open failed:", e);
    }
  };
  const closePopout = async () => {
    try { const w = await WebviewWindow.getByLabel("screenshare-popout"); if (w) await w.close(); } catch { /* ignore */ }
    setPoppedOut(false);
  };

  // Close the popout if the stream ends while it's open.
  useEffect(() => { if (!visible && poppedOut) void closePopout(); }, [visible, poppedOut]); // eslint-disable-line react-hooks/exhaustive-deps

  if (!visible) return null;

  // Drag by the header (but not when grabbing a button/slider).
  const startDrag = (e: React.MouseEvent) => {
    if ((e.target as HTMLElement).closest("button, input")) return;
    const el = (panelRef.current ?? (e.currentTarget as HTMLElement)).closest(".screen-stage, .screen-stage-mini") as HTMLElement | null;
    const rect = (el ?? (e.currentTarget as HTMLElement)).getBoundingClientRect();
    dragRef.current = { dx: e.clientX - rect.left, dy: e.clientY - rect.top };
    const onMove = (ev: MouseEvent) => {
      if (!dragRef.current) return;
      setPos({ x: ev.clientX - dragRef.current.dx, y: ev.clientY - dragRef.current.dy });
    };
    const onUp = () => {
      dragRef.current = null;
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  // When dragged, pin to explicit coords (overriding the CSS centering).
  const posStyle: React.CSSProperties | undefined = pos
    ? { left: pos.x, top: pos.y, right: "auto", transform: "none" }
    : undefined;
  const member = Object.values(state.servers).flatMap((s) => s.members).find((m) => publicKeyToString(m.public_key) === watchedPubkey);
  const title = showSelf ? "You're sharing" : `${member ? memberDisplayName(member.display_name) : "Your friend"} is sharing`;

  // While popped out, the in-app panel collapses to a small restore pill.
  if (poppedOut) {
    return (
      <div className="screen-stage-mini" style={posStyle} onMouseDown={startDrag}>
        <span className="screen-stage-mini-dot" />
        <span className="screen-stage-mini-label">Popped out</span>
        <button className="screen-stage-min" title="Bring preview back into the app" onClick={() => void closePopout()}><Icon name="dock" /></button>
      </div>
    );
  }

  if (minimized) {
    return (
      <div className="screen-stage-mini" style={posStyle} onMouseDown={startDrag}>
        <span className="screen-stage-mini-dot" />
        <span className="screen-stage-mini-label">{showSelf ? "Sharing" : "Watching"}</span>
        <button className="screen-stage-min" title="Show preview" onClick={() => { setMinimized(false); void voiceRequestKeyframe(); }}><Icon name="window" slot="restore" /></button>
      </div>
    );
  }

  return (
    <div className={`screen-stage${big ? " big" : ""}`} ref={panelRef} style={big ? room : posStyle}>
      <div className="screen-stage-head" onMouseDown={big ? undefined : startDrag}>
        <span className="screen-stage-title">{title}</span>
        {showPeer && watchedPubkey && (
          <input
            className="screen-stage-vol" type="range" min={0} max={2} step={0.05} value={voice.sharedVolume(watchedPubkey)}
            title="How loud the shared sound is" aria-label="How loud the shared sound is"
            onChange={(e) => voice.setGameAudioVolume(watchedPubkey, Number(e.target.value))}
          />
        )}
        {showSelf && <button className="screen-stage-min" title="Turn the picture off and go on with the sound" aria-label="Turn the picture off and go on with the sound" onClick={() => void voice.dropPicture()}><Icon name="voice-channel" slot="share-sound" /></button>}
        <button className="screen-stage-min" title={big ? "Make the picture smaller" : "Make the picture bigger"} aria-label={big ? "Make the picture smaller" : "Make the picture bigger"} onClick={() => setBig(!big)}><Icon name={big ? "shrink" : "expand"} slot={big ? "smaller-picture" : "bigger-picture"} /></button>
        <button className="screen-stage-min" title="Pop out into a floating window" onClick={() => void openPopout()}><Icon name="pop-out" /></button>
        <button className="screen-stage-min" title="Hide preview (keep sharing)" onClick={() => setMinimized(true)}><Icon name="down" slot="hide-preview" /></button>
        <button
          className="screen-stage-close"
          title={showSelf ? "Stop sharing" : "Stop watching"}
          onClick={() => { if (showSelf) void voice.stopShare(); else if (watchedPubkey) voice.toggleWatch(watchedPubkey); }}
        ><Icon name="leave" slot="close" /></button>
      </div>
      <canvas ref={canvasRef} className="screen-stage-canvas" title={big ? undefined : "Double-click to make it bigger"} onDoubleClick={() => setBig(!big)} />
    </div>
  );
}

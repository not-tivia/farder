import { useEffect, useRef } from "react";
import { emit } from "@tauri-apps/api/event";
import { listen } from "../lib/events";
import { picturePlayer, type PictureFrame } from "../lib/picture";

// Standalone view rendered in the detached "screenshare-popout" OS window
// (main.tsx routes here when ?popout=screenshare is present). It does NOT mount
// the full app — it just decodes the same H.264 frame events the backend emits
// app-wide (reaching every window) and paints them to a canvas. Self-contained
// inline styling so it never depends on the theme/providers of the main window.

export default function ScreenSharePopout() {
  const canvasRef = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const player = picturePlayer(() => canvasRef.current), handle = (p: PictureFrame) => player.show(p);
    // One sharer per channel: only one of these streams flows at a time.
    const unSelf = listen<PictureFrame>("voice://self-video-frame", (e) => handle(e.payload));
    const unPeer = listen<PictureFrame>("voice://peer-video-frame", (e) => handle(e.payload));
    // Tell the main window we're listening so it forces a keyframe (no ~2s wait
    // for the periodic one), and let it restore the in-app panel when we close.
    void emit("voice://popout-ready");
    const onUnload = () => { void emit("voice://popout-closed"); };
    window.addEventListener("beforeunload", onUnload);
    return () => {
      unSelf.then((u) => u());
      unPeer.then((u) => u());
      player.close();
      window.removeEventListener("beforeunload", onUnload);
    };
  }, []);

  return (
    <canvas
      ref={canvasRef}
      style={{ position: "fixed", inset: 0, width: "100%", height: "100%", background: "#000", objectFit: "contain", display: "block" }}
    />
  );
}

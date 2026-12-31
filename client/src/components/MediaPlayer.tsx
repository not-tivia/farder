import Icon from "./Icon";
import { useEffect, useRef, useState } from "react";
import { useProxiedMedia } from "../hooks/useProxiedMedia";
import { setFloatAnchor } from "../lib/floatAnchor";
import { getMediaVolume, setMediaVolume } from "../lib/mediaPrefs";
import { useMediaPlayers, type MediaPlayerInfo } from "../context/MediaPlayersContext";
import { attachLimiter } from "../lib/audioLimiter";

export default function MediaPlayer({ player }: { player: MediaPlayerInfo }) {
  const { focusPlayer, updatePlayer, setPlayerState, closePlayer } = useMediaPlayers();
  const rootRef = useRef<HTMLDivElement>(null);
  const videoRef = useRef<HTMLVideoElement>(null);
  const dragRef = useRef<{ startX: number; startY: number; baseX: number; baseY: number; raf: number } | null>(null);

  // Video bytes via the relay; kept loaded in ALL states (incl. minimized) so the
  // element never reloads. iframe needs no proxy.
  const videoUrl = useProxiedMedia(player.kind === "video" ? player.src : null, player.kind === "video");

  // Apply remembered volume once the <video> + src are ready; persist on change.
  useEffect(() => {
    if (player.kind === "video" && videoRef.current) {
      videoRef.current.volume = getMediaVolume();
      attachLimiter(videoRef.current); // the universal loudness ceiling (no-op at defaults)
    }
  }, [videoUrl, player.kind]);
  // A quiet (autoplayed) video starts muted and does not touch the remembered
  // volume until the person does. Their first click on it hands control over.
  const [userTookOver, setUserTookOver] = useState(false);
  const onVolume = () => {
    if (!videoRef.current) return;
    if (player.quiet && !userTookOver) return; // the browser's own mute is not a preference
    setMediaVolume(videoRef.current.volume);
  };

  // A quiet video pauses when it scrolls out of view and resumes when it returns,
  // until the person takes over (so it never plays to nobody).
  useEffect(() => {
    if (!player.quiet || userTookOver || player.kind !== "video") return;
    const el = rootRef.current; if (!el) return;
    const io = new IntersectionObserver((entries) => {
      const v = videoRef.current; if (!v) return;
      for (const e of entries) { if (e.isIntersecting) void v.play().catch(() => {}); else v.pause(); }
    }, { threshold: 0.25 });
    io.observe(el);
    return () => io.disconnect();
  }, [player.quiet, userTookOver, player.kind, videoUrl]);

  // Drag (floating/minimized) via pointer capture — release outside the window still ends it.
  // DELTA-based: we add the pointer's MOVEMENT to the player's current position rather
  // than mixing getBoundingClientRect (viewport coords) with the applied left/top. This is
  // immune to coordinate-origin mismatches, so the pane never "teleports" on grab.
  const startDrag = (e: React.PointerEvent) => {
    if ((e.target as HTMLElement).closest("button, input")) return;
    dragRef.current = { startX: e.clientX, startY: e.clientY, baseX: player.pos.x, baseY: player.pos.y, raf: 0 };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  };
  const onDragMove = (e: React.PointerEvent) => {
    const d = dragRef.current; if (!d) return;
    const x = d.baseX + (e.clientX - d.startX);
    const y = d.baseY + (e.clientY - d.startY);
    if (!d.raf) d.raf = requestAnimationFrame(() => { d.raf = 0; updatePlayer(player.id, { pos: { x, y } }); });
  };
  const endDrag = (e: React.PointerEvent) => {
    const d = dragRef.current; if (!d) return;
    if (d.raf) cancelAnimationFrame(d.raf);
    dragRef.current = null;
    try { (e.currentTarget as HTMLElement).releasePointerCapture(e.pointerId); } catch { /* ignore */ }
    setFloatAnchor({ x: player.pos.x, y: player.pos.y, w: player.size.w, h: player.size.h });
  };

  // Persist size after a CSS resize (floating only).
  useEffect(() => {
    if (player.state !== "floating") return;
    const el = rootRef.current; if (!el) return;
    const ro = new ResizeObserver(() => {
      const w = el.offsetWidth, h = el.offsetHeight;
      if (w && h && (w !== player.size.w || h !== player.size.h)) {
        updatePlayer(player.id, { size: { w, h } });
        setFloatAnchor({ x: player.pos.x, y: player.pos.y, w, h });
      }
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, [player.state, player.id]); // eslint-disable-line react-hooks/exhaustive-deps

  // The media element — rendered ONCE; never repositioned in the DOM.
  const media = player.kind === "video"
    ? (videoUrl
        ? <video ref={videoRef} className="mp-media" src={videoUrl} controls autoPlay muted={player.quiet && !userTookOver}
                 playsInline onVolumeChange={onVolume} onPointerDown={() => { setUserTookOver(true); if (player.quiet) updatePlayer(player.id, { quiet: false }); }} />
        : <div className="mp-state">Couldn&rsquo;t load video</div>)
    : <iframe className="mp-media" src={player.src} title={player.title}
        sandbox="allow-scripts allow-same-origin allow-presentation allow-popups"
        referrerPolicy="origin" allow="autoplay; encrypted-media; fullscreen; picture-in-picture"
        loading="lazy" allowFullScreen />;

  const floating = player.state === "floating";
  const minimized = player.state === "minimized";
  const cls = minimized ? "mp-mini" : floating ? "mp-float" : "mp-docked";
  const style: React.CSSProperties | undefined = floating
    ? { left: player.pos.x, top: player.pos.y, width: player.size.w, height: player.size.h, opacity: player.opacity, zIndex: player.z }
    : minimized
      ? { left: player.pos.x, top: player.pos.y, zIndex: player.z }
      : { zIndex: player.z }; // docked: position/inset come from .mp-docked CSS

  return (
    <div ref={rootRef} className={cls} style={style} onMouseDown={(floating || minimized) ? () => focusPlayer(player.id) : undefined}>
      {floating && (
        <div className="mp-head" onPointerDown={startDrag} onPointerMove={onDragMove} onPointerUp={endDrag} onPointerCancel={endDrag}>
          <span className="mp-title">{player.title}</span>
          <input className="mp-opacity" type="range" min={0.2} max={1} step={0.05} value={player.opacity}
                 title="Opacity" onChange={(e) => updatePlayer(player.id, { opacity: Number(e.target.value) })} />
          {player.hostId && <button className="mp-btn" title="Dock back into chat" onClick={() => setPlayerState(player.id, "docked")}><Icon name="dock" /></button>}
          <button className="mp-btn" title="Minimize" onClick={() => setPlayerState(player.id, "minimized")}><Icon name="down" slot="hide-preview" /></button>
          <button className="mp-btn" title="Close" onClick={() => closePlayer(player.id)}><Icon name="leave" slot="close" /></button>
        </div>
      )}
      {minimized && (
        <div className="mp-mini-bar" onPointerDown={startDrag} onPointerMove={onDragMove} onPointerUp={endDrag} onPointerCancel={endDrag}>
          <span className="mp-title">{player.title}</span>
          <button className="mp-btn" title="Restore" onClick={() => setPlayerState(player.id, "floating")}><Icon name="window" slot="restore" /></button>
          <button className="mp-btn" title="Close" onClick={() => closePlayer(player.id)}><Icon name="leave" slot="close" /></button>
        </div>
      )}
      {!floating && !minimized && (
        <button className="mp-pop" title="Pop out" onClick={() => setPlayerState(player.id, "floating")}><Icon name="pop-out" /></button>
      )}
      <div className="mp-media-wrap" style={minimized ? { display: "none" } : undefined}>
        {media}
      </div>
    </div>
  );
}

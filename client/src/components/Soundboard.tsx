import { useEffect, useRef, useState } from "react";
import * as api from "../lib/tauri-bridge";
import { readSound } from "../lib/soundFile";
import Icon from "./Icon";

/** The sounds. In a call a click plays one for everybody; in the settings only for you. */
export default function Soundboard({ inCall }: { inCall: boolean }) {
  const [board, setBoard] = useState<api.SoundBoard | null>(null), [error, setError] = useState<string | null>(null), [note, setNote] = useState<string | null>(null);
  const [changing, setChanging] = useState(false), [playing, setPlaying] = useState<string | null>(null);
  const file = useRef<HTMLInputElement>(null), over = useRef(0), alone = useRef<HTMLAudioElement | null>(null);
  const run = (what: () => Promise<unknown>) => { setError(null); setNote(null); void what().catch((e) => { setPlaying(null); setError(e instanceof Error ? e.message : String(e)); }); };
  useEffect(() => {
    run(async () => setBoard(await api.listSounds()));
    return () => { window.clearTimeout(over.current); alone.current?.pause(); };
  }, []);

  const stop = () => { window.clearTimeout(over.current); alone.current?.pause(); setPlaying(null); if (inCall) run(() => api.stopSound()); };
  const play = (s: api.SoundInfo) => run(async () => {
    window.clearTimeout(over.current); alone.current?.pause();
    setPlaying(s.id);
    if (inCall) await api.playSound(s.id);
    else {
      const a = new Audio(`data:audio/wav;base64,${await api.getSound(s.id)}`);
      a.volume = board!.volume; alone.current = a; await a.play();
    }
    over.current = window.setTimeout(() => setPlaying(null), s.ms);
  });
  const add = (f: File) => run(async () => {
    const s = await readSound(f);
    setBoard(await api.addSound(s.name, s.pcm));
    if (s.cut) setNote("Only the first ten seconds were kept.");
  });

  return (
    <div className="soundboard">
      <p className="settings-help">{inCall ? "Everybody in the call hears it, also while you are muted." : "Click one to listen. In a call the button with the notes plays them for everybody."}</p>
      <div className="sound-list">
        {board?.sounds.map((s) => changing ? (
          <div key={s.id} className="sound-row">
            <input className="connect-input" aria-label={`Name of ${s.name}`} defaultValue={s.name} maxLength={30} onBlur={(e) => { const n = e.target.value.trim(); if (n && n !== s.name) run(async () => setBoard(await api.changeSound(s.id, n))); else e.target.value = s.name; }} />
            <button className="call-btn" title={`Remove ${s.name}`} aria-label={`Remove ${s.name}`} onClick={() => run(async () => setBoard(await api.changeSound(s.id, null)))}><Icon name="remove" /></button>
          </div>
        ) : <button key={s.id} className={`sound-key${playing === s.id ? " playing" : ""}`} title={s.name} onClick={() => play(s)}>{s.name}</button>)}
        {board && board.sounds.length === 0 && <p className="settings-help">No sounds yet. Add one from a file.</p>}
      </div>
      {board && (
        <label className="sound-volume"><span>Loudness for everybody</span>
          <input type="range" min={0} max={1} step={0.05} value={board.volume} onChange={(e) => setBoard({ ...board, volume: Number(e.target.value) })} onPointerUp={() => run(() => api.setSoundVolume(board.volume))} onKeyUp={() => run(() => api.setSoundVolume(board.volume))} />
        </label>
      )}
      {note && <p className="settings-help" role="status">{note}</p>}
      {error && <div className="error-text" role="alert">{error}</div>}
      <div className="sound-foot">
        <button className="call-btn" onClick={() => file.current?.click()}><Icon name="plus" />Add a sound</button>
        {(changing || !!board?.sounds.length) && <button className="call-btn" aria-pressed={changing} onClick={() => setChanging(!changing)}>{changing ? "Done" : "Change"}</button>}
        <button className="call-btn" disabled={!playing} onClick={stop}>Stop</button>
      </div>
      <input ref={file} type="file" hidden accept="audio/*,video/mp4,video/webm" aria-label="Sound file" onChange={(e) => { const f = e.target.files?.[0]; e.target.value = ""; if (f) add(f); }} />
    </div>
  );
}

/** The button in a call, in any window. */
export function SoundsButton({ className }: { className: string }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button className={className} title="Play a sound" aria-label="Play a sound" aria-expanded={open} onClick={() => setOpen(!open)}><Icon name="music" slot="call-sounds" /></button>
      {open && (
        <div className="share-modal-backdrop" onClick={() => setOpen(false)}>
          <div className="share-popover" role="dialog" aria-label="Sounds" onClick={(e) => e.stopPropagation()}>
            <div className="share-popover-head"><span>Sounds</span><button className="share-popover-refresh" title="Close" aria-label="Close" onClick={() => setOpen(false)}><Icon name="leave" slot="close" /></button></div>
            <Soundboard inCall />
          </div>
        </div>
      )}
    </>
  );
}

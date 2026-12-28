import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import * as api from "../lib/tauri-bridge";
import { cameraTrouble, closeCamera, openCamera, recordCamera } from "../lib/camera";

export interface UseCamera {
  /** Your own is on; it is being opened. */
  on: boolean;
  starting: boolean;
  /** Why it is off although it was wanted. */
  note: string | null;
  toggle: () => Promise<void>;
  /** The others whose camera is on. */
  peers: Set<string>;
}

/** Cameras in a call. Only the main window uses this: it is always there, also in the tray. Never on by itself. */
export function useCamera(): UseCamera {
  const [on, setOn] = useState(false), [starting, setStarting] = useState(false), [note, setNote] = useState<string | null>(null);
  const [peers, setPeers] = useState<Set<string>>(new Set());
  const own = useRef<{ stream: MediaStream; run?: { stop: () => void; whole: () => void } } | null>(null);
  /** Counts starts and stops, so that a camera that opens after all is closed again. */
  const turn = useRef(0);

  const off = useCallback(() => {
    turn.current++;
    own.current?.run?.stop();
    closeCamera(own.current?.stream);
    own.current = null;
    setOn(false); setStarting(false);
  }, []);
  const quit = useCallback((why: string | null) => { off(); setNote(why); void api.voiceStopCamera().catch(() => {}); }, [off]);

  const toggle = useCallback(async () => {
    if (own.current || starting) { quit(null); return; }
    const mine = ++turn.current;
    setNote(null); setStarting(true);
    let stream: MediaStream | null = null;
    try {
      await api.allowOwnCamera().catch(() => {});
      stream = await openCamera();
      if (mine !== turn.current) { closeCamera(stream); return; }
      own.current = { stream };
      await api.voiceStartCamera();
      const run = await recordCamera(stream, (data, key) => api.voiceSendCamera(data, key), quit);
      if (mine !== turn.current) { run.stop(); closeCamera(stream); void api.voiceStopCamera().catch(() => {}); return; }
      own.current = { stream, run };
      setOn(true); setStarting(false);
    } catch (e) {
      closeCamera(stream);
      if (mine === turn.current) quit(cameraTrouble(e));
    }
  }, [quit, starting]);

  useEffect(() => {
    let gone = false;
    const un: (() => void)[] = [], keep = (p: Promise<() => void>) => void p.then((u) => { if (gone) u(); else un.push(u); });
    keep(listen<api.VoiceState>("voice://state-changed", ({ payload: s }) => {
      if (s.channel_id !== null) return;
      off(); setNote(null); setPeers(new Set());
    }));
    keep(listen<{ reason: string }>("voice://camera-ended", (e) => { off(); setNote(e.payload.reason); }));
    keep(listen("voice://camera-keyframe", () => own.current?.run?.whole()));
    keep(listen<{ pubkey: string; sharing: boolean }>("voice://peer-camera", ({ payload: p }) => setPeers((was) => {
      const next = new Set(was);
      if (p.sharing) next.add(p.pubkey); else next.delete(p.pubkey);
      return next;
    })));
    return () => { gone = true; un.forEach((u) => u()); off(); };
  }, [off]);

  return { on, starting, note, toggle, peers };
}

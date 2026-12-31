import { largest, saveQuality, savedQuality, type ShareRes } from "../lib/shareQuality";
import { useCamera, type UseCamera } from "./useCamera";
import { useEffect, useState, useCallback } from "react";
import { listen } from "../lib/events";
import * as api from "../lib/tauri-bridge";
import { noteOwnVoice } from "../lib/rejoin";
import { publicKeyToString } from "../lib/types";

export interface VoiceUiPeer {
  pubkey: string;        // publicKeyToString(peer.pubkey)
  speaking: boolean;
  muted: boolean;
  deafened: boolean;
}

/** What to share and how, for the choosing window (`ShareSetupPopover`). Any window of Farder can start it; `voice://state-changed` tells them all. */
export interface ShareSetup {
  audioDevices: api.AudioOutputDevice[];
  /** null: the usual for what is shared. See voiceStartScreenShare. */
  shareSound: string | null;
  setShareSound: (sound: string | null) => void;
  /** Something went wrong with sharing, in words for the person. */
  shareNote: string | null;
  setShareNote: (note: string | null) => void;
  displaySources: api.DisplaySource[];
  /** Why no screen can be shared on this computer. */
  displayProblem: string | null;
  sourceId: string | null;
  setSourceId: (id: string | null) => void;
  refreshDisplaySources: () => Promise<void>;
  shareFps: number;
  setShareFps: (fps: number) => void;
  shareResId: ShareRes;
  setShareResId: (id: "720" | "1080" | "source") => void;
  /** Share only sound, no picture. Whose sound is then `shareSound`: "others" or a window. */
  shareSoundOnly: boolean;
  setShareSoundOnly: (on: boolean) => void;
  startShare: () => Promise<void>;
}

export function useShareSetup(): ShareSetup {
  const [audioDevices, setAudioDevices] = useState<api.AudioOutputDevice[]>([]);
  const [shareSound, setShareSound] = useState<string | null>(null);
  const [shareSoundOnly, setOnly] = useState(false);
  const [shareNote, setShareNote] = useState<string | null>(null);
  useEffect(() => {
    api.listAudioOutputDevices().then(setAudioDevices).catch(() => {});
  }, []);
  const [displaySources, setDisplaySources] = useState<api.DisplaySource[]>([]);
  const [displayProblem, setDisplayProblem] = useState<string | null>(null);
  const [sourceId, setSource] = useState<string | null>(null);
  // The sound of one program goes with a shared screen; a shared window has its own.
  const setSourceId = useCallback((id: string | null) => {
    setSource(id);
    if (id?.startsWith("window:")) setShareSound((s) => (s?.startsWith("window:") ? null : s));
  }, []);
  useEffect(() => {
    api.listDisplaySources().then((s) => {
      setDisplaySources(s);
      setSource((cur) => cur ?? s[0]?.id ?? null);
    }).catch((e) => setDisplayProblem(String(e)));
  }, []);
  const refreshDisplaySources = useCallback(async () => {
    try {
      const s = await api.listDisplaySources();
      setDisplaySources(s);
      setDisplayProblem(null);
      setSource((cur) => (cur && s.some((x) => x.id === cur)) ? cur : (s[0]?.id ?? null));
      // Its window was closed.
      setShareSound((cur) => (cur?.startsWith("window:") && !s.some((x) => x.id === cur) ? null : cur));
    } catch (e) { setDisplaySources([]); setSource(null); setDisplayProblem(String(e)); }
  }, []);
  // How sharp (lib/shareQuality.ts), as chosen the last time.
  const [{ fps: shareFps, res: shareResId }, setQuality] = useState(savedQuality);
  const setShareFps = useCallback((fps: number) => setQuality((q) => saveQuality({ ...q, fps })), []);
  const setShareResId = useCallback((res: ShareRes) => setQuality((q) => saveQuality({ ...q, res })), []);
  const setShareSoundOnly = useCallback((on: boolean) => {
    setOnly(on);
    setShareSound(on && sourceId?.startsWith("window:") ? sourceId : null);
  }, [sourceId]);
  const startShare = useCallback(async () => {
    setShareNote(null);
    const [mw, mh] = largest(shareResId);
    try {
      const silent = await api.voiceStartScreenShare(shareFps, mw, mh, sourceId, shareSoundOnly ? shareSound ?? "others" : shareSound, !shareSoundOnly);
      if (silent) setShareNote(`You are sharing without sound: ${silent}.`);
    } catch (e) {
      setShareNote(`Sharing did not start. ${e}`);
    }
  }, [shareFps, shareResId, sourceId, shareSound, shareSoundOnly]);
  return { audioDevices, shareSound, setShareSound, shareNote, setShareNote, displaySources, displayProblem, sourceId, setSourceId, refreshDisplaySources, shareFps, setShareFps, shareResId, setShareResId, shareSoundOnly, setShareSoundOnly, startShare };
}

export interface UseVoice extends ShareSetup {
  inCall: boolean;
  muted: boolean;
  deafened: boolean;
  transmitting: boolean;
  localSpeaking: boolean;
  peers: VoiceUiPeer[];
  join: (serverId: string, channelId: number) => Promise<void>;
  leave: () => Promise<void>;
  setMute: (muted: boolean) => Promise<void>;
  setDeafen: (deafened: boolean) => Promise<void>;
  pushToTalk: boolean;
  keysBlocked: string | null;
  soundProblem: string | null;
  mayNotSpeak: boolean;
  camera: UseCamera;
  connectionQuality: { rttMs: number; lossPct: number } | null;
  peerVolume: (pubkey: string) => number;
  setPeerVolume: (pubkey: string, v: number) => Promise<void>;
  isSharing: boolean;
  /** What you share is only sound. */
  soundOnly: boolean;
  /** Go on with the sound of what you share, without the picture. */
  dropPicture: () => Promise<void>;
  /** Who shares sound, with a picture or without. */
  soundPeers: Set<string>;
  /** How loud the shared sound of somebody is here (1: as it comes). */
  sharedVolume: (pubkey: string) => number;
  stopShare: () => Promise<void>;
  /** The processor does the work of sharing although the graphics card was chosen. */
  shareByProcessor: boolean;
  someoneElseSharing: boolean;
  sharingPeers: Set<string>;
  watching: Set<string>;
  toggleWatch: (pubkey: string) => void;
  setGameAudioVolume: (pubkey: string, gain: number) => void;
}

function normalize(state: api.VoiceState): { inCall: boolean; peers: VoiceUiPeer[] } {
  return {
    inCall: state.channel_id !== null,
    peers: state.peers.map((p) => ({
      pubkey: publicKeyToString(p.pubkey),
      speaking: p.speaking,
      muted: p.muted,
      deafened: p.deafened,
    })),
  };
}

export function useVoice(): UseVoice {
  const [inCall, setInCall] = useState(false);
  const [muted, setMutedState] = useState(false);
  const [deafened, setDeafenedState] = useState(false);
  const [transmitting, setTransmitting] = useState(false);
  const [pushToTalk, setPushToTalk] = useState(false);
  const [keysBlocked, setKeysBlocked] = useState<string | null>(null);
  const [soundProblem, setSoundProblem] = useState<string | null>(null);
  const [mayNotSpeak, setMayNotSpeak] = useState(false);
  const [localSpeaking, setLocalSpeaking] = useState(false);
  const [peers, setPeers] = useState<VoiceUiPeer[]>([]);
  const [connectionQuality, setConnectionQuality] =
    useState<{ rttMs: number; lossPct: number } | null>(null);
  const [peerVolumes, setPeerVolumes] = useState<Record<string, number>>({});
  const share = useShareSetup(), { setShareNote } = share, camera = useCamera();
  const [isSharing, setIsSharing] = useState(false);
  const [soundOnly, setSoundOnly] = useState(false);
  const [soundPeers, setSoundPeers] = useState<Set<string>>(new Set());
  const [sharedVolumes, setSharedVolumes] = useState<Record<string, number>>({});
  const [sharingPeers, setSharingPeers] = useState<Set<string>>(new Set());
  const [watching, setWatching] = useState<Set<string>>(new Set());
  const [shareByProcessor, setShareByProcessor] = useState(false);

  const applyState = useCallback((s: api.VoiceState) => {
    noteOwnVoice(s);
    const n = normalize(s);
    setInCall(n.inCall);
    setMutedState(s.muted);
    setDeafenedState(s.deafened);
    setTransmitting(s.transmitting);
    setPushToTalk(s.push_to_talk);
    setKeysBlocked(s.keys_blocked);
    setSoundProblem(s.sound_problem);
    setMayNotSpeak(s.may_not_speak);
    setPeers(n.peers);
    setIsSharing(s.sharing);
    setSoundOnly(s.sound_only);
    if (!n.inCall) {
      setLocalSpeaking(false);
      setTransmitting(false);
      setConnectionQuality(null);
      setShareNote(null);
      setShareByProcessor(false);
      setSharingPeers(new Set());
      setSoundPeers(new Set());
      setSharedVolumes({});
      setWatching(new Set());
    }
  }, []);

  useEffect(() => {
    let cleanupRan = false;
    const unlisten: Array<() => void> = [];
    // If cleanup already ran before a listen() promise resolved (StrictMode
    // double-mount), unlisten immediately instead of leaking the handler.
    const safePush = (u: () => void) => { if (cleanupRan) u(); else unlisten.push(u); };

    api.voiceGetState().then(applyState).catch(() => {});

    listen<api.VoiceState>("voice://state-changed", (e) => applyState(e.payload)).then(safePush);
    listen<api.VoiceLocalSpeakingPayload>("voice://local-speaking", (e) =>
      setLocalSpeaking(e.payload.speaking)).then(safePush);
    listen<api.VoicePeerSpeakingPayload>("voice://peer-speaking", (e) => {
      // If the peer isn't seeded yet (event raced ahead of state-changed),
      // this is a no-op; the next state-changed fills in the speaking flag.
      setPeers((prev) => prev.map((p) =>
        p.pubkey === e.payload.pubkey ? { ...p, speaking: e.payload.active } : p));
    }).then(safePush);
    listen<api.ConnectionQualityPayload>("voice://connection-quality", (e) =>
      setConnectionQuality({ rttMs: e.payload.rtt_ms, lossPct: e.payload.loss_pct })).then(safePush);
    listen<api.VideoEncoderRunning>("voice://share-encoder", (e) => setShareByProcessor(e.payload.instead !== null)).then(safePush);
    listen<{ reason?: string }>("voice://share-ended", (e) => {
      void api.voiceStopScreenShare().catch(() => {});
      setShareNote(`Sharing has ended. ${e.payload.reason ?? "What you shared is not open any more."}`);
    }).then(safePush);
    listen<{ pubkey: string; sharing: boolean }>("voice://peer-sound-sharing", ({ payload: p }) => {
      setSoundPeers((prev) => { const next = new Set(prev); if (p.sharing) next.add(p.pubkey); else next.delete(p.pubkey); return next; });
      // Every sharing begins at full loudness in the core as well.
      setSharedVolumes(({ [p.pubkey]: _, ...rest }) => rest);
    }).then(safePush);
    listen<{ pubkey: string; sharing: boolean }>("voice://peer-video-sharing", (e) => {
      setSharingPeers((prev) => {
        const next = new Set(prev);
        if (e.payload.sharing) next.add(e.payload.pubkey); else next.delete(e.payload.pubkey);
        return next;
      });
      // A stopped share should also close any open viewer for that peer.
      if (!e.payload.sharing) {
        setWatching((prev) => {
          if (!prev.has(e.payload.pubkey)) return prev;
          const next = new Set(prev);
          next.delete(e.payload.pubkey);
          return next;
        });
      }
    }).then(safePush);

    return () => { cleanupRan = true; unlisten.forEach((u) => u()); };
  }, [applyState]);

  useEffect(() => { if (!isSharing) setShareByProcessor(false); }, [isSharing]);
  const stopShare = useCallback(async () => {
    try { await api.voiceStopScreenShare(); } catch {}
    setIsSharing(false);
    setShareNote(null);
    setShareByProcessor(false);
  }, []);

  const join = useCallback((serverId: string, channelId: number) => api.voiceJoin(serverId, channelId), []);
  const leave = useCallback(() => api.voiceLeave(), []);
  const setMute = useCallback((m: boolean) => api.voiceSetMute(m), []);
  const setDeafen = useCallback((d: boolean) => api.voiceSetDeafen(d), []);

  // sharingPeers only ever contains OTHER peers (backend never emits
  // peer-video-sharing for the local client), so size > 0 means someone else is sharing.
  const someoneElseSharing = sharingPeers.size > 0;

  const toggleWatch = useCallback((pubkey: string) => {
    setWatching((prev) => (prev.has(pubkey) ? new Set() : new Set([pubkey])));
  }, []);
  const dropPicture = useCallback(() => api.voiceShareSoundOnly().catch((e) => setShareNote(String(e))), [setShareNote]);
  const sharedVolume = useCallback((pubkey: string) => sharedVolumes[pubkey] ?? 1, [sharedVolumes]);
  const setGameAudioVolume = useCallback((pubkey: string, gain: number) => {
    setSharedVolumes((prev) => ({ ...prev, [pubkey]: gain }));
    void api.voiceSetScreenAudioGain(pubkey, gain);
  }, []);

  // Per-peer playback volume (gain), keyed by pubkey string (the same
  // publicKeyToString / PublicKey::to_string() form the backend keys by).
  // Loaded once from persisted settings; updates are optimistic so the slider
  // reflects changes immediately while the backend clamps + persists.
  useEffect(() => { void api.getPeerVolumes().then(setPeerVolumes).catch(() => {}); }, []);
  const peerVolume = useCallback(
    (pubkey: string) => peerVolumes[pubkey] ?? 1.0,
    [peerVolumes],
  );
  const setPeerVolume = useCallback(async (pubkey: string, v: number) => {
    const clamped = Math.max(0, Math.min(2, v));
    setPeerVolumes((prev) => ({ ...prev, [pubkey]: clamped }));
    await api.voiceSetPeerVolume(pubkey, clamped);
  }, []);

  return { ...share, inCall, muted, deafened, transmitting, localSpeaking, peers, join, leave, setMute, setDeafen, pushToTalk, keysBlocked, soundProblem, mayNotSpeak, camera, connectionQuality, peerVolume, setPeerVolume, isSharing, soundOnly, dropPicture, soundPeers, sharedVolume, stopShare, shareByProcessor, someoneElseSharing, sharingPeers, watching, toggleWatch, setGameAudioVolume };
}

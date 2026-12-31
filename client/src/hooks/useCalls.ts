import { phoneAway } from "../lib/system";
import { beginPhoneCall, endPhoneCall, initPhoneCall } from "../lib/phoneCall";
import { noteOnPhone } from "../lib/phoneNotes";
import { useEffect, useRef } from "react";
import { listen } from "../lib/events";
import { useApp } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { loadVoiceState } from "../lib/voiceState";
import { CALL_DO_EVENT, RING_MS, getCall, inGroupCall, isBusy, overWords, parseCallRequest, sameCall, setCall, type CallRequest } from "../lib/calls";
import { chatName } from "../lib/privateChat";
import { memberDisplayName, publicKeyToString } from "../lib/types";
import { CAMERAS_APART } from "../components/CameraStage";
import { WATCH_APART } from "../components/ScreenShareStage";
import type { UseVoice } from "./useVoice";
import { announceCall, getOwnPk } from "./useServerEvents";

const HANG_UP = "farder:hang-up";
/** Before joining a voice channel: a private call ends first. */
export async function endCallFirst(): Promise<void> {
  if (!isBusy(getCall())) return;
  await new Promise<void>((done) => window.dispatchEvent(new CustomEvent(HANG_UP, { detail: done })));
}

/** Two soft notes. */
function twoNotes(ctx: AudioContext, loud: number, notes: number[], apart: number) {
  notes.forEach((f, i) => {
    const o = ctx.createOscillator(), g = ctx.createGain(), t = ctx.currentTime + i * apart;
    o.frequency.value = f;
    g.gain.setValueAtTime(0, t); g.gain.linearRampToValueAtTime(loud, t + 0.03); g.gain.exponentialRampToValueAtTime(0.0001, t + 0.5);
    o.connect(g).connect(ctx.destination); o.start(t); o.stop(t + 0.55);
  });
}
/** The caller hears it slower and quieter than the one who is called. */
const ringOnce = (ctx: AudioContext, loud: number) => twoNotes(ctx, loud, [523, 659], 0.22);

/**
 * Private calls (docs/modules/calls.md): a direct message is also a call between its two people, a group chat one between all of them. Lives in the main window, once.
 * The microphone is opened when BOTH are there, never while it rings.
 */
export function useCalls(voice: UseVoice): void {
  const voiceRef = useRef(voice);
  voiceRef.current = voice;
  const { state, dispatch } = useApp();
  const stateRef = useRef(state);
  stateRef.current = state;
  const lostRef = useRef((_words: string) => {});

  // The server is gone, and the call with it.
  const call = getCall();
  const lost = !!call && isBusy(call) && (!state.servers[call.server_id] || !state.servers[call.server_id].connected || !!state.servers[call.server_id].connectionLost);

  useEffect(() => {
    let ring: number | undefined, giveUp: number | undefined, fade: number | undefined, ctx: AudioContext | undefined, told = false;
    const quiet = () => { window.clearInterval(ring); window.clearTimeout(giveUp); void ctx?.close().catch(() => {}); ctx = undefined; };
    const ringing = (every: number, loud: number) => {
      quiet();
      try { ctx = new AudioContext(); const c = ctx; ringOnce(c, loud); ring = window.setInterval(() => ringOnce(c, loud), every); } catch { /* no sound, then */ }
    };
    const over = (words: string) => {
      const c = getCall();
      quiet();
      if (!c) return;
      if (c.phase === "on") api.voiceLeave().catch(() => {}); else endPhoneCall();
      // Instead of "is calling you", which would stay there.
      if (c.phase === "in" && told && phoneAway()) noteOnPhone("Farder", "Missed call", null, true);
      setCall({ server_id: c.server_id, channel_id: c.channel_id, name: c.name, phase: "over", words });
      window.clearTimeout(fade);
      fade = window.setTimeout(() => { if (getCall()?.phase === "over") setCall(null); }, 6000);
    };
    lostRef.current = (words) => { if (isBusy(getCall())) over(words); };
    const leave = async (words?: string) => {
      const c = getCall();
      if (!c || !isBusy(c)) return;
      over(words ?? "The call has ended.");
      if (!words) setCall(null);
      await api.leaveVoice(c.server_id, c.channel_id).catch(() => {});
    };
    const talk = async () => {
      const c = getCall();
      if (!c || c.phase === "on" || c.phase === "over") return;
      quiet();
      setCall({ ...c, phase: "on", since: Date.now(), muted: false });
      try { await api.voiceJoin(c.server_id, c.channel_id); } catch (e) {
        console.warn("[call] no sound:", e);
        if (sameCall(getCall(), c.server_id, c.channel_id)) await leave(`The call did not work: ${e}`);
        return;
      }
      if (!c.group && c.peer) await api.startDirectCall(c.server_id, c.channel_id, c.peer).catch((e) => console.warn("[call] not direct:", e));
    };
    /** Out of any voice channel first: one microphone, one conversation. */
    const leaveChannels = async () => {
      for (const [sid, v] of Object.entries(stateRef.current.servers)) if (v.currentVoiceChannelId != null) {
        await api.voiceLeave().catch(() => {});
        await api.leaveVoice(sid, v.currentVoiceChannelId).catch(() => {});
        dispatch({ type: "LEAVE_VOICE_CHANNEL", serverId: sid });
      }
    };
    const run = async (r: CallRequest) => {
      const c = getCall();
      if (r.action === "call") {
        if (isBusy(c)) return;
        let id = r.channel_id, name = r.name, group = false, peer: string | undefined;
        const view = stateRef.current.servers[r.server_id];
        if (!view) return;
        try {
          await beginPhoneCall();
          if (id === 0) {
            const { channel } = await api.openDm(r.server_id, r.key!);
            dispatch({ type: "SET_DMS", serverId: r.server_id, payload: await api.listDms(r.server_id) });
            id = channel.id;
          }
          const dm = view.dms.find((d) => d.channel.id === id);
          group = !!dm?.group;
          peer = group ? undefined : dm?.participant ? publicKeyToString(dm.participant.public_key) : r.key;
          name = dm?.group ? chatName(dm) : memberDisplayName(dm?.participant?.display_name ?? view.members.find((m) => publicKeyToString(m.public_key) === r.key)?.display_name ?? r.name);
          setCall({ server_id: r.server_id, channel_id: id, name, phase: "out", group, peer });
          await leaveChannels();
          await api.joinVoice(r.server_id, id);
          // Others are in it already: this was not a call but coming in.
          if (group && inGroupCall(dm, (await api.getVoiceState(r.server_id, id)).map((v) => ({ publicKey: publicKeyToString(v.public_key) }))) > 0) { await talk(); return; }
        } catch (e) {
          setCall({ server_id: r.server_id, channel_id: id, name, phase: "out", group });
          // An older server only knows voice channels.
          over(/not a voice channel|not possible yet/i.test(String(e)) ? "This server is too old for calls. It needs an update." : `Could not call ${name}: ${e}`);
          return;
        }
        if (!sameCall(getCall(), r.server_id, id) || getCall()?.phase !== "out") return; // hung up, or picked up, meanwhile
        ringing(3600, 0.04);
        giveUp = window.setTimeout(() => { const l = getCall(); if (l) void leave(overWords(l)); }, RING_MS);
        return;
      }
      if (!c || !sameCall(c, r.server_id, r.channel_id)) return;
      if (r.action === "hangup") { if (c.phase === "over") setCall(null); else await leave(); return; }
      if (r.action === "answer" && c.phase === "in") {
        try { await leaveChannels(); await beginPhoneCall(); await api.joinVoice(c.server_id, c.channel_id); } catch (e) { over(`Could not answer: ${e}`); return; }
        await talk();
        return;
      }
      if (r.action === "watch" && c.phase === "on") {
        const v = voiceRef.current, who = [...v.sharingPeers][0];
        if (!who) return;
        v.toggleWatch(who);
        if (r.apart && !v.watching.has(who)) window.dispatchEvent(new Event(WATCH_APART));
        return;
      }
      if ((r.action === "camera" || r.action === "cameras") && c.phase === "on") {
        const cam = voiceRef.current.camera;
        if (r.action === "camera") await cam.toggle();
        // Asked in a small window: this one may not be on screen at all.
        if (r.apart && (r.action === "cameras" || !cam.on)) window.dispatchEvent(new Event(CAMERAS_APART));
        return;
      }
      if (r.action === "volume" && c.phase === "on") {
        const v = voiceRef.current;
        for (const who of v.soundPeers) v.setGameAudioVolume(who, r.volume ?? 1);
        return;
      }
      if (r.action === "mute" && c.phase === "on") {
        await api.voiceSetMute(!c.muted).catch(() => {});
        const l = getCall(); if (l?.phase === "on") setCall({ ...l, muted: !c.muted });
      }
    };

    const un: (() => void)[] = [];
    let gone = false;
    const keep = (p: Promise<() => void>) => p.then((u) => { if (gone) u(); else un.push(u); });
    keep(listen(CALL_DO_EVENT, (e) => { const r = parseCallRequest(e.payload); if (r) void run(r); }));
    // The microphone's own state, however it was changed: by the button, a key in a game, or the settings.
    keep(listen<api.VoiceState>("voice://state-changed", ({ payload: s }) => {
      const c = getCall(), talking = s.push_to_talk ? s.transmitting : undefined;
      if (c?.phase !== "on" || !s.channel_id || (c.muted === s.muted && c.talking === talking && (c.blocked ?? null) === s.keys_blocked && (c.problem ?? null) === s.sound_problem)) return;
      setCall({ ...c, muted: s.muted, talking, blocked: s.keys_blocked, problem: s.sound_problem });
    }));
    keep(listen<{ server_id: string; channel_id: number; on: boolean }>("voice://direct", ({ payload: d }) => {
      const c = getCall();
      if (c?.phase === "on" && sameCall(c, d.server_id, d.channel_id)) setCall({ ...c, direct: d.on });
    }));
    // The mute and deafen keys are heard, not seen: down for off, up for on.
    keep(listen<{ what: string; on: boolean }>("voice://key", (e) => {
      const [a, b] = e.payload.what === "mute" ? [440, 587] : [330, 494];
      try { const c = new AudioContext(); twoNotes(c, 0.05, e.payload.on ? [b, a] : [a, b], 0.09); window.setTimeout(() => void c.close().catch(() => {}), 900); } catch { /* no sound, then */ }
    }));
    keep(listen("server:call_incoming", (e) => {
      const p = e.payload as { server_id: string; channel_id: number; caller: string; caller_name: string };
      if (isBusy(getCall())) { if (!sameCall(getCall(), p.server_id, p.channel_id)) void api.leaveVoice(p.server_id, p.channel_id).catch(() => {}); return; }
      const from = memberDisplayName(p.caller_name), dm = stateRef.current.servers[p.server_id]?.dms.find((d) => d.channel.id === p.channel_id), group = dm?.group ? chatName(dm) : undefined;
      setCall({ server_id: p.server_id, channel_id: p.channel_id, name: group ?? from, phase: "in", ...(group ? { group: true, from } : { peer: p.caller }) });
      quiet();
      told = announceCall(p.server_id, p.channel_id, p.caller, from, group);
      if (told) ringing(2600, 0.09);
      giveUp = window.setTimeout(() => { const l = getCall(); if (l) over(overWords(l)); }, RING_MS + 5000);
    }));
    keep(listen("server:call_ended", (e) => {
      const p = e.payload as { server_id: string; channel_id: number }, c = getCall();
      if (!c || !isBusy(c) || !sameCall(c, p.server_id, p.channel_id)) return;
      over(overWords(c));
      // They hung up: this end leaves too, or the next call would not ring.
      if (c.phase !== "in") void api.leaveVoice(p.server_id, p.channel_id).catch(() => {});
    }));
    keep(listen("server:voice_joined", (e) => {
      const p = e.payload as { server_id: string; channel_id: number; public_key: string }, c = getCall();
      if (!c || c.phase !== "out" || !sameCall(c, p.server_id, p.channel_id)) return;
      void getOwnPk().then((own) => { if (own && p.public_key !== own) void talk(); });
    }));
    const hang = (e: Event) => { void leave().then(() => (e as CustomEvent<() => void>).detail()); };
    window.addEventListener(HANG_UP, hang);
    const phone = initPhoneCall(() => { void leave(); void leaveChannels(); });
    return () => { gone = true; phone(); un.forEach((u) => u()); window.removeEventListener(HANG_UP, hang); quiet(); window.clearTimeout(fade); };
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  // Who shares, for the call bar in every window.
  const sharing = voice.isSharing, shared = voice.sharingPeers.size > 0, watching = voice.watching.size > 0, soundOnly = voice.soundOnly;
  const [heard] = [...voice.soundPeers].filter((p) => !voice.sharingPeers.has(p));
  const sharedVolume = heard === undefined ? undefined : voice.sharedVolume(heard);
  const camera = voice.camera.on || voice.camera.starting, cameras = voice.camera.peers.size > 0, cameraNote = voice.camera.note;
  useEffect(() => {
    const c = getCall();
    if (c?.phase === "on" && (!!c.camera !== camera || !!c.cameras !== cameras || (c.cameraNote ?? null) !== cameraNote)) setCall({ ...c, camera, cameras, cameraNote });
  }, [camera, cameras, cameraNote, call?.phase]);
  useEffect(() => {
    const c = getCall();
    if (c?.phase === "on" && (!!c.sharing !== sharing || !!c.shared !== shared || !!c.watching !== watching || !!c.soundOnly !== soundOnly || c.sharedVolume !== sharedVolume)) setCall({ ...c, sharing, shared, watching, soundOnly, sharedVolume });
  }, [sharing, shared, watching, soundOnly, sharedVolume, call?.phase]);

  useEffect(() => { if (lost) lostRef.current("The connection was lost."); }, [lost]);
  // Left the group, or taken out of it: out of its call too.
  const out = !lost && !!call?.group && isBusy(call) && !state.servers[call.server_id].dms.some((d) => d.channel.id === call.channel_id);
  useEffect(() => { if (out) lostRef.current("You are not in this group any more."); }, [out]);

  // How many are in the call of a group.
  const people = voice.peers.length + 1;
  useEffect(() => {
    const c = getCall();
    if (c?.phase === "on" && c.group && c.people !== people) setCall({ ...c, people });
  }, [people, call?.phase]);

  // A call that began before this Farder was there, or before you were in the group. After that the server tells of every change.
  const asked = useRef(new Set<string>());
  const groups = Object.entries(state.servers).flatMap(([sid, s]) => s.connected && !s.connectionLost ? s.dms.filter((d) => d.group).map((d) => `${d.channel.id}@${sid}`) : []).join(" ");
  useEffect(() => {
    const now = new Set(groups.split(" ").filter(Boolean));
    for (const g of now) if (!asked.current.has(g)) {
      const at = g.indexOf("@"), channelId = Number(g.slice(0, at)), serverId = g.slice(at + 1);
      loadVoiceState(dispatch, serverId, channelId)
        .catch(() => { /* an older server has no calls in groups */ });
    }
    asked.current = now;
  }, [groups, dispatch]);
}

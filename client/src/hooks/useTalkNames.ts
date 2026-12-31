import { useEffect, useRef } from "react";
import { emitTo } from "@tauri-apps/api/event";
import { listen } from "../lib/events";
import { useApp } from "../context/ServerContext";
import { getCall } from "../lib/calls";
import { TALK_PEOPLE_EVENT, TALK_READY_EVENT, talkPeople } from "../lib/talk";
import { getOwnPk } from "./useServerEvents";
import type { UseVoice } from "./useVoice";

/**
 * Tells the "who is talking" window what the people of the call are called. WHO talks it hears from the voice engine
 * itself, so it does not depend on this window being awake behind a game.
 */
export function useTalkNames(voice: UseVoice): void {
  const { state } = useApp();
  const now = useRef({ state, voice });
  now.current = { state, voice };
  const sent = useRef("");
  const send = useRef(async (again: boolean) => {
    const own = await getOwnPk();
    const { state: { servers }, voice: v } = now.current;
    if (!v.inCall) { sent.current = ""; return; }
    const server = Object.keys(servers).find((s) => servers[s].currentVoiceChannelId !== null) ?? getCall()?.server_id ?? null;
    const people = talkPeople(servers, server, v.peers.map((p) => p.pubkey), own);
    const json = JSON.stringify(people);
    if (!again && json === sent.current) return;
    sent.current = json;
    await emitTo("talk", TALK_PEOPLE_EVENT, people);
  });
  const warn = (e: unknown) => console.warn("[talk] could not send the names:", e);

  const who = voice.peers.map((p) => p.pubkey).join();
  useEffect(() => { void send.current(false).catch(warn); }, [state.servers, voice.inCall, who]);
  useEffect(() => {
    const un = listen(TALK_READY_EVENT, () => void send.current(true).catch(warn));
    return () => { void un.then((f) => f()); };
  }, []);
}

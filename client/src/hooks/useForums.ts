import { useEffect, useRef } from "react";
import { useApp } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";

/** Asks every connected server which of its channels are forums: after connecting, and when the list of channels has changed. */
export function useForums(): void {
  const { state, dispatch } = useApp();
  const asked = useRef(new Map<string, string>());
  useEffect(() => {
    for (const { id } of state.serverList) {
      const s = state.servers[id];
      if (!s || !s.connected || s.connectionLost) { asked.current.delete(id); continue; }
      const key = s.channels.filter((c) => c.channel_type === "Text").map((c) => c.id).sort((a, b) => a - b).join();
      if (asked.current.get(id) === key) continue;
      asked.current.set(id, key);
      api.listForums(id).then((forums) => dispatch({ type: "SET_FORUMS", serverId: id, payload: forums }), (e) => { asked.current.delete(id); console.warn("[forums]", e); });
    }
  }, [state.serverList, state.servers, dispatch]);
}

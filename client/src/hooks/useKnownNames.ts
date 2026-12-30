import { useEffect, useRef } from "react";
import { useApp } from "../context/ServerContext";
import { forgetNames, keepNames } from "../lib/knownNames";
import { publicKeyToString } from "../lib/types";

/** Writes down what the people of every server are called; a server that goes off the list takes its names along. */
export function useKnownNames(): void {
  const { state } = useApp();
  const listed = useRef<string[]>([]);
  useEffect(() => {
    for (const { id } of state.serverList) {
      const members = state.servers[id]?.members;
      if (members?.length) keepNames(id, Object.fromEntries(members.map((m) => [publicKeyToString(m.public_key), m.display_name])));
    }
    const now = state.serverList.map((s) => s.id);
    for (const id of listed.current) if (!now.includes(id)) forgetNames(id);
    listed.current = now;
  }, [state.serverList, state.servers]);
}

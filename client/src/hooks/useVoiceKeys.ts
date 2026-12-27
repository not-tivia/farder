import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getVoiceKeys, type VoiceKeys } from "../lib/tauri-bridge";

const FIRST: VoiceKeys = { talk: "Backquote", mute: null, deafen: null, everywhere: true };

/** The chosen voice keys, kept up to date in every window. */
export function useVoiceKeys(): VoiceKeys {
  const [keys, setKeys] = useState(FIRST);
  useEffect(() => {
    const load = () => void getVoiceKeys().then(setKeys).catch(() => {});
    load();
    const un = listen("voice-keys-changed", load);
    return () => { void un.then((u) => u()); };
  }, []);
  return keys;
}

import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import * as api from "../lib/tauri-bridge";

/** What the app knows about newer versions, kept current by `update:status`. */
export function useUpdateStatus() {
  const [status, setStatus] = useState<api.UpdateStatus | null>(null);
  useEffect(() => {
    api.getUpdateStatus().then(setStatus).catch(() => { /* no notice */ });
    const off = listen<api.UpdateStatus>("update:status", (e) => setStatus(e.payload));
    return () => { void off.then((f) => f()); };
  }, []);
  return [status, setStatus] as const;
}

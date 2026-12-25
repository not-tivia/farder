import { useEffect, useState } from "react";
import { getAutoWebName } from "../lib/tauri-bridge";

/** The web name a server has without anybody setting it up (it is on the default relay), or null. */
export function useAutoWebName(serverId: string | null): string | null {
  const [name, setName] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    setName(null);
    if (serverId) getAutoWebName(serverId).then((n) => { if (!gone) setName(n); }).catch(() => { /* then the host's name is typed */ });
    return () => { gone = true; };
  }, [serverId]);
  return name;
}

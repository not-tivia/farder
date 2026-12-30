import { useEffect, useState } from "react";
import { emit } from "@tauri-apps/api/event";
import { listen } from "../lib/events";
import { useApp } from "../context/ServerContext";
import { getOwnPk } from "../hooks/useServerEvents";
import type { MessengerScreen } from "../lib/buddy";
import GroupDialog from "./GroupDialog";

const GROUP_SHOW_EVENT = "group:show";
/** Opens the group dialog in the main window, from any window. Without a channel: to make a new one. */
export const showGroup = (server_id: string | null, channel_id: number | null): void => void emit(GROUP_SHOW_EVENT, { server_id, channel_id });

/** Lives in the main window, once. In messenger mode that window comes up for it and goes away after. */
export default function GroupHost({ go }: { go: (s: MessengerScreen) => void }) {
  const { state } = useApp();
  const [at, setAt] = useState<{ serverId: string; channelId: number | null; n: number } | null>(null), [own, setOwn] = useState<string | null>(null);
  const [asked, setAsked] = useState<{ server_id: unknown; channel_id: unknown } | null>(null);
  useEffect(() => { void getOwnPk().then(setOwn); }, [asked]);
  useEffect(() => { const un = listen<{ server_id: unknown; channel_id: unknown }>(GROUP_SHOW_EVENT, (e) => setAsked({ ...e.payload })); return () => { void un.then((u) => u()); }; }, []);
  useEffect(() => {
    if (!asked) return;
    const sid = typeof asked.server_id === "string" ? asked.server_id : state.activeServerId;
    if (!sid || !state.servers[sid]) return;
    setAt({ serverId: sid, channelId: typeof asked.channel_id === "number" ? asked.channel_id : null, n: Date.now() });
    go("dialog");
  }, [asked]); // eslint-disable-line react-hooks/exhaustive-deps
  return at && <GroupDialog key={at.n} serverId={at.serverId} channelId={at.channelId} own={own} onClose={() => { setAt(null); go("nothing"); }} />;
}

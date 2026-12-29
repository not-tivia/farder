import { useApp } from "../context/ServerContext";
import { isE2eeChannel } from "../lib/types";

/** The channels the server itself can write in: ordinary ones, not encrypted. */
export function ServerChannelSelect({ id, serverId, value, onChange, none }: { id: string; serverId: string; value: number | null; onChange: (channel: number | null) => void; none: string }) {
  const channels = (useApp().state.servers[serverId]?.channels ?? []).filter((c) => (c.channel_type === "Text" || c.channel_type === "Announcement") && !isE2eeChannel(c));
  return (
    <select id={id} className="connect-input" value={value ?? ""} onChange={(e) => onChange(e.target.value ? Number(e.target.value) : null)}>
      <option value="">{none}</option>
      {value != null && !channels.some((c) => c.id === value) && <option value={value}>A channel that is gone or encrypted</option>}
      {channels.map((c) => <option key={c.id} value={c.id}>#{c.name}</option>)}
    </select>
  );
}

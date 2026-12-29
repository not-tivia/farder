import { useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useApp } from "../context/ServerContext";
import { memberDisplayName, publicKeyToString } from "../lib/types";
import { EVERY } from "../lib/repeat";

/** What repeats, with a button that ends it. */
export default function PlanList({ serverId, plans, onChange }: { serverId: string; plans: api.PlanInfo[]; onChange: (plans: api.PlanInfo[]) => void }) {
  const server = useApp().state.servers[serverId];
  const [error, setError] = useState<string | null>(null);
  const stop = (id: number) => { setError(null); api.stopPlan(serverId, id).then(onChange).catch((e) => setError(String(e))); };
  return (
    <>
      {plans.map((p) => {
        const text = "Event" in p.what ? p.what.Event.title : "Post" in p.what ? p.what.Post.text : p.what.Reminder.text;
        const by = server?.members.find((m) => publicKeyToString(m.public_key) === publicKeyToString(p.by)), when = (s: number) => new Date(s * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" });
        return (
          <div key={p.id} className="organizer-row plan-row">
            <span className="plan-what">
              <span className="plan-text">{text}</span>
              <span className="settings-help">
                {EVERY.find(([e]) => e === p.every)?.[1] ?? "Repeats"}{!("Reminder" in p.what) && <> in #{server?.channels.find((c) => c.id === p.channel_id)?.name ?? "a deleted channel"}, by {by ? memberDisplayName(by.display_name) : "somebody who left"}</>}. Next: {when(p.next)}. Last: {when(p.last)}.
              </span>
            </span>
            <button className="organizer-btn organizer-delete" onClick={() => stop(p.id)}>Stop</button>
          </div>
        );
      })}
      {error && <div className="error-text">{error}</div>}
    </>
  );
}

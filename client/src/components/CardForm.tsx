import { useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useApp } from "../context/ServerContext";
import type { CardInfo } from "../lib/types";
import RoleChecks from "./RoleChecks";
import { ServerChannelSelect } from "./ServerChannelSelect";

const KINDS = {
  roles: { title: "Which games do you play?", text: "", post: "Post the menu", id: "menu" },
  suggestions: { title: "What should we do next?", text: "Press the button and write your idea. Everybody can vote on it.", post: "Post the suggestion box", id: "box" },
  tickets: { title: "Do you need help?", text: "Press the button to talk to us in private.", post: "Post the ticket desk", id: "desk" },
};

/** Posts one of the cards that members press buttons on (docs/modules/helpers.md). With `card`, a menu of roles, it changes that one. */
export default function CardForm({ serverId, kind, card, onDone }: { serverId: string; kind: keyof typeof KINDS; card?: CardInfo; onDone: (a: api.CardAnswer) => void }) {
  const roles = useApp().state.servers[serverId]?.roles ?? [], words = KINDS[kind], id = (x: string) => `${words.id}-${x}`;
  const [channel, setChannel] = useState<number | null>(card?.channel_id ?? null);
  const [title, setTitle] = useState(card?.title ?? "");
  const [text, setText] = useState(card?.text ?? "");
  const [chosen, setChosen] = useState<number[]>(card?.buttons.map((b) => b.id) ?? []);
  const [oneOnly, setOneOnly] = useState(card?.kind === "roles-one");
  const [to, setTo] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function post() {
    if (channel == null) return;
    setBusy(true); setError(null);
    try {
      const said = { title, text };
      const answer = await api.postCard(serverId, channel,
        kind === "roles" ? { Roles: { ...said, roles: chosen, one_only: oneOnly } } : kind === "tickets" ? { Tickets: { ...said, roles: chosen } } : { Suggestions: { ...said, to } }, card?.id ?? null);
      if (!card) { setTitle(""); setText(""); setChosen([]); setOneOnly(false); }
      onDone(answer);
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  return (
    <>
      {!card && <div className="connect-section">
        <label className="connect-label" htmlFor={id("channel")}>Channel</label>
        <ServerChannelSelect id={id("channel")} serverId={serverId} value={channel} onChange={setChannel} none="Choose a channel" />
      </div>}
      <div className="connect-section">
        <label className="connect-label" htmlFor={id("title")}>Title</label>
        <input id={id("title")} className="connect-input" maxLength={120} value={title} placeholder={words.title} onChange={(e) => setTitle(e.target.value)} />
      </div>
      <div className="connect-section">
        <label className="connect-label" htmlFor={id("text")}>Text (can stay empty)</label>
        <textarea id={id("text")} className="connect-input" rows={2} maxLength={1000} value={text} placeholder={words.text} onChange={(e) => setText(e.target.value)} />
      </div>
      {kind === "suggestions" && <div className="connect-section">
        <label className="connect-label" htmlFor={id("to")}>Where the suggestions go</label>
        <ServerChannelSelect id={id("to")} serverId={serverId} value={to} onChange={setTo} none="The same channel" />
      </div>}
      {kind !== "suggestions" && <div className="connect-section">
        <label className="connect-label">{kind === "roles" ? "Roles to pick from" : "Who answers: everybody with one of these roles"}</label>
        <RoleChecks roles={roles} chosen={chosen} onChange={setChosen} any={kind === "tickets"} />
        {kind === "roles" && <label className="settings-check"><input type="checkbox" checked={oneOnly} onChange={(e) => setOneOnly(e.target.checked)} /> Only one of them at a time</label>}
      </div>}
      <div className="connect-actions">
        <button className="xp-button" disabled={busy || channel == null || !title.trim() || (kind !== "suggestions" && !chosen.length)} onClick={() => void post()}>{busy ? "Saving..." : card ? "Save" : words.post}</button>
      </div>
      {error && <div className="error-text">{error}</div>}
    </>
  );
}

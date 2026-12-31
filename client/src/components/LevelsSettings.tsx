import { useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useApp } from "../context/ServerContext";
import { isFreeRole } from "../lib/permissions";
import { LEVELS_CHANGED } from "../lib/levels";
import { ConfirmDialog } from "./ConfirmDialog";
import Icon from "./Icon";
import { ServerChannelSelect } from "./ServerChannelSelect";

/** Levels for writing (docs/modules/levels.md), in Server Settings, Helpers. */
export default function LevelsSettings({ serverId, start }: { serverId: string; start: api.LevelSettings }) {
  const server = useApp().state.servers[serverId], roles = (server?.roles ?? []).filter((r) => isFreeRole(r) || start.roles.some(([, id]) => id === r.id));
  const places = (server?.channels ?? []).filter((c) => c.channel_type !== "Voice" && c.channel_type !== "Dm" && c.thread_parent_message_id == null);
  const [form, setForm] = useState(start);
  const [busy, setBusy] = useState(false);
  const [asking, setAsking] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const change = (part: Partial<api.LevelSettings>) => { setForm({ ...form, ...part }); setResult(null); };
  const setRole = (i: number, row: [number, number]) => change({ roles: form.roles.map((r, n) => (n === i ? row : r)) });

  async function send(what: api.HelperChange, said: string) {
    setBusy(true); setResult(null);
    try { const now = (await api.setHelper(serverId, what)).levels; if (now) setForm(now); setResult({ ok: true, text: said }); window.dispatchEvent(new CustomEvent(LEVELS_CHANGED, { detail: serverId })); }
    catch (e) { setResult({ ok: false, text: String(e) }); }
    finally { setBusy(false); setAsking(false); }
  }

  return <>
    <p className="settings-help">Every minute in which somebody writes in a channel counts once, however much they write. 10 of those minutes make level 1, 30 make level 2, 60 make level 3, and so on. The server keeps only the total for each person, not when or where. Private messages never count. Everybody can see the list, and everybody can choose not to be counted.</p>
    <label className="tick-row"><input type="checkbox" checked={form.on} onChange={(e) => change({ on: e.target.checked })} /><span>Levels for writing</span></label>
    {form.on && <>
      <div className="connect-section"><label className="connect-label" htmlFor="levels-channel">Say it in this channel when somebody has a new level</label>
        <ServerChannelSelect id="levels-channel" serverId={serverId} value={form.channel} onChange={(channel) => change({ channel })} none="Nowhere" /></div>
      {form.channel !== null && <div className="connect-section"><label className="connect-label" htmlFor="levels-text">Message</label>
        <input id="levels-text" className="connect-input" maxLength={1000} value={form.text} onChange={(e) => change({ text: e.target.value })} />
        <p className="settings-help">{"{name}"} becomes the person&apos;s name, {"{level}"} the level, and {"{server}"} the name of this server.</p></div>}
      <div className="connect-section"><span className="connect-label">Roles for a level</span>
        {form.roles.map(([level, role], i) => <div className="helper-line" key={i}>
          <input className="connect-input level-number" type="number" min={1} max={200} aria-label={`Level for role ${i + 1}`} value={level || ""} onChange={(e) => setRole(i, [Math.floor(Number(e.target.value)), role])} />
          <select className="connect-input" aria-label={`Role ${i + 1}`} value={role} onChange={(e) => setRole(i, [level, Number(e.target.value)])}>
            {!roles.some((r) => r.id === role) && <option value={role}>A role that is gone</option>}
            {roles.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}
          </select>
          <button className="xp-button" aria-label={`Remove role ${i + 1}`} title="Remove" onClick={() => change({ roles: form.roles.filter((_, n) => n !== i) })}><Icon name="remove" slot="question-remove" /></button>
        </div>)}
        {roles.length > 0 && form.roles.length < 20 && <div><button className="xp-button quiet" onClick={() => change({ roles: [...form.roles, [Math.min(200, Math.max(0, ...form.roles.map((r) => r[0])) + 5), roles[0].id]] })}>Add a role</button></div>}
        <p className="settings-help">{roles.length ? "Whoever reaches the level gets the role and keeps it." : "There is no role for this yet. Make one under Roles."} Roles with power over other people are never given out automatically.</p></div>
      {places.length > 0 && <details className="helper"><summary className="connect-label">Channels that do not count{form.quiet.length > 0 && ` (${form.quiet.length})`}</summary><div className="role-checks">
        {places.map((c) => <label key={c.id} className="settings-check"><input type="checkbox" checked={form.quiet.includes(c.id)} onChange={(e) => change({ quiet: e.target.checked ? [...form.quiet, c.id] : form.quiet.filter((id) => id !== c.id) })} /><span>#{c.name}</span></label>)}</div></details>}
    </>}
    <div className="connect-actions"><button className="xp-button" disabled={busy || form.roles.some(([l]) => !(l >= 1 && l <= 200))} onClick={() => void send({ Levels: form }, "Saved!")}>Save</button>
      <button className="xp-button quiet" disabled={busy} onClick={() => setAsking(true)}>Start over...</button></div>
    {result && <div className={result.ok ? "success-text" : "error-text"}>{result.text}</div>}
    {asking && <ConfirmDialog title="Start over" consequence="Everybody goes back to nothing. Roles they got stay. This cannot be undone." confirmLabel="Start over" busy={busy} error={null} onCancel={() => setAsking(false)} onConfirm={() => void send("LevelsStartOver", "Everybody starts with nothing.")} />}
  </>;
}

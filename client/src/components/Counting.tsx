import { useState } from "react";
import * as api from "../lib/tauri-bridge";
import { ServerChannelSelect } from "./ServerChannelSelect";

/** A channel where people count together (docs/modules/helpers.md). */
export default function Counting({ serverId, start }: { serverId: string; start: api.Counting }) {
  const [now, setNow] = useState(start);
  const [form, setForm] = useState({ channel: start.channel, start_again: start.start_again });
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const change = (part: Partial<typeof form>) => { setForm({ ...form, ...part }); setResult(null); };

  async function save() {
    setBusy(true); setResult(null);
    try { setNow((await api.setHelper(serverId, { Counting: form })).counting ?? { ...now, ...form }); setResult({ ok: true, text: "Saved!" }); }
    catch (e) { setResult({ ok: false, text: String(e) }); }
    finally { setBusy(false); }
  }

  return <>
    <p className="settings-help">In this channel people count up together: 1, 2, 3 and so on. Only numbers can be written there, and nobody can write two in a row.</p>
    <div className="connect-section"><label className="connect-label" htmlFor="counting-channel">Channel to count in</label>
      <ServerChannelSelect id="counting-channel" serverId={serverId} value={form.channel} onChange={(channel) => change({ channel })} none="None" /></div>
    {form.channel !== null && <label className="tick-row"><input type="checkbox" checked={form.start_again} onChange={(e) => change({ start_again: e.target.checked })} /><span>Start again with 1 after a wrong number</span></label>}
    {form.channel !== null && !form.start_again && <p className="settings-help">A wrong number is then not let through, and the counting goes on.</p>}
    {now.channel !== null && now.channel === form.channel && <p className="settings-help">The next number is {now.next}. {now.best > 0 && <>The furthest they got is {now.best}.</>}</p>}
    {now.channel !== null && now.channel !== form.channel && <p className="settings-help">{form.channel === null ? "Without a channel the game ends" : "In another channel it starts with 1"}, and the record is forgotten.</p>}
    <div className="connect-actions"><button className="xp-button" disabled={busy} onClick={() => void save()}>Save</button></div>
    {result && <div className={result.ok ? "success-text" : "error-text"}>{result.text}</div>}
  </>;
}

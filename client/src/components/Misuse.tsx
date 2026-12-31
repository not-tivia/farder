import { useState } from "react";
import * as api from "../lib/tauri-bridge";
import { Times } from "./Crowd";

/** A timeout by itself for somebody whose messages keep being stopped (docs/modules/server-safety.md). */
export default function Misuse({ serverId, start }: { serverId: string; start: api.Misuse }) {
  const [on, setOn] = useState(start.most > 0);
  const [form, setForm] = useState({ ...start, most: start.most || 5 });
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);

  async function save() {
    setBusy(true); setResult(null);
    try { await api.setHelper(serverId, { Misuse: { ...form, most: on ? form.most : 0 } }); setResult({ ok: true, text: "Saved!" }); }
    catch (e) { setResult({ ok: false, text: String(e) }); }
    finally { setBusy(false); }
  }

  return <>
    <p className="settings-help">When the word filter keeps stopping somebody's messages, or they keep sending far too many at once, they cannot write or talk for a while. They see why, and it is in the audit log. You can end it early, as with any timeout. The owner and people who may manage messages, members or the server never get one.</p>
    <label className="tick-row"><input type="checkbox" checked={on} onChange={(e) => { setOn(e.target.checked); setResult(null); }} /><span>Give a timeout by itself</span></label>
    {on && <>
      <div className="connect-section"><label className="connect-label" htmlFor="misuse-most">After this many stopped messages</label>
        <input id="misuse-most" className="connect-input crowd-most" type="number" min={2} max={100} value={form.most} onChange={(e) => setForm({ ...form, most: Math.floor(Number(e.target.value)) })} /></div>
      <div className="connect-section"><label className="connect-label" htmlFor="misuse-minutes">Within</label><Times id="misuse-minutes" value={form.minutes} most={1440} onChange={(minutes) => setForm({ ...form, minutes })} /></div>
      <div className="connect-section"><label className="connect-label" htmlFor="misuse-long">The timeout lasts</label><Times id="misuse-long" value={form.timeout_minutes} most={40320} onChange={(timeout_minutes) => setForm({ ...form, timeout_minutes })} /></div>
    </>}
    <div className="connect-actions"><button className="xp-button" disabled={busy || (on && !(form.most >= 2 && form.most <= 100))} onClick={() => void save()}>Save</button></div>
    {result && <div className={result.ok ? "success-text" : "error-text"}>{result.text}</div>}
  </>;
}

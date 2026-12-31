import { useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";

const TIMES: [number, string][] = [[5, "5 minutes"], [10, "10 minutes"], [30, "30 minutes"], [60, "1 hour"], [360, "6 hours"], [1440, "1 day"], [10080, "1 week"], [40320, "28 days"]];
const said = (n: number) => TIMES.find(([m]) => m === n)?.[1] ?? `${n} minutes`;
export function Times({ id, value, most, onChange }: { id: string; value: number; most: number; onChange: (n: number) => void }) {
  const all = [...new Set([...TIMES.map(([m]) => m).filter((m) => m <= most), value])].sort((a, b) => a - b);
  return <select id={id} className="connect-input" value={value} onChange={(e) => onChange(Number(e.target.value))}>{all.map((m) => <option key={m} value={m}>{said(m)}</option>)}</select>;
}

/** When too many people join at once, nobody new comes in for a while (docs/modules/server-safety.md). */
export default function Crowd({ serverId, start }: { serverId: string; start: api.Crowd }) {
  const [now, setNow] = useState(start);
  const [on, setOn] = useState(start.most > 0);
  const [form, setForm] = useState({ most: start.most || 10, minutes: start.minutes, close_minutes: start.close_minutes });
  const [shutFor, setShutFor] = useState(60);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const [clock, setClock] = useState(() => Date.now() / 1000);
  useEffect(() => { const t = setInterval(() => setClock(Date.now() / 1000), 10_000); return () => clearInterval(t); }, []);
  const shut = now.closed_until > clock;

  async function change(what: api.HelperChange, text: string) {
    setBusy(true); setResult(null);
    try { const c = (await api.setHelper(serverId, what)).crowd; if (c) setNow(c); setClock(Date.now() / 1000); setResult({ ok: true, text }); }
    catch (e) { setResult({ ok: false, text: String(e) }); }
    finally { setBusy(false); }
  }

  return <>
    <p className="settings-help">Protects against a crowd of unwanted accounts. When too many new people come within a short time, the server lets nobody new in for a while, and writes to everybody who may manage it. Members who are here already notice nothing.</p>
    <div className="crowd-door" role="status">
      <strong>{shut ? `Nobody new can join until ${new Date(now.closed_until * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" })}` : "People with an invite can join"}</strong>
      {shut
        ? <button className="xp-button" disabled={busy} onClick={() => void change({ Door: { closed_minutes: 0 } }, "People can join again.")}>Let people in again</button>
        : <span className="setup-row"><label htmlFor="crowd-shut">Let nobody new in for</label><Times id="crowd-shut" value={shutFor} most={10080} onChange={setShutFor} />
          <button className="xp-button" disabled={busy} onClick={() => void change({ Door: { closed_minutes: shutFor } }, "Nobody new can join for now.")}>Start now</button></span>}
    </div>
    <label className="tick-row"><input type="checkbox" checked={on} onChange={(e) => { setOn(e.target.checked); setResult(null); }} /><span>Do this by itself when too many people join</span></label>
    {on && <>
      <div className="connect-section"><label className="connect-label" htmlFor="crowd-most">Too many is this many new people</label>
        <input id="crowd-most" className="connect-input crowd-most" type="number" min={2} max={1000} value={form.most} onChange={(e) => setForm({ ...form, most: Math.floor(Number(e.target.value)) })} /></div>
      <div className="connect-section"><label className="connect-label" htmlFor="crowd-minutes">Within</label><Times id="crowd-minutes" value={form.minutes} most={1440} onChange={(minutes) => setForm({ ...form, minutes })} /></div>
      <div className="connect-section"><label className="connect-label" htmlFor="crowd-close">Then let nobody new in for</label><Times id="crowd-close" value={form.close_minutes} most={10080} onChange={(close_minutes) => setForm({ ...form, close_minutes })} /></div>
    </>}
    <div className="connect-actions"><button className="xp-button" disabled={busy || (on && !(form.most >= 2 && form.most <= 1000))} onClick={() => void change({ Crowd: { ...form, most: on ? form.most : 0 } }, "Saved!")}>Save</button></div>
    {result && <div className={result.ok ? "success-text" : "error-text"}>{result.text}</div>}
  </>;
}

import { useState } from "react";
import * as api from "../lib/tauri-bridge";

/** What somebody new has to do before writing (docs/modules/server-safety.md). */
export default function CheckSettings({ serverId, start }: { serverId: string; start: api.NewcomerCheck }) {
  const [form, setForm] = useState({ text: start.text, question: start.question, answers: start.answers.join(", ") });
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const change = (part: Partial<typeof form>) => { setForm({ ...form, ...part }); setResult(null); };

  async function save() {
    setBusy(true); setResult(null);
    try {
      const c = (await api.setHelper(serverId, { Check: { text: form.text, question: form.question, answers: form.answers.split(","), since: 0 } })).check;
      if (c) setForm({ text: c.text, question: c.question, answers: c.answers.join(", ") });
      setResult({ ok: true, text: c && (c.text || c.question) ? "Saved! It is on." : "Saved! It is off." });
    } catch (e) { setResult({ ok: false, text: String(e) }); }
    finally { setBusy(false); }
  }

  return <>
    <p className="settings-help">People who join from now on can read, but write only after they agree to your rules or answer your question. This keeps out most spam accounts without anybody having to let people in. Leave everything empty to switch it off.</p>
    <div className="connect-section"><label className="connect-label" htmlFor="check-text">Your rules</label>
      <textarea id="check-text" className="connect-input" rows={4} maxLength={2000} value={form.text} placeholder="Be kind. No advertising." onChange={(e) => change({ text: e.target.value })} /></div>
    <div className="connect-section"><label className="connect-label" htmlFor="check-question">A question (if you like)</label>
      <input id="check-question" className="connect-input" maxLength={200} value={form.question} placeholder="Which game is this server about?" onChange={(e) => change({ question: e.target.value })} /></div>
    {form.question.trim() && <div className="connect-section"><label className="connect-label" htmlFor="check-answers">Right answers, with commas between them</label>
      <input id="check-answers" className="connect-input" maxLength={2000} value={form.answers} onChange={(e) => change({ answers: e.target.value })} />
      <p className="settings-help">Capital letters and punctuation do not matter. After five tries somebody has to wait for ten minutes.</p></div>}
    <div className="connect-actions"><button className="xp-button" disabled={busy} onClick={() => void save()}>Save</button></div>
    {result && <div className={result.ok ? "success-text" : "error-text"}>{result.text}</div>}
  </>;
}

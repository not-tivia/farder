import { useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";

/** For somebody who waits to be let in: what the server asks, and their answers. Shows nothing when it asks nothing (or is too old to). */
export default function JoinQuestions({ serverId }: { serverId: string }) {
  const [ask, setAsk] = useState<api.JoinQuestions | null>(null);
  const [answers, setAnswers] = useState<string[]>([]);
  const [sent, setSent] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  function load() {
    return api.getJoinQuestions(serverId).then((q) => {
      setAsk(q);
      // Answers to questions that have changed since are not answers to these.
      const fits = q.answered.length === q.questions.length;
      setAnswers(q.questions.map((_, i) => (fits ? q.answered[i] : "")));
      setSent(fits && q.questions.length > 0);
    });
  }
  useEffect(() => { load().catch(() => setAsk(null)); }, [serverId]); // eslint-disable-line react-hooks/exhaustive-deps

  async function send() {
    setBusy(true); setError(null);
    try { await api.answerJoinQuestions(serverId, answers); setSent(true); }
    catch (e) {
      setError(String(e));
      if (/questions have changed/.test(String(e))) await load().catch(() => {});
    }
    finally { setBusy(false); }
  }

  if (!ask || ask.questions.length === 0) return null;
  if (sent) {
    return (
      <div className="join-questions">
        <div className="success-text">Your answers are sent.</div>
        <button className="xp-button" onClick={() => setSent(false)}>Change my answers</button>
      </div>
    );
  }
  return (
    <form className="join-questions" onSubmit={(e) => { e.preventDefault(); void send(); }}>
      {ask.text && <p className="join-questions-text">{ask.text}</p>}
      {ask.questions.map((q, i) => (
        <div className="connect-section" key={i}>
          <label className="connect-label" htmlFor={`join-question-${i}`}>{q}</label>
          <textarea id={`join-question-${i}`} className="connect-input" rows={2} maxLength={500} value={answers[i] ?? ""}
            onChange={(e) => setAnswers((all) => all.map((a, n) => (n === i ? e.target.value : a)))} />
        </div>
      ))}
      <p className="settings-help">The people who decide about new members of this server can read your answers. They are deleted once it is decided.</p>
      <div className="connect-actions"><button type="submit" className="xp-button" disabled={busy || answers.some((a) => !a.trim())}>{busy ? "Sending..." : "Send answers"}</button></div>
      {error && <div className="error-text">{error}</div>}
    </form>
  );
}

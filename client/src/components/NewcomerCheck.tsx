import { useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";
import Formatted from "./Formatted";

/** Above the place where one writes, for somebody new: what the server wants first (docs/modules/server-safety.md). Shows nothing to everybody else. */
export default function NewcomerCheck({ serverId }: { serverId: string }) {
  const [check, setCheck] = useState<api.CheckInfo | null>(null);
  const [answer, setAnswer] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let here = true;
    setCheck(null); setAnswer(""); setError(null);
    api.getCheck(serverId).then((c) => { if (here) setCheck(c); }).catch(() => {});
    return () => { here = false; };
  }, [serverId]);

  if (!check?.needed) return null;

  async function send() {
    setBusy(true); setError(null);
    try { setCheck(await api.passCheck(serverId, answer)); }
    catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  return (
    <form className="newcomer-check" aria-label="Before you can write" onSubmit={(e) => { e.preventDefault(); void send(); }}>
      <div className="newcomer-check-title">Before you can write here</div>
      {check.text && <div className="newcomer-check-text"><Formatted text={check.text} /></div>}
      <div className="newcomer-check-row">
        {check.question && <label>{check.question}<input className="connect-input" maxLength={100} value={answer} onChange={(e) => setAnswer(e.target.value)} /></label>}
        <button type="submit" className="xp-button" disabled={busy || (!!check.question && !answer.trim())}>{check.question ? "Answer" : "I agree"}</button>
      </div>
      {error && <div className="error-text">{error}</div>}
    </form>
  );
}

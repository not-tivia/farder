import { useState } from "react";
import { staysConnected, stayConnected } from "../lib/phoneNotes";

/** Phones only: messages while Farder is in the background (docs/modules/phone.md). */
export default function StayConnected() {
  const [on, setOn] = useState(staysConnected);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function change(next: boolean) {
    setBusy(true); setError(null);
    try { await stayConnected(next); setOn(next); }
    catch (e) { setOn(false); setError(e instanceof Error ? e.message : String(e)); }
    finally { setBusy(false); }
  }

  return (
    <div className="connect-section">
      <div className="connect-section-title">While Farder is in the background</div>
      <label className="tick-row"><input type="checkbox" checked={on} disabled={busy} onChange={(e) => void change(e.target.checked)} /><span>Stay connected and tell me about messages</span></label>
      <div className="settings-help">
        Your phone normally puts Farder to sleep when you look at something else, and then messages wait until you open it again. With this on, Farder keeps running: it shows a notification for new messages, and you can answer right there. Nothing goes through Google. It uses more battery, your phone shows that Farder is running, and it ends when you swipe Farder away.
      </div>
      {error && <div className="error-text">{error}</div>}
    </div>
  );
}

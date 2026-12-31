import { useState } from "react";
import type { NotificationPrefs } from "../lib/tauri-bridge";
import { staysConnected, stayConnected } from "../lib/phoneNotes";

/** Phones only: messages while Farder is in the background (docs/modules/phone.md). */
export default function StayConnected({ prefs, save }: { prefs: NotificationPrefs; save: (p: NotificationPrefs) => void }) {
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
        Your phone normally puts Farder to sleep when you look at something else, and then messages wait until you open it again. With this on, Farder keeps running: it shows a notification for new messages, and you can answer right there. Nothing goes through Google. It uses noticeably more battery, your phone shows that Farder is running, and it ends when you swipe Farder away or restart the phone. Some makers' phones stop apps all the same: then allow Farder in the phone's battery settings.
      </div>
      {on && <>
        <label className="tick-row"><input type="checkbox" checked={prefs.popupReply !== false} onChange={(e) => save({ ...prefs, popupReply: e.target.checked })} /><span>Let me answer in the notification</span></label>
        <div style={{ marginTop: 10, fontWeight: "bold" }}>What a notification may show</div>
        <select className="connect-input" aria-label="What a notification may show" value={prefs.popupContent ?? "full"} onChange={(e) => save({ ...prefs, popupContent: e.target.value as NonNullable<NotificationPrefs["popupContent"]> })}>
          <option value="full">Who sent it, where, and the message</option>
          <option value="sender">Only who sent it</option>
          <option value="hidden">Nothing: just &ldquo;New message&rdquo;</option>
        </select>
        <div className="settings-help">Notifications may also show on the locked screen, as your phone is set.</div>
      </>}
      {error && <div className="error-text">{error}</div>}
    </div>
  );
}

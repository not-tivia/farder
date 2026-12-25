import { useState } from "react";
import { useUpdateStatus } from "../hooks/useUpdateStatus";
import * as api from "../lib/tauri-bridge";
import { toast } from "../lib/toast";

const LATER = "farder.update-later";

/**
 * One line when a pushed update is waiting. "Automatic" shows it only once the download is done (it goes in at
 * the next quit anyway); "ask me" shows it as soon as there is one. Optional releases never appear here.
 */
export default function UpdateBanner() {
  const [status] = useUpdateStatus();
  const [later, setLater] = useState(() => { try { return localStorage.getItem(LATER); } catch { return null; } });
  const [busy, setBusy] = useState(false);

  const offer = status?.offers.find((o) => !o.optional);
  if (!status || !offer || status.mode === "off" || offer.version === later) return null;
  if (status.mode === "auto" && !offer.ready) return null;

  async function install() {
    setBusy(true);
    try { await api.installUpdate(offer!.version); }
    catch (e) { toast.error(`Couldn't update: ${e}`); setBusy(false); }
  }

  return (
    <div className="session-banner update-banner" role="status" aria-label="Update">
      <span><b>Farder {offer.version}</b> {offer.ready ? "is ready." : "is out."}{status.mode === "auto" && " It goes in when you quit, or now:"}</span>
      <button className="xp-button" disabled={busy} onClick={install} title="Farder closes, updates, and opens again by itself">
        {busy ? "Updating..." : offer.ready ? "Restart now" : "Update now"}
      </button>
      <button className="xp-button" disabled={busy} onClick={() => { setLater(offer.version); try { localStorage.setItem(LATER, offer.version); } catch { /* shown again next time */ } }}>Later</button>
    </div>
  );
}

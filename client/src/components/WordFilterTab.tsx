import { useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";

/** What members may not write in the server's normal channels (`word_filter.rs`). For who manages the server. */
export default function WordFilterTab({ serverId }: { serverId: string }) {
  const [filter, setFilter] = useState<api.WordFilter | null>(null);
  const [words, setWords] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [busy, setBusy] = useState(false);

  const show = (f: api.WordFilter) => { setFilter(f); setWords(f.words.join("\n")); };
  useEffect(() => { api.getWordFilter(serverId).then(show).catch((e) => setError(String(e))); }, [serverId]);

  async function save() {
    if (!filter) return;
    setBusy(true); setError(null); setSaved(false);
    try { show(await api.setWordFilter(serverId, { ...filter, words: words.split("\n") })); setSaved(true); }
    catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }
  const change = (part: Partial<api.WordFilter>) => { setFilter((f) => f && { ...f, ...part }); setSaved(false); };

  return (
    <div className="settings-tab-content">
      <p className="settings-help">
        A message with one of these in it is not sent, and the person is told why. It works in normal channels. Encrypted channels,
        direct messages and group chats are private, so the server cannot check them. You and moderators can write anything.
      </p>
      {filter && <>
        <div className="connect-section">
          <label className="connect-label" htmlFor="filter-words">Words that are not allowed, one per line</label>
          <textarea id="filter-words" className="connect-input" rows={8} value={words} onChange={(e) => { setWords(e.target.value); setSaved(false); }} />
          <p className="settings-help">Only whole words count: &quot;ass&quot; does not stop &quot;class&quot;. Put a * at the end to stop everything that starts with it, like spam*.</p>
        </div>
        <label className="settings-check"><input type="checkbox" checked={filter.links} onChange={(e) => change({ links: e.target.checked })} /> Stop all links</label>
        <label className="settings-check"><input type="checkbox" checked={filter.links || filter.invites} disabled={filter.links} onChange={(e) => change({ invites: e.target.checked })} /> Stop invitations to other Farder and Discord servers</label>
        <div className="connect-actions"><button className="xp-button" disabled={busy} onClick={() => void save()}>{busy ? "Saving..." : "Save"}</button></div>
      </>}
      {error && <div className="error-text">{error}</div>}
      {saved && <div className="success-text">Saved!</div>}
    </div>
  );
}

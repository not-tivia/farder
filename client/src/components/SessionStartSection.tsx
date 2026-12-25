import { useState } from "react";
import * as api from "../lib/tauri-bridge";
import { SESSIONS_CHANGED } from "../hooks/useSessions";
import { useAutoWebName } from "../hooks/useAutoWebName";
import { browserLink, savedWebName, saveWebName, toWebName } from "../lib/invite";

/**
 * "Start a session" in the invite dialog: a voice channel plus a link for friends who join just for this
 * (a game night). The person starting it picks how it ends; temporary members see only that channel and are
 * signed out when it ends. Design: docs/specs/2026-11-28-temporary-sessions-design.md.
 */
export default function SessionStartSection({ serverId, logServerId, serverName }: { serverId: string; logServerId: string | null; serverName: string }) {
  const [name, setName] = useState("Game night");
  const [mode, setMode] = useState<"empty" | "manual" | "timed">("empty");
  const [mins, setMins] = useState(60);
  const [sharing, setSharing] = useState(true);
  const [people, setPeople] = useState(5);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [link, setLink] = useState<string | null>(null);
  const [code, setCode] = useState("");
  const auto = useAutoWebName(serverId);
  const [typedName, setTypedName] = useState(() => savedWebName(serverId) || toWebName(serverName));
  const webName = auto ?? typedName;
  const [copied, setCopied] = useState<"app" | "web" | null>(null);

  async function start() {
    setBusy(true); setError(null); setCopied(null);
    try {
      const r = await api.createSession(serverId, logServerId, name.trim(), mode, mode === "timed" ? mins * 60 : null, sharing, sharing ? null : people);
      setLink(r.link);
      setCode(r.code);
      window.dispatchEvent(new CustomEvent(SESSIONS_CHANGED, { detail: { serverId } }));
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  async function copy(which: "app" | "web", text: string) {
    if (which === "web" && !auto) saveWebName(serverId, webName);
    try { await navigator.clipboard.writeText(text); setCopied(which); setTimeout(() => setCopied(null), 2000); } catch { /* the field is selectable */ }
  }

  return (
    <details className="connect-section" style={{ marginTop: 10 }}>
      <summary>Start a session (a voice channel and a link for friends who join just for now)</summary>
      <div style={{ marginTop: 6 }}>
        <div style={{ fontSize: 11, marginBottom: 6 }}>
          People who join with this link see only the session's channel. When the session ends, the channel goes
          away and they are signed out. Session channels are not encrypted: the server can read them, and ending
          the session does not erase what was said from the server's history.
        </div>
        {link ? (
          <div className="connect-section">
            <label className="connect-label">Send this link to the people you want in the session:</label>
            <div className="invite-link-display">
              <input className="connect-input" aria-label="Session link" value={link} readOnly onClick={(e) => (e.target as HTMLInputElement).select()} />
              <button className="xp-button" onClick={() => copy("app", link)}>{copied === "app" ? "Copied!" : "Copy"}</button>
            </div>
            <label className="connect-label" style={{ marginTop: 8 }}>Or, for friends without the app, a link that opens in their browser (chat and voice):</label>
            <div className="invite-link-display">
              <input className="connect-input" aria-label="Browser session link" value={webName ? browserLink(webName, code) : ""} readOnly onClick={(e) => (e.target as HTMLInputElement).select()} />
              <button className="xp-button" disabled={!webName} onClick={() => copy("web", browserLink(webName, code))}>{copied === "web" ? "Copied!" : "Copy"}</button>
            </div>
            {!auto && <label className="connect-label">
              Web name{" "}
              <input className="connect-input" aria-label="Session web name" style={{ width: 160, display: "inline-block" }} value={typedName} onChange={(e) => setTypedName(e.target.value.replace(/[^A-Za-z0-9_-]/g, ""))} />
            </label>}
            <div style={{ fontSize: 11 }}>
              {auto
                ? "The Farder web gateway can see the messages, like a relay. It cannot hear the voice."
                : "The browser link works only if whoever runs this server has put it on the Farder web gateway, under this web name. The gateway can see the messages, like a relay. It cannot hear the voice."}
            </div>
            <button className="xp-button" style={{ marginTop: 6 }} onClick={() => setLink(null)}>Start another</button>
          </div>
        ) : (
          <>
            <div className="connect-section">
              <label className="connect-label">Name</label>
              <input className="connect-input" aria-label="Session name" value={name} maxLength={60} onChange={(e) => setName(e.target.value)} />
            </div>
            <div className="connect-section">
              <label className="connect-label">It ends</label>
              <label className="connect-label"><input type="radio" name="session-mode" checked={mode === "empty"} onChange={() => setMode("empty")} />{" "}when everyone has left the voice channel</label>
              <label className="connect-label"><input type="radio" name="session-mode" checked={mode === "manual"} onChange={() => setMode("manual")} />{" "}only when I end it</label>
              <label className="connect-label">
                <input type="radio" name="session-mode" checked={mode === "timed"} onChange={() => setMode("timed")} />{" "}after
                {" "}<select className="connect-input" aria-label="Session length" style={{ width: "auto", display: "inline-block" }} value={mins} disabled={mode !== "timed"} onChange={(e) => setMins(Number(e.target.value))}>
                  <option value={30}>30 minutes</option>
                  <option value={60}>1 hour</option>
                  <option value={120}>2 hours</option>
                  <option value={180}>3 hours</option>
                  <option value={360}>6 hours</option>
                </select>
                {" "}(anyone in it can add 10 minutes)
              </label>
              <div style={{ fontSize: 11 }}>You can always end it yourself, whichever you pick.</div>
            </div>
            <div className="connect-section">
              <label className="connect-label">
                <input type="checkbox" checked={sharing} onChange={(e) => setSharing(e.target.checked)} />
                {" "}Friends can bring friends (anyone with the link can join, and people in the session can pass it on)
              </label>
              {!sharing && (
                <label className="connect-label">
                  The link works for{" "}
                  <select className="connect-input" aria-label="Session people" style={{ width: "auto", display: "inline-block" }} value={people} onChange={(e) => setPeople(Number(e.target.value))}>
                    {[1, 2, 3, 5, 10, 20].map((n) => <option key={n} value={n}>{n} {n === 1 ? "person" : "people"}</option>)}
                  </select>
                </label>
              )}
            </div>
            {error && <div className="error-text">{error}</div>}
            <button className="xp-button" disabled={busy || !name.trim()} onClick={start}>{busy ? "Starting..." : "Start session"}</button>
          </>
        )}
      </div>
    </details>
  );
}

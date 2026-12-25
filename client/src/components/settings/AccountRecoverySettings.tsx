import { useEffect, useRef, useState } from "react";
import * as api from "../../lib/tauri-bridge";
import { useActiveServer, useActiveServerId } from "../../context/ServerContext";
import { backupWarningText } from "../../lib/accountBackup";
import { PinField } from "../IdentityGate";
import SettingsSection from "./SettingsSection";

const note: React.CSSProperties = { fontSize: 12, color: "var(--xp-text-muted)", marginTop: 6 };
const words: React.CSSProperties = { fontFamily: "monospace", padding: 10, borderRadius: 6, border: "1px solid var(--xp-border)", userSelect: "text", wordSpacing: 4, margin: "6px 0" };

/** A square code, drawn as one path. Always dark on white with a white edge: cameras need that in every theme. */
function SquareCode({ rows }: { rows: string[] }) {
  const n = rows.length + 8;
  let d = "";
  rows.forEach((r, y) => { for (let x = 0; x < r.length; x++) if (r[x] === "1") d += `M${x + 4} ${y + 4}h1v1h-1z`; });
  return (
    <svg width={200} height={200} viewBox={`0 0 ${n} ${n}`} shapeRendering="crispEdges" role="img" aria-label="Square code for your authenticator app">
      <rect width={n} height={n} fill="#fff" /><path d={d} fill="#000" />
    </svg>
  );
}

/** One page per server: an answer that comes late must never show up under another one. */
export default function AccountRecoverySettings() {
  const serverId = useActiveServerId();
  return <RecoveryPage key={serverId ?? ""} serverId={serverId} />;
}

function RecoveryPage({ serverId }: { serverId: string | null }) {
  const server = useActiveServer();
  const serverName = server?.serverName ?? "this server";
  const connected = !!server?.connected && !server?.connectionLost;

  const [phrasePin, setPhrasePin] = useState("");
  const [phrase, setPhrase] = useState<string | null>(null);
  const [phraseError, setPhraseError] = useState<string | null>(null);

  const [status, setStatus] = useState<api.AccountBackupStatus | null>(null);
  const [step, setStep] = useState<"idle" | "pin" | "scan" | "words" | "remove">("idle");
  const [setup, setSetup] = useState<api.AccountBackupSetup | null>(null);
  const setupRef = useRef(setup); setupRef.current = setup;
  const [pin, setPin] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!serverId || !connected) return;
    let gone = false;
    setError(null);
    api.accountBackupStatus(serverId).then((s) => {
      if (gone) return;
      setStatus(s);
      // The connection dropped while saving, but the server did get it.
      if (setupRef.current && s.recovery_name === setupRef.current.recovery_name) { setSetup(null); setStep("idle"); }
    }).catch((e) => { if (!gone) setError(String(e)); });
    return () => { gone = true; };
  }, [serverId, connected]);

  async function showPhrase(p: string) {
    setPhraseError(null);
    try { setPhrase(await api.showRecoveryPhrase(p)); } catch (e) { setPhraseError(String(e)); }
    setPhrasePin("");
  }

  async function run(job: () => Promise<void>) {
    setBusy(true); setError(null);
    try { await job(); } catch (e) { setError(String(e)); } finally { setBusy(false); setPin(""); }
  }
  const prepare = (p: string) => run(async () => { setSetup(await api.accountBackupPrepare(serverId!, p)); setCode(""); setStep("words"); });
  const save = () => run(async () => { setStatus(await api.accountBackupSave(serverId!, code)); setSetup(null); setStep("idle"); });
  const remove = (p: string) => run(async () => { setStatus(await api.accountBackupRemove(serverId!, p)); setStep("idle"); });
  const back = () => { setStep("idle"); setSetup(null); setPin(""); setError(null); };

  return (
    <div className="settings-panel account-recovery">
      <h2 className="settings-panel-title">Account recovery</h2>
      <p style={{ marginTop: 0 }}>Your account lives on this computer. Nobody can reset it for you, so keep at least one way back.</p>

      <SettingsSection label="Your 24 words">
        {phrase === null ? (
          <>
            <div>The strongest way back. Works without any server. Type your PIN to see them:</div>
            <PinField value={phrasePin} onChange={setPhrasePin} onComplete={showPhrase} />
          </>
        ) : (
          <>
            <div className="recovery-words" style={words}>{phrase}</div>
            <div style={note}>Write them on paper. Anyone who has them has your account.</div>
            <button className="xp-button" style={{ marginTop: 6 }} onClick={() => setPhrase(null)}>Hide</button>
          </>
        )}
        {phraseError && <div className="error-text">{phraseError}</div>}
      </SettingsSection>

      <SettingsSection label="Your authenticator app">
        {!serverId || !connected ? <div>Open one of your servers first. That server will keep a locked copy of your account for you.</div> : !status && !error ? <div>Looking...</div> : (
          <>
            {step === "idle" && status && (status.recovery_name ? (
              <>
                <div>On: <b>{serverName}</b> keeps a locked copy. Recovery name <b>{status.recovery_name}</b>, made {new Date(status.created_at! * 1000).toLocaleDateString()}.</div>
                {status.last_opened && <div style={note}>Last used to get the account back: {new Date(status.last_opened * 1000).toLocaleString()}</div>}
                <div style={{ display: "flex", gap: 8, marginTop: 8 }}>
                  <button className="xp-button" onClick={() => setStep("pin")}>Make a new one</button>
                  <button className="xp-button" onClick={() => setStep("remove")}>Turn off</button>
                </div>
              </>
            ) : (
              <>
                <div>Lost your computer? Get your account back with the digits in your authenticator app and six words. <b>{serverName}</b> keeps a locked copy of your account for that.</div>
                <button className="xp-button" style={{ marginTop: 8 }} onClick={() => setStep("pin")}>Set up</button>
              </>
            ))}
            {status?.warning && step === "idle" && (
              <div className="error-text" style={{ marginTop: 8 }}>{backupWarningText(status.warning, serverName, status.last_opened)}
                <div><button className="xp-button" style={{ marginTop: 6 }} disabled={busy} onClick={() => run(async () => setStatus(await api.accountBackupAcknowledge(serverId)))}>I have read this</button></div>
              </div>
            )}
            {(step === "pin" || step === "remove") && (
              <>
                <div>{step === "pin" ? "Type your PIN to start:" : `Type your PIN to make ${serverName} forget the copy:`}</div>
                <PinField value={pin} onChange={setPin} autoFocus onComplete={step === "pin" ? prepare : remove} />
                {busy && <div style={note}>One moment...</div>}
                <button className="xp-button" disabled={busy} onClick={back}>Cancel</button>
              </>
            )}
            {step === "words" && setup && (
              <>
                <div><b>1.</b> Write these six words down. They are shown only now, and the server never gets them.</div>
                <div className="recovery-words" style={words}>{setup.words}</div>
                <button className="xp-button" onClick={() => setStep("scan")}>I wrote them down</button>{" "}
                <button className="xp-button" onClick={back}>Cancel</button>
              </>
            )}
            {step === "scan" && setup && (
              <>
                <div><b>2.</b> Scan this with your authenticator app:</div>
                <div style={{ margin: "8px 0" }}><SquareCode rows={setup.qr} /></div>
                <div style={note}>Cannot scan? Type this key into the app: <span style={{ userSelect: "text", fontFamily: "monospace", overflowWrap: "anywhere" }}>{setup.secret}</span></div>
                <div style={{ marginTop: 10 }}><b>3.</b> Type the six digits it shows:</div>
                <form style={{ display: "flex", gap: 8, marginTop: 6 }} onSubmit={(e) => { e.preventDefault(); if (code.length === 6) void save(); }}>
                  <input className="connect-input" style={{ width: 110, margin: 0 }} inputMode="numeric" autoComplete="off" aria-label="Code from your authenticator app" placeholder="123456"
                    value={code} onChange={(e) => setCode(e.target.value.replace(/\D/g, "").slice(0, 6))} />
                  <button className="xp-button" disabled={busy || code.length !== 6}>{busy ? "Saving..." : "Finish"}</button>
                  <button type="button" className="xp-button" disabled={busy} onClick={back}>Cancel</button>
                </form>
                <div style={note}>Your authenticator app also shows your recovery name, <b>{setup.recovery_name}</b>. You need it to come back.</div>
              </>
            )}
            {error && <div className="error-text" style={{ marginTop: 8 }}>{error}</div>}
            <div style={note}>
              To come back you need: a link to this server, the recovery name, the digits, and the six words. Whoever runs the server (or a relay in between) can see the locked copy but
              cannot open it without your six words. If the server goes away, or you are removed from it, this way back is gone too, so keep the 24 words as well.
              Taking a server off your list does not turn this off: turn it off here first.
              Copies in the host's own old backups are not erased when you turn this off.
            </div>
          </>
        )}
      </SettingsSection>
    </div>
  );
}

import { useEffect, useState } from "react";
import { listen } from "../../lib/events";
import * as api from "../../lib/tauri-bridge";
import type { SignalState } from "../../lib/tauri-bridge";
import More from "./More";
import SquareCode from "./SquareCode";

/** Signal has no website: Farder is linked to the person's phone, as Signal's own computer program is (signal.rs). */
export default function SignalSettings() {
    const [s, setS] = useState<SignalState | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [sure, setSure] = useState(false);

    useEffect(() => {
        const read = () => api.signalState().then(setS).catch((e) => setError(String(e)));
        void read();
        const un = listen("signal:changed", () => void read());
        return () => { void un.then((u) => u()); };
    }, []);

    if (!s) return null;
    const run = (p: Promise<void>) => { setError(null); p.catch((e) => setError(String(e))); };

    return (
        <div className="connect-section" style={{ marginTop: 18 }}>
            <div className="connect-section-title">Signal</div>
            <div className="settings-help">
                Signal has no website, so its chats open in Farder's own chat windows. Switching it on downloads a helper program once (190 MB). It is not made by
                Signal, which does not officially support it and could block it.
            </div>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <input type="checkbox" checked={s.enabled} onChange={(e) => run(api.signalSetEnabled(e.target.checked))} />
                <span>Show Signal in the buddy list</span>
            </label>
            {s.enabled && (
                <div style={{ marginTop: 10 }}>
                    {s.phase === "getting" && <div role="status">Getting the helper program: {s.percent}%</div>}
                    {(s.phase === "starting" || s.phase === "off") && <div role="status">Starting Signal...</div>}
                    {s.phase === "unlinked" && <button className="connect-btn" onClick={() => run(api.signalLink())}>Link your phone</button>}
                    {s.phase === "linking" && s.qr && (
                        <>
                            <SquareCode rows={s.qr} label="Square code for Signal on your phone" />
                            <div style={{ marginTop: 6 }}>On your phone: Signal, Settings, Linked devices, Link new device, then point the camera here within two minutes. If it asks about your old messages, choose not to transfer them.</div>
                            <button className="connect-btn" style={{ marginTop: 6 }} onClick={() => run(api.signalLink())}>New code</button>
                        </>
                    )}
                    {s.phase === "ready" && (
                        <>
                            <div role="status">Linked{s.number ? ` (${s.number})` : ""}. Your people come into the buddy list when somebody writes; its search finds everybody.</div>
                            <div className="settings-help">
                                You see messages from now on, not older ones, and they are gone from here when Farder closes (they stay on your phone). Pictures and files are only
                                named: look at them on your phone. Reading here does not mark a message as read on your phone or for the other person. Calls ring on your phone.
                            </div>
                        </>
                    )}
                    {s.phase === "trouble" && <button className="connect-btn" onClick={() => run(api.signalSetEnabled(false).then(() => new Promise<void>((r) => setTimeout(r, 1500))).then(() => api.signalSetEnabled(true)))}>Try again</button>}
                    {s.error && <div className="error-text" style={{ marginTop: 6 }}>{s.error}</div>}
                    {(s.phase === "ready" || s.phase === "trouble") && (
                        <div style={{ marginTop: 10 }}>
                            {sure
                                ? <><span>Forget this link? </span><button className="connect-btn" onClick={() => { setSure(false); run(api.signalUnlink()); }}>Yes, unlink</button> <button className="connect-btn" onClick={() => setSure(false)}>No</button></>
                                : <button className="connect-btn" onClick={() => setSure(true)}>Unlink</button>}
                            <div className="settings-help">Unlinking deletes the keys from this computer. Remove "Farder" on your phone too, under Linked devices.</div>
                        </div>
                    )}
                </div>
            )}
            <More>
                Farder is linked to your phone like Signal's own program for computers. The helper is signal-cli, which is free and open; unpacked it takes 310 MB.
                Messages are protected by Signal's encryption on their way. On this computer the helper keeps the keys of your link in Farder's folder, so anybody
                who can use your account on this computer could read along.
            </More>
            {error && <div className="error-text" style={{ marginTop: 6 }}>{error}</div>}
        </div>
    );
}

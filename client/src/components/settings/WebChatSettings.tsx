import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import * as api from "../../lib/tauri-bridge";
import type { WebChats } from "../../lib/tauri-bridge";
import { WEB_CHATS_EVENT } from "../../lib/buddy";

/** Discord in the buddy list: its own website in a Farder window, and the people saved from it. */
export default function WebChatSettings() {
    const [w, setW] = useState<WebChats | null>(null);
    const [error, setError] = useState<string | null>(null);

    useEffect(() => {
        const read = () => api.getWebChats().then(setW).catch((e) => setError(String(e)));
        void read();
        const un = listen(WEB_CHATS_EVENT, () => void read());
        return () => { void un.then((u) => u()); };
    }, []);

    async function run(p: Promise<WebChats>) {
        setError(null);
        try { setW(await p); } catch (e) { setError(String(e)); }
    }

    return (
        <div className="connect-section" style={{ marginTop: 18 }}>
            <div className="connect-section-title">Discord</div>
            <div style={{ fontSize: 11, color: "var(--xp-text-muted)", marginBottom: 8 }}>
                Opens Discord's own website in a Farder window. You sign in there, and Farder never sees your password.
                While this is on, Discord stays open out of sight whenever Farder runs, so you show as online there and messages reach you.
                Unless you say otherwise below, Farder reads only the window's title and address and shows the notifications Discord raises; it does not keep them. These chats go through Discord, so Farder's encryption does not protect them. Discord does not officially
                support showing its site inside another app.
            </div>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <input type="checkbox" checked={w?.enabled ?? false} disabled={!w} onChange={(e) => void run(api.setWebChatsEnabled(e.target.checked))} />
                <span>Show Discord in the buddy list</span>
            </label>
            {w?.enabled && (
                <>
                    <button className="connect-btn" style={{ marginTop: 10 }} onClick={() => { setError(null); api.openWebChat(null).catch((e) => setError(String(e))); }}>
                        Open Discord
                    </button>
                    <label style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 10 }}>
                        <input type="checkbox" checked={w.show_all} onChange={(e) => void run(api.setWebChatsShowAll(e.target.checked))} />
                        <span>Show everybody</span>
                    </label>
                    <div style={{ fontSize: 11, color: "var(--xp-text-muted)", marginTop: 4 }}>
                        Off, the buddy list has people with something new and your most recent ones. Its search finds everybody.
                    </div>
                    {!w.show_all && (
                        <label style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 10 }}>
                            <span>Most recent people to show:</span>
                            <select className="connect-input" style={{ width: "auto" }} value={w.recent} onChange={(e) => void run(api.setWebChatsRecent(Number(e.target.value)))}>
                                {[...new Set([0, 1, 3, 5, 10, 15, 20, w.recent])].sort((a, b) => a - b).map((n) => <option key={n} value={n}>{n === 0 ? "None" : n}</option>)}
                            </select>
                        </label>
                    )}
                    <label style={{ display: "flex", alignItems: "flex-start", gap: 8, marginTop: 10 }}>
                        <input type="checkbox" checked={w.small} onChange={(e) => void run(api.setWebChatsSmall(e.target.checked))} />
                        <span>Open people in a small chat window</span>
                    </label>
                    <div style={{ fontSize: 11, color: "var(--xp-text-muted)", marginTop: 4 }}>
                        Only the conversation, in Farder's colours; one at a time. "Show full Discord" at the top of it brings back the rest. It is
                        still Discord's page with parts put out of sight, which Discord's rules do not allow either.
                    </div>
                    <label style={{ display: "flex", alignItems: "flex-start", gap: 8, marginTop: 10 }}>
                        <input type="checkbox" checked={w.read} onChange={(e) => void run(api.setWebChatsRead(e.target.checked))} />
                        <span>Look at Discord's page for who wrote and who you chat with (works on Do Not Disturb too)</span>
                    </label>
                    <div style={{ fontSize: 11, color: "var(--xp-text-muted)", marginTop: 4 }}>
                        Discord's rules do not allow this. Your Discord account could be suspended for it. Farder only looks at the names and
                        unread marks in your message list, and scrolls through it once at the start; it sends and clicks nothing.
                    </div>
                    <div style={{ marginTop: 10 }}>
                        To see who writes to you, Discord's own switch must be on: open Discord, click the gear next to your name, then Notifications, and
                        turn on Enable Desktop Notifications.
                    </div>
                    <div style={{ marginTop: 10 }}>
                        {w.people.length === 0
                            ? "Open Discord and open your chat with somebody: they then get their own row in the buddy list."
                            : "People from Discord in your buddy list. Anybody whose chat you open in Farder's Discord window is added; somebody you remove stays out. Tick Always to keep somebody in the list."}
                    </div>
                    <div style={{ maxHeight: 280, overflowY: "auto", marginTop: 4 }}>
                    {w.people.map((p) => (
                        <div key={p.id} style={{ display: "flex", gap: 8, alignItems: "center", marginTop: 6 }}>
                            <input
                                key={p.name}
                                className="connect-input"
                                style={{ flex: 1, minWidth: 0 }}
                                aria-label={`Name for ${p.name}`}
                                maxLength={60}
                                defaultValue={p.name}
                                onBlur={(e) => {
                                    const name = e.target.value.trim();
                                    if (!name) e.target.value = p.name;
                                    else if (name !== p.name) void run(api.renameWebPerson(p.id, name));
                                }}
                                onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }}
                            />
                            <label style={{ display: "flex", alignItems: "center", gap: 4 }}>
                                <input type="checkbox" checked={p.always} aria-label={`Always show ${p.name}`} onChange={(e) => void run(api.setWebPersonAlways(p.id, e.target.checked))} />
                                Always
                            </label>
                            <button className="connect-btn" onClick={() => void run(api.removeWebPerson(p.id))}>Remove</button>
                        </div>
                    ))}
                    </div>
                </>
            )}
            {error && <div className="error-text" style={{ marginTop: 6 }}>{error}</div>}
        </div>
    );
}

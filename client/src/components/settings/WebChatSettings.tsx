import { useEffect, useState } from "react";
import { listen } from "../../lib/events";
import * as api from "../../lib/tauri-bridge";
import type { WebChats } from "../../lib/tauri-bridge";
import More from "./More";
import { WEB_CHATS_EVENT } from "../../lib/buddy";

/** What differs between the services, in the words of the settings. `rules`: what looking at or restyling the page may lead to. */
const WORDS: Record<string, { official: string; signIn?: string; silent: string; rules: string }> = {
    discord: {
        official: "Discord does not officially support showing its site inside another app.",
        silent: "open Discord, click the gear next to your name, then Notifications, and turn on Enable Desktop Notifications.",
        rules: "Discord's rules do not allow this. Your Discord account could be suspended for it.",
    },
    messenger: {
        official: "Messenger needs a Facebook account and lives on facebook.com/messages. Facebook does not officially support showing its site inside another app.",
        signIn: "Sign in with your password, or with the square code Facebook shows: point your phone's camera at it.",
        silent: "open Messenger and look in its settings for notifications.",
        rules: "Facebook's rules do not allow this. Your whole Facebook account could be suspended or closed for it.",
    },
    telegram: {
        official: "It is Telegram's own web version.",
        signIn: "The easiest way in is the square code: on your phone, Telegram, Settings, Devices, Add Device.",
        silent: "open Telegram, then its menu, Settings, Notifications.",
        rules: "Telegram's rules forbid programs that collect things from it. Your Telegram account could be limited or banned for it.",
    },
    twitter: {
        official: "These are the direct messages of Twitter, now called X. X does not officially support showing its site inside another app.",
        signIn: "Sign in with your user name and password: the Google and Apple buttons do not work here. X may ask for the passcode of your messages.",
        silent: "open Twitter and look in its settings for notifications.",
        rules: "Farder's makers could not check X's rules on this. Expect that X does not allow it and could suspend your account for it.",
    },
    snapchat: {
        official: "Snapchat's rules forbid other apps that work with Snapchat without its written permission, and it is strict about it. Use an account you can afford to lose.",
        signIn: "Sign in with your user name and password; Snapchat may ask you to confirm on your phone.",
        silent: "open Snapchat, click your picture and look for notifications.",
        rules: "Snapchat's rules forbid this in so many words. Your account could be locked or closed for it: only do this with one you can afford to lose.",
    },
    google_messages: {
        official: "These are the text messages of an Android phone that uses the app Google Messages. Google does not officially support showing its site inside another app.",
        signIn: "Choose the square code, not the Google sign-in, which does not work here. Switch on Remember this computer. Then on your phone: Google Messages, your picture, Device pairing, QR code scanner. The page works in one place at a time: while it is open here, it stops in your other browser.",
        silent: "open Google Messages, then its menu, Settings, and switch notifications on.",
        rules: "Google does not promise that it is allowed. If Google takes it for a breach of its rules, it could suspend your access.",
    },
    tiktok: {
        official: "These are the direct messages of TikTok. Only chats with one person get a row here; group chats are in TikTok's own window. TikTok does not officially support showing its site inside another app.",
        signIn: "The easiest way in is the square code: choose it on TikTok's sign-in page and scan it with TikTok on your phone. The Google, Apple and Facebook buttons do not work here.",
        silent: "open TikTok and look in its settings for notifications.",
        rules: "TikTok's rules forbid programs that read its pages. Your TikTok account could be suspended or banned for it, without a warning first.",
    },
};

/** Chat services in the buddy list: each one's own website in a Farder window, and the people from it. */
export default function WebChatSettings() {
    const [all, setAll] = useState<WebChats[]>([]);
    const [error, setError] = useState<string | null>(null);

    useEffect(() => {
        const read = () => api.getWebChats().then(setAll).catch((e) => setError(String(e)));
        void read();
        const un = listen(WEB_CHATS_EVENT, () => void read());
        return () => { void un.then((u) => u()); };
    }, []);

    return (
        <>
            {all.map((w) => <Service key={w.service} w={w} onChange={(n) => setAll((l) => l.map((x) => (x.service === n.service ? n : x)))} />)}
            {error && <div className="error-text" style={{ marginTop: 6 }}>{error}</div>}
        </>
    );
}

function Service({ w, onChange }: { w: WebChats; onChange: (w: WebChats) => void }) {
    const [error, setError] = useState<string | null>(null);
    const s = w.service, name = w.service_name, words = WORDS[s];

    async function run(p: Promise<WebChats>) {
        setError(null);
        try { onChange(await p); } catch (e) { setError(String(e)); }
    }

    return (
        <div className="connect-section" style={{ marginTop: 18 }}>
            <div className="connect-section-title">{name}</div>
            <div className="settings-help">
                Opens {name}'s own website in a Farder window. Farder never sees your password. While this is on, you show as online there, and
                Farder's encryption does not protect these chats. {words.official}
            </div>
            <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <input type="checkbox" checked={w.enabled} onChange={(e) => void run(api.setWebChatsEnabled(s, e.target.checked))} />
                <span>Show {name} in the buddy list</span>
            </label>
            {w.enabled && (
                <>
                    <button className="connect-btn" style={{ marginTop: 10 }} onClick={() => { setError(null); api.openWebChat(s, null).catch((e) => setError(String(e))); }}>
                        Open {name}
                    </button>
                    {words.signIn && w.people.length === 0 && <div className="settings-help">{words.signIn}</div>}
                    <label style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 10 }}>
                        <input type="checkbox" checked={w.show_all} onChange={(e) => void run(api.setWebChatsShowAll(s, e.target.checked))} />
                        <span>Show everybody</span>
                    </label>
                    <div className="settings-help">
                        Off, the buddy list has people with something new and your most recent ones. Its search finds everybody.
                    </div>
                    {!w.show_all && (
                        <label style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 10 }}>
                            <span>Most recent people to show:</span>
                            <select className="connect-input" style={{ width: "auto" }} value={w.recent} onChange={(e) => void run(api.setWebChatsRecent(s, Number(e.target.value)))}>
                                {[...new Set([0, 1, 3, 5, 10, 15, 20, w.recent])].sort((a, b) => a - b).map((n) => <option key={n} value={n}>{n === 0 ? "None" : n}</option>)}
                            </select>
                        </label>
                    )}
                    {w.can_small && <>
                    <label style={{ display: "flex", alignItems: "flex-start", gap: 8, marginTop: 10 }}>
                        <input type="checkbox" checked={w.small} onChange={(e) => void run(api.setWebChatsSmall(s, e.target.checked))} />
                        <span>Open people in a small chat window</span>
                    </label>
                    <div className="settings-help">
                        Only the conversation, in Farder's colours. {words.rules}
                    </div>
                    </>}
                    {w.can_read && <>
                    <label style={{ display: "flex", alignItems: "flex-start", gap: 8, marginTop: 10 }}>
                        <input type="checkbox" checked={w.read} onChange={(e) => void run(api.setWebChatsRead(s, e.target.checked))} />
                        <span>Look at {name}'s page for who wrote and who you chat with (works on Do Not Disturb too)</span>
                    </label>
                    <div className="settings-help">
                        Names, pictures and unread marks only; Farder sends and clicks nothing there. {words.rules}
                    </div>
                    </>}
                    <div className="settings-help" style={{ marginTop: 12 }}>
                        {w.people.length === 0
                            ? (w.can_read && !w.scrolls ? `Switch on looking at ${name}'s page above: the people you chat with then get their own rows. Without it, only people who write to you do.` : `Open ${name} and open your chat with somebody: they then get their own row in the buddy list.`)
                            : `People from ${name}. Always keeps somebody in the list; somebody you remove stays out.`}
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
                                    else if (name !== p.name) void run(api.renameWebPerson(s, p.id, name));
                                }}
                                onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }}
                            />
                            <label style={{ display: "flex", alignItems: "center", gap: 4 }}>
                                <input type="checkbox" checked={p.always} aria-label={`Always show ${p.name}`} onChange={(e) => void run(api.setWebPersonAlways(s, p.id, e.target.checked))} />
                                Always
                            </label>
                            <button className="connect-btn" onClick={() => void run(api.removeWebPerson(s, p.id))}>Remove</button>
                        </div>
                    ))}
                    </div>
                </>
            )}
            <More>
                While this is on, {name} stays open out of sight whenever Farder runs, so messages reach you. Unless you switch on more, Farder reads only the window's title and address and
                shows the notifications {name} raises; it does not keep them.
                <p>To see who writes to you, {name}'s own switch must be on: {words.silent}</p>
                {w.can_small && <p>A small chat window is still {name}'s page with parts put out of sight, one at a time. "Show full {name}" at the top of it brings back the rest.</p>}
                {w.scrolls && <p>To know everybody, Farder scrolls through your message list once at the start.</p>}
                <p>Anybody whose chat you open in Farder's {name} window is added to the list.</p>
            </More>
            {error && <div className="error-text" style={{ marginTop: 6 }}>{error}</div>}
        </div>
    );
}

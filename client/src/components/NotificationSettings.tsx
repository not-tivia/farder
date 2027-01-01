import { useState, useEffect, useMemo } from "react";
import { listen } from "../lib/events";
import * as api from "../lib/tauri-bridge";
import type { NotificationPrefs } from "../lib/tauri-bridge";
import { useApp } from "../context/ServerContext";
import { changePrefs } from "../lib/channelMarks";
import { NOTES, playNotifySound } from "../lib/notifySound";
import { publicKeyToString } from "../lib/types";
import Icon from "./Icon";
import { HOLD, PHONE } from "../lib/system";
import StayConnected from "./StayConnected";
import PhoneApps from "./PhoneApps";

/**
 * Notification preferences, as a PANEL inside your own settings.
 *
 * This used to be a modal of its own, opened by a button labelled "N" next to
 * the gear in the user footer — two settings entry points a pixel apart, one of
 * them a single letter. The preferences are per-identity (they live in
 * `notifications.json` in your data directory, not on any server), so the place
 * they belong is beside Appearance, Voice and Privacy.
 */
export default function NotificationSettings() {
    const { state } = useApp();
    const [prefs, setPrefs] = useState<NotificationPrefs | null>(null);
    const [newKeyword, setNewKeyword] = useState("");
    const [saved, setSaved] = useState(false);
    const [userSearch, setUserSearch] = useState("");

    // Collect unique members across all connected servers
    const allMembers = useMemo(() => {
        const seen = new Set<string>();
        const result: { pk: string; displayName: string }[] = [];
        for (const serverId in state.servers) {
            for (const m of state.servers[serverId].members) {
                const pk = publicKeyToString(m.public_key);
                if (!seen.has(pk)) {
                    seen.add(pk);
                    result.push({ pk, displayName: m.display_name });
                }
            }
        }
        return result.sort((a, b) => a.displayName.localeCompare(b.displayName));
    }, [state.servers]);

    useEffect(() => {
        api.getNotificationPrefs().then(setPrefs);
    }, []);

    async function save(updated: NotificationPrefs) {
        setPrefs(updated);
        // What is muted and pinned is changed elsewhere, maybe since this page opened.
        await changePrefs((now) => ({ ...updated, mutedChannels: now.mutedChannels, pinnedChannels: now.pinnedChannels }));
        setSaved(true);
        setTimeout(() => setSaved(false), 2000);
    }

    if (!prefs) return null;

    return (
        <div className="settings-panel">
            <h2 className="settings-panel-title">Notifications</h2>
            <div>

                    {/* How a notification looks, and how much it may say */}
                    {PHONE ? <><StayConnected prefs={prefs} save={save} /><PhoneApps /></> : <div className="connect-section">
                        <div className="connect-section-title">Pop-ups</div>
                        <select className="connect-input" value={prefs.popupStyle ?? "skinned"}
                            onChange={e => save({ ...prefs, popupStyle: e.target.value as NonNullable<NotificationPrefs["popupStyle"]> })}>
                            <option value="skinned">Farder pop-up (themed, where you want it)</option>
                            <option value="system">System notification</option>
                            <option value="off">No pop-ups at all</option>
                        </select>
                        <div className="settings-help">
                            Your computer keeps system notifications in its history. The Farder pop-up is never stored.
                        </div>
                        <label style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 10 }}>
                            <input type="checkbox" checked={prefs.popupReply !== false}
                                disabled={(prefs.popupStyle ?? "skinned") !== "skinned"}
                                onChange={e => save({ ...prefs, popupReply: e.target.checked })} />
                            <span>Let me reply by typing into a pop-up</span>
                        </label>
                        <div className="settings-help">
                            With the Farder pop-up only, and when it shows who wrote.
                        </div>
                        <PopupPlace off={(prefs.popupStyle ?? "skinned") !== "skinned"} />
                        <div style={{ marginTop: 10, fontWeight: "bold" }}>How many at once</div>
                        <select className="connect-input" aria-label="How many pop-ups at once" disabled={(prefs.popupStyle ?? "skinned") !== "skinned"}
                            value={prefs.popupMost ?? 2}
                            onChange={e => save({ ...prefs, popupMost: Number(e.target.value) })}>
                            {[1, 2, 3, 4].map(n => <option key={n} value={n}>{n === 1 ? "One" : `Up to ${n}`}</option>)}
                        </select>
                        <div className="settings-help">
                            Each conversation gets one pop-up with a count. Somebody who keeps writing goes quiet after 12 seconds, until they pause. Unread marks still count.
                        </div>
                        <div style={{ marginTop: 10, fontWeight: "bold" }}>While a game or video fills the screen</div>
                        <select className="connect-input" aria-label="Pop-ups in a game" disabled={(prefs.popupStyle ?? "skinned") === "off"}
                            value={prefs.popupInGame ?? "small"}
                            onChange={e => save({ ...prefs, popupInGame: e.target.value as NonNullable<NotificationPrefs["popupInGame"]> })}>
                            <option value="small">One small line, and clicks go through it to the game</option>
                            <option value="nothing">No pop-ups</option>
                            <option value="normal">Pop-ups as usual</option>
                        </select>
                        <div className="settings-help">
                            Only when it covers the whole screen that pop-ups appear on. The small line needs the Farder pop-up; system notifications can only be switched off here.
                        </div>
                        <div style={{ marginTop: 10, fontWeight: "bold" }}>What a pop-up may show</div>
                        <select className="connect-input" disabled={(prefs.popupStyle ?? "skinned") === "off"}
                            value={prefs.popupContent ?? "full"}
                            onChange={e => save({ ...prefs, popupContent: e.target.value as NonNullable<NotificationPrefs["popupContent"]> })}>
                            <option value="full">Who sent it, where, and the message</option>
                            <option value="sender">Only who sent it</option>
                            <option value="hidden">Nothing: just &ldquo;New message&rdquo;</option>
                        </select>
                        <div className="settings-help">
                            Pop-ups also show in screen shares and recordings. Previews of videos and images come only with the full message.
                        </div>
                    </div>}

                    {!PHONE && <div className="connect-section">
                        <div className="connect-section-title">My phone</div>
                        <label className="tick-row"><input type="checkbox" checked={prefs.phoneNotes === true} onChange={e => void save({ ...prefs, phoneNotes: e.target.checked })} /><span>Show notifications of my phone here</span></label>
                        <div className="settings-help">
                            Needs Farder on your Android phone with the same account. Choose there which apps: Settings, Notifications. They come as Farder pop-ups, follow the choices above, and are never stored.
                        </div>
                    </div>}

                    <Sounds prefs={prefs} save={save} />

                    {/* DM Notifications */}
                    <div className="connect-section">
                        <div className="connect-section-title">Direct Messages</div>
                        <select className="connect-input" value={prefs.dmNotifications}
                            onChange={e => save({ ...prefs, dmNotifications: e.target.value as NotificationPrefs["dmNotifications"] })}>
                            <option value="all">All DMs</option>
                            <option value="specific">Specific users only</option>
                            <option value="none">None</option>
                        </select>
                        <div className="settings-help">
                            To silence one conversation or channel, {HOLD} it in the list and choose Mute.
                        </div>
                        {prefs.dmNotifications === "specific" && (
                            <div style={{ marginTop: 8 }}>
                                <input className="connect-input" placeholder="Search users..." value={userSearch}
                                    onChange={e => setUserSearch(e.target.value)} style={{ marginBottom: 6 }} />
                                <div style={{ maxHeight: 150, overflowY: "auto", border: "1px solid var(--xp-border)", borderRadius: 2 }}>
                                    {allMembers
                                        .filter(m => m.displayName.toLowerCase().includes(userSearch.toLowerCase()))
                                        .map(m => {
                                            const isAllowed = prefs.dmAllowedUsers.includes(m.pk);
                                            return (
                                                <div key={m.pk} style={{ display: "flex", alignItems: "center", gap: 6, padding: "3px 8px", fontSize: 11, cursor: "pointer",
                                                    background: isAllowed ? "rgba(49,105,198,0.1)" : undefined }}
                                                    onClick={() => {
                                                        const updated = isAllowed
                                                            ? prefs.dmAllowedUsers.filter(k => k !== m.pk)
                                                            : [...prefs.dmAllowedUsers, m.pk];
                                                        save({ ...prefs, dmAllowedUsers: updated });
                                                    }}>
                                                    <span style={{ width: 16, textAlign: "center" }}>{isAllowed ? "+" : ""}</span>
                                                    <span>{m.displayName}</span>
                                                </div>
                                            );
                                        })}
                                </div>
                            </div>
                        )}
                    </div>

                    {/* Per-Server Settings */}
                    <div className="connect-section">
                        <div className="connect-section-title">Server Notifications</div>
                        {state.serverList.map(s => {
                            const serverPref = prefs.servers[s.id]?.mode ?? "all";
                            return (
                                <div key={s.id} style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginBottom: 4 }}>
                                    <span style={{ fontSize: 11 }}>{s.name}</span>
                                    <select className="connect-input" style={{ width: 120 }} value={serverPref}
                                        onChange={e => save({
                                            ...prefs,
                                            servers: { ...prefs.servers, [s.id]: { mode: e.target.value as "all" | "mentions" | "none" } }
                                        })}>
                                        <option value="all">All messages</option>
                                        <option value="mentions">Mentions only</option>
                                        <option value="none">None</option>
                                    </select>
                                </div>
                            );
                        })}
                    </div>

                    {/* Keywords */}
                    <div className="connect-section">
                        <div className="connect-section-title">Notification Keywords</div>
                        <p className="settings-help">Get notified when these words appear in any message</p>
                        <div style={{ display: "flex", flexWrap: "wrap", gap: 4, marginBottom: 6 }}>
                            {prefs.keywords.map((kw, i) => (
                                <span key={i} className="profile-card-role" style={{ cursor: "pointer" }}
                                    onClick={() => save({ ...prefs, keywords: prefs.keywords.filter((_, j) => j !== i) })}>
                                    {kw} x
                                </span>
                            ))}
                        </div>
                        <div style={{ display: "flex", gap: 4 }}>
                            <input className="connect-input" value={newKeyword} onChange={e => setNewKeyword(e.target.value)}
                                placeholder="Add keyword..." onKeyDown={e => {
                                    if (e.key === "Enter" && newKeyword.trim()) {
                                        save({ ...prefs, keywords: [...prefs.keywords, newKeyword.trim()] });
                                        setNewKeyword("");
                                    }
                                }} />
                            <button className="xp-button" onClick={() => {
                                if (newKeyword.trim()) {
                                    save({ ...prefs, keywords: [...prefs.keywords, newKeyword.trim()] });
                                    setNewKeyword("");
                                }
                            }}>Add</button>
                        </div>
                    </div>

                    {/* Mention notifications */}
                    <div className="connect-section">
                        <label style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 11 }}>
                            <input type="checkbox" checked={prefs.mentionNotifications}
                                onChange={e => save({ ...prefs, mentionNotifications: e.target.checked })} />
                            Notify on @mentions
                        </label>
                    </div>

                    {/* Custom Event Triggers */}
                    <div className="connect-section">
                        <div className="connect-section-title">Event Notifications</div>
                        <p className="settings-help">Get notified when these events happen</p>

                        <label className="notif-toggle">
                            <input type="checkbox" checked={prefs.notifyOnMemberJoin ?? false}
                                onChange={e => save({ ...prefs, notifyOnMemberJoin: e.target.checked })} />
                            New member joins a server
                        </label>

                        <label className="notif-toggle">
                            <input type="checkbox" checked={prefs.notifyOnMemberLeave ?? false}
                                onChange={e => save({ ...prefs, notifyOnMemberLeave: e.target.checked })} />
                            Member leaves a server
                        </label>

                        <label className="notif-toggle">
                            <input type="checkbox" checked={prefs.notifyOnReaction ?? false}
                                onChange={e => save({ ...prefs, notifyOnReaction: e.target.checked })} />
                            Someone reacts to your message
                        </label>

                        <label className="notif-toggle">
                            <input type="checkbox" checked={prefs.notifyOnThreadReply ?? false}
                                onChange={e => save({ ...prefs, notifyOnThreadReply: e.target.checked })} />
                            New reply in a thread you participated in
                        </label>
                    </div>

                {saved && <div className="success-text">Settings saved!</div>}
            </div>
        </div>
    );
}

/** What you hear when somebody writes. Only on this computer. */
function Sounds({ prefs, save }: { prefs: NotificationPrefs; save: (p: NotificationPrefs) => Promise<void> }) {
    const [own, setOwn] = useState<api.SoundInfo[]>([]);
    const [failed, setFailed] = useState(false);
    useEffect(() => { api.listSounds().then(b => setOwn(b.sounds)).catch(() => {}); }, []);
    const loud = prefs.soundVolume ?? 0.6;
    const [now, setNow] = useState(loud);
    const hear = (sound: string | undefined, at = loud) => { setFailed(false); playNotifySound(sound, at, true).catch(e => { console.warn("[notify] sound:", e); setFailed(true); }); };
    const pick = (label: string, field: "soundPrivate" | "soundChannel") => (
        <div className="notify-sound">
            <span>{label}</span>
            <select className="connect-input" aria-label={`Sound for ${label.toLowerCase()}`} value={prefs[field] ?? "none"}
                onChange={e => { void save({ ...prefs, [field]: e.target.value }); hear(e.target.value); }}>
                <option value="none">No sound</option>
                {Object.entries(NOTES).map(([id, s]) => <option key={id} value={id}>{s.name}</option>)}
                {own.length > 0 && <optgroup label="Your soundboard">{own.map(s => <option key={s.id} value={`board:${s.id}`}>{s.name}</option>)}</optgroup>}
            </select>
            <button className="call-btn" aria-label={`Play the sound for ${label.toLowerCase()}`} title="Listen" disabled={(prefs[field] ?? "none") === "none"} onClick={() => hear(prefs[field])}><Icon name="voice-channel" slot="notify-listen" /></button>
        </div>
    );
    return (
        <div className="connect-section">
            <div className="connect-section-title">Sounds</div>
            {pick("Private messages", "soundPrivate")}
            {pick("Channels", "soundChannel")}
            <label className="notify-sound"><span>Loudness</span>
                <input type="range" min={0} max={1} step={0.05} value={now} onChange={e => setNow(Number(e.target.value))}
                    onPointerUp={() => void save({ ...prefs, soundVolume: now })} onKeyUp={() => void save({ ...prefs, soundVolume: now })} />
            </label>
            <div className="settings-help">
                Your own sound: add it to the soundboard (Settings, Sound), then choose it here. Silent while you are Busy, and for what you muted.
            </div>
            {failed && <div className="error-text">That sound could not be played.</div>}
        </div>
    );
}

const SPOTS = ["top-left", "top-middle", "top-right", "bottom-left", "bottom-middle", "bottom-right"];

/** Where pop-ups appear: drag a sample there, or pick a spot. */
function PopupPlace({ off }: { off: boolean }) {
    const [place, setPlace] = useState("top-middle");
    const [failed, setFailed] = useState(false);
    useEffect(() => {
        const read = () => { api.getPopupPlace().then(setPlace).catch(() => {}); };
        read();
        const un = listen("popup-place-changed", read);
        return () => { void un.then(f => f()); };
    }, []);
    const doIt = (p: Promise<void>) => p.then(() => setFailed(false)).catch((e) => { console.warn("[notify] place:", e); setFailed(true); });
    return (
        <>
            <div style={{ marginTop: 10, fontWeight: "bold" }}>Where they appear</div>
            <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
                <select className="connect-input" style={{ flex: 1, minWidth: 0 }} aria-label="Where pop-ups appear" disabled={off} value={place}
                    onChange={e => { setPlace(e.target.value); void doIt(api.setPopupPlace(e.target.value)); }}>
                    {place === "dragged" && <option value="dragged">Where you dragged them</option>}
                    {SPOTS.map(s => <option key={s} value={s}>{(s[0].toUpperCase() + s.slice(1)).replace("-", " ")}</option>)}
                </select>
                <button className="xp-button quiet" disabled={off} onClick={() => void doIt(api.startPopupPlace())}>Drag it into place</button>
            </div>
            {failed && <div className="error-text">That did not work. Try again.</div>}
        </>
    );
}

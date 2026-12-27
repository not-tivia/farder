import { useEffect, useRef, useState } from "react";
import Face from "./Face";
import Icon from "./Icon";
import { emit } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import * as api from "../lib/tauri-bridge";
import MemberAvatar from "./MemberAvatar";
import { useMemberProfile } from "../hooks/useMemberProfile";
import { BUDDY_ERROR_EVENT, BUDDY_READY_EVENT, BUDDY_START_EVENT, BUDDY_STATE_EVENT, MESSENGER_SHOW_EVENT, buddyGroups, findEntries, type BuddyEntry, type BuddyState, type MessengerScreen } from "../lib/buddy";

// The view rendered inside the buddy list window (see src-tauri/src/buddy.rs): your
// people and channels in one narrow column, like MSN Messenger. It REUSES the
// channel list's classes so it looks like the sidebar in every theme. The main
// window decides what is in the list (`buddy:state`); this page only draws it and
// asks for a chat window to be opened.

function badge(n: number): string {
  return n >= 99 ? "99+" : String(n);
}

const kept = (key: string): string[] => { try { const v = JSON.parse(localStorage.getItem(key) ?? "[]"); return Array.isArray(v) ? v : []; } catch { return []; } };
const keep = (key: string, v: unknown) => { try { localStorage.setItem(key, JSON.stringify(v)); } catch { /* for this time only, then */ } };
const show = (s: MessengerScreen) => void emit(MESSENGER_SHOW_EVENT, s);

export default function BuddyList() {
  const [me, setMe] = useState<BuddyState["me"]>(undefined);
  const [closed, setClosed] = useState(() => kept("farder.buddy.closed"));
  const [withServers, setWithServers] = useState(() => kept("farder.buddy.servers").length > 0);
  const [entries, setEntries] = useState<BuddyEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [waited, setWaited] = useState(0);
  const [query, setQuery] = useState("");
  const [status, setStatus] = useState<string | null>(null);
  const entriesRef = useRef<BuddyEntry[] | null>(null);
  entriesRef.current = entries;

  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let cancelled = false;
    getCurrentWebviewWindow().listen<BuddyState>(BUDDY_STATE_EVENT, async (e) => {
      try {
        // A theme change made while the app runs should show here too.
        const { id: themeId, css } = await api.getActiveTheme();
        const style = document.getElementById("active-theme");
        if (style && document.documentElement.dataset.theme !== themeId) {
          style.textContent = css;
          document.documentElement.dataset.theme = themeId;
        }
      } catch { /* keep the current look */ }
      setEntries(e.payload?.entries ?? []);
      setMe(e.payload?.me);
    }).then((u) => { if (cancelled) u(); else unlisten = u; });
    let unError: (() => void) | null = null;
    getCurrentWebviewWindow().listen<string>(BUDDY_ERROR_EVENT, (e) => { setStatus(null); setError(e.payload); }).then((u) => { if (cancelled) u(); else unError = u; });
    // Ask for the list, and keep asking until it arrives (the main window may
    // still be starting, or locked behind the PIN screen).
    let got = false;
    const ask = () => { if (!got && !cancelled) void emit(BUDDY_READY_EVENT, {}); };
    ask();
    const retry = window.setInterval(() => { if (entriesRef.current !== null) { got = true; window.clearInterval(retry); } else { setWaited((n) => n + 1); ask(); } }, 2000);
    return () => { cancelled = true; unlisten?.(); unError?.(); window.clearInterval(retry); };
  }, []);

  function open(en: BuddyEntry) {
    setError(null);
    const title = en.kind === "person" ? en.label : `#${en.label}`;
    setStatus(`Opening ${title}...`);
    window.setTimeout(() => setStatus(null), 2500);
    if (en.fresh) { void emit(BUDDY_START_EVENT, { server_id: en.server_id, key: en.who?.key }); return; }
    const opening = en.web ? api.openWebChat(en.web.service, en.web.person) : api.chatOpen(en.server_id, en.channel_id, title);
    opening.catch((e) => { setStatus(null); setError(`Could not open the chat window: ${e}`); });
  }

  const shown = findEntries(entries ?? [], query);
  const people = shown.filter((e) => e.kind === "person");
  const channels = shown.filter((e) => e.kind === "channel");
  const servers = [...new Set(channels.map((c) => c.server_name))];
  const unreadTotal = (entries ?? []).reduce((n, e) => n + e.unread, 0);

  const searching = query.trim() !== "";
  const groups = me ? buddyGroups(shown, withServers || searching) : [];
  const toggle = (id: string) => { const next = closed.includes(id) ? closed.filter((x) => x !== id) : [...closed, id]; setClosed(next); keep("farder.buddy.closed", next); };
  const pick = (e: BuddyEntry) => { open(e); setQuery(""); };

  return (
    <div className={`channel-sidebar buddy-list${me ? " messenger" : ""}`} style={{ width: "100%", minWidth: 0, height: "100%", boxSizing: "border-box" }}>
      {me ? <Me me={me} /> : <div className="server-header">
        <div className="server-name" style={{ flex: 1, minWidth: 0 }}>Farder{unreadTotal > 0 ? ` (${badge(unreadTotal)})` : ""}</div>
        <button className="server-invite-btn" onClick={() => api.stripOpen(null, null).catch(() => {})} title="Open the Farder window"><Icon name="window" /></button>
      </div>}
      {entries !== null && entries.length > 0 && (
        <div style={{ padding: "6px 8px" }}>
          <input
            className="connect-input"
            style={{ width: "100%", boxSizing: "border-box", margin: 0 }}
            type="search"
            aria-label="Find a person or channel"
            placeholder={me ? "Find someone" : "Find a person or channel"}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") setQuery("");
              const first = people[0] ?? channels[0];
              if (e.key === "Enter" && query.trim() && first) { open(first); setQuery(""); }
            }}
          />
        </div>
      )}
      <div className="channel-list" style={{ flex: 1, overflowY: "auto" }}>
        {entries === null && (
          <div style={{ padding: 10, color: "var(--xp-text-normal)" }}>
            {waited < 2
              ? "Loading..."
              : "Waiting for the main Farder window. Make sure Farder is open and unlocked."}
          </div>
        )}
        {entries !== null && entries.length === 0 && (
          <div style={{ padding: 10, color: "var(--xp-text-normal)" }}>{me ? "Nobody here yet. Add someone below." : "No conversations yet."}</div>
        )}
        {groups.map((g) => {
          const folded = !searching && closed.includes(g.id);
          return (
            <div key={g.id} role="group" aria-label={g.name}>
              <button className="buddy-group" aria-expanded={!folded} onClick={() => toggle(g.id)}><Icon name={folded ? "right" : "down"} />{g.name} ({g.rows.length})</button>
              {!folded && g.rows.map((r) => <BuddyRow key={`${r.server_id}:${r.web?.person ?? r.who?.key ?? r.channel_id}`} entry={r} plain={g.id.startsWith("app:")} rich onOpen={pick} />)}
            </div>
          );
        })}
        {query.trim() !== "" && shown.length === 0 && (
          <div style={{ padding: 10, color: "var(--xp-text-normal)" }}>Nobody here by that name.</div>
        )}
        {!me && people.length > 0 && <div className="channel-category">People ({people.length})</div>}
        {!me && people.map((p) => (
          <BuddyRow key={`${p.server_id}:${p.web?.person ?? p.channel_id}`} entry={p} onOpen={(e) => { open(e); setQuery(""); }} />
        ))}
        {!me && servers.map((name) => (
          <div key={name}>
            <div className="channel-category">{name}</div>
            {channels.filter((c) => c.server_name === name).map((c) => (
              <BuddyRow key={`${c.server_id}:${c.channel_id}`} entry={c} onOpen={(e) => { open(e); setQuery(""); }} />
            ))}
          </div>
        ))}
      </div>
      {me && (
        <div className="buddy-bar">
          <button aria-label="Add someone" title="Add someone" onClick={() => show("add")}><Icon name="plus" /><span className="buddy-bar-words">Add someone</span></button>
          <span style={{ flex: 1 }} />
          <button aria-pressed={withServers} aria-label="Servers and channels" title={withServers ? "Hide servers and channels" : "Show servers and channels"} onClick={() => { setWithServers(!withServers); keep("farder.buddy.servers", withServers ? [] : [1]); }}><Icon name="channel" /></button>
          <button aria-label="Show everything" title="Show everything in the big window (calls, encrypted channels)" onClick={() => show("everything")}><Icon name="window" /></button>
          <button aria-label="Your settings" title="Your settings" onClick={() => show("settings")}><Icon name="settings" /></button>
        </div>
      )}
      {status && <div style={{ padding: 6, color: "var(--xp-text-normal)" }}>{status}</div>}
      {error && <div className="error-text" style={{ padding: 6 }}>{error}</div>}
    </div>
  );
}

/** You, on top of the list: picture, name, and the words under your name, which a click changes. */
function Me({ me }: { me: NonNullable<BuddyState["me"]> }) {
  const [words, setWords] = useState("");
  const [typing, setTyping] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => { api.getProfileStatus().then((s) => setWords(s ?? "")).catch(() => {}); }, [me.profile]);
  function save() {
    if (typing === null) return;
    const next = typing.trim();
    setTyping(null);
    if (next === words) return;
    const before = words;
    setWords(next); setFailed(false);
    api.setProfileStatus(next || null).catch(() => { setWords(before); setFailed(true); });
  }
  return (
    <div className="buddy-me">
      <MemberAvatar className="buddy-me-face" serverId={me.server_id} publicKey={me.key ?? undefined} profileHash={me.profile} name={me.name} />
      <div className="buddy-me-text">
        <div className="buddy-me-name">{me.name}</div>
        {typing === null
          ? <button className="buddy-me-words" title="Click to change what people see under your name" onClick={() => setTyping(words)}>{failed ? "That was not saved. Try again." : words || "Say something about yourself"}</button>
          : <input className="connect-input" autoFocus aria-label="What people see under your name" maxLength={128} value={typing} onChange={(e) => setTyping(e.target.value)} onBlur={save} onKeyDown={(e) => { if (e.key === "Enter") save(); if (e.key === "Escape") setTyping(null); }} />}
      </div>
    </div>
  );
}

/** What somebody does or says about themselves, small, under their name. */
function Words({ entry }: { entry: BuddyEntry }) {
  const { status } = useMemberProfile(entry.server_id, entry.who?.key ?? "", entry.who?.profile);
  const words = entry.doing ?? status;
  return words ? <span className="buddy-words">{words}</span> : null;
}

/** `rich`: as in messenger mode, with a second line and a dot. `plain`: the group already says which app they are from. */
function BuddyRow({ entry, onOpen, rich, plain }: { entry: BuddyEntry; onOpen: (e: BuddyEntry) => void; rich?: boolean; plain?: boolean }) {
  const label = plain ? entry.label.replace(` (${entry.server_name})`, "") : entry.label;
  const person = entry.kind === "person";
  return (
    <div
      className={`channel-item${person ? " dm-item" : ""}${entry.unread > 0 || entry.news ? " unread" : ""}`}
      role="button"
      tabIndex={0}
      title={entry.web ? `Click to open it on ${entry.server_name}'s website, in a window of its own` : "Click to open a chat window"}
      onClick={() => onOpen(entry)}
      onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); onOpen(entry); } }}
    >
      {person
        ? <span className={`buddy-face${entry.online === false ? " away" : ""}`}><Face entry={entry} className="dm-avatar-mini" />{entry.online && <span className="buddy-dot" title="Online" />}</span>
        : <span className="channel-prefix"><Icon name={entry.encrypted ? "lock" : "channel"} /></span>}
      <span style={{ flex: 1, minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{label}{rich && entry.who && <Words entry={entry} />}</span>
      {entry.unread > 0 && <span className="buddy-unread">{badge(entry.unread)}</span>}
      {entry.unread === 0 && entry.news && <span className="buddy-unread">new</span>}
    </div>
  );
}

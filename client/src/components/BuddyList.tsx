import { useEffect, useRef, useState } from "react";
import Face from "./Face";
import Icon from "./Icon";
import { emit } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import * as api from "../lib/tauri-bridge";
import { BUDDY_READY_EVENT, BUDDY_STATE_EVENT, findEntries, type BuddyEntry, type BuddyState } from "../lib/buddy";

// The view rendered inside the buddy list window (see src-tauri/src/buddy.rs): your
// people and channels in one narrow column, like MSN Messenger. It REUSES the
// channel list's classes so it looks like the sidebar in every theme. The main
// window decides what is in the list (`buddy:state`); this page only draws it and
// asks for a chat window to be opened.

function badge(n: number): string {
  return n >= 99 ? "99+" : String(n);
}

export default function BuddyList() {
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
    }).then((u) => { if (cancelled) u(); else unlisten = u; });
    // Ask for the list, and keep asking until it arrives (the main window may
    // still be starting, or locked behind the PIN screen).
    let got = false;
    const ask = () => { if (!got && !cancelled) void emit(BUDDY_READY_EVENT, {}); };
    ask();
    const retry = window.setInterval(() => { if (entriesRef.current !== null) { got = true; window.clearInterval(retry); } else { setWaited((n) => n + 1); ask(); } }, 2000);
    return () => { cancelled = true; unlisten?.(); window.clearInterval(retry); };
  }, []);

  function open(en: BuddyEntry) {
    setError(null);
    const title = en.kind === "person" ? en.label : `#${en.label}`;
    setStatus(`Opening ${title}...`);
    window.setTimeout(() => setStatus(null), 2500);
    const opening = en.web ? api.openWebChat(en.web.service, en.web.person) : api.chatOpen(en.server_id, en.channel_id, title);
    opening.catch((e) => { setStatus(null); setError(`Could not open the chat window: ${e}`); });
  }

  const shown = findEntries(entries ?? [], query);
  const people = shown.filter((e) => e.kind === "person");
  const channels = shown.filter((e) => e.kind === "channel");
  const servers = [...new Set(channels.map((c) => c.server_name))];
  const unreadTotal = (entries ?? []).reduce((n, e) => n + e.unread, 0);

  return (
    <div className="channel-sidebar buddy-list" style={{ width: "100%", minWidth: 0, height: "100vh", boxSizing: "border-box" }}>
      <div className="server-header">
        <div className="server-name" style={{ flex: 1, minWidth: 0 }}>Farder{unreadTotal > 0 ? ` (${badge(unreadTotal)})` : ""}</div>
        <button className="server-invite-btn" onClick={() => api.stripOpen(null, null).catch(() => {})} title="Open the Farder window"><Icon name="window" /></button>
      </div>
      {entries !== null && entries.length > 0 && (
        <div style={{ padding: "6px 8px" }}>
          <input
            className="connect-input"
            style={{ width: "100%", boxSizing: "border-box", margin: 0 }}
            type="search"
            aria-label="Find a person or channel"
            placeholder="Find a person or channel"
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
          <div style={{ padding: 10, color: "var(--xp-text-normal)" }}>No conversations yet.</div>
        )}
        {query.trim() !== "" && shown.length === 0 && (
          <div style={{ padding: 10, color: "var(--xp-text-normal)" }}>Nobody here by that name.</div>
        )}
        {people.length > 0 && <div className="channel-category">People ({people.length})</div>}
        {people.map((p) => (
          <BuddyRow key={`${p.server_id}:${p.web?.person ?? p.channel_id}`} entry={p} onOpen={(e) => { open(e); setQuery(""); }} />
        ))}
        {servers.map((name) => (
          <div key={name}>
            <div className="channel-category">{name}</div>
            {channels.filter((c) => c.server_name === name).map((c) => (
              <BuddyRow key={`${c.server_id}:${c.channel_id}`} entry={c} onOpen={(e) => { open(e); setQuery(""); }} />
            ))}
          </div>
        ))}
      </div>
      {status && <div style={{ padding: 6, color: "var(--xp-text-normal)" }}>{status}</div>}
      {error && <div className="error-text" style={{ padding: 6 }}>{error}</div>}
    </div>
  );
}

function BuddyRow({ entry, onOpen }: { entry: BuddyEntry; onOpen: (e: BuddyEntry) => void }) {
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
        ? <Face entry={entry} className="dm-avatar-mini" />
        : <span className="channel-prefix"><Icon name={entry.encrypted ? "lock" : "channel"} /></span>}
      <span style={{ flex: 1, minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{entry.label}</span>
      {entry.unread > 0 && <span className="buddy-unread">{badge(entry.unread)}</span>}
      {entry.unread === 0 && entry.news && <span className="buddy-unread">new</span>}
    </div>
  );
}

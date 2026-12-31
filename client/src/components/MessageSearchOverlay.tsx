// client/src/components/MessageSearchOverlay.tsx
import { wordsOf } from "../lib/replies";
import { plainWords } from "../lib/format";
import { NOTHING, fits, toFilter } from "../lib/searchFilter";
import { useEffect, useMemo, useRef, useState } from "react";
import Icon from "./Icon";
import { useActiveServer, useActiveServerId, useApp } from "../context/ServerContext";
import { publicKeyToString, isE2eeChannel } from "../lib/types";
import { knownNames } from "../lib/knownNames";
import * as api from "../lib/tauri-bridge";
import type { MessageInfo, ChannelInfo } from "../lib/types";
import Message from "./Message";
import { useMessageContext } from "../hooks/useMessageContext";

interface Props {
  open: boolean;
  /** Bumped each time the overlay should refocus its input — lets Ctrl+K
   *  refocus when the overlay is already open (which `open` going from true
   *  to true is a no-op for React state diffing). */
  openTrigger?: number;
  onClose: () => void;
}

type SearchStatus =
  | { kind: "idle" }
  | { kind: "loading" }
  | { kind: "ready"; results: MessageInfo[] }
  | { kind: "error"; reason: string };

/** How many hits to take from each encrypted channel's local store. */
const LOCAL_LIMIT_PER_CHANNEL = 20;

/** How many of them are read there when a filter sorts out the rest. */
const LOCAL_READ = 500;

/** The combined cap, applied after merging so neither source can crowd the
 *  other out. */
const MERGED_LIMIT = 50;

// ---------------------------------------------------------------------------
// Searching encrypted channels (sub-7b)
//
// `search_messages` is the server's FTS index, and a sealed row is deliberately
// never in it — the server holds ciphertext and could not index it if it wanted
// to. So a server-only search silently answers "no matches" for every encrypted
// channel, which reads as "you never said that" rather than "this search cannot
// see there".
//
// The readable copy of an encrypted message lives in this device's history
// store, so that is what gets searched for those channels, and the two result
// sets are merged. The difference is surfaced per result rather than hidden: a
// local hit is marked, because "found on this device only" is a different
// statement from "found on the server".
// ---------------------------------------------------------------------------

/** Search this device's history store across the server's encrypted channels.
 *
 *  Failures are swallowed per channel on purpose. The usual cause is a locked
 *  identity (the store cannot be opened yet), which is a state, not an error:
 *  the plaintext channels' results are still worth showing, and a thrown search
 *  would replace them with an error screen. */
async function searchEncryptedChannels(
  channels: ChannelInfo[],
  query: string,
  filter: api.SearchFilter | null,
): Promise<MessageInfo[]> {
  const encrypted = channels.filter((c) => isE2eeChannel(c));
  const pages = await Promise.all(
    encrypted.map((ch) =>
      // With a filter more are read: those that do not fit fall out here.
      (query ? api.historySearch(ch.id, query, filter ? LOCAL_READ : LOCAL_LIMIT_PER_CHANNEL) : api.historyPage(ch.id, null, LOCAL_READ))
        .then((rows) => rows.filter((r) => fits(filter, { author: publicKeyToString({ bytes: r.author }), timestamp: r.timestamp, files: r.attachments.length })).slice(0, LOCAL_LIMIT_PER_CHANNEL))
        .catch(() => []),
    ),
  );
  return pages.flat().map((row) => ({
    id: row.message_id,
    channel_id: row.channel_id,
    author: { bytes: row.author },
    // The decrypted text, from our own store. The row keeps `is_e2ee` so the
    // UI can say where it came from.
    content: row.content || row.attachments.map((a) => a.file_name).join(", "),
    timestamp: row.timestamp,
    edited_at: null,
    reply_to: null,
    pinned: false,
    attachments: [],
    reactions: [],
    thread_id: null,
    thread_message_count: 0,
    is_e2ee: true,
    event_hash: row.event_hash === "" ? null : row.event_hash,
  }));
}

export function MessageSearchOverlay({ open, openTrigger = 0, onClose }: Props) {
  const activeServer = useActiveServer();
  const serverId = useActiveServerId();
  const inputRef = useRef<HTMLInputElement>(null);

  const [query, setQuery] = useState("");
  const [chosen, setChosen] = useState(NOTHING);
  const [status, setStatus] = useState<SearchStatus>({ kind: "idle" });
  const [selectedIndex, setSelectedIndex] = useState(0);
  // Debounced "stable selection" — what actually drives the preview fetch.
  // Updated 200ms after selectedIndex stops changing.
  const [stableIndex, setStableIndex] = useState(0);
  // Bumped to retrigger the search effect with the same query (e.g., user hit
  // Enter on an error state to retry).
  const [retryTick, setRetryTick] = useState(0);

  useEffect(() => {
    if (!open) return;
    const prevFocus = document.activeElement as HTMLElement | null;
    inputRef.current?.focus();
    return () => {
      prevFocus?.focus?.();
    };
  }, [open]);

  // Refocus the input whenever the parent bumps openTrigger (e.g., Ctrl+K
  // fired while the overlay was already open). Selects existing text so a
  // second Ctrl+K behaves like "open fresh search".
  useEffect(() => {
    if (!open || openTrigger === 0) return;
    inputRef.current?.focus();
    inputRef.current?.select();
  }, [openTrigger, open]);

  useEffect(() => {
    if (!open) return;
    const handler = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", handler, true);
    return () => window.removeEventListener("keydown", handler, true);
  }, [open, onClose]);

  useEffect(() => {
    if (!open) {
      setQuery("");
      setChosen(NOTHING);
      setStatus({ kind: "idle" });
      setSelectedIndex(0);
      setStableIndex(0);
    }
  }, [open]);

  useEffect(() => {
    if (!open || !serverId) return;
    const trimmed = query.trim();
    const filter = toFilter(chosen);
    if (trimmed.length === 0 && !filter) {
      setStatus({ kind: "idle" });
      return;
    }
    setStatus({ kind: "loading" });
    let cancelled = false;
    const timer = setTimeout(async () => {
      try {
        // The server's index covers plaintext channels; this device's store
        // covers the encrypted ones. Neither sees the other's messages.
        const [remote, local] = await Promise.all([
          api.searchMessages(serverId, trimmed, undefined, MERGED_LIMIT, filter),
          searchEncryptedChannels(activeServer?.channels ?? [], trimmed, filter),
        ]);
        if (cancelled) return;
        const results = [...remote, ...local]
          .sort((a, b) => b.timestamp - a.timestamp)
          .slice(0, MERGED_LIMIT);
        setStatus({ kind: "ready", results });
        setSelectedIndex(0);
        setStableIndex(0);
      } catch (e) {
        if (cancelled) return;
        setStatus({
          kind: "error",
          reason: e instanceof Error ? e.message : String(e),
        });
      }
    }, 300);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [query, chosen, open, serverId, retryTick, activeServer?.channels]);

  // Debounce stableIndex 200ms behind selectedIndex.
  useEffect(() => {
    const t = setTimeout(() => setStableIndex(selectedIndex), 200);
    return () => clearTimeout(t);
  }, [selectedIndex]);

  // ↑ / ↓ keyboard nav.
  useEffect(() => {
    if (!open) return;
    const handler = (e: KeyboardEvent) => {
      if (status.kind !== "ready" || status.results.length === 0) return;
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setSelectedIndex((i) => (i + 1) % status.results.length);
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        setSelectedIndex((i) =>
          (i - 1 + status.results.length) % status.results.length,
        );
      }
    };
    window.addEventListener("keydown", handler, true);
    return () => window.removeEventListener("keydown", handler, true);
  }, [open, status]);

  const { dispatch } = useApp();

  function commit(messageId: number, channelId: number) {
    if (!serverId) return;
    onClose();
    const found = status.kind === "ready" ? status.results.find((r) => r.id === messageId) : undefined;
    const known = activeServer?.channels.some((c) => c.id === channelId && c.channel_type !== "Thread") || activeServer?.dms.some((d) => d.channel.id === channelId);
    // Said in a thread: that is what has to open. A post in a forum opens with its answers.
    if (!known) dispatch({ type: "VIEW_THREAD", serverId, payload: channelId });
    else {
      dispatch({ type: "SELECT_CHANNEL", serverId, payload: channelId });
      if (found?.thread_id != null && activeServer?.forums.includes(channelId)) dispatch({ type: "VIEW_THREAD", serverId, payload: found.thread_id, post: found });
    }
    dispatch({
      type: "HIGHLIGHT_MESSAGE",
      serverId,
      payload: { messageId },
    });
  }

  const results = status.kind === "ready" ? status.results : [];
  const selectedResult = results[stableIndex] ?? null;

  const context = useMessageContext(
    serverId,
    selectedResult?.channel_id ?? null,
    selectedResult?.id ?? null,
  );

  const channelsById = useMemo(
    () => new Map((activeServer?.channels ?? []).map((c) => [c.id, c])),
    [activeServer?.channels],
  );

  const memberNames: Record<string, string> = useMemo(() => {
    const out: Record<string, string> = {};
    for (const m of activeServer?.members ?? []) {
      out[publicKeyToString(m.public_key)] = m.display_name;
    }
    return out;
  }, [activeServer?.members]);

  const people = useMemo(() => Object.entries(memberNames).sort((a, b) => a[1].localeCompare(b[1])), [memberNames]);

  if (!open) return null;

  // Under the title bar: the buttons of the window stay free. (A phone has none.)
  const bar = document.querySelector<HTMLElement>(".titlebar");
  return (
    // Right-docked side panel. No backdrop, no click-outside-to-close — the
    // user wants the chat to remain interactive while searching. Close via
    // Esc, the × button, or by clicking a result.
    <div
      style={{
        position: "fixed",
        top: bar ? bar.offsetTop + bar.offsetHeight : 0,
        right: 0,
        bottom: 0,
        width: "min(440px, 90vw)",
        background: "var(--xp-panel-bg, #ECE9D8)",
        color: "inherit",
        borderLeft: "1px solid var(--xp-border, #ACA899)",
        boxShadow: "-4px 0 16px rgba(0, 0, 0, 0.18)",
        display: "flex",
        flexDirection: "column",
        overflow: "hidden",
        zIndex: 1200,
      }}
    >
      <div
        style={{
          flex: 1,
          display: "flex",
          flexDirection: "column",
          overflow: "hidden",
        }}
      >
        <div
          style={{
            padding: "12px 16px",
            borderBottom: "1px solid var(--xp-border, #ACA899)",
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
          }}
        >
          <span style={{ fontWeight: 600 }}>
            Search messages in {activeServer?.serverName ?? ""}
          </span>
          <button
            onClick={onClose}
            style={{ background: "none", border: "none", cursor: "pointer", fontSize: 18 }}
            aria-label="Close search"
          >
            ×
          </button>
        </div>
        <div style={{ padding: 12, borderBottom: "1px solid var(--xp-border, #ACA899)" }}>
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key !== "Enter") return;
              if (status.kind === "ready" && status.results[selectedIndex]) {
                e.preventDefault();
                const sel = status.results[selectedIndex];
                commit(sel.id, sel.channel_id);
              } else if (status.kind === "error") {
                e.preventDefault();
                setRetryTick((n) => n + 1);
              }
            }}
            placeholder="Type to search messages…"
            style={{
              width: "100%",
              padding: "8px 12px",
              fontSize: 14,
              border: "1px solid var(--xp-border, #ACA899)",
              borderRadius: 4,
              background: "var(--xp-window-bg, #ECE9D8)",
              color: "inherit",
            }}
          />
          <div className="search-filters">
            <label>From
              <select value={chosen.author} onChange={(e) => setChosen({ ...chosen, author: e.target.value })}>
                <option value="">anybody</option>
                {people.map(([key, name]) => <option key={key} value={key}>{name}</option>)}
              </select>
            </label>
            <label>Since<input type="date" value={chosen.from} max={chosen.to || undefined} onChange={(e) => setChosen({ ...chosen, from: e.target.value })} /></label>
            <label>Until<input type="date" value={chosen.to} min={chosen.from || undefined} onChange={(e) => setChosen({ ...chosen, to: e.target.value })} /></label>
            <label><input type="checkbox" checked={chosen.files} onChange={(e) => setChosen({ ...chosen, files: e.target.checked })} />With a picture or file</label>
          </div>
        </div>
        <div style={{ flex: 1, display: "flex", flexDirection: "column", overflow: "hidden", minHeight: 0 }}>
          <div
            style={{
              flex: selectedResult ? "1 1 50%" : "1 1 auto",
              minHeight: 0,
              overflowY: "auto",
              padding: 8,
              fontSize: 12,
              borderBottom: selectedResult ? "1px solid var(--xp-border, #ACA899)" : "none",
            }}
          >
            {status.kind === "idle" && (
              <div style={{ color: "var(--xp-text-muted, #888880)" }}>Type to search messages.</div>
            )}
            {status.kind === "loading" && (
              <div style={{ color: "var(--xp-text-muted, #888880)" }}>Searching…</div>
            )}
            {status.kind === "error" && (
              <div style={{ color: "var(--error, #c44)" }}>
                Search failed — {status.reason}. Press Enter to retry.
              </div>
            )}
            {status.kind === "ready" && results.length === 0 && (
              <div style={{ color: "var(--xp-text-muted, #888880)" }}>
                {query.trim() ? `No messages match "${query.trim()}"${toFilter(chosen) ? " and what is chosen above" : ""}.` : "No messages match what is chosen above."}
              </div>
            )}
            {results.map((msg, i) => {
              const ch = channelsById.get(msg.channel_id);
              const authorName = memberNames[publicKeyToString(msg.author)] ?? (serverId ? knownNames(serverId)[publicKeyToString(msg.author)] : undefined) ?? "unknown";
              const isSelected = i === selectedIndex;
              return (
                <div
                  key={`${msg.channel_id}:${msg.id}`}
                  onMouseEnter={() => setSelectedIndex(i)}
                  onClick={() => commit(msg.id, msg.channel_id)}
                  style={{
                    padding: 8,
                    marginBottom: 4,
                    borderRadius: 4,
                    cursor: "pointer",
                    background: isSelected ? "color-mix(in srgb, var(--xp-blue, #0058E6) 12%, transparent)" : "transparent",
                  }}
                >
                  <div style={{ fontWeight: 600 }}>{authorName}</div>
                  <div style={{ color: "var(--xp-text-muted, #888880)", fontSize: 11 }}>
                    in #{ch?.name ?? "unknown"}
                    {msg.is_e2ee && (
                      <span title="Found in this device's copy — the server cannot search encrypted channels">
                        {" "}
                        <Icon name="lock" /> on this device
                      </span>
                    )}
                  </div>
                  <div
                    style={{
                      marginTop: 2,
                      whiteSpace: "nowrap",
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                    }}
                  >
                    {plainWords(wordsOf(msg.content)) || msg.attachments.map((a) => a.name).join(", ")}
                  </div>
                </div>
              );
            })}
          </div>
          <div
            style={{
              flex: selectedResult ? "1 1 50%" : "0 0 0",
              minHeight: 0,
              overflowY: "auto",
              padding: selectedResult ? 12 : 0,
              fontSize: 12,
            }}
          >
            {!selectedResult && null /* preview pane collapses when nothing selected */}
            {selectedResult && context.status === "loading" && (
              <div style={{ color: "var(--xp-text-muted, #888880)" }}>Loading context…</div>
            )}
            {selectedResult && context.status === "error" && (
              <div style={{ color: "var(--error, #c44)" }}>
                Couldn't load context — {context.error}.
              </div>
            )}
            {selectedResult && context.status === "ready" && serverId && (
              <div>
                {context.messages.map((m) => (
                  <Message
                    key={m.id}
                    message={m}
                    memberNames={memberNames}
                    grouped={false}
                    serverId={serverId}
                    highlighted={m.id === selectedResult.id}
                    onReply={() => {}}
                  />
                ))}
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}

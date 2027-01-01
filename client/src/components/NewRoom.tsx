import { useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useActiveServer } from "../context/ServerContext";
import Dialog from "./Dialog";
import Icon from "./Icon";

/** What an encrypted channel and a normal one mean, where somebody chooses between them (decided 2026-08-28: the difference has to be clear there). */
export function ChannelClass({ encrypted }: { encrypted: boolean }) {
  return (
    <div className="channel-class-explainer" style={{ marginBottom: 8 }}>
      {encrypted ? (
        <>
          <strong>Encrypted channel — only the people in it can read the messages.</strong>
          <br />
          <span className="channel-class-who">
            Messages are scrambled on your device and only unscrambled on the devices of
            the people in this channel. <strong>Whoever runs this server cannot read
            them</strong>, even with full access to the machine — and neither can a relay
            or anyone watching the network.
          </span>
          <br />
          <span className="channel-class-cost">
            The cost: polls, reactions, threads, bots, link previews and server-side
            search do not work here, because those all need the server to read messages.
          </span>
        </>
      ) : (
        <>
          <strong>Normal channel — the person running this server can read the messages.</strong>
          <br />
          <span className="channel-class-who">
            Messages are protected in transit and stored on your own server rather than a
            company&apos;s, and a relay never sees their contents — but they are stored
            unscrambled, so <strong>whoever administers this server can read them</strong>.
            On your own server that is you; on someone else&apos;s, it is them.
          </span>
          <br />
          <span className="channel-class-cost">
            In exchange, everything works: polls, reactions, threads, bots, link previews
            and search.
          </span>
        </>
      )}
    </div>
  );
}

const KINDS = [
  { kind: "Text", icon: "channel", name: "Text", what: "Write messages and send pictures." },
  { kind: "Voice", icon: "voice-channel", name: "Voice", what: "Talk, and share your camera or screen." },
  { kind: "Forum", icon: "message", name: "Forum", what: "Posts with a title, each with its own answers." },
  { kind: "Announcement", icon: "news", name: "Announcements", what: "News for everybody." },
] as const;

export interface NewRoomAt { what: "channel" | "category"; categoryId: number | null }

/** Makes a channel or a category from the channel list, where it was clicked. The server settings can do the same. */
export default function NewRoom({ serverId, at, onClose }: { serverId: string; at: NewRoomAt; onClose: () => void }) {
  const server = useActiveServer(), log = server?.logServerId ?? null;
  const category = at.what === "channel" ? server?.categories.find((c) => c.id === at.categoryId) : undefined;
  const [name, setName] = useState(""), [kind, setKind] = useState<(typeof KINDS)[number]["kind"]>("Text"), [encrypted, setEncrypted] = useState(false);
  const [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null);
  const sealed = encrypted && kind === "Text" && !!log, called = name.trim();

  async function make() {
    if (!called || busy) return;
    setBusy(true); setError(null);
    try {
      if (at.what === "category") await api.createCategory(serverId, called);
      else if (sealed) await api.createE2eeChannel(serverId, log!, called);
      else if (kind === "Forum") await api.createForum(serverId, called, category?.id);
      else await api.createChannel(serverId, called, kind, category?.id);
      onClose();
    } catch (e) { setError(String(e)); setBusy(false); }
  }

  return (
    <Dialog title={at.what === "category" ? "New category" : category ? `New channel in ${category.name}` : "New channel"} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); void make(); }}>
        {at.what === "channel" && (
          <div className="room-kinds" role="radiogroup" aria-label="Kind of channel">
            {KINDS.map((k) => (
              <label key={k.kind} className={`room-kind${kind === k.kind ? " on" : ""}`}>
                <input type="radio" name="room-kind" checked={kind === k.kind} onChange={() => setKind(k.kind)} />
                <Icon name={k.icon} />
                <span><strong>{k.name}</strong><span className="room-what">{k.what}</span></span>
              </label>
            ))}
          </div>
        )}
        <input className="connect-input room-name" autoFocus aria-label={at.what === "category" ? "Name of the category" : "Name of the channel"} placeholder={at.what === "category" ? "For example: Games" : "For example: movie-night"} value={name} onChange={(e) => setName(e.target.value)} />
        {at.what === "category" && <p className="settings-help">A category is a heading that keeps channels together.</p>}
        {at.what === "channel" && kind === "Text" && log && (
          <>
            <label className="room-sealed"><input type="checkbox" checked={encrypted} onChange={(e) => setEncrypted(e.target.checked)} /><span>Encrypted</span></label>
            <ChannelClass encrypted={encrypted} />
            {sealed && category && <p className="settings-help" role="status">Encrypted channels cannot be in a category yet, so it will stand at the top.</p>}
          </>
        )}
        {error && <div className="error-text" role="alert">{error}</div>}
        <div className="room-buttons">
          <button type="button" className="connect-btn" onClick={onClose}>Cancel</button>
          <button type="submit" className="connect-btn" disabled={!called || busy}>{busy ? "Making it..." : "Create"}</button>
        </div>
      </form>
    </Dialog>
  );
}

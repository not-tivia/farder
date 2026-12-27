import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import * as api from "../lib/tauri-bridge";
import { directMediaKind } from "../lib/autoplay";
import { useProxiedMedia } from "../hooks/useProxiedMedia";
import { useReplySender } from "../hooks/useReplySender";
import { MAX_REPLY_CHARS, type ReplyTarget } from "../lib/quickReply";

// The view rendered inside the detached, always-on-top "notify" window (see
// src-tauri/src/notify_popup.rs). It shows the ACTIVE THEME's look, holds the
// text only in memory, and fetches nothing: the only input is the local
// `notify:push` event the Rust side emits.

interface Card {
  id: number;
  title: string;
  body: string;
  /** A direct video/image link to preview (only sent for a trusted sender). */
  mediaUrl: string | null;
  /** Where a typed reply goes; absent when replying is not allowed for this card. */
  reply: ReplyTarget | null;
  /** From a chat service's website: a click opens that window (at this saved person), not Farder's. */
  web: { service: string; person: string | null } | null;
}

// Most cards on screen: 4 plain ones, but 3 when any carries a media preview, so
// the stack stays inside notify_popup::MAX_HEIGHT.
const MAX_PLAIN = 4;
const MAX_WITH_MEDIA = 3;
const SHOW_MS = 6000;

let nextId = 1;

export default function NotifyPopup() {
  const [cards, setCards] = useState<Card[]>([]);
  const timers = useRef<Map<number, number>>(new Map());
  const stackRef = useRef<HTMLDivElement>(null);
  // The card whose reply box is open. While one is open its card must not
  // time out from under the person's fingers.
  const [replyingId, setReplyingId] = useState<number | null>(null);
  const replyingRef = useRef<number | null>(null);
  replyingRef.current = replyingId;

  function remove(id: number) {
    const t = timers.current.get(id);
    if (t !== undefined) window.clearTimeout(t);
    timers.current.delete(id);
    setCards((cs) => cs.filter((c) => c.id !== id));
  }

  function arm(id: number) {
    const old = timers.current.get(id);
    if (old !== undefined) window.clearTimeout(old);
    timers.current.set(id, window.setTimeout(() => {
      if (replyingRef.current === id) return; // being replied to: stays until done
      remove(id);
    }, SHOW_MS));
  }

  /** Close the reply box and give keyboard focus back (the pop-up never keeps it). */
  function endReply(id: number, rearm: boolean) {
    setReplyingId((cur) => (cur === id ? null : cur));
    api.notifyFocus(false).catch(() => {});
    if (rearm) arm(id);
  }

  // Receive pushes. A fresh theme fetch per push keeps the pop-up in step with
  // a theme change made while the app is running.
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let cancelled = false;
    listen<{ title: string; body: string; media_url?: string | null; reply?: ReplyTarget | null; web?: { service: string; person: string | null } | null }>("notify:push", async (e) => {
      try {
        const { id: themeId, css } = await api.getActiveTheme();
        const style = document.getElementById("active-theme");
        if (style && document.documentElement.dataset.theme !== themeId) {
          style.textContent = css;
          document.documentElement.dataset.theme = themeId;
        }
      } catch { /* keep the current look */ }
      const card: Card = { id: nextId++, title: e.payload.title, body: e.payload.body, mediaUrl: e.payload.media_url ?? null, reply: e.payload.reply ?? null, web: e.payload.web ?? null };
      setCards((cs) => {
        const next = [...cs, card];
        // Drop the oldest beyond the cap so the window never outgrows itself.
        const limit = next.some((x) => x.mediaUrl) ? MAX_WITH_MEDIA : MAX_PLAIN;
        while (next.length > limit) {
          const dropped = next.shift()!;
          const t = timers.current.get(dropped.id);
          if (t !== undefined) window.clearTimeout(t);
          timers.current.delete(dropped.id);
        }
        return next;
      });
      arm(card.id);
    }).then((u) => {
      if (cancelled) u();
      else unlisten = u;
    });
    return () => {
      cancelled = true;
      unlisten?.();
      timers.current.forEach((t) => window.clearTimeout(t));
      timers.current.clear();
    };
  }, []);

  // Size/show/hide the native window to fit what is on screen. The HEIGHT is
  // measured, not computed: a card with a video in it is taller than one without,
  // and the video's own size is only known once it has loaded.
  useEffect(() => {
    if (cards.length === 0) { api.notifyLayout(0, 0).catch(() => {}); return; }
    const el = stackRef.current;
    // The natural height of the stack (not clipped to the window), rounded up.
    const report = () => api.notifyLayout(cards.length, el ? Math.ceil(el.getBoundingClientRect().height) : 0).catch(() => {});
    report();
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(report);
    ro.observe(el);
    return () => ro.disconnect();
  }, [cards.length]);

  return (
    <div className="notify-popup-stack" ref={stackRef} style={{ flexShrink: 0 }}>
      {cards.map((c) => (
        <div
          key={c.id}
          className="notify-popup-card"
          // Never let a card shrink below its content: the page is as tall as the window
          // (height: 100%), the card has overflow: hidden, so without this the cards were
          // squashed to their minimum height and the bottom (Reply button, long text) was cut off.
          style={{ flexShrink: 0 }}
          role="status"
          onMouseEnter={() => {
            const t = timers.current.get(c.id);
            if (t !== undefined) window.clearTimeout(t); // reading it: hold it
          }}
          onMouseLeave={() => { if (replyingId !== c.id) arm(c.id); }}
          onClick={() => {
            (c.web ? api.openWebChat(c.web.service, c.web.person) : api.notifyActivate(c.reply, c.title)).catch((e) => console.warn("[notify] could not open it:", e));
            remove(c.id);
          }}
        >
          <div className="notify-popup-row">
            <div className="notify-popup-text">
              <div className="notify-popup-title">{c.title}</div>
              <div className="notify-popup-body">{c.body}</div>
            </div>
            <button
              className="notify-popup-close"
              aria-label="Dismiss"
              onClick={(e) => {
                e.stopPropagation();
                remove(c.id);
              }}
            >
              ×
            </button>
          </div>
          {c.mediaUrl && <PopupMedia url={c.mediaUrl} />}
          {c.reply && replyingId !== c.id && (
            <button
              className="notify-popup-reply-btn"
              onClick={(e) => {
                e.stopPropagation();
                const t = timers.current.get(c.id);
                if (t !== undefined) window.clearTimeout(t);
                setReplyingId(c.id);
                // The window is unfocusable until now: make it focusable, then focus it.
                api.notifyFocus(true).catch(() => {});
              }}
            >
              Reply
            </button>
          )}
          {c.reply && replyingId === c.id && (
            <ReplyBox
              target={c.reply}
              onSent={() => { endReply(c.id, false); remove(c.id); }}
              onCancel={() => endReply(c.id, true)}
            />
          )}
        </div>
      ))}
    </div>
  );
}

/**
 * A muted, looping preview of a direct video/image link. Only ever mounted for a
 * sender the person trusts (decided before the notification is raised). It goes
 * through the same relay-proxied path as media in chat, so the link's host never
 * sees the viewer's address, and it renders nothing at all if anything fails.
 */
function PopupMedia({ url }: { url: string }) {
  // A direct media link is fetched straight through the relay's media proxy (which
  // only serves allowlisted media hosts). It used to be sent to the PAGE preview
  // lookup first, which answers "Unavailable" for every direct media link, so the
  // preview could never appear at all.
  const kind = directMediaKind(url);
  const blob = useProxiedMedia(kind ? url : null, !!kind);
  if (!kind || !blob) return null;
  const isVideo = kind === "video";
  return isVideo
    ? <video className="notify-popup-media" src={blob} autoPlay muted loop playsInline />
    : <img className="notify-popup-media" src={blob} alt="" />;
}

/**
 * One-line reply box. Sending goes through `useReplySender`, which only ASKS the
 * main window to send (it checks the request first).
 */
function ReplyBox({ target, onSent, onCancel }: { target: ReplyTarget; onSent: () => void; onCancel: () => void }) {
  const [text, setText] = useState("");
  const { state, error, send } = useReplySender(onSent);

  return (
    <div className="notify-popup-reply" onClick={(e) => e.stopPropagation()}>
      <input
        className="notify-popup-reply-input"
        autoFocus
        maxLength={MAX_REPLY_CHARS}
        value={text}
        disabled={state === "sending" || state === "sent"}
        placeholder="Reply... (Enter to send, Esc to cancel)"
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") { e.preventDefault(); void send(target, text.trim()); }
          else if (e.key === "Escape") { e.preventDefault(); onCancel(); }
        }}
        onBlur={() => { if (state !== "sending" && state !== "sent") onCancel(); }}
      />
      {state === "sending" && <div className="notify-popup-reply-status">Sending...</div>}
      {state === "sent" && <div className="notify-popup-reply-status">Sent</div>}
      {state === "error" && <div className="notify-popup-reply-status notify-popup-reply-error">{error}</div>}
    </div>
  );
}

import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import * as api from "../lib/tauri-bridge";
import { directMediaKind } from "../lib/autoplay";
import { useProxiedMedia } from "../hooks/useProxiedMedia";
import { useReplySender } from "../hooks/useReplySender";
import { PopupStack, type Card } from "../lib/popupStack";
import { MAX_REPLY_CHARS, type ReplyTarget } from "../lib/quickReply";

// The view rendered inside the detached, always-on-top "notify" window (see
// src-tauri/src/notify_popup.rs). It shows the ACTIVE THEME's look, holds the
// text only in memory, and fetches nothing: the only input is the local
// `notify:push` event the Rust side emits.

// Cards with a picture or video are tall: fewer of them, so the pile stays inside notify_popup::MAX_HEIGHT.
const MOST_WITH_MEDIA = 3;

export default function NotifyPopup() {
  const stack = useRef(new PopupStack());
  const [cards, setCards] = useState<Card[]>([]);
  const timers = useRef<Map<number, number>>(new Map());
  const stackRef = useRef<HTMLDivElement>(null);
  // The sample card is up, to be dragged to where pop-ups should appear.
  const [placing, setPlacing] = useState(false);
  // The card whose reply box is open. While one is open its card must not
  // time out from under the person's fingers.
  const [replyingId, setReplyingId] = useState<number | null>(null);
  const replyingRef = useRef<number | null>(null);
  replyingRef.current = replyingId;
  const hovered = useRef<number | null>(null);
  /** Where the mouse was seen last, on the screen. */
  const mouse = useRef("");

  function disarm(id: number) {
    const t = timers.current.get(id);
    if (t !== undefined) window.clearTimeout(t);
    timers.current.delete(id);
  }

  function remove(id: number, rest = false) {
    disarm(id);
    if (hovered.current === id) hovered.current = null;
    stack.current.remove(id, Date.now(), rest);
    setCards(stack.current.cards);
  }

  function arm(id: number) {
    disarm(id);
    timers.current.set(id, window.setTimeout(() => {
      if (replyingRef.current === id) return; // answered: stays until done
      if (hovered.current === id) { keepReading(id); return; }
      remove(id);
    }, stack.current.left(id, Date.now())));
  }

  /**
   * Read under the mouse: it stays. Only a mouse that MOVES over the card counts. One that was lying there when the card
   * appeared (in a game, or after a click on the card before) would keep it on the screen for ever. After half a minute
   * without a movement it goes too.
   */
  function reading(id: number, at: string) {
    if (at === mouse.current) return;
    mouse.current = at;
    hovered.current = id;
    keepReading(id);
  }

  function keepReading(id: number) {
    disarm(id);
    timers.current.set(id, window.setTimeout(() => { if (replyingRef.current !== id) remove(id); }, 30_000));
  }

  /** Close the reply box and give keyboard focus back (the pop-up never keeps it). */
  function endReply(id: number, rearm: boolean) {
    setReplyingId((cur) => (cur === id ? null : cur));
    replyingRef.current = null;
    api.notifyFocus(false).catch(() => {});
    if (rearm) arm(id);
  }

  // A fresh theme fetch per push keeps the pop-up in step with a theme change made while the app is running.
  async function dress() {
    try {
      const { id: themeId, css } = await api.getActiveTheme();
      const style = document.getElementById("active-theme");
      if (style && document.documentElement.dataset.theme !== themeId) {
        style.textContent = css;
        document.documentElement.dataset.theme = themeId;
      }
    } catch { /* keep the current look */ }
  }

  useEffect(() => {
    const offs = [
      listen<{ title: string; body: string; media_url?: string | null; reply?: ReplyTarget | null; web?: Card["web"]; small?: boolean; most?: number }>("notify:push", async (e) => {
        await dress();
        const p = e.payload;
        const most = p.media_url ? Math.min(p.most ?? 2, MOST_WITH_MEDIA) : p.most ?? 2;
        const card = stack.current.push({ title: p.title, body: p.body, mediaUrl: p.media_url ?? null, reply: p.reply ?? null, web: p.web ?? null, small: !!p.small }, Date.now(), most, replyingRef.current ?? hovered.current);
        setCards(stack.current.cards);
        for (const id of [...timers.current.keys()]) if (!stack.current.cards.some((c) => c.id === id)) disarm(id);
        if (card) arm(card.id);
      }),
      listen("notify:place", async () => {
        await dress();
        await api.notifyPlace(true, false).catch((e) => console.warn("[notify] place:", e));
        setPlacing(true);
      }),
    ];
    const running = timers.current;
    return () => {
      offs.forEach((o) => void o.then((off) => off()));
      running.forEach((t) => window.clearTimeout(t));
      running.clear();
    };
  }, []);

  function placed(save: boolean) {
    api.notifyPlace(false, save).catch((e) => console.warn("[notify] place:", e)).finally(() => setPlacing(false));
  }

  // Size/show/hide the native window to fit what is on screen. The HEIGHT is
  // measured, not computed: a card with a video in it is taller than one without,
  // and the video's own size is only known once it has loaded.
  const count = placing ? 1 : cards.length;
  const small = !placing && cards.some((c) => c.small);
  useEffect(() => {
    if (count === 0) { api.notifyLayout(0, 0).catch(() => {}); return; }
    const el = stackRef.current;
    // The natural height of the stack (not clipped to the window), rounded up.
    const report = () => api.notifyLayout(count, el ? Math.ceil(el.getBoundingClientRect().height) : 0).catch(() => {});
    report();
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(report);
    ro.observe(el);
    // A game may come to the front while a card is up: from then on clicks must go through it.
    const again = placing ? undefined : window.setInterval(report, 1000);
    return () => { ro.disconnect(); window.clearInterval(again); };
  }, [count, placing, small]);

  if (placing) return (
    <div className="notify-popup-stack" ref={stackRef} style={{ flexShrink: 0 }}>
      <div className="notify-popup-card notify-popup-sample" onMouseDown={(e) => {
        if (e.button === 0 && !(e.target as HTMLElement).closest("button")) void getCurrentWindow().startDragging();
      }}>
        <div className="notify-popup-text">
          <div className="notify-popup-title">Drag me where you want pop-ups</div>
          <div className="notify-popup-body">On any of your screens. More than one pile up from here.</div>
        </div>
        <div className="notify-popup-sample-row">
          <button className="notify-popup-reply-btn" onClick={() => placed(true)}>Put them here</button>
          <button className="notify-popup-reply-btn" onClick={() => placed(false)}>Cancel</button>
        </div>
      </div>
    </div>
  );

  return (
    <div className="notify-popup-stack" ref={stackRef} style={{ flexShrink: 0 }}>
      {cards.map((c) => (
        <div
          key={c.id}
          className={`notify-popup-card${c.small ? " is-small" : ""}`}
          // Never let a card shrink below its content: the page is as tall as the window
          // (height: 100%), the card has overflow: hidden, so without this the cards were
          // squashed to their minimum height and the bottom (Reply button, long text) was cut off.
          style={{ flexShrink: 0 }}
          role="status"
          onMouseEnter={(e) => { mouse.current = `${e.screenX},${e.screenY}`; }}
          onMouseMove={(e) => reading(c.id, `${e.screenX},${e.screenY}`)}
          onMouseLeave={() => { hovered.current = null; if (replyingId !== c.id) arm(c.id); }}
          onClick={() => {
            (c.web ? api.openWebChat(c.web.service, c.web.person) : api.notifyActivate(c.reply, c.title)).catch((e) => console.warn("[notify] could not open it:", e));
            remove(c.id);
          }}
        >
          <div className="notify-popup-row">
            <div className="notify-popup-text">
              <div className="notify-popup-title">{c.title}</div>
              {c.body && <div className="notify-popup-body">{c.body}</div>}
            </div>
            {c.count > 1 && <span className="buddy-unread notify-popup-count" title={`${c.count} messages`}>{c.count > 99 ? "99+" : c.count}</span>}
            {!c.small && <button
              className="notify-popup-close"
              aria-label="Dismiss"
              onClick={(e) => {
                e.stopPropagation();
                if (replyingId === c.id) endReply(c.id, false);
                remove(c.id, true); // closed by hand: this conversation leaves them alone for a while
              }}
            >
              ×
            </button>}
          </div>
          {c.mediaUrl && <PopupMedia url={c.mediaUrl} />}
          {c.reply && replyingId !== c.id && (
            <button
              className="notify-popup-reply-btn"
              onClick={(e) => {
                e.stopPropagation();
                disarm(c.id);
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

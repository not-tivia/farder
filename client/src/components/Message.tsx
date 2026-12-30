import { splitReplies, wordsOf } from "../lib/replies";
import { peerOf, sendLocked } from "../lib/privateChat";
import { useState, useEffect, useMemo, useRef } from "react";
import Icon from "./Icon";
import { useDensity } from "../hooks/useDensity";
import { foldsRepeatedAuthors, shortClock } from "../lib/density";
import type { MessageInfo, AttachmentInfo, SealedDecryptEntry, SealedAttachmentRef } from "../lib/types";
import { knownNames } from "../lib/knownNames";
import { publicKeyToString, isDeletedUser, memberDisplayName, isSealedBeforeJoined } from "../lib/types";
import { deleteWithUndo } from "../lib/deleteMessage";
import * as api from "../lib/tauri-bridge";
import { toast } from "../lib/toast";
import { forwardOf, unmark } from "../lib/forward";
import { showForward } from "./ForwardDialog";
import * as bookApi from "../lib/book/client";
import type { BookItem } from "../lib/book/types";
import { useApp, useActiveServer } from "../context/ServerContext";
import ReactionPicker from "./ReactionPicker";
import UserProfilePopup from "./UserProfilePopup";
import MemberContextMenu from "./MemberContextMenu";
import RenderedMessageContent from "./RenderedMessageContent";
import ReportMessageDialog from "./ReportMessageDialog";
import TimedOutBadge from "./TimedOutBadge";
import { getActorPermissions, isModerator, hasPermission, PERMISSIONS } from "../lib/permissions";
import { renderUnicodeEmoji } from "../lib/unicodeEmoji";
import { TranslatedRow } from "./TranslatedRow";
import BigPicture from "./BigPicture";
import { SpoilerFiles } from "./Spoiler";
import { plainWords } from "../lib/format";
import { coversFiles, hideSpoilers, pictureWords, withoutFilesMark } from "../lib/spoiler";
import { TranslationDownloadDialog } from "./TranslationDownloadDialog";
import { translateMessage, subscribe as subscribeTranslation, dismiss as dismissTranslation } from "../lib/translation/store";
import { getTranslationSettings } from "../lib/translation/api";
import InviteEmbed from "./InviteEmbed";
import { invitesIn, isWholeInvite, parseInviteLink, splitAtInvites } from "../lib/invite";
import LinkEmbed from "./LinkEmbed";
import { detectEmbedUrls } from "../lib/linkEmbed";
import PollWidget from "./PollWidget";
import CardWidget from "./CardWidget";
import GiveawayWidget from "./GiveawayWidget";
import EventWidget from "./EventWidget";
import LinkedWidgetCard from "./LinkedWidgetCard";
import type { WidgetLink } from "./LinkedWidgetCard";
import MemberAvatar, { hueOf } from "./MemberAvatar";
import { useDataSaver } from "../context/DataSaverContext";
import { imageIsGated, needsDownloadConsent } from "../lib/dataSaver";
import { useClickAnchoredPosition } from "../lib/useClickAnchoredPosition";
import { displayGarble } from "../lib/garble";
import { attachLimiter } from "../lib/audioLimiter";
import { menuItem, pressable } from "../lib/pressable";
import { useEscape } from "../hooks/useEscape";

// Shareable widget links: farder://widget/(poll|giveaway|event)/<channel_id>/<widget_id>.
// They share the farder:// scheme, so `invitesIn` / `splitAtInvites` already
// match and tokenize them — every invite-side consumer must exclude the
// farder://widget/ prefix first (isInviteLink, the invite-embeds IIFE) or a
// widget link would render as a bogus invite pill / garbage join card.
const WIDGET_LINK_REGEX = /farder:\/\/widget\/(poll|giveaway|event)\/(\d+)\/(\d+)/gi;

interface MessageProps {
  message: MessageInfo;
  memberNames: Record<string, string>;
  grouped?: boolean;
  serverId: string;
  highlighted?: boolean;
  onReply?: (message: MessageInfo) => void;
  /** While a reply is being written: answer this one too, or (`replyPicked`) not any more. */
  onReplyAlso?: (message: MessageInfo) => void;
  replyPicked?: boolean;
  /** The terminal decrypt result for this sealed row (decrypted plaintext or
   *  the undecryptable marker). Absent = decrypt not yet run (T5 placeholder). */
  sealedDecrypt?: SealedDecryptEntry;
}

function formatTimestamp(ts: number): string {
  try {
    const date = new Date(ts * 1000);
    const now = new Date();
    const isToday = date.toDateString() === now.toDateString();
    const yesterday = new Date(now);
    yesterday.setDate(yesterday.getDate() - 1);
    const isYesterday = date.toDateString() === yesterday.toDateString();

    const time = date.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });

    if (isToday) return `Today at ${time}`;
    if (isYesterday) return `Yesterday at ${time}`;
    return `${date.toLocaleDateString([], { month: "short", day: "numeric", year: "numeric" })} at ${time}`;
  } catch {
    return String(ts);
  }
}

function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

// Module-level cache: file_id → data URL
const imageCache = new Map<number, string>();

/// Sealed opens, cached by (blob, key) — the SANITIZED name and the SNIFFED type
/// alongside the bytes.
///
/// Caching the data URL alone would be a trap: re-rendering from the cache has
/// to show the same name the policy produced, and the only other name available
/// here is the sender's raw claim. Putting them in one entry makes it impossible
/// to reuse the bytes while forgetting what the policy said about them.
const sealedOpenCache = new Map<string, { dataUrl: string; fileName: string; mimeType: string }>();

// Module-level cache for own public key
let cachedOwnPk: string | null = null;

// Module-level cache for own display name
let cachedOwnDisplayName: string | null = null;

// Module-level cache for book index
let cachedBookIndex: BookItem[] = [];
let bookIndexLoadPromise: Promise<void> | null = null;
function loadBookIndex(): Promise<void> {
  if (!bookIndexLoadPromise) {
    bookIndexLoadPromise = bookApi.bookListItems()
      .then((items) => { cachedBookIndex = items; })
      .catch(() => {});
  }
  return bookIndexLoadPromise;
}

/** Prefix test: is this token in the widget-link namespace (even if malformed)?
 *  Used to keep widget links out of the invite pipeline. */
function isWidgetSchemeLink(s: string): boolean {
  return /^farder:\/\/widget\//i.test(s);
}

/** Anchored, non-global full-token tester (a shared /g regex is stateful). */
function isWidgetLink(s: string): boolean {
  return /^farder:\/\/widget\/(poll|giveaway|event)\/\d+\/\d+$/i.test(s);
}

/** Parse a widget link; null when malformed or either id overflows a safe
 *  integer. The channel id is display/consistency data only — never sent to
 *  the server. */
function parseWidgetLink(link: string): WidgetLink | null {
  const m = /^farder:\/\/widget\/(poll|giveaway|event)\/(\d+)\/(\d+)$/i.exec(link);
  if (!m) return null;
  const channelId = Number(m[2]);
  const widgetId = Number(m[3]);
  if (!Number.isSafeInteger(channelId) || !Number.isSafeInteger(widgetId)) return null;
  return { kind: m[1].toLowerCase() as "poll" | "giveaway" | "event", channelId, widgetId };
}

/** Pill label for a widget-link token (already validated by isWidgetLink). */
function widgetPillLabel(seg: string) {
  if (/^farder:\/\/widget\/poll\//i.test(seg)) return <><Icon name="poll" /> Poll link</>;
  if (/^farder:\/\/widget\/event\//i.test(seg)) return <><Icon name="calendar" slot="event" /> Event link</>;
  return <><Icon name="gift" slot="giveaway" /> Giveaway link</>;
}

/** Prefix test: is this token in the channel-link namespace (even if
 *  malformed)? Used to keep channel links out of the invite pipeline — the
 *  reminder DM's link-back rides the same farder:// scheme. */
function isChannelSchemeLink(s: string): boolean {
  return /^farder:\/\/channel\//i.test(s);
}

/** Anchored full-token tester for farder://channel/<id>. */
function isChannelLink(s: string): boolean {
  return /^farder:\/\/channel\/\d+$/i.test(s);
}

/** Channel id from a channel link; null when malformed or the id overflows a
 *  safe integer. */
function parseChannelLink(s: string): number | null {
  const m = /^farder:\/\/channel\/(\d+)$/i.exec(s);
  if (!m) return null;
  const id = Number(m[1]);
  return Number.isSafeInteger(id) ? id : null;
}

function isInviteLink(s: string): boolean {
  // farder://widget/... and farder://channel/... are never invites — both match
  // the farder:// alternative, so they must be excluded here or a
  // reminder DM / widget link renders a bogus join card.
  if (isWidgetSchemeLink(s) || isChannelSchemeLink(s)) return false;
  return isWholeInvite(s);
}

function copyInviteLink(link: string) {
  navigator.clipboard?.writeText(link).then(
    () => toast.success("Invite link copied"),
    () => {},
  );
}

function copyWidgetLink(link: string) {
  navigator.clipboard?.writeText(link).then(
    () => toast.success("Widget link copied"),
    () => {},
  );
}

function renderMentions(text: string, memberNames: Record<string, string>, ownDisplayName: string | null) {
  const parts = text.split(/(@\w+)/g);
  return parts.map((part, i) => {
    if (part.startsWith("@")) {
      const name = part.slice(1);
      const isMention =
        name === "everyone" ||
        Object.values(memberNames).some((n) => n.toLowerCase() === name.toLowerCase());
      const isSelfMention =
        ownDisplayName != null && name.toLowerCase() === ownDisplayName.toLowerCase();
      if (isMention) {
        return (
          <span key={i} className={`mention${isSelfMention ? " mention-self" : ""}`}>
            {part}
          </span>
        );
      }
    }
    return <span key={i}>{part}</span>;
  });
}

function renderContent(
  text: string,
  memberNames: Record<string, string>,
  ownDisplayName: string | null,
  channelNames: Record<number, string>,
  onSelectChannel: (channelId: number) => void,
) {
  // Farder invite URLs display as a compact pill (the invite card below the
  // message carries the details); clicking the pill copies the full link.
  // The underlying message content is untouched — only the display changes.
  const segments = splitAtInvites(text);
  return segments.map((seg, si) => {
    // Widget check FIRST: widget links match the invite split's farder://
    // alternative, so they arrive here as tokens too.
    if (seg && isWidgetLink(seg)) {
      return (
        <span
          key={`wpill-${si}`}
          className="widget-link-pill" {...pressable}
          title={seg}
          onClick={(e) => {
            e.stopPropagation();
            copyWidgetLink(seg);
          }}
        >
          {widgetPillLabel(seg)}
        </span>
      );
    }
    // Channel links (the reminder DM's link-back) also match the invite split's
    // farder:// alternative — handle them BEFORE the invite branch.
    if (seg && isChannelLink(seg)) {
      const cid = parseChannelLink(seg);
      if (cid != null) {
        const name = channelNames[cid];
        return (
          <span
            key={`cpill-${si}`}
            className="widget-link-pill" {...pressable}
            title={seg}
            onClick={(e) => {
              e.stopPropagation();
              onSelectChannel(cid);
            }}
          >
            {name ? `Go to #${name}` : "Open channel"}
          </span>
        );
      }
    }
    if (seg && isInviteLink(seg)) {
      return (
        <span
          key={`pill-${si}`}
          className="invite-link-pill" {...pressable}
          title={seg}
          onClick={(e) => {
            e.stopPropagation();
            copyInviteLink(seg);
          }}
        >
          {"Server invite"}
        </span>
      );
    }
    return <span key={`seg-${si}`}>{renderMentions(seg, memberNames, ownDisplayName)}</span>;
  });
}

/** Also of somebody who left. */
function nameOf(pk: string, serverId: string, memberNames: Record<string, string>): string | null {
  const name = memberNames[pk] ?? knownNames(serverId)[pk];
  return name != null ? memberDisplayName(name) : null;
}

export default function Message({ message, memberNames, grouped: groupedProp = false, serverId, highlighted = false, onReply, onReplyAlso, replyPicked, sealedDecrypt }: MessageProps) {
  // The dense layouts show the name on every line instead of folding repeats.
  const density = useDensity();
  const grouped = groupedProp && foldsRepeatedAuthors(density);
  const { dispatch } = useApp();
  const activeServer = useActiveServer();
  const [showPicker, setShowPicker] = useState(false);
  const [pickerAt, setPickerAt] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
  const [reacting, setReacting] = useState(false);
  const [profilePopup, setProfilePopup] = useState<{ x: number; y: number } | null>(null);
  const [ownPk, setOwnPk] = useState(cachedOwnPk);
  const [ownDisplayName, setOwnDisplayName] = useState(cachedOwnDisplayName);
  const [bookIndex, setBookIndex] = useState<BookItem[]>(cachedBookIndex);
  const [contextMenu, setContextMenu] = useState<{ x: number; y: number } | null>(null);
  useEscape(!!contextMenu, () => setContextMenu(null));
  const [memberMenu, setMemberMenu] = useState<{ x: number; y: number } | null>(null);
  const [editing, setEditing] = useState(false);
  // Widget fallback signal: when the widget's data can't be fetched (deleted/
  // unknown), the card degrades to its plain-text content.
  const [widgetUnavailable, setWidgetUnavailable] = useState(false);
  const contextMenuRef = useRef<HTMLDivElement | null>(null);
  const contextMenuPos = useClickAnchoredPosition(contextMenuRef, contextMenu ?? { x: 0, y: 0 }, { anchor: "auto" });
  const [editContent, setEditContent] = useState("");

  const [pendingDownload, setPendingDownload] = useState<{
    pair: { src: string; trg: string };
    resolve: () => void;
    reject: (reason: unknown) => void;
    inProgress: boolean;
  } | null>(null);

  const [translationSettings, setTranslationSettings] = useState<{
    enabled: boolean;
    default_target: string;
    user_language_overrides: Record<string, string>;
  } | null>(null);

  useEffect(() => {
    if (!cachedOwnPk) {
      api.getPublicKey().then((pk) => { cachedOwnPk = pk; setOwnPk(pk); });
    }
    if (!cachedOwnDisplayName) {
      api.getDisplayName().then((name) => { cachedOwnDisplayName = name; setOwnDisplayName(name); });
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    loadBookIndex().then(() => {
      if (!cancelled) setBookIndex(cachedBookIndex);
    });
    return () => { cancelled = true; };
  }, []);

  useEffect(() => {
    getTranslationSettings().then((s) =>
      setTranslationSettings({
        enabled: s.enabled,
        default_target: s.default_target,
        user_language_overrides: s.user_language_overrides,
      })
    );
  }, []);

  const deleted = isDeletedUser(message.author);
  const pkStr = publicKeyToString(message.author);
  const displayName = message.author_name_override
    ? message.author_name_override
    : deleted
      ? "Deleted User"
      : nameOf(pkStr, serverId, memberNames) ?? pkStr.slice(0, 16) + "…";
  const color = deleted ? "#999" : `color-mix(in srgb, hsl(${hueOf(displayName || "?")} 80% 50%) 40%, var(--xp-text-normal, #1b1b1b))`;
  const member = deleted ? null : (activeServer?.members.find((m) => publicKeyToString(m.public_key) === pkStr) ?? null);
  const roles = activeServer?.roles ?? [];

  // Auto-translate: when this message's author has a per-user language
  // override set (different from the target), fire translateMessage on mount.
  // The store's idempotency guard prevents re-translation on re-renders.
  useEffect(() => {
    if (!translationSettings?.enabled || !serverId) return;
    const override = translationSettings.user_language_overrides[pkStr];
    if (!override || override === translationSettings.default_target) return;
    translateMessage({
      messageId: String(message.id),
      content: hideSpoilers(wordsOf(message.content)),
      defaultTarget: translationSettings.default_target,
      authorPublicKeyHex: pkStr,
      confirmDownload: async (pair) =>
        new Promise<void>((resolve, reject) => {
          setPendingDownload({ pair, resolve, reject, inProgress: false });
        }),
    });
  }, [translationSettings, pkStr, message.id, message.content, serverId]);

  const isOwnMessage = ownPk === pkStr;

  const [reporting, setReporting] = useState(false);

  // Computed BEFORE the action list, which needs MANAGE_MESSAGES for the pin
  // entry. (It used to sit below; nothing above it depends on the actions.)
  const { bits: viewerBits } = ownPk
    ? getActorPermissions(activeServer?.members ?? [], roles, ownPk, activeServer?.ownerPublicKey ?? null)
    : { bits: 0n };
  const showModBadges = isModerator(viewerBits);
  const canTakeDown = hasPermission(viewerBits, PERMISSIONS.KICK_MEMBERS);
  const canManageMessages = hasPermission(viewerBits, PERMISSIONS.MANAGE_MESSAGES);
  const logServerId = activeServer?.logServerId ?? null;

  // The server refuses a thread in a direct message, in an encrypted channel and inside another thread.
  const canHaveThread = !message.is_e2ee && activeServer?.threadChannelId == null
    && !activeServer?.dms.some((d) => d.channel.id === message.channel_id);

  const forward = forwardOf(serverId, message, isOwnMessage, sealedDecrypt, !!activeServer?.dms.some((d) => d.channel.id === message.channel_id));

  // Build the list of message actions mirroring the context menu (same conditions),
  // so AttachmentDisplay can append them to the merged image right-click menu.
  // NOTE: these are intentionally plain onClick callbacks, not async -- the async
  // bodies are handled inside the callbacks via void/catch patterns matching above.
  const inDm = !!activeServer?.dms.some((d) => d.channel.id === message.channel_id);
  const canHide = !message.is_e2ee && !message.widget;
  const messageActions: { label: string; onClick: () => void }[] = [
    ...(onReply ? [{ label: "Reply", onClick: () => { if (onReply) onReply(message); } }] : []),
    ...(onReplyAlso ? [{ label: replyPicked ? "Do not reply to this" : "Reply to this too", onClick: () => onReplyAlso(message) }] : []),
    ...(forward ? [{ label: "Forward", onClick: () => showForward({ forward }) }] : []),
    ...(isOwnMessage ? [{ label: "Edit Message", onClick: () => { setEditing(true); setEditContent(wordsOf(message.content)); } }] : []),
    { label: "Copy Text", onClick: () => { navigator.clipboard.writeText(wordsOf(message.content)); } },
    ...(translationSettings?.enabled ? [{
      label: "Translate",
      onClick: () => {
        if (!translationSettings) return;
        void translateMessage({
          messageId: String(message.id),
          content: hideSpoilers(wordsOf(message.content)),
          defaultTarget: translationSettings.default_target,
          authorPublicKeyHex: pkStr,
          confirmDownload: async (pair) =>
            new Promise<void>((resolve, reject) => {
              setPendingDownload({ pair, resolve, reject, inProgress: false });
            }),
        });
      },
    }] : []),
    ...(!message.thread_id && canHaveThread ? [{
      label: "Create Thread",
      onClick: () => {
        void api.createThread(serverId, message.id).catch((e) => { toast.error(`Couldn't create thread: ${e}`); });
      },
    }] : []),
    ...(!isOwnMessage ? [{
      label: "Report Message",
      onClick: () => setReporting(true),
    }] : []),
    ...(hasPermission(viewerBits, PERMISSIONS.PIN_MESSAGES) ? [{
      label: message.pinned ? "Unpin Message" : "Pin Message",
      onClick: () => {
        // The state comes back as a broadcast, so both this client and everyone
        // else learn about it the same way -- no optimistic flip to undo.
        //
        // Called directly in each branch rather than through a variable holding
        // the function: `reachability_audit.py` reported both commands as
        // unreachable when it was `const call = ... ; call(...)`, and a person
        // grepping for `pinMessage(` would have missed it too.
        if (message.pinned) {
          void api.unpinMessage(serverId, message.id).catch((e) => {
            toast.error(`Couldn't unpin the message: ${e}`);
          });
        } else {
          void api.pinMessage(serverId, message.id).catch((e) => {
            toast.error(`Couldn't pin the message: ${e}`);
          });
        }
      },
    }] : []),
    ...(canManageMessages && !isOwnMessage && canHide ? [{
      label: "Hide Message",
      onClick: () => {
        api.setMessageHidden(serverId, message.id, true)
          .then(() => toast.success("Hidden. You find it in the server settings, under Reports."))
          .catch((e) => { toast.error(`Couldn't hide the message: ${e}`); });
      },
    }] : []),
    ...(isOwnMessage || (canManageMessages && !inDm) ? [{
      label: "Delete Message",
      onClick: () => {
        // Log-sourced messages need a tombstone EVENT, or the next server
        // start re-derives them from the still-stored event and the message
        // comes back. `deleteMessageAnywhere` picks the right path.
        void deleteWithUndo({
          serverId,
          logServerId: activeServer?.logServerId ?? null,
          channelId: message.channel_id,
          messageId: message.id,
          eventHash: message.event_hash ?? null,
          ownMessage: isOwnMessage,
        }, canHide);
      },
    }] : []),
  ];

  // Channel names for the farder://channel/<id> pill (the reminder DM's
  // link-back). An id we don't know renders the generic "Open channel".
  const channels = activeServer?.channels;
  const channelNames = useMemo(() => {
    const map: Record<number, string> = {};
    for (const c of channels ?? []) map[c.id] = c.name;
    return map;
  }, [channels]);

  // Server-written widget marker ({"type":"poll","id":7}); treated as untrusted:
  // try/catch parse, id must be a number. Unknown types fall back to plain content.
  const parsedWidget = useMemo((): { type: string; id: number } | null => {
    if (!message.widget) return null;
    try {
      const p = JSON.parse(message.widget);
      if (p && typeof p.type === "string" && typeof p.id === "number") {
        return { type: p.type, id: p.id };
      }
    } catch {
      // malformed widget JSON → plain content
    }
    return null;
  }, [message.widget]);

  // Widget dispatch: known types render an interactive card IN PLACE OF the
  // .message-content text body (the content string is the old-client fallback).
  const widgetNode = (() => {
    if (!parsedWidget || deleted || widgetUnavailable) return null;
    switch (parsedWidget.type) {
      case "card":
        return <CardWidget serverId={serverId} cardId={parsedWidget.id} onUnavailable={() => setWidgetUnavailable(true)} />;
      case "poll":
        return (
          <PollWidget
            serverId={serverId}
            pollId={parsedWidget.id}
            onUnavailable={() => setWidgetUnavailable(true)}
          />
        );
      case "giveaway":
        return (
          <GiveawayWidget
            serverId={serverId}
            giveawayId={parsedWidget.id}
            onUnavailable={() => setWidgetUnavailable(true)}
          />
        );
      case "event":
        return (
          <EventWidget
            serverId={serverId}
            eventId={parsedWidget.id}
            onUnavailable={() => setWidgetUnavailable(true)}
          />
        );
      default:
        return null;
    }
  })();
  // Keep the editor reachable: editing always shows the plain-content branch.
  const showWidget = widgetNode !== null && !editing;

  // Sealed E2EE row (content is empty; ciphertext rides in `sealed`).
  const isSealedRow = message.is_e2ee === true && message.sealed != null && message.content === "";
  // Decrypted plaintext comes from the per-message cache (D4), never the row:
  // the row keeps `content === ""` so the sealed shape stays canonical.
  const decryptedContent = sealedDecrypt?.kind === "decrypted" ? sealedDecrypt.content : null;
  // Distinct fail-closed state: the ciphertext was opened once and could not
  // be verified (tampered / wrong group / no keys). Full styling in T11; the
  // data distinction lives here.
  const undecryptable = isSealedRow && sealedDecrypt?.kind === "undecryptable";
  // No decrypt result yet -> the 4b-1 placeholder (T5).
  const isSealed = isSealedRow && sealedDecrypt === undefined;

  // A translation outlives the message it came from: it is decrypted text in a
  // module-level map keyed by message id, and nothing was dropping it. So a DM
  // that went back to being sealed on reopen kept its plaintext on screen, in
  // the translation row, underneath the words "Encrypted message". Drop it the
  // moment the row stops being readable — from the STORE, not just the view,
  // because the leak is the memory, not the markup.
  useEffect(() => {
    if (deleted || isSealed || undecryptable) {
      dismissTranslation(String(message.id));
    }
  }, [deleted, isSealed, undecryptable, message.id]);

  // Sealed attachments (sub-6). The envelope's refs pair with the row's
  // attachment records POSITIONALLY: the sender builds the caps and the envelope
  // arrays from one list, in order, and the server materializes caps in that same
  // order. A count disagreement means a cap was quarantined (or the envelope is
  // malformed), and there is then no honest way to say which key belongs to which
  // blob — so nothing is offered rather than the wrong file. A mis-pairing that
  // slipped through would still fail closed at the AEAD, which is the backstop,
  // not the plan.
  const sealedRefs = sealedDecrypt?.kind === "decrypted" ? sealedDecrypt.attachments ?? [] : [];
  const sealedAttachmentsPair = isSealedRow && sealedRefs.length === message.attachments.length;
  const showSealedAttachments = sealedAttachmentsPair && sealedRefs.length > 0;
  const sealedAttachmentsUnpairable = isSealedRow && sealedRefs.length > 0 && !sealedAttachmentsPair;

  // Strip image URLs from message text when there are image attachments
  const { also, text: displayContent } = splitReplies(deleted
    ? message.content
    : decryptedContent !== null
      ? decryptedContent
      : message.attachments.length > 0
        ? message.content.replace(/https?:\/\/[^\s]+\.(?:png|jpg|jpeg|gif|webp)(?:\?[^\s|]*)?/gi, "").trim()
        : message.content);

  // Speech garbling: when a garble rule covered this author as the message was
  // accepted, other people's copy is DRAWN garbled (the stored words are never
  // changed). The author always sees their own words, with a note. The seed is
  // the event hash so every viewer, and every re-render, draws the same thing.
  const garbleMark = !deleted && message.garble ? message.garble : null;
  const shownContent = garbleMark && !isOwnMessage
    ? displayGarble(displayContent, garbleMark, message.event_hash ?? `m${message.id}`)
    : displayContent;
  const forwardedWords = unmark(shownContent);
  // From the words as they came: garbled ones may have lost the mark, and that must not uncover the pictures.
  const filesCovered = coversFiles(displayContent);
  // What a picture shows stands on the picture, not under the words. Also from the words as they came. Without a picture it stays a line.
  const hasPicture = sealedRefs.some((r) => r.mimeType.startsWith("image/")) || message.attachments.some((a) => (a.key?.mimeType ?? a.mime_type).startsWith("image/"));
  const shows = hasPicture ? pictureWords(withoutFilesMark(displayContent)).shows : null;
  // What the previews below may know of the words.
  const openContent = hideSpoilers(wordsOf(message.content));

  async function handleReactionClick(emoji: string, alreadyMe: boolean, fileId?: number) {
    if (reacting) return;
    setReacting(true);
    try {
      if (alreadyMe) {
        await api.removeReaction(serverId, message.id, emoji, fileId);
      } else {
        await api.addReaction(serverId, message.id, emoji, fileId);
      }
    } catch (e) {
      toast.error(`Reaction failed: ${e}`);
    } finally {
      setReacting(false);
    }
  }

  async function handlePickerSelect(emoji: string) {
    if (reacting) return;
    setShowPicker(false);
    setReacting(true);
    try {
      await api.addReaction(serverId, message.id, emoji);
    } catch (e) {
      toast.error(`Reaction failed: ${e}`);
    } finally {
      setReacting(false);
    }
  }

  async function handlePickerBookSelect(item: BookItem) {
    if (reacting) return;
    setShowPicker(false);
    setReacting(true);
    try {
      const fileId = await bookApi.bookGetFileForServer(serverId, item.id);
      await api.addReaction(serverId, message.id, ":custom:", fileId);
    } catch (e) {
      console.error("[reaction:book] failed:", e);
    } finally {
      setReacting(false);
    }
  }

  function handleThreadClick() {
    if (message.thread_id !== null) {
      dispatch({ type: "VIEW_THREAD", serverId, payload: message.thread_id });
    }
  }

  async function handleSaveEdit() {
    if (!editContent.trim()) return;
    try {
      const dm = activeServer?.dms.find((d) => d.channel.id === message.channel_id), text = splitReplies(message.content).head + editContent.trim();
      // A private message leaves this computer locked, the changed one too.
      const save = (words: string) => api.editMessage(serverId, message.id, words);
      await (dm ? sendLocked(serverId, peerOf(dm), text, message.attachments.flatMap((a) => a.key ?? []), save) : save(text));
      setEditing(false); // only close the editor once the edit actually saved
    } catch (e) {
      toast.error(`Couldn't save edit: ${e}`);
    }
  }

  return (
    <div
      id={`msg-${message.id}`}
      className={`message${grouped ? " grouped" : ""}${highlighted ? " search-highlight" : ""}`}
      tabIndex={-1}
      onContextMenu={(e) => {
        e.preventDefault();
        if (!deleted) setContextMenu({ x: e.clientX, y: e.clientY });
      }}
    >
      {grouped && (
        <span className="grouped-timestamp">
          {new Date(message.timestamp * 1000).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}
        </span>
      )}
      {!grouped && (
        <div className="message-header">
          <MemberAvatar
            className="message-avatar"
            serverId={serverId}
            publicKey={member ? pkStr : undefined}
            profileHash={member?.profile_hash}
            name={displayName || "?"}
          />
          <span
            className="message-author"
            style={{ color, cursor: member ? "pointer" : undefined }}
            onClick={member ? (e) => setProfilePopup({ x: e.clientX, y: e.clientY }) : undefined}
            onContextMenu={member ? (e) => {
              e.preventDefault();
              e.stopPropagation();
              setMemberMenu({ x: e.clientX, y: e.clientY });
            } : undefined}
          >
            {displayName}
          </span>
          {message.author_name_override && (
            <span className="message-webhook-badge">{message.author_badge ?? "WEBHOOK"}</span>
          )}
          {!message.author_name_override && member?.program && <span className="message-webhook-badge" title="A program runs this account">BOT</span>}
          {showModBadges && member && (
            <TimedOutBadge untilMs={member.timeout_until} reason={member.timeout_reason} />
          )}
          <span className="message-timestamp">{density === "irc" ? shortClock(message.timestamp) : formatTimestamp(message.timestamp)}</span>
          {message.edited_at && <span className="message-edited">(edited)</span>}
          {/* `pinned` has always been on the row and never shown. Reusing
              `.message-edited` keeps it styled in every theme; a new class with
              no CSS would render raw. */}
          {message.pinned && (
            <span className="message-edited" title="Pinned message"><Icon name="pin" /> pinned</span>
          )}
        </div>
      )}
      {profilePopup && member && (
        <UserProfilePopup
          member={member}
          roles={roles}
          position={profilePopup}
          onClose={() => setProfilePopup(null)}
          isSelf={ownPk === pkStr}
          serverId={serverId}
        />
      )}
      {memberMenu && member && (
        <MemberContextMenu
          target={member}
          serverId={serverId}
          position={memberMenu}
          ownPk={ownPk}
          onClose={() => setMemberMenu(null)}
        />
      )}
      {(message.reply_to || also.length > 0) && !deleted && [...(message.reply_to ? [message.reply_to] : []), ...also].map((answered) => {
        // Who and what this answers, and a click to jump to it (it used to say only
        // "Replying to a message"). The target may not be loaded (older history).
        const target = activeServer?.messages?.[message.channel_id]?.find((m) => m.id === answered);
        if (!target) return <div key={answered} className="message-reply-context"><Icon name="reply" slot="replying" /> Replying to an earlier message</div>;
        const who = nameOf(publicKeyToString(target.author), serverId, memberNames) ?? "someone";
        const words = target.content ? plainWords(wordsOf(target.content)) || "a picture" : target.sealed ? "an encrypted message" : "an attachment";
        const snippet = words.length > 60 ? words.slice(0, 60) + "..." : words;
        return (
          <div
            key={answered}
            className="message-reply-context"
            role="button"
            tabIndex={0}
            style={{ cursor: "pointer" }}
            title="Show the message this answers"
            onClick={() => { if (serverId) dispatch({ type: "HIGHLIGHT_MESSAGE", serverId, payload: { messageId: target.id } }); }}
            onKeyDown={(e) => { if ((e.key === "Enter" || e.key === " ") && serverId) { e.preventDefault(); dispatch({ type: "HIGHLIGHT_MESSAGE", serverId, payload: { messageId: target.id } }); } }}
          >
            <Icon name="reply" slot="replying" /> Replying to <strong>{who}</strong>: {snippet}
          </div>
        );
      })}
      {/* Attachment-only messages (voice notes, captionless images) have empty
          content — the body must still render so the attachments do. */}
      {(deleted || isSealed || undecryptable || displayContent || message.attachments.length > 0) && !showWidget && (
        <div className={`message-content${deleted ? " deleted-content" : ""}${isSealed || undecryptable ? " sealed-content" : ""}${undecryptable && !isSealedBeforeJoined(sealedDecrypt) ? " sealed-undecryptable" : ""}`}>
          {deleted ? (
            <em>This message has been deleted.</em>
          ) : isSealed ? (
            <em title="Encrypted message — awaiting decryption"><Icon name="lock" /> Encrypted message</em>
          ) : undecryptable ? (
            isSealedBeforeJoined(sealedDecrypt) ? (
              <em title={sealedDecrypt?.kind === "undecryptable" ? sealedDecrypt.reason : undefined}><Icon name="lock" /> Sent before you could read this channel</em>
            ) : (
              <em title={sealedDecrypt?.kind === "undecryptable" ? sealedDecrypt.reason : undefined}><Icon name="lock" /> Encrypted message — couldn't decrypt</em>
            )
          ) : editing ? (
            <div className="message-edit-area">
              <textarea
                className="message-edit-input"
                value={editContent}
                onChange={(e) => setEditContent(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); handleSaveEdit(); }
                  if (e.key === "Escape") setEditing(false);
                }}
                autoFocus
              />
              <div style={{ display: "flex", gap: 4, fontSize: 10 }}>
                <span style={{ cursor: "pointer", color: "var(--xp-link)" }} onClick={handleSaveEdit}>save</span>
                <span style={{ cursor: "pointer", color: "var(--xp-text-muted)" }} onClick={() => setEditing(false)}>cancel</span>
              </div>
            </div>
          ) : (
            <>
            {forwardedWords !== null && <div className="forwarded"><Icon name="right" />Forwarded</div>}
            <RenderedMessageContent
              text={shows === null ? withoutFilesMark(forwardedWords ?? shownContent) : pictureWords(withoutFilesMark(forwardedWords ?? shownContent)).text}
              // A sealed row's blobs are ciphertext under a neutral name: the
              // plaintext renderer would show "attachment.bin" and try to
              // download bytes it cannot read. They render below instead.
              attachments={isSealedRow ? [] : message.attachments}
              bookIndex={bookIndex}
              serverId={serverId}
              renderTextSegment={(t) => renderContent(
                t,
                memberNames,
                ownDisplayName,
                channelNames,
                (cid) => dispatch({ type: "SELECT_CHANNEL", serverId, payload: cid }),
              )}
              renderRemainingAttachments={(remaining) =>
                remaining.length > 0 ? (
                  <SpoilerFiles covered={filesCovered && !isOwnMessage} count={remaining.length}><div className="message-attachments">
                    {remaining.map((att) => (
                      <AttachmentDisplay
                        key={att.id}
                        attachment={att}
                        messageContent={message.content}
                        shows={shows}
                        serverId={serverId}
                        messageActions={messageActions}
                        logServerId={logServerId}
                        isOwnMessage={isOwnMessage}
                        canTakeDown={canTakeDown}
                      />
                    ))}
                  </div></SpoilerFiles>
                ) : null
              }
            />
            </>
          )}

          {garbleMark && !editing && (
            <div
              style={{ fontSize: 10, color: "var(--xp-text-muted)", marginTop: 2 }}
              title={garbleMark.moderation ? "A moderator set this" : "They agreed to this"}
            >
              {isOwnMessage
                ? (garbleMark.moderation
                    ? "Others see this garbled (set by a moderator)."
                    : "Others see this garbled (as you agreed).")
                : (garbleMark.moderation ? "garbled by a moderator" : "garbled (they agreed to this)")}
            </div>
          )}
          {/* A message grouped under the one before has no header, which is where "(edited)" and the pin
              marker live: without this a pinned or edited follow-up line showed neither. */}
          {grouped && !editing && (message.edited_at || message.pinned) && (
            <div style={{ marginTop: 1 }}>
              {message.edited_at && <span className="message-edited">(edited)</span>}
              {message.pinned && <span className="message-edited" title="Pinned message"><Icon name="pin" /> pinned</span>}
            </div>
          )}

          {reporting && (
        <ReportMessageDialog
          serverId={serverId}
          channelId={message.channel_id}
          messageId={message.id}
          eventHash={message.event_hash ?? null}
          // What THIS client can read: the decrypted text for a sealed row, the
          // plain content otherwise, and null when we cannot read it either —
          // in which case there is honestly nothing to attach.
          readableText={
            isSealedRow
              ? (sealedDecrypt?.kind === "decrypted" ? sealedDecrypt.content : null)
              : message.content
          }
          encrypted={isSealedRow}
          onClose={() => setReporting(false)}
        />
      )}

      {showSealedAttachments && (
            <SpoilerFiles covered={filesCovered && !isOwnMessage} count={message.attachments.length}><div className="message-attachments">
              {message.attachments.map((att, i) => (
                <SealedAttachmentDisplay
                  key={att.id}
                  serverId={serverId}
                  attachment={att}
                  sealedRef={sealedRefs[i]}
                  shows={shows}
                />
              ))}
            </div></SpoilerFiles>
          )}
          {sealedAttachmentsUnpairable && (
            <div className="error-text">
              <Icon name="lock" /> This message has a file, but its keys do not line up with what the server
              stored — it cannot be opened safely.
            </div>
          )}
        </div>
      )}

      {showWidget && widgetNode}

      {!deleted && (() => {
        const rawMatches = invitesIn(openContent);
        const seen = new Set<string>();
        const embeds: string[] = [];
        for (const m of rawMatches) {
          if (embeds.length >= 3) break;
          // Widget and channel links match the farder:// alternative
          // — keep them out of parseInviteLink (they'd misparse into a garbage
          // join card).
          if (isWidgetSchemeLink(m) || isChannelSchemeLink(m)) continue;
          const parsed = parseInviteLink(m);
          if (!parsed.address) continue;
          if (seen.has(parsed.address)) continue;
          seen.add(parsed.address);
          embeds.push(m);
        }
        return embeds.length > 0 ? (
          <div className="invite-embeds">
            {embeds.map((m, i) => <InviteEmbed key={i} link={m} />)}
          </div>
        ) : null;
      })()}

      {!deleted && (() => {
        // Linked widget cards: same dedupe + cap-3 discipline as invite embeds.
        const rawMatches = openContent.match(WIDGET_LINK_REGEX) ?? [];
        const seen = new Set<string>();
        const links: WidgetLink[] = [];
        for (const m of rawMatches) {
          if (links.length >= 3) break;
          const parsed = parseWidgetLink(m);
          if (!parsed) continue;
          const key = `${parsed.kind}/${parsed.channelId}/${parsed.widgetId}`;
          if (seen.has(key)) continue;
          seen.add(key);
          links.push(parsed);
        }
        return links.length > 0 ? (
          <div className="linked-widget-embeds">
            {links.map((l) => (
              <LinkedWidgetCard
                key={`${l.kind}/${l.channelId}/${l.widgetId}`}
                serverId={serverId}
                link={l}
                messageChannelId={message.channel_id}
              />
            ))}
          </div>
        ) : null;
      })()}

      {!deleted && (() => {
        const urls = detectEmbedUrls(openContent);
        return urls.length > 0 ? (
          <div className="link-embeds">
            {urls.map((u, i) => <LinkEmbed key={i} url={u} authorPk={pkStr} />)}
          </div>
        ) : null;
      })()}

      {/* Gated on the row being READABLE. A translation is the decrypted text
          in another language: showing it next to "Encrypted message" (or a
          deleted one) displays exactly the content the row is saying it cannot
          show. The effect above drops it from the store too — hiding it in the
          view while the plaintext sits in memory is not a fix. */}
      {!deleted && !isSealed && !undecryptable && (
      <TranslatedRow
        messageId={String(message.id)}
        content={openContent}
        defaultTarget={translationSettings?.default_target ?? "en"}
        authorPublicKeyHex={pkStr}
        confirmDownload={async (pair) =>
          new Promise<void>((resolve, reject) => {
            setPendingDownload({ pair, resolve, reject, inProgress: false });
          })
        }
      />
      )}

      <div className={`reaction-bar${message.reactions.length === 0 ? " hover-only" : ""}`}>
        {message.reactions.map((r) => (
          <ReactionBadge
            key={`${r.emoji}-${r.file_id ?? "u"}`}
            serverId={serverId}
            reaction={r}
            onClick={() => handleReactionClick(r.emoji, r.me, r.file_id)}
          />
        ))}
        <div style={{ position: "relative" }}>
          <button
            className="reaction-add-btn"
            onClick={(e) => { setPickerAt({ x: e.clientX, y: e.clientY }); setShowPicker((p) => !p); }}
            title="Add reaction"
          >
            +
          </button>
          {showPicker && (
            <ReactionPicker
              onSelect={handlePickerSelect}
              onSelectBookItem={handlePickerBookSelect}
              at={pickerAt}
              onClose={() => setShowPicker(false)}
            />
          )}
        </div>
      </div>

      {message.thread_id !== null && (
        <div className="thread-link" {...pressable} onClick={handleThreadClick}>
          &gt; {message.thread_message_count > 0 ? `${message.thread_message_count} replies` : "View thread"}
        </div>
      )}

      {contextMenu && (
        <>
          <div style={{ position: "fixed", inset: 0, zIndex: 999 }} onClick={() => setContextMenu(null)} />
          <div ref={contextMenuRef} className="context-menu" role="menu" style={contextMenuPos}>
            {/* The ONE list of message actions (also used by the attachment menu). This menu used to be a
                hand-made copy that lacked Pin and Report, so neither could be reached from a right-click. */}
            {messageActions.map((action) => (
              <div
                key={action.label}
                className={`context-menu-item${action.label === "Delete Message" ? " delete" : ""}`} {...menuItem}
                onClick={() => { setContextMenu(null); action.onClick(); }}
              >{action.label}</div>
            ))}
          </div>
        </>
      )}
      {pendingDownload && (
        <TranslationDownloadDialog
          pair={pendingDownload.pair}
          inProgress={pendingDownload.inProgress}
          onCancel={() => {
            pendingDownload.reject(new Error("user cancelled"));
            setPendingDownload(null);
            // Clear the translation row too — the user explicitly opted out,
            // so a lingering "Translation failed: user cancelled" error is wrong.
            dismissTranslation(String(message.id));
          }}
          onConfirm={() => {
            setPendingDownload((prev) => (prev ? { ...prev, inProgress: true } : null));
            pendingDownload.resolve();
          }}
        />
      )}
      {pendingDownload && pendingDownload.inProgress && (
        <DismissDialogWhenDone
          messageId={String(message.id)}
          onDone={() => setPendingDownload(null)}
        />
      )}
    </div>
  );
}

function DismissDialogWhenDone({ messageId, onDone }: { messageId: string; onDone: () => void }) {
  useEffect(() => {
    let active = true;
    const unsub = subscribeTranslation((m) => {
      if (!active) return;
      const s = m.get(messageId);
      if (s && (s.kind === "translating" || s.kind === "done" || s.kind === "error")) {
        onDone();
      }
    });
    return () => { active = false; unsub(); };
  }, [messageId, onDone]);
  return null;
}

/** One attachment of a SEALED message.
 *
 *  Everything this renders comes back from `download_sealed_file`, which opens
 *  the blob, sanitizes the sender's claimed name, sniffs the bytes against the
 *  claimed type and only then hands anything over. Nothing here renders the
 *  sender's claims directly — the name shown is the SANITIZED one, and a file
 *  that fails the policy renders its reason instead of the file.
 *
 *  Why images auto-open and other types need a click: a non-inline type is
 *  WRITTEN TO DISK by the backend (to Downloads). Opening a picture on sight is
 *  what a chat client does; writing a stranger's file to disk on sight is not.
 *  A claimed image whose bytes are something else never reaches that branch —
 *  the sniff refuses it first. */
function SealedAttachmentDisplay({
  serverId,
  attachment,
  sealedRef,
  shows,
}: {
  serverId: string;
  attachment: AttachmentInfo;
  sealedRef: SealedAttachmentRef;
  /** What a picture shows, in words. */
  shows: string | null;
}) {
  type State =
    | { kind: "idle" }
    | { kind: "loading" }
    | { kind: "opened"; dataUrl: string | null; fileName: string; mimeType: string; savedPath: string | null }
    | { kind: "refused"; reason: string };

  const [state, setState] = useState<State>({ kind: "idle" });
  const { settings: ds } = useDataSaver();
  const cacheKey = `${attachment.file_id}:${sealedRef.keyHex}`;
  const [big, setBig] = useState(false);
  // The CLAIM, used only to decide whether opening is safe to do unprompted.
  const claimsInlineMedia =
    sealedRef.mimeType.startsWith("image/") || sealedRef.mimeType.startsWith("audio/");
  // Data Saver applies here exactly as it does to a plaintext attachment. The
  // size is the CIPHERTEXT's (a few bytes over the real one) and it is the only
  // size anyone knows before opening — which is the right basis anyway, since
  // that is what actually comes over the connection.
  // The ceiling applies to sealed files too, on the CIPHERTEXT size — which is
  // the only size anyone knows before opening, and is what actually crosses the
  // connection.
  const tooBigToAutoLoad =
    !sealedOpenCache.has(cacheKey) && needsDownloadConsent(ds, attachment.size);

  const gated =
    tooBigToAutoLoad ||
    (sealedRef.mimeType.startsWith("image/") &&
      !sealedOpenCache.has(cacheKey) &&
      imageIsGated(ds, attachment.size));

  async function open() {
    // Already opened this session: reuse the bytes AND the name the policy
    // produced for them. Re-downloading would cost bandwidth and a second
    // decryption for an identical result.
    const cached = sealedOpenCache.get(cacheKey);
    if (cached) {
      setState({ kind: "opened", ...cached, savedPath: null });
      return;
    }
    setState({ kind: "loading" });
    try {
      const r = await api.downloadSealedFile(
        serverId,
        attachment.file_id,
        sealedRef.keyHex,
        sealedRef.fileName,
        sealedRef.mimeType,
      );
      if (r.kind === "refused") {
        setState({ kind: "refused", reason: r.reason });
        return;
      }
      if (r.data_url) {
        // Only inline media is cached: a non-inline open WROTE a file, and
        // replaying that from cache would hide the second write.
        sealedOpenCache.set(cacheKey, {
          dataUrl: r.data_url,
          fileName: r.file_name,
          mimeType: r.mime_type,
        });
      }
      setState({
        kind: "opened",
        dataUrl: r.data_url,
        fileName: r.file_name,
        mimeType: r.mime_type,
        savedPath: r.saved_path,
      });
    } catch (e) {
      setState({ kind: "refused", reason: String(e) });
    }
  }

  useEffect(() => {
    if (claimsInlineMedia && !gated) void open();
    // One open per (blob, key): re-running would re-download and, for a
    // non-inline type, re-write the file.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [attachment.file_id, sealedRef.keyHex, gated]);

  if (state.kind === "loading") {
    return <div className="attachment-loading"><Icon name="lock" /> Opening encrypted file...</div>;
  }
  if (state.kind === "refused") {
    return <div className="error-text"><Icon name="lock" /> {state.reason}</div>;
  }
  if (state.kind === "idle") {
    return (
      <div className="attachment-item">
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <button className="link-embed-chip" onClick={() => void open()}>
            <span className="ico-word"><Icon name="lock" />{tooBigToAutoLoad
              ? `Accept and download (${formatSize(attachment.size)})`
              : gated
                ? `Load encrypted image (${formatSize(attachment.size)})`
                : `Open encrypted file (${formatSize(attachment.size)})`}</span>
          </button>
          {gated && shows && <div className="picture-shows">{shows}</div>}
          {tooBigToAutoLoad && (
            <div style={{ fontSize: 11, color: "var(--xp-text-muted)" }}>
              Nothing has been downloaded yet.
            </div>
          )}
        </div>
      </div>
    );
  }

  if (state.dataUrl && state.mimeType.startsWith("audio/")) {
    return (
      <div className="attachment-audio">
        <audio controls src={state.dataUrl} ref={attachLimiter} />
        <div className="attachment-name"><Icon name="lock" /> {state.fileName}</div>
      </div>
    );
  }
  if (state.dataUrl) {
    return (
      <div className="attachment-image">
        <img src={state.dataUrl} alt={shows ?? state.fileName} title={shows ?? "See it big"} style={{ cursor: "zoom-in" }} onClick={() => setBig(true)} />
        {big && <BigPicture src={state.dataUrl} name={state.fileName} shows={shows} onClose={() => setBig(false)} />}
        <div className="attachment-name"><Icon name="lock" /> {state.fileName}</div>
      </div>
    );
  }
  return (
    <div className="attachment-item">
      <div className="attachment-name">
        <Icon name="lock" /> {state.fileName}
        {state.savedPath ? ` — saved to ${state.savedPath}` : ""}
      </div>
    </div>
  );
}

function AttachmentDisplay({
  attachment,
  messageContent,
  shows,
  serverId,
  messageActions,
  logServerId,
  isOwnMessage,
  canTakeDown,
}: {
  attachment: AttachmentInfo;
  messageContent: string;
  /** What a picture shows, in words. */
  shows: string | null;
  serverId: string;
  messageActions?: { label: string; onClick: () => void }[];
  logServerId: string | null;
  isOwnMessage: boolean;
  canTakeDown: boolean;
}) {
  const [imageUrl, setImageUrl] = useState<string | null>(null);
  const [refused, setRefused] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [downloading, setDownloading] = useState(false);
  const [big, setBig] = useState(false);
  const [menu, setMenu] = useState<{ x: number; y: number; isRightClick: boolean } | null>(null);
  const attachMenuRef = useRef<HTMLDivElement | null>(null);
  useEscape(!!menu, () => setMenu(null));
  const attachMenuPos = useClickAnchoredPosition(attachMenuRef, menu ?? { x: 0, y: 0 }, { anchor: "auto" });
  const isImage = attachment.mime_type.startsWith("image/");
  const isAudio = attachment.mime_type.startsWith("audio/");
  const { settings: ds } = useDataSaver();
  const [userLoaded, setUserLoaded] = useState(false);
  // Two different gates, and they are not the same idea.
  //
  //  - `imageIsGated` is Data Saver: a preference, images only, opt-in.
  //  - `needsDownloadConsent` is the ceiling: ANY file over it, for everyone,
  //    Data Saver or not. Someone dropping a 2 GB clip into a channel should
  //    not start spending the bandwidth of everyone who scrolls past it.
  const tooBigToAutoLoad =
    !userLoaded &&
    !imageCache.has(attachment.file_id) &&
    needsDownloadConsent(ds, attachment.size);

  const gated =
    tooBigToAutoLoad ||
    (isImage &&
      !userLoaded &&
      !imageCache.has(attachment.file_id) &&
      imageIsGated(ds, attachment.size));

  useEffect(() => {
    if (!isImage && !isAudio) return;
    if (gated) return;
    const cached = imageCache.get(attachment.file_id);
    if (cached) {
      setImageUrl(cached);
      return;
    }
    setLoading(true);
    api.openAttachment(serverId, attachment).then((r) => {
      if (r.data_url) {
        imageCache.set(attachment.file_id, r.data_url);
        setImageUrl(r.data_url);
      }
    }).catch((e) => { if (attachment.key) setRefused(e instanceof Error ? e.message : String(e)); }).finally(() => setLoading(false));
  }, [attachment.file_id, isImage, isAudio, serverId, gated]);

  async function handleSaveToBook() {
    const defaultName = (attachment.name ?? "").replace(/\.[^.]+$/, "");
    const name = window.prompt(`Save "${attachment.name ?? "image"}" to your book. Name it:`, defaultName);
    if (!name) return;
    try {
      await bookApi.bookSaveFromUrl(serverId, attachment.file_id, name, attachment.key);
    } catch (e) {
      console.error("[book:save-from-chat] failed:", e);
    }
    setMenu(null);
  }

  async function handleSave() {
    setDownloading(true);
    try {
      const result = await api.openAttachment(serverId, attachment);
      if (result.saved_path) toast.success(`Saved to ${result.saved_path}`);
    } catch (e) {
      toast.error(`Download failed: ${e}`);
    } finally {
      setDownloading(false);
      setMenu(null);
    }
  }

  function handleCopyLink() {
    const urlMatch = messageContent.match(/https?:\/\/[^\s]+/);
    if (urlMatch) navigator.clipboard.writeText(urlMatch[0]);
    setMenu(null);
  }

  if (refused) return <div className="error-text"><Icon name="lock" /> {refused}</div>;
  if (attachment.redacted_by_moderator != null) {
    const who = attachment.redacted_by_moderator ? "a moderator" : "the uploader";
    return (
      <div className="attachment-item">
        <Icon name="block" />
        <span>Removed by {who}</span>
      </div>
    );
  }

  if (tooBigToAutoLoad) {
    // Any type, any settings. The size is the whole message: it is what the
    // person is being asked to spend.
    return (
      <div className="attachment-item">
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <div className="attachment-name">
            <span className="ico-word"><Icon name="download" />{attachment.name} &mdash; {formatSize(attachment.size)}</span>
          </div>
          <div>
            <button className="link-embed-chip" onClick={() => setUserLoaded(true)}>
              Accept and download
            </button>
          </div>
          <div style={{ fontSize: 11, color: "var(--xp-text-muted)" }}>
            Nothing has been downloaded yet. Change the limit in Settings &rarr;
            Privacy &amp; Data.
          </div>
        </div>
      </div>
    );
  }

  if (isImage && gated) {
    // Reserve the image's real footprint so loading doesn't shift layout,
    // capped to the same 400x300 max the loaded <img> uses.
    const maxW = 400, maxH = 300;
    let w = attachment.width ?? 0;
    let h = attachment.height ?? 0;
    if (w > 0 && h > 0) {
      const scale = Math.min(1, maxW / w, maxH / h);
      w = Math.round(w * scale);
      h = Math.round(h * scale);
    } else {
      w = 200; h = 150;
    }
    return (
      <div
        className="attachment-image"
        style={{ width: w, height: h, display: "flex", alignItems: "center", justifyContent: "center" }}
      >
        <button className="link-embed-chip" onClick={() => setUserLoaded(true)}>
          <Icon name="download" /> Load image ({formatSize(attachment.size)})
        </button>
        {shows && <div className="picture-shows">{shows}</div>}
      </div>
    );
  }

  if ((isImage || isAudio) && loading) {
    return <div className="attachment-loading">Loading {isAudio ? "audio" : "image"}...</div>;
  }

  if (isAudio && imageUrl) {
    return (
      <div className="attachment-audio">
        <audio src={imageUrl} controls ref={attachLimiter} style={{ width: "100%", maxWidth: 300, height: 32 }} />
        <div className="attachment-name">{attachment.name} ({formatSize(attachment.size)})</div>
      </div>
    );
  }

  if (isImage && imageUrl) {
    return (
      <div className="attachment-image">
        <img
          src={imageUrl}
          alt={shows ?? attachment.name}
          title={shows ?? undefined}
          onClick={(e) => setMenu({ x: e.clientX, y: e.clientY, isRightClick: false })}
          onContextMenu={(e) => {
            e.preventDefault();
            e.stopPropagation();
            setMenu({ x: e.clientX, y: e.clientY, isRightClick: true });
          }}
          style={{ cursor: "pointer", maxWidth: "min(400px, 100%)", maxHeight: 300, borderRadius: 3 }}
        />
        <div className="attachment-name">{attachment.name} ({formatSize(attachment.size)})</div>
        {big && <BigPicture src={imageUrl} name={attachment.name} shows={shows} onClose={() => setBig(false)} />}
        {menu && (
          <>
            <div style={{ position: "fixed", inset: 0, zIndex: 999 }} onClick={() => setMenu(null)} />
            <div ref={attachMenuRef} className="context-menu" role="menu" style={attachMenuPos}>
              <div className="context-menu-item" {...menuItem} onClick={() => { setMenu(null); setBig(true); }}>See it big</div>
              <div className="context-menu-item" {...menuItem} onClick={handleCopyLink}>Copy Image Link</div>
              {/* "Favorite" was removed: it wrote to a legacy favorites store
                  nothing in the UI reads anymore — the book replaced it. */}
              <div className="context-menu-item" {...menuItem} onClick={() => { void handleSaveToBook(); }}>Save to book</div>
              {logServerId && attachment.redacted_by_moderator == null && attachment.content_hash && (isOwnMessage || canTakeDown) && (
                <div className="context-menu-item" {...menuItem} onClick={async () => {
                  try { await api.redactAttachment(serverId, logServerId, attachment.content_hash!); }
                  catch (e) { console.error("[attachment:redact]", e); }
                  setMenu(null);
                }}>
                  {isOwnMessage ? "Remove" : "Take down"}
                </div>
              )}
              {menu.isRightClick && messageActions && messageActions.length > 0 && (
                <>
                  <div className="context-menu-divider" />
                  {messageActions.map((action) => (
                    <div
                      key={action.label}
                      className="context-menu-item" {...menuItem}
                      onClick={() => { setMenu(null); action.onClick(); }}
                    >
                      {action.label}
                    </div>
                  ))}
                </>
              )}
            </div>
          </>
        )}
      </div>
    );
  }

  return (
    <div className="attachment-item" onClick={handleSave} style={{ cursor: "pointer" }}>
      <span>[file]</span>
      <span>{attachment.name} ({formatSize(attachment.size)})</span>
      {downloading && <span> downloading...</span>}
    </div>
  );
}

function ReactionBadge({
  serverId,
  reaction,
  onClick,
}: {
  serverId: string;
  reaction: { emoji: string; count: number; me: boolean; file_id?: number };
  onClick: () => void;
}) {
  const [imageUrl, setImageUrl] = useState<string | null>(null);

  useEffect(() => {
    if (reaction.file_id == null) return;
    const fileId = reaction.file_id;
    const cached = imageCache.get(fileId);
    if (cached) {
      setImageUrl(cached);
      return;
    }
    let cancelled = false;
    api.downloadFile(serverId, fileId).then((r) => {
      if (!cancelled && r.data_url) {
        imageCache.set(fileId, r.data_url);
        setImageUrl(r.data_url);
      }
    }).catch(() => {});
    return () => { cancelled = true; };
  }, [reaction.file_id, serverId]);

  return (
    <button
      className={`reaction${reaction.me ? " me" : ""}`}
      onClick={onClick}
      title={`${reaction.emoji === ":custom:" ? "" : reaction.emoji} ${reaction.count}`}
    >
      {reaction.file_id != null ? (
        imageUrl ? (
          <img src={imageUrl} alt="reaction" style={{ width: 18, height: 18, verticalAlign: "middle" }} />
        ) : (
          <span style={{ fontSize: 10 }}>…</span>
        )
      ) : (
        renderUnicodeEmoji(reaction.emoji)
      )}
      <span className="reaction-count">{reaction.count}</span>
    </button>
  );
}

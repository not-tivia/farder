import { toggleAround } from "../lib/format";
import { markFiles, MOST_PICTURE_WORDS, withPictureWords } from "../lib/spoiler";
import { peerOf, refOf, sendLocked } from "../lib/privateChat";
import { useServerText } from "./ServerText";
import Icon from "./Icon";
import MemberAvatar from "./MemberAvatar";
import { editingIcons } from "../lib/iconPictures";
import { useEffect, useState, useRef, KeyboardEvent, type ReactNode } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import * as api from "../lib/tauri-bridge";
import { PHONE } from "../lib/system";
import type { AttachmentCapInput } from "../lib/tauri-bridge";
import * as bookApi from "../lib/book/client";
import * as gifApi from "../lib/gifSearch";
import type { MemberInfo, CommandInfo } from "../lib/types";
import type { BookItem } from "../lib/book/types";
import { publicKeyToString, isE2eeChannel } from "../lib/types";
import { describeE2eeFailure } from "../lib/e2eeStates";
import { useActiveServer, useApp } from "../context/ServerContext";
import SendStickerPicker from "./SendStickerPicker";
import EmojiAutocomplete from "./EmojiAutocomplete";
import VoiceRecorder from "./VoiceRecorder";
import BookBrowser from "./BookBrowser";
import GifPicker from "./GifPicker";
import GifSearchOptIn from "./GifSearchOptIn";
import TimeoutBanner from "./TimeoutBanner";
import NewcomerCheck from "./NewcomerCheck";
import PollBuilderModal from "./PollBuilderModal";
import GiveawayBuilderModal from "./GiveawayBuilderModal";
import EventBuilderModal from "./EventBuilderModal";
import ReminderBuilderModal from "./ReminderBuilderModal";
import { toast } from "../lib/toast";
import { postText } from "../lib/forum";
import { garbleText, makeTransform, MODE_LABELS } from "../lib/garble";
import { GARBLE_CHANGED, getGarble, setGarble } from "../lib/garbleSettings";
import { withReplies } from "../lib/replies";
import { chooseReplyTarget, REPLY_TOO_OLD_NOTE } from "../lib/replyTarget";
import { useGarbleState } from "../hooks/useGarbleState";

interface MessageInputProps {
  channelId: number;
  serverId: string;
  replyTo?: number;
  /** The others it answers (`lib/replies.ts`). */
  replyAlso?: { id: number; name: string }[];
  onSent?: () => void;
  /** A new post in a forum: its title, which goes on a line of its own above the text. */
  title?: string;
}

const SIGNS: [string, string, ReactNode][] = [["**", "Bold (Ctrl+B)", <strong>B</strong>], ["*", "Italic (Ctrl+I)", <i>I</i>], ["__", "Underline (Ctrl+U)", <u>U</u>], ["~~", "Crossed out", <s>S</s>], ["`", "Code", <code>{"</>"}</code>]];
const isPicture = (name: string | null) => !!name && /\.(png|jpe?g|gif|webp)$/i.test(name);

export default function MessageInput({ channelId, serverId, replyTo, replyAlso = [], onSent, title }: MessageInputProps) {
  const [content, setContent] = useState("");
  const [sending, setSending] = useState(false);
  // The sender's own garbler choice; the badge below shows while it is on.
  const [garble, setGarbleView] = useState(getGarble);
  useEffect(() => {
    const onChange = () => setGarbleView(getGarble());
    window.addEventListener(GARBLE_CHANGED, onChange);
    return () => window.removeEventListener(GARBLE_CHANGED, onChange);
  }, []);
  const lastTypingSent = useRef(0);
  const [attachedFileId, setAttachedFileId] = useState<number | null>(null);
  const [attachedFileName, setAttachedFileName] = useState<string | null>(null);
  const [attachedCap, setAttachedCap] = useState<AttachmentCapInput | null>(null);
  /** The sealed upload staged for an E2EE channel (sub-6). Distinct from
   *  `attachedCap`: that one describes a PLAINTEXT blob the server can read,
   *  this one carries the per-file key that never leaves the ciphertext. */
  const [sealedAttachment, setSealedAttachment] = useState<api.SealedUploadOutcome | null>(null);
  const [uploading, setUploading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [showStickerPicker, setShowStickerPicker] = useState(false);
  /** The staged file is covered until somebody clicks it. */
  const [spoiler, setSpoiler] = useState(false);
  /** What the chosen picture shows, for whoever cannot see it. */
  const [shows, setShows] = useState("");
  /** What is selected in the box, to make a spoiler of it. */
  const [picked, setPicked] = useState<[number, number] | null>(null);
  const [showVoiceRecorder, setShowVoiceRecorder] = useState(false);
  const [showBook, setShowBook] = useState(false);
  const [showGifPicker, setShowGifPicker] = useState(false);
  const [showGifOptIn, setShowGifOptIn] = useState(false);
  const [showMentions, setShowMentions] = useState(false);
  const [mentionQuery, setMentionQuery] = useState("");
  const [mentionIndex, setMentionIndex] = useState(0);
  const [bookIndex, setBookIndex] = useState<BookItem[]>([]);
  const [autocompleteQuery, setAutocompleteQuery] = useState<string | null>(null);
  const [autocompletePos, setAutocompletePos] = useState<{ x: number; y: number } | null>(null);
  const [commands, setCommands] = useState<CommandInfo[]>([]);
  const [commandIndex, setCommandIndex] = useState(0);
  // Open builder modal for structured command kinds (poll/giveaway/event/reminder).
  const [builder, setBuilder] = useState<{ kind: "poll" | "giveaway" | "event" | "reminder"; trigger: string } | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const textareaWrapperRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    bookApi.bookListItems().then(setBookIndex).catch(() => {});
  }, []);

  // Again with every "/" that starts a message: nothing tells the app that somebody added, changed or removed one.
  const slashed = content.startsWith("/");
  useEffect(() => {
    let current = true;
    api.listCommands(serverId).then((list) => { if (current) setCommands(list); }).catch(() => {});
    return () => { current = false; };
  }, [serverId, slashed]);

  const activeServer = useActiveServer();
  // Garbling someone ELSE started on me (moderation, or one I agreed to): say so
  // above the box, every time, so it is never a surprise.
  const { state: garbleState, ownPk: garbleOwnPk } = useGarbleState(activeServer?.logServerId ? serverId : null);
  const garbledByOthers = garbleState.rules.filter((r) => r.target === garbleOwnPk);
  const { dispatch } = useApp();
  const [repairing, setRepairing] = useState(false);
  const members = activeServer?.members ?? [];
  const isE2ee = isE2eeChannel(activeServer?.channels.find((c) => c.id === channelId) ?? null);

  const [ownPk, setOwnPk] = useState<string | null>(null);
  useEffect(() => {
    api.getPublicKey().then(setOwnPk).catch(() => {});
  }, []);

  const me = ownPk ? activeServer?.members.find(m => publicKeyToString(m.public_key) === ownPk) ?? null : null;
  const timeoutActive = !!(me?.timeout_until && me.timeout_until > Date.now());

  // Tick once per second while timed out so UI re-renders for the countdown.
  const [, setNowTick] = useState(0);
  useEffect(() => {
    if (!timeoutActive) return;
    const t = setInterval(() => setNowTick(n => n + 1), 1000);
    return () => clearInterval(t);
  }, [timeoutActive]);

  const filteredMembers = members.filter(m =>
    m.display_name.toLowerCase().includes(mentionQuery)
  ).slice(0, 8);

  const privateWith = activeServer?.dms.find((d) => d.channel.id === channelId);

  /** Counts up with every file staged or taken away: an upload that is not the latest any more changes nothing. */
  const staging = useRef(0);
  /** The one listener for dropped files uses what is on screen now, not what was when it began to listen. */
  const stageNow = useRef(stageFile);
  stageNow.current = stageFile;

  async function handleAttach() {
    setError(null);
    const path = await api.pickFile();
    if (!path) return;
    await stageNow.current(path);
  }

  const lost = useRef(false);
  lost.current = !!activeServer?.connectionLost;
  /** The connection was lost and came back. Not, when it is there all the time or stays away for half a minute. */
  async function backAgain(): Promise<boolean> {
    let was = false;
    for (const start = Date.now(); Date.now() - start < (was ? 30000 : 3000); await new Promise((r) => setTimeout(r, 200))) { if (lost.current) was = true; else if (was) return true; }
    return false;
  }

  /** Upload one file and stage it on the composer.
   *
   *  Shared by the paperclip and by dropping a file on the window, so a dropped
   *  file takes exactly the same path — including the sealed one, where the
   *  policy refuses a bad file BEFORE anything is uploaded. A drop that behaved
   *  differently from the picker would be a second upload path to keep in step,
   *  which is how the sealed and plaintext paths drifted in the first place. */
  async function stageFile(path: string, again = false): Promise<void> {
    const fileName = path.split(/[/\\]/).pop() ?? "file";
    // Whoever changes the conversation while it uploads does not want it in the next one.
    const mine = ++staging.current, gone = () => mine !== staging.current;
    setAttachedFileName(fileName);
    setSpoiler(false);
    setShows("");
    setUploading(true);
    try {
      if (isE2ee || privateWith) {
        // Sealed before it leaves the machine: the server stores ciphertext
        // under a neutral name, and the key rides inside the message. A file
        // that fails the policy is refused HERE, while another can still be
        // picked.
        const sealed = await api.uploadSealedFile(serverId, channelId, path);
        if (gone()) return;
        setSealedAttachment(sealed);
        setAttachedFileId(sealed.file_id);
        setAttachedFileName(sealed.file_name);
      } else {
        const outcome = await api.uploadFile(serverId, channelId, path);
        if (gone()) return;
        setAttachedFileId(outcome.fileId);
        setAttachedCap({ contentHash: outcome.contentHash, declaredType: outcome.declaredType, size: outcome.size });
      }
    } catch (e) {
      if (gone()) return;
      // A phone puts Farder to sleep while its file chooser is open, and the connection ends: go on when it is back.
      if (!again && /timed out|connection (lost|closed)|closed by|reset by|not connected/i.test(String(e)) && (await backAgain()) && !gone()) return await stageNow.current(path, true);
      if (gone()) return;
      setError(String(e));
      setAttachedFileName(null);
      setAttachedFileId(null);
      setAttachedCap(null);
      setSealedAttachment(null);
    } finally {
      if (!gone()) setUploading(false);
    }
  }

  function handleRemoveAttachment() {
    staging.current++;
    setUploading(false);
    setAttachedFileId(null);
    setAttachedFileName(null);
    setAttachedCap(null);
    setSealedAttachment(null);
    setError(null);
  }

  /** A file is hovering over the window. Drives the drop overlay, which exists
   *  mostly to answer "where is this about to go" — the window can show several
   *  channels at once and a drop is otherwise a guess. */
  const [dropActive, setDropActive] = useState(false);

  // Dropping a file anywhere on the window attaches it to the channel you are
  // looking at. The webview's own HTML drop is disabled by Tauri when
  // dragDropEnabled is on (the default), so this event IS the mechanism, not a
  // supplement to it.
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let alive = true;

    void getCurrentWindow()
      .onDragDropEvent((event) => {
        if (!alive || editingIcons()) return; // `alive`: ending it right after it began does not always work (lib/events.ts); IconEditor.tsx
        const p = event.payload;
        if (p.type === "enter" || p.type === "over") {
          setDropActive(true);
          return;
        }
        setDropActive(false);
        if (p.type !== "drop" || p.paths.length === 0) return;
        // One at a time: the composer stages a single attachment, and silently
        // dropping all but the first file would be worse than saying so.
        if (p.paths.length > 1) {
          setError(`Dropped ${p.paths.length} files — attaching the first. Send it, then drop the next.`);
        }
        void stageNow.current(p.paths[0]);
      })
      .then((fn) => {
        if (alive) unlisten = fn;
        else fn();
      })
      .catch(() => {
        // No Tauri window (a browser-hosted dev view): the paperclip still works.
      });

    // Once, not per conversation: listening again takes a moment, and a file dropped in it was lost.
    return () => { alive = false; unlisten?.(); };
  }, []);

  // A staged attachment belongs to the channel it was picked in. This component
  // is not keyed by channel, so without this the file follows you: stage one in
  // an encrypted channel, switch to a plaintext one, hit send, and the plaintext
  // path posts the CIPHERTEXT blob — an `attachment.bin` nobody can open, in a
  // channel where the whole point is that everyone can. (The same staleness
  // existed for plaintext uploads; it was just less visible.)
  useEffect(() => {
    handleRemoveAttachment();
    // Only on a channel change — handleRemoveAttachment is stable enough here
    // and re-running this on every render would clear an attachment mid-pick.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [serverId, channelId]);

  async function handleGifButtonClick() {
    try {
      const settings = await gifApi.getGifSearchSettings();
      if (settings.enabled) {
        setShowGifPicker((s) => !s);
      } else {
        setShowGifOptIn(true);
      }
    } catch (e) {
      setError(String(e));
    }
  }

  async function handleGifOptInEnable() {
    try {
      const current = await gifApi.getGifSearchSettings();
      await gifApi.setGifSearchSettings({ ...current, enabled: true });
      setShowGifOptIn(false);
      setShowGifPicker(true);
    } catch (e) {
      setError(String(e));
    }
  }

  function detectTokenAtCursor(text: string, cursor: number): string | null {
    let i = cursor - 1;
    while (i >= 0) {
      const c = text[i];
      if (c === ":") {
        const after = text.slice(i + 1, cursor);
        if (after.length < 2 || /[:\s]/.test(after)) return null;
        if (!/^[a-z0-9_+\-]+$/i.test(after)) return null;
        return after;
      }
      if (/[\s:]/.test(c)) return null;
      i--;
    }
    return null;
  }

  function handleAutocompleteSelect(name: string) {
    const ta = textareaRef.current;
    if (!ta) return;
    const cursor = ta.selectionStart;
    let colonIdx = cursor - 1;
    while (colonIdx >= 0 && content[colonIdx] !== ":") colonIdx--;
    if (colonIdx < 0) return;
    const before = content.slice(0, colonIdx);
    const after = content.slice(cursor);
    const inserted = `:${name}: `;
    const next = before + inserted + after;
    setContent(next);
    setAutocompleteQuery(null);
    setAutocompletePos(null);
    setTimeout(() => {
      ta.focus();
      const newCursor = colonIdx + inserted.length;
      ta.setSelectionRange(newCursor, newCursor);
    }, 0);
  }

  /** Everything in a private conversation leaves this computer locked: the words, and every picture and file with its own key. */
  async function sendPrivate(text: string, staged: api.SealedUploadOutcome[]) {
    const files = [...staged];
    // A picture that cannot be fetched stays a link, an emoji that is not in the book stays a word.
    for (const url of text.match(imageUrlRegex) ?? []) await api.uploadSealedUrl(serverId, channelId, url).then((f) => files.push(f), () => {});
    for (const name of new Set([...text.matchAll(/:([a-z0-9_+\-]+):/gi)].map((m) => m[1].toLowerCase()))) {
      const item = bookIndex.find((b) => b.name === name);
      if (item) await bookApi.bookUploadSealed(serverId, channelId, item.id).then((f) => files.push(f), (e) => console.error("[message-input:inline-emoji]", name, e));
    }
    await sendLocked(serverId, peerOf(privateWith!), text, files.map(refOf), (locked) => api.sendMessage(serverId, channelId, locked, replyTo, files.length ? files.map((f) => f.file_id) : undefined));
  }

  async function resolveInlineEmojiAttachments(text: string, currentAttachments: number[]): Promise<number[]> {
    const tokens: string[] = [];
    const re = /:([a-z0-9_+\-]+):/gi;
    let m;
    while ((m = re.exec(text)) !== null) {
      tokens.push(m[1].toLowerCase());
    }
    const out = [...currentAttachments];
    const seen = new Set<string>();
    for (const name of tokens) {
      if (seen.has(name)) continue;
      seen.add(name);
      const item = bookIndex.find((b) => b.name === name);
      if (!item) continue;
      try {
        const fileId = await bookApi.bookGetFileForServer(serverId, item.id);
        if (!out.includes(fileId)) out.push(fileId);
      } catch (e) {
        console.error("[message-input:inline-emoji]", name, e);
      }
    }
    return out;
  }

  async function handleVoiceRecorded(filePath: string, _duration: number) {
    setShowVoiceRecorder(false);
    setSending(true);
    try {
      // W4: in an encrypted channel a voice message is exactly an attachment
      // with nothing typed, so it rides the sealed path rather than uploading a
      // readable WAV to the server.
      if (isE2ee) {
        const logServerId = activeServer?.logServerId ?? null;
        if (!logServerId) {
          setError("This channel is encrypted but the server has no log id");
          return;
        }
        const sealed = await api.uploadSealedFile(serverId, channelId, filePath);
        const sent = await api.sendSealedMessage(serverId, logServerId, channelId, "", null, [sealed]);
        dispatch({
          type: "OWN_SEALED_SENT",
          serverId,
          payload: {
            eventHash: sent.event_hash,
            content: "",
            attachments: [{ keyHex: sealed.key_hex, fileName: sealed.file_name, mimeType: sealed.mime_type }],
          },
        });
        return;
      }

      if (privateWith) {
        await sendPrivate("", [await api.uploadSealedFile(serverId, channelId, filePath)]);
        return;
      }

      // Upload the WAV file via existing system
      const outcome = await api.uploadFile(serverId, channelId, filePath);

      // Send message with attachment
      await api.sendMessage(serverId, channelId, postText(title ?? "", ""), undefined, [outcome.fileId]);
      onSent?.();
    } catch (e) {
      setError(String(e));
    } finally {
      setSending(false);
    }
  }

  const imageUrlRegex = /https?:\/\/[^\s]+\.(?:png|jpg|jpeg|gif|webp)(?:\?[^\s|]*)?/gi;

  async function handleSend() {
    let text = content.trim();
    // While a file is on its way Enter waits too, like the button: the text would go without it, and the file would be lost.
    if ((!text && !attachedFileId && !title?.trim()) || sending || uploading) return;

    if (text.startsWith("/")) {
      const [word, ...rest] = text.slice(1).split(/\s+/);
      const cmd = commands.find(c => c.trigger === word.toLowerCase());
      if (cmd) {
        const args = rest.join(" ");
        // Builder kinds with no args: open the form instead of sending (the
        // server would just reject an empty arg string with a usage error).
        // Non-empty args keep the direct power-user path below.
        if ((cmd.kind === "poll" || cmd.kind === "giveaway" || cmd.kind === "event" || cmd.kind === "reminder") && !args.trim()) {
          setBuilder({ kind: cmd.kind, trigger: cmd.trigger });
          return;
        }
        setSending(true); setError(null);
        try {
          // Notice-returning commands (/remind) post nothing to the channel, so
          // this toast is the ONLY confirmation the typed power-user path gets —
          // same contract as the builder's handleBuilderCreated.
          const notice = await api.runCommand(serverId, cmd.trigger, channelId, args);
          if (notice) toast.success(notice);
          setContent("");
        } catch (e) { setError(String(e)); }        // RunCommand Error shown to invoker; no channel post
        finally { setSending(false); }
        return;
      }
      // unknown /word -> fall through and send as a normal message
    }

    if (title !== undefined) {
      if (!title.trim()) { setError("Give your post a title first."); return; }
      text = postText(title, text);
    }

    // The sender's own "speak as..." choice (Settings -> Speech Garbler). Applied
    // after slash commands so they keep working, and before every send path below
    // (sealed, direct, mesh) so all of them carry the same words.
    const g = getGarble();
    if (g.enabled) text = garbleText(text, makeTransform(g.mode, g.phrase));
    text = withReplies(replyAlso, markFiles(attachedFileId && isPicture(attachedFileName) ? withPictureWords(text, shows) : text, spoiler && !!attachedFileId, imageUrlRegex));

    // Sealed branch (T10): an E2EE channel routes to the seal-and-submit
    // command instead of the legacy submitEvent/sendMessage paths. The legacy
    // fetchUrl image-embed, DM encryption, inline :emoji: book-item resolution,
    // and attachment paths are all EXCLUDED here — a sealed message is text-only
    // this rung (sub-6 owns attachments). A reply cites the target's event hash in
    // the event's OUTER `reply_to`, as designed (sub-4a plan): the server learns which
    // message answers which (not what they say) so it can thread them.
    if (isE2ee) {
      const logServerId = activeServer?.logServerId ?? null;
      if (!logServerId) {
        setError("This channel is encrypted but the server has no log id");
        return;
      }
      setSending(true);
      setError(null);
      try {
        // Record what we typed against the event hash the server assigns. The
        // author cannot decrypt their own MLS message, so this is the ONLY way
        // their own text ever renders — see `ownSealedSends`.
        const staged = sealedAttachment ? [sealedAttachment] : [];
        // Replies cite the target's event hash, as on the plain log path (#19).
        const pick = chooseReplyTarget(replyTo, activeServer?.messages[channelId] ?? []);
        const sent = await api.sendSealedMessage(serverId, logServerId, channelId, text, pick.replyTo, staged);
        if (pick.tooOld) toast.info(REPLY_TOO_OLD_NOTE);
        dispatch({
          type: "OWN_SEALED_SENT",
          serverId,
          payload: {
            eventHash: sent.event_hash,
            content: text,
            // Our own files need the same local echo as our own words: the
            // sender cannot open its own ciphertext, so this is the only place
            // the key, name and type survive.
            attachments: staged.map((a) => ({
              keyHex: a.key_hex,
              fileName: a.file_name,
              mimeType: a.mime_type,
            })),
          },
        });
        setContent("");
        setAttachedFileId(null);
        setAttachedFileName(null);
        setAttachedCap(null);
        setSealedAttachment(null);
        if (onSent) onSent();
      } catch (e) {
        setError(String(e));
      } finally {
        setSending(false);
      }
      return;
    }

    if (privateWith) {
      setSending(true);
      setError(null);
      try {
        await sendPrivate(text, sealedAttachment ? [sealedAttachment] : []);
        setContent("");
        handleRemoveAttachment();
        onSent?.();
      } catch (e) {
        setError(`Not sent: ${e instanceof Error ? e.message : String(e)}`);
      } finally {
        setSending(false);
      }
      return;
    }

    setSending(true);
    setError(null);
    try {
      const attachments: number[] = attachedFileId ? [attachedFileId] : [];

      // Auto-fetch image URLs found in the message text (legacy-only: no client-known hash).
      const urls = text.match(imageUrlRegex) || [];
      let hasUncappableAttachment = urls.length > 0;
      for (const url of urls) {
        try {
          const fileId = await api.fetchUrl(serverId, url, channelId);
          attachments.push(fileId);
        } catch {
          // Failed to fetch — leave the URL as plain text
        }
      }

      // Resolve inline :name: tokens into book-item file_ids (legacy-only: no client cap).
      const beforeEmoji = attachments.length;
      const finalAttachments = await resolveInlineEmojiAttachments(text, attachments);
      if (finalAttachments.length > beforeEmoji) hasUncappableAttachment = true;

      const logServerId = activeServer?.logServerId ?? null;
      // Route over the mesh log when this is a log server and every
      // attachment carries a client-known cap (i.e. only the staged upload — URL
      // images and inline emoji have no client-side hash and stay on legacy).
      if (logServerId && !hasUncappableAttachment) {
        const caps = attachedCap ? [attachedCap] : [];
        // The reply bar holds a numeric id; the log cites the target's event hash.
        const pick = chooseReplyTarget(replyTo, activeServer?.messages[channelId] ?? []);
        await api.submitEvent(serverId, logServerId, channelId, text, pick.replyTo, caps);
        if (pick.tooOld) toast.info(REPLY_TOO_OLD_NOTE);
      } else {
        await api.sendMessage(
          serverId,
          channelId,
          text,
          replyTo,
          finalAttachments.length > 0 ? finalAttachments : undefined,
        );
      }
      setContent("");
      setAttachedFileId(null);
      setAttachedFileName(null);
      setAttachedCap(null);
      if (onSent) onSent();
    } catch (e) {
      setError(String(e));
    } finally {
      setSending(false);
    }
  }

  // Derived: slash command autocomplete prefix and filtered list.
  // Active when content starts with "/" and contains no space yet.
  const commandPrefix =
    content.startsWith("/") && !content.includes(" ")
      ? content.slice(1).toLowerCase()
      : null;
  const filteredCommands =
    commandPrefix !== null
      ? commands.filter((c) => c.trigger.startsWith(commandPrefix))
      : [];

  function insertCommand(cmd: CommandInfo) {
    // Builder kinds: selecting from the "/" autocomplete opens the matching
    // builder modal instead of inserting the trigger text — the modal builds
    // the pipe/token syntax and calls runCommand itself.
    if (cmd.kind === "poll" || cmd.kind === "giveaway" || cmd.kind === "event" || cmd.kind === "reminder") {
      setBuilder({ kind: cmd.kind, trigger: cmd.trigger });
      setCommandIndex(0);
      return;
    }
    setContent("/" + cmd.trigger + " ");
    setCommandIndex(0);
    setTimeout(() => { textareaRef.current?.focus(); }, 0);
  }

  function handleBuilderCreated(notice?: string | null) {
    // Reminder creation posts nothing, so its only confirmation is the server's
    // Notice text (poll/giveaway/event pass nothing -> no toast).
    if (notice) toast.success(notice);
    setBuilder(null);
    // Clear the input if it still holds the slash text that opened the builder.
    setContent((c) => (c.trim().startsWith("/") ? "" : c));
    setTimeout(() => { textareaRef.current?.focus(); }, 0);
    if (onSent) onSent();
  }

  function insertMention(member: MemberInfo) {
    const cursorPos = textareaRef.current?.selectionStart ?? content.length;
    const textBeforeCursor = content.slice(0, cursorPos);
    const textAfterCursor = content.slice(cursorPos);
    const atPos = textBeforeCursor.lastIndexOf("@");
    const newText = textBeforeCursor.slice(0, atPos) + `@${member.display_name} ` + textAfterCursor;
    setContent(newText);
    setShowMentions(false);
  }

  function handleChange(e: React.ChangeEvent<HTMLTextAreaElement>) {
    const val = e.target.value;
    setContent(val);
    setCommandIndex(0);

    // Detect @mention
    const cursorPos = e.target.selectionStart ?? val.length;
    const textBeforeCursor = val.slice(0, cursorPos);
    const atMatch = textBeforeCursor.match(/@(\w*)$/);

    if (atMatch) {
      setMentionQuery(atMatch[1].toLowerCase());
      setShowMentions(true);
      setMentionIndex(0);
    } else {
      setShowMentions(false);
    }

    // Throttled typing indicator
    const now = Date.now();
    if (now - lastTypingSent.current > 5000 && val.trim()) {
      lastTypingSent.current = now;
      api.sendTyping(serverId, channelId).catch(() => {});
    }

    // Token autocomplete detection.
    const query = detectTokenAtCursor(val, cursorPos);
    setAutocompleteQuery(query);
    if (query) {
      const rect = textareaWrapperRef.current?.getBoundingClientRect();
      if (rect) {
        setAutocompletePos({ x: rect.left, y: rect.top - 4 });
      }
    } else {
      setAutocompletePos(null);
    }
  }

  /** Puts a sign around the chosen words, or takes it away, and keeps them chosen. */
  function around(sign: string) {
    const box = textareaRef.current;
    if (!box || box.selectionEnd <= box.selectionStart) return;
    const now = toggleAround(content, box.selectionStart, box.selectionEnd, sign);
    setContent(now.text);
    requestAnimationFrame(() => { box.focus(); box.setSelectionRange(...now.at); setPicked(now.at); });
  }

  function handleKeyDown(e: KeyboardEvent<HTMLTextAreaElement>) {
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && /^[biu]$/i.test(e.key)) {
      e.preventDefault();
      around({ b: "**", i: "*", u: "__" }[e.key.toLowerCase()]!);
      return;
    }
    if (filteredCommands.length > 0) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setCommandIndex((prev) => Math.min(prev + 1, filteredCommands.length - 1));
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setCommandIndex((prev) => Math.max(prev - 1, 0));
        return;
      }
      if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
        const chosen = filteredCommands[Math.min(commandIndex, filteredCommands.length - 1)];
        // Written out in full, and nothing has to follow it: Enter sends it, like everywhere else.
        const whole = e.key === "Enter" && chosen.trigger === commandPrefix && (chosen.kind === "game" || chosen.kind === "text");
        e.preventDefault();
        if (whole) void handleSend(); else insertCommand(chosen);
        return;
      }
    }
    if (showMentions && filteredMembers.length > 0) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setMentionIndex(prev => Math.min(prev + 1, filteredMembers.length - 1));
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setMentionIndex(prev => Math.max(prev - 1, 0));
        return;
      }
      if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
        e.preventDefault();
        insertMention(filteredMembers[mentionIndex]);
        return;
      }
      if (e.key === "Escape") {
        setShowMentions(false);
        return;
      }
    }
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      handleSend();
    }
  }

  const channelName = useServerText(serverId, activeServer?.channels.find((c) => c.id === channelId)?.name ?? "").text;

  return (
    <div className="message-input-area">
      {/* Where the drop is going. The window shows several channels at once, so
          without this a drop is a guess — and in an encrypted channel the answer
          changes what happens to the file, which is worth saying out loud. */}
      {dropActive && (
        <div
          style={{
            position: "fixed",
            inset: 0,
            zIndex: 9000,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            background: "rgba(0,0,0,0.35)",
            pointerEvents: "none",
          }}
        >
          <div
            style={{
              padding: "18px 26px",
              textAlign: "center",
              background: "var(--xp-window-bg, #ECE9D8)",
              color: "var(--xp-text-normal, #000)",
              border: "2px dashed var(--xp-blue, #0058E6)",
              borderRadius: 6,
              fontFamily: "var(--xp-font, Tahoma, sans-serif)",
            }}
          >
            <div style={{ fontSize: 15, fontWeight: 700, marginBottom: 4 }}>
              Drop to attach{channelName ? ` to #${channelName}` : ""}
            </div>
            <div style={{ fontSize: 12 }}>
              {isE2ee
                ? "It is sealed on this machine before it is uploaded."
                : "It uploads to this server, which can read it."}
            </div>
          </div>
        </div>
      )}
      {garbledByOthers.map((r) => (
        <div
          key={`${r.by}-${r.mode}`}
          role="status"
          style={{
            display: "flex", alignItems: "center", gap: 8, padding: "3px 8px", fontSize: 11,
            color: "var(--xp-text-normal)", background: "var(--xp-panel-bg)",
            border: "1px solid var(--xp-border)", borderRadius: 4, marginBottom: 4,
          }}
        >
          <span style={{ flex: 1 }}>
            {r.moderation
              ? `A moderator is garbling your next ${r.remaining} message${r.remaining === 1 ? "" : "s"}. You see your own words as you type them; others see them garbled and labelled.`
              : `Someone you agreed to is garbling your next ${r.remaining} message${r.remaining === 1 ? "" : "s"}.`}
          </span>
          {!r.moderation && activeServer?.logServerId && (
            <button className="xp-button" onClick={() => void api.garbleClear(serverId, activeServer.logServerId as string, r.target).catch(() => {})}>
              Stop
            </button>
          )}
        </div>
      ))}
      {garble.enabled && (
        <div
          role="status"
          style={{
            display: "flex", alignItems: "center", gap: 8, padding: "3px 8px", fontSize: 11,
            color: "var(--xp-text-normal)", background: "var(--xp-panel-bg)",
            border: "1px solid var(--xp-border)", borderRadius: 4, marginBottom: 4,
          }}
        >
          <span style={{ flex: 1 }}>
            Speaking as: <strong>{MODE_LABELS[garble.mode]}</strong> -- your messages are being changed before they send.
          </span>
          <button className="xp-button" onClick={() => setGarble({ ...garble, enabled: false })}>
            Turn off
          </button>
        </div>
      )}
      <NewcomerCheck serverId={serverId} />
      <div className="message-input-wrapper">
        {showMentions && filteredMembers.length > 0 && (
          <div className="mention-autocomplete">
            {filteredMembers.map((m, i) => (
              <div
                key={publicKeyToString(m.public_key)}
                className={`mention-autocomplete-item${i === mentionIndex ? " active" : ""}`}
                onMouseDown={(e) => { e.preventDefault(); insertMention(m); }}
              >
                <MemberAvatar className="mention-avatar" serverId={serverId} publicKey={publicKeyToString(m.public_key)} profileHash={m.profile_hash} name={m.display_name} />
                <span>{m.display_name}</span>
              </div>
            ))}
          </div>
        )}
        {(attachedFileName || uploading) && (
          <div className="attachment-preview">
            {uploading ? (
              <span>Uploading...</span>
            ) : (
              <>
                <span className="attachment-preview-name">{attachedFileName}</span>
                <label className="spoiler-tick" title="Covered until somebody clicks it"><input type="checkbox" checked={spoiler} onChange={(e) => setSpoiler(e.target.checked)} />Spoiler</label>
                {isPicture(attachedFileName) && <input className="connect-input picture-words" value={shows} maxLength={MOST_PICTURE_WORDS} aria-label="What the picture shows" placeholder="What does it show? For people who cannot see it" onChange={(e) => setShows(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter") e.preventDefault(); }} />}
                <button className="attachment-remove-btn" onClick={handleRemoveAttachment} title="Remove attachment">
                  x
                </button>
              </>
            )}
          </div>
        )}
        {error && !isE2ee && <div className="error-text" style={{ padding: "2px 4px" }}>{error}</div>}
        {error && isE2ee && (() => {
          // G3: encryption failures are real conditions with real remedies, not
          // error text to shrug at. Each one names what happened and offers the
          // single action that fixes it, where one exists.
          const state = describeE2eeFailure(error);
          return (
            <div className={`e2ee-state${state.terminal ? " e2ee-state-terminal" : ""}`}>
              <div className="e2ee-state-title">{state.title}</div>
              <div className="e2ee-state-detail">{state.detail}</div>
              {state.repair === "refresh-keys" && (
                <button
                  className="xp-button"
                  style={{ marginTop: 6 }}
                  disabled={repairing}
                  onClick={async () => {
                    const logServerId = activeServer?.logServerId ?? null;
                    if (!logServerId) return;
                    setRepairing(true);
                    try {
                      await api.rekeyE2eeChannel(serverId, logServerId, channelId);
                      setError(null);
                    } catch (e) {
                      setError(String(e));
                    } finally {
                      setRepairing(false);
                    }
                  }}
                >
                  {repairing ? "Refreshing…" : "Refresh keys"}
                </button>
              )}
              {state.repair === "owner-rebuild" && (
                <div className="e2ee-state-detail" style={{ marginTop: 6, fontStyle: "italic" }}>
                  Channel settings → Encryption → Rebuild channel (owner only).
                </div>
              )}
            </div>
          );
        })()}
        {me?.timeout_until != null && me.timeout_until > Date.now() && (
          <TimeoutBanner untilMs={me.timeout_until} reason={me.timeout_reason ?? null} />
        )}
        {showVoiceRecorder ? (
          <VoiceRecorder
            onRecorded={handleVoiceRecorded}
            onCancel={() => setShowVoiceRecorder(false)}
          />
        ) : (
          <div className="message-input-row">
            <button
              className="composer-btn"
              onClick={handleAttach}
              disabled={sending || uploading}
              aria-label="Attach file"
              title="Attach file"
            >
              <Icon name="attach" />
            </button>
            <div ref={textareaWrapperRef} className="message-input-textwrap" style={{ position: "relative", flex: 1 }}>
              {filteredCommands.length > 0 && (
                <div className="mention-autocomplete">
                  {filteredCommands.map((cmd, i) => (
                    <div
                      key={cmd.trigger}
                      className={`mention-autocomplete-item${i === Math.min(commandIndex, filteredCommands.length - 1) ? " active" : ""}`}
                      onMouseDown={(e) => { e.preventDefault(); insertCommand(cmd); }}
                    >
                      <span style={{ fontWeight: 600 }}>/{cmd.trigger}</span>
                      <span style={{ color: "var(--xp-text-muted)", marginLeft: 6 }}>{cmd.description}</span>
                    </div>
                  ))}
                </div>
              )}
              {picked && <div className="format-bar" role="toolbar" aria-label="How the chosen words look" onMouseDown={(e) => e.preventDefault()}>
                {SIGNS.map(([sign, name, show]) => <button key={sign} tabIndex={-1} aria-label={name} title={name} onClick={() => around(sign)}>{show}</button>)}
                <button className="spoiler-make" tabIndex={-1} title="Covered until somebody clicks it" onClick={() => around("||")}><Icon name="eye" slot="spoiler" />Spoiler</button>
              </div>}
              <textarea
                ref={textareaRef}
                className={`message-input${isE2ee ? " e2ee" : ""}`}
                value={content}
                onChange={handleChange}
                onKeyDown={handleKeyDown}
                onSelect={(e) => { const { selectionStart: a, selectionEnd: b, value } = e.currentTarget; setPicked(b > a && value.slice(a, b).trim() ? [a, b] : null); }}
                onBlur={() => setPicked(null)}
                title="Enter sends, Shift+Enter makes a new line"
                placeholder={isE2ee ? "Encrypted message…" : "Type a message"}
                rows={1}
                disabled={sending || timeoutActive}
                style={{ width: "100%", boxSizing: "border-box" }}
              />
            </div>
            <div>
              <button
                className="composer-btn"
                onClick={handleGifButtonClick}
                disabled={sending}
                aria-label="GIF"
                title="GIF Search"
              >
                <Icon name="gif" />
              </button>
              {showGifPicker && (
                <GifPicker
                  serverId={serverId}
                  channelId={channelId}
                  sendLocked={privateWith && ((f) => sendPrivate("", [f]))}
                  onClose={() => setShowGifPicker(false)}
                />
              )}
            </div>
            <div>
              <button
                className="composer-btn"
                onClick={() => setShowStickerPicker((s) => !s)}
                disabled={sending}
                aria-label="Sticker"
                title="Send Sticker"
              >
                <Icon name="sticker" />
              </button>
              {showStickerPicker && (
                <SendStickerPicker
                  serverId={serverId}
                  channelId={channelId}
                  sendLocked={privateWith && ((f) => sendPrivate("", [f]))}
                  onClose={() => setShowStickerPicker(false)}
                />
              )}
            </div>
            <button
              className="composer-btn"
              onClick={() => setShowBook(true)}
              disabled={sending}
              aria-label="Reaction Book"
              title="Reaction Book"
            >
              <Icon name="book" />
            </button>
            {!PHONE && <button
              className="composer-btn"
              onClick={() => setShowVoiceRecorder(true)}
              disabled={sending}
              aria-label="Voice message"
              title="Voice Message"
            >
              <Icon name="mic" />
            </button>}
            <button
              className="composer-btn composer-send"
              title="Send (Enter)"
              aria-label="Send"
              onClick={handleSend}
              disabled={sending || uploading || timeoutActive || (!content.trim() && !attachedFileId)}
            >
              <Icon name="send" />
            </button>
          </div>
        )}
      </div>
      {showBook && <BookBrowser onClose={() => setShowBook(false)} />}
      {builder?.kind === "poll" && (
        <PollBuilderModal
          serverId={serverId}
          channelId={channelId}
          trigger={builder.trigger}
          onClose={() => setBuilder(null)}
          onCreated={handleBuilderCreated}
        />
      )}
      {builder?.kind === "giveaway" && (
        <GiveawayBuilderModal
          serverId={serverId}
          channelId={channelId}
          trigger={builder.trigger}
          onClose={() => setBuilder(null)}
          onCreated={handleBuilderCreated}
        />
      )}
      {builder?.kind === "event" && (
        <EventBuilderModal
          serverId={serverId}
          channelId={channelId}
          trigger={builder.trigger}
          onClose={() => setBuilder(null)}
          onCreated={handleBuilderCreated}
        />
      )}
      {builder?.kind === "reminder" && (
        <ReminderBuilderModal
          serverId={serverId}
          channelId={channelId}
          trigger={builder.trigger}
          onClose={() => setBuilder(null)}
          onCreated={handleBuilderCreated}
        />
      )}
      {showGifOptIn && (
        <GifSearchOptIn
          onCancel={() => setShowGifOptIn(false)}
          onEnable={handleGifOptInEnable}
        />
      )}
      {autocompleteQuery !== null && autocompletePos && (
        <EmojiAutocomplete
          query={autocompleteQuery}
          bookIndex={bookIndex}
          position={autocompletePos}
          onSelect={handleAutocompleteSelect}
          onClose={() => { setAutocompleteQuery(null); setAutocompletePos(null); }}
        />
      )}
    </div>
  );
}

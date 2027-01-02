import { setPhoneView } from "../lib/layout";
import { wordsOf } from "../lib/replies";
import { finishDeletes } from "../lib/deleteMessage";
import { chatName, peerOf, readMessage, readPage, readText, sendLocked } from "../lib/privateChat";
import { MEMBER_EVENTS, PICTURE_EVENTS, membersKey, noteChange } from "../lib/freshInfo";
import { useEffect, useRef } from "react";
import { emit } from "@tauri-apps/api/event";
import { listen } from "../lib/events";
import { useApp, type PerServerState } from "../context/ServerContext";
import type { MessageInfo, ChannelInfo, CategoryInfo, RoleInfo, Presence, PollInfo, PollMore, CardInfo, GiveawayInfo, EventInfo, MessageInfoV2, ChannelInfoV2 } from "../lib/types";
import { memberDisplayName, publicKeyToString, flattenMessageInfoV2, flattenChannelInfoV2, isE2eeChannel } from "../lib/types";
import * as api from "../lib/tauri-bridge";
import { noteVoice } from "../lib/voiceState";
import { amBusy, useMyStatus } from "../lib/myStatus";
import { PHONE, phoneAway } from "../lib/system";
import { refreshServerClasses } from "../lib/refreshServerClasses";
import { dismiss as dismissTranslation, clearAll as clearTranslations } from "../lib/translation/store";
import type { NotificationPrefs, AuditEvent } from "../lib/tauri-bridge";
import { getPrefs, onPrefs } from "../lib/channelMarks";
import { isMuted, shouldNotify } from "../lib/notifyRules";
import { plainWords } from "../lib/format";
import { playNotifySound } from "../lib/notifySound";
import { noteArrival, noteTouched } from "../lib/history";
import { toast } from "../lib/toast";
import { getAutoplay, shouldAutoplay, firstDirectMediaUrl, prefersReducedMotion } from "../lib/autoplay";
import { getDataSaver } from "../lib/dataSaver";
import { buildNotificationText, normalizePopupContent } from "../lib/notificationText";
import {
  MIN_REPLY_GAP_MS, REPLY_EVENT, REPLY_RESULT_EVENT, cleanReplyText, executeReply, planReply,
  type ReplyRequest, type ReplyResult, type ReplyServerView,
} from "../lib/quickReply";
import { connectorHub, isExternal } from "../lib/connectors";
import { answerOnPhone, isOnPhone } from "../lib/phoneApps";
import { getGarble } from "../lib/garbleSettings";
import { SESSIONS_CHANGED, knownSession } from "./useSessions";
import {
  STRIP_OPEN_EVENT, STRIP_READY_EVENT, STRIP_STATE_EVENT, StripModel, parseOpen,
} from "../lib/edgeStrip";
import { garbleText, makeTransform } from "../lib/garble";

// Module-level cache for notification prefs and own public key
let notifPrefs: NotificationPrefs | null = getPrefs();
onPrefs(() => { notifPrefs = getPrefs(); });
// How the module-level notification code looks up a server's members/channels
// (set by the hook below, which owns the app state).
let serverLookup: ((serverId: string) => PerServerState | undefined) | null = null;
// The edge strip (a one-line docked bar, see edge_strip.rs). When it is on it
// REPLACES the pop-up: the same messages, the same privacy setting, one line.
const strip = new StripModel();
let stripEnabled = false;
export function refreshStripCache(): void {
  api.getEdgeStrip().then((s) => { stripEnabled = s.enabled; if (!s.enabled) strip.clear(); }).catch(() => {});
}
refreshStripCache();
function publishStrip(): void {
  void emit(STRIP_STATE_EVENT, strip.state()).catch(() => {});
}
// Own public key, fetched LAZILY: at module load the identity is still
// PIN-locked, so an eager getPublicKey() fails and would leave this null for
// the whole session (making every own-reaction event look like someone
// else's — the stacking-reactions bug). A failed fetch retries next call.
let cachedOwnPk: string | null = null;
let ownPkPromise: Promise<string | null> | null = null;
export function getOwnPk(): Promise<string | null> {
  if (cachedOwnPk != null) return Promise.resolve(cachedOwnPk);
  if (!ownPkPromise) {
    ownPkPromise = api
      .getPublicKey()
      .then((pk) => {
        // Only a REAL key is cached. While the identity is still PIN-locked the
        // command answers `null` SUCCESSFULLY, and caching that pinned "we don't
        // know who we are" for the whole session — the same root cause behind
        // the stacking-reactions bug this comment already describes.
        if (pk) cachedOwnPk = pk;
        else ownPkPromise = null;
        return pk;
      })
      .catch(() => {
        ownPkPromise = null; // retry on the next event
        return null;
      });
  }
  return ownPkPromise;
}

/**
 * Raise a pop-up for a message if the person's preferences want one. Never for
 * our own messages (another device of ours can echo one back). Prefs not loaded
 * yet fall back to notifying, as before.
 */
function notifyIfWanted(serverId: string, message: MessageInfo, text: string, answerIn: number | null = null, onlySound = false): void {
  if (!text) { console.log("[notify] skipped: empty text"); return; }
  const said = text = wordsOf(text);
  text = plainWords(text) || "(spoiler)"; // a pop-up cannot be clicked open
  const isDm = !!serverLookup?.(serverId)?.dms.some((d) => d.channel.id === message.channel_id);
  if (notifPrefs && !shouldNotify({ serverId, channelId: message.channel_id, author: publicKeyToString(message.author), content: said, isDm }, notifPrefs)) { console.log("[notify] skipped: notification settings say no for this server/channel/user"); return; }
  void getOwnPk().then((own) => {
    const author = publicKeyToString(message.author);
    if (own && author === own) { console.log("[notify] skipped: message is from this identity"); return; }
    // Also without pop-ups: some only want to hear it.
    // In the background of a phone its own notification makes the sound.
    if (!amBusy() && !phoneAway()) void playNotifySound(isDm ? notifPrefs?.soundPrivate : notifPrefs?.soundChannel, notifPrefs?.soundVolume ?? 0.6).catch((e) => console.warn("[notify] sound failed:", e));
    if (onlySound) return;
    // "Off" means off: do not even build the text.
    // A phone has one style, and "Stay connected" to switch it off.
    const style = PHONE ? "skinned" : notifPrefs?.popupStyle ?? "skinned";
    if (style === "off") { console.log("[notify] skipped: pop-ups are set to off"); return; }

    // What the pop-up may say is the person's choice (full / sender only / nothing).
    // Decided here, before the text reaches either pop-up style.
    const server = serverLookup?.(serverId);
    const sender = server?.members.find((m) => publicKeyToString(m.public_key) === author)?.display_name ?? null;
    const channel = server?.channels.find((c) => c.id === message.channel_id)?.name ?? null;
    const group = server?.dms.find((d) => d.channel.id === message.channel_id && d.group);
    const shown = buildNotificationText(normalizePopupContent(notifPrefs?.popupContent), { sender: group ? `${sender ?? "Someone"} (${chatName(group)})` : sender, channel, text });

    // A muted preview of a direct video/image link, but only from someone the
    // person has chosen to trust (never under Data Saver / reduced motion) and
    // only when the pop-up is allowed to show the message at all.
    const media = shown.allowMedia && shouldAutoplay(
      getAutoplay(), author,
      { dataSaverOn: getDataSaver().enabled, reducedMotion: prefersReducedMotion() },
      "popup",
    ) ? firstDirectMediaUrl(text) : null;
    // Replying from the pop-up: only with the themed pop-up, only when it shows
    // who the message is from, and only if the person has not turned it off.
    const canReply =
      style === "skinned" &&
      normalizePopupContent(notifPrefs?.popupContent) !== "hidden" &&
      notifPrefs?.popupReply !== false;
    // Answering a post is answering in its thread, not writing the next post.
    const replyIn = answerIn ?? (server?.forums.includes(message.channel_id) ? message.thread_id ?? message.channel_id : message.channel_id);
    const reply = canReply ? { server_id: serverId, channel_id: replyIn } : null;
    if (stripEnabled) {
      const mode = normalizePopupContent(notifPrefs?.popupContent);
      strip.note({
        serverId,
        channelId: message.channel_id,
        mode,
        sender,
        channel,
        isDm: !!server?.dms.some((d) => d.channel.id === message.channel_id),
        title: shown.title,
        body: shown.body,
        // Replying from the strip follows the same rules as from the pop-up,
        // except that it does not need the pop-up style to be the themed one.
        reply: mode !== "hidden" && notifPrefs?.popupReply !== false
          ? { server_id: serverId, channel_id: replyIn }
          : null,
      });
      if (amBusy()) strip.hidePreview(); // counted on the strip, but nothing slides out
      publishStrip();
      console.log("[notify] showing it on the strip");
      return; // the strip replaces the pop-up
    }
    console.log("[notify] showing a pop-up");
    api.showNotification(shown.title, shown.body, media, reply).catch((e) => console.warn("[notify] pop-up failed:", e));
  });
}

/**
 * Somebody calls: tell about it by the same rules as a message, and say whether it may ring. A muted person, a silenced server and
 * pop-ups that are off stay quiet; the call still shows in Farder's own windows. ("Only mentions" lets it through: a call is meant for you.)
 */
export function announceCall(serverId: string, channelId: number, caller: string, name: string, group?: string): boolean {
  if (notifPrefs?.popupStyle === "off" || notifPrefs?.mutedUsers.includes(caller) || notifPrefs?.servers[serverId]?.mode === "none" || isMuted(notifPrefs, serverId, channelId)) return false;
  const mode = normalizePopupContent(notifPrefs?.popupContent), shown = buildNotificationText(mode, { sender: name, channel: null, text: group ? `is calling ${group}` : "is calling you" });
  if (stripEnabled) {
    strip.note({ serverId, channelId, mode, sender: name, channel: null, isDm: true, title: shown.title, body: shown.body, reply: null });
    if (amBusy()) strip.hidePreview();
    publishStrip();
  } else api.showNotification(shown.title, shown.body, null, null).catch((e) => console.warn("[notify] pop-up failed:", e));
  return !amBusy();
}

/** On the server that is on screen: a pop-up when Farder is behind something; in front, only the sound, and only for a chat that is not open. */
function notifyHere(serverId: string, message: MessageInfo, text: string): void {
  if (appIsInBackground()) { notifyIfWanted(serverId, message, text); return; }
  const at = serverLookup?.(serverId);
  if (at?.currentChannelId !== message.channel_id && at?.threadChannelId !== message.channel_id) notifyIfWanted(serverId, message, text, null, true);
}

/** True when Farder is minimised, behind another program, or on another desktop. */
function appIsInBackground(): boolean {
  // A phone's page goes on saying it has the focus while another app is in front.
  const bg = typeof document !== "undefined" && (!document.hasFocus() || phoneAway());
  if (!bg) console.log("[notify] no pop-up: Farder is the window in front, so the unread marker shows it instead");
  return bg;
}

interface ReactionAddedPayload {
  server_id: string;
  channel_id: number;
  message_id: number;
  emoji: string;
  public_key: string;
  file_id?: number;
}

interface ReactionRemovedPayload {
  server_id: string;
  channel_id: number;
  message_id: number;
  emoji: string;
  file_id?: number;
}



interface ChannelDeletedPayload {
  server_id: string;
  channel_id: number;
}

interface MessageDeletedPayload {
  server_id: string;
  channel_id: number;
  message_id: number;
}

export function useServerEvents(): void {
  const { state, dispatch } = useApp();
  useMyStatus(); // keeps `amBusy` right, whichever windows and lists are open
  const activeRef = useRef(state.activeServerId);
  useEffect(() => { activeRef.current = state.activeServerId; }, [state.activeServerId]);

  // Keep a live reference to per-server state for use inside event callbacks
  const stateRef = useRef(state);
  useEffect(() => { stateRef.current = state; }, [state]);
  useEffect(() => {
    serverLookup = (id) => stateRef.current.servers[id];
    return () => { serverLookup = null; };
  }, []);

  useEffect(() => {
    // Each listen() returns a Promise<UnlistenFn>. Cleanup runs synchronously
    // and may fire before those promises resolve — without the cancelled flag
    // the resolved unlisten functions would be pushed onto a discarded array
    // and the listener would leak into the next mount cycle (StrictMode dev).
    // safePush invokes the unlisten fn immediately if cleanup already ran.
    let cancelled = false;
    const unlisten: Array<() => void> = [];
    const safePush = (u: () => void) => {
      if (cancelled) u();
      else unlisten.push(u);
    };

    // Of a server that is not the one on screen as well: chat windows show it, and what is unread (in the buddy list, and in the
    // channel list once that server is opened) is counted from the messages that are here.
    const keep = (serverId: string, message: MessageInfo) => dispatch({ type: "NEW_MESSAGE", serverId, payload: message });

    listen("server:new_message", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      const message = data.message as MessageInfo;
      noteArrival(serverId, message.channel_id, message.id);
      // A game in the call we are in: the bar of the call says so (`CallGames`), it is no line to be told about.
      // (The voice channel of a temporary session is a chat as well: words in it go the ordinary way.)
      if (message.widget && stateRef.current.servers[serverId]?.channels.some((c) => c.id === message.channel_id && c.channel_type === "Voice")) {
        dispatch({ type: "NEW_MESSAGE", serverId, payload: message });
        return;
      }

      // A message for a conversation this window has never heard of is almost
      // always the first message of a NEW direct message (the "new DM" event can be
      // missed): ask for the DM list again so it appears instead of staying hidden.
      {
        const known = stateRef.current.servers[serverId];
        if (known && !known.channels.some((c) => c.id === message.channel_id) && !known.dms.some((d) => d.channel.id === message.channel_id)) {
          const channelId = message.channel_id;
          api.listDms(serverId).then(async (dms) => {
            dispatch({ type: "SET_DMS", serverId, payload: dms });
            // This very message was just stored as raw ciphertext (the DM was not
            // known yet): load the conversation again, decrypted, to replace it.
            const dm = dms.find((d) => d.channel.id === channelId);
            if (!dm) return;
            const plain = await readPage(peerOf(dm), await api.fetchHistory(serverId, channelId));
            dispatch({ type: "SET_MESSAGES", serverId, payload: { channelId, messages: plain.reverse() } });
          }).catch(() => {});
        }
      }

      // Check if this is a DM channel so we can decrypt the content
      const serverState = stateRef.current.servers[serverId];
      const dmEntry = serverState?.dms.find(d => d.channel.id === message.channel_id);

      if (dmEntry) {
        // Decrypt asynchronously then dispatch
        readMessage(peerOf(dmEntry), message)
          .then((decryptedMsg) => {
            const plaintext = decryptedMsg.content;
            if (serverId === activeRef.current) {
              dispatch({ type: "NEW_MESSAGE", serverId, payload: decryptedMsg });
              // Reading it right now needs no pop-up; reading it from behind
              // another program does.
              notifyHere(serverId, decryptedMsg, plaintext);
            } else {
              if (!isMuted(notifPrefs, serverId, message.channel_id)) dispatch({ type: "INCREMENT_UNREAD", serverId });
              keep(serverId, decryptedMsg);
              notifyIfWanted(serverId, decryptedMsg, plaintext);
            }
          })
          .catch((e) => console.error("[dm] could not show a message:", e));
        return;
      }

      if (serverId === activeRef.current) {
        dispatch({ type: "NEW_MESSAGE", serverId, payload: message });
        notifyHere(serverId, message, message.content);
      } else {
        if (!isMuted(notifPrefs, serverId, message.channel_id)) dispatch({ type: "INCREMENT_UNREAD", serverId });
        keep(serverId, message);
        notifyIfWanted(serverId, message, message.content);
      }
    }).then(safePush);

    listen("server:message_edited", (e) => {
      const data = e.payload as any;
      noteTouched(data.server_id, data.channel_id);
      const serverId = data.server_id as string;
      const server = stateRef.current.servers[serverId], channelId = data.channel_id as number, messageId = data.message_id as number;
      // Nobody loaded it: there is nothing to change.
      const old = server?.messages[channelId]?.find((m) => m.id === messageId);
      if (!old) return;
      const dm = server.dms.find((d) => d.channel.id === channelId), sent = data.new_content as string;
      // Every server, not just the one on screen: a chat window may show it.
      void (dm ? readText(peerOf(dm), publicKeyToString(old.author), sent) : Promise.resolve(sent)).then((newContent) =>
        dispatch({ type: "MESSAGE_EDITED", serverId, payload: { channelId, messageId, newContent, editedAt: data.edited_at as number } }));
    }).then(safePush);

    listen("server:message_deleted", (e) => {
      const data = e.payload as MessageDeletedPayload;
      noteTouched(data.server_id, data.channel_id);
      const serverId = data.server_id;
      // Every server: the local decrypted copy must be dropped even when this is
      // not the server on screen (a delete that only worked on screen would leave
      // the readable text behind everywhere else).
      dispatch({
        type: "MESSAGE_DELETED",
        serverId,
        payload: { channelId: data.channel_id, messageId: data.message_id },
      });
      // Compliant-client purge rule: server-side a delete only removes the
      // ciphertext, so end to end it means nothing unless this device also drops
      // its own decrypted copy. The TRANSLATION is a second decrypted copy,
      // keyed by message id in memory, and the row unmounts on delete — so the
      // component-level cleanup never runs and only this reaches it.
      dismissTranslation(String(data.message_id));
      void api
        .historyPurgeMessage(data.channel_id, data.message_id)
        .catch((err) => console.warn("[history] purge failed:", err));
    }).then(safePush);

    listen("server:message_restored", (e) => {
      const { server_id: serverId, message } = e.payload as { server_id: string; message: MessageInfo };
      noteTouched(serverId, message.channel_id);
      const dm = stateRef.current.servers[serverId]?.dms.find((d) => d.channel.id === message.channel_id);
      void (dm ? readMessage(peerOf(dm), message) : Promise.resolve(message))
        .then((payload) => dispatch({ type: "MESSAGE_RESTORED", serverId, payload }))
        .catch((err) => console.error("[messages] could not show a restored message:", err));
    }).then(safePush);
    // Deletes that were still waiting for "Undo" when a window was closed.
    const deletes = window.setInterval(() => void finishDeletes(), 20_000);
    safePush(() => window.clearInterval(deletes));

    listen("server:sealed_message", (e) => {
      const data = e.payload as { server_id: string; channel_id: number; message: MessageInfoV2 };
      const serverId = data.server_id;
      noteArrival(serverId, data.channel_id, flattenMessageInfoV2([data.message])[0].id);
      if (serverId !== activeRef.current && !stateRef.current.servers[serverId]?.messages[data.channel_id]) return;
      const message = flattenMessageInfoV2([data.message])[0];
      dispatch({ type: "ADD_OR_UPDATE_MESSAGE", serverId, payload: message });
    }).then(safePush);

    listen("server:sealed_message_edited", (e) => {
      const data = e.payload as { server_id: string; channel_id: number; message: MessageInfoV2 };
      noteTouched(data.server_id, data.channel_id);
      const serverId = data.server_id;
      if (serverId !== activeRef.current && !stateRef.current.servers[serverId]?.messages[data.channel_id]) return;
      const message = flattenMessageInfoV2([data.message])[0];
      dispatch({ type: "ADD_OR_UPDATE_MESSAGE", serverId, payload: message });
    }).then(safePush);

    listen("server:message_tombstoned", (e) => {
      const data = e.payload as { server_id: string; channel_id: number; message_id: number };
      noteTouched(data.server_id, data.channel_id);
      const serverId = data.server_id;
      // Every server (see message_deleted): the local readable copy must go.
      dispatch({
        type: "MESSAGE_DELETED",
        serverId,
        payload: { channelId: data.channel_id, messageId: data.message_id },
      });
      // Compliant-client purge rule: server-side a delete only removes the
      // ciphertext, so end to end it means nothing unless this device also drops
      // its own decrypted copy. The TRANSLATION is a second decrypted copy,
      // keyed by message id in memory, and the row unmounts on delete — so the
      // component-level cleanup never runs and only this reaches it.
      dismissTranslation(String(data.message_id));
      void api
        .historyPurgeMessage(data.channel_id, data.message_id)
        .catch((err) => console.warn("[history] purge failed:", err));
    }).then(safePush);

    listen("server:channel_created_v2", (e) => {
      const data = e.payload as { server_id: string; channel: ChannelInfoV2 };
      const serverId = data.server_id;
      if (serverId !== activeRef.current) return;
      const channel = flattenChannelInfoV2([data.channel])[0];
      dispatch({ type: "CHANNEL_CREATED", serverId, payload: channel });
      // A new ENCRYPTED channel: make this device addable right away instead of waiting until the channel
      // is opened. The owner's app adds a member when its KeyPackage appears (MlsKeyPackagePublished above),
      // so publishing now means the member is in the group before anyone writes. Seen live 2026-11-26: the
      // first message in a new encrypted channel was sealed before the friend was added, so they never got
      // it. Same steps and guards as the steward (useMlsSteward): never publish over a confirmed or
      // equivocated state, because publishing resets this device's channel state.
      const logServerId = stateRef.current.servers[serverId]?.logServerId ?? null;
      if (isE2eeChannel(channel) && logServerId) {
        api.processMlsControlEvents(serverId, logServerId, channel.id)
          .then((result) => {
            dispatch({
              type: "MLS_STATE",
              serverId,
              payload: { channelId: result.channel_id, confirmed: result.confirmed, outcome: result.outcome as ("advanced" | "equivocation"), reason: result.reason },
            });
            if (!result.confirmed && result.outcome !== "equivocation") {
              return api.publishOwnKeyPackage(serverId, logServerId, channel.id);
            }
            return undefined;
          })
          .catch((e) => console.warn("[e2ee] early key package for new channel failed:", e));
      }
    }).then(safePush);

    listen("server:mls_control_event", (e) => {
      const data = e.payload as { server_id: string; channel_id: number | null; event_hash: string; payload_type: string };
      // Record for the steward (T9). No active-server filter: a commit/welcome
      // for a background server must still advance that server's ratchet.
      dispatch({
        type: "MLS_CONTROL_EVENT",
        serverId: data.server_id,
        payload: {
          channelId: data.channel_id,
          eventHash: data.event_hash,
          payloadType: data.payload_type,
        },
      });
      // A server-scoped MlsKeyPackagePublished (channel_id == null) is the
      // signal that a member just became addable. This closes the C2 race: a
      // late joiner is skipped by the membership_changed auto-add (they have no
      // package until they open the channel), so the owner retries the add here,
      // when the package actually exists. Owner-gated on the frontend (the add
      // path has no server-side owner check); the add loop is idempotent so a
      // redundant pass is a cheap no-op, never a spin.
      if (data.channel_id == null && data.payload_type === "MlsKeyPackagePublished") {
        const logServerId = stateRef.current.servers[data.server_id]?.logServerId ?? null;
        const serverState = stateRef.current.servers[data.server_id];
        const e2eeChannelIds = (serverState?.channels ?? [])
          .filter(isE2eeChannel)
          .map((c) => c.id);
        if (logServerId && e2eeChannelIds.length > 0) {
          getOwnPk().then((ownPk) => {
            if (!ownPk || ownPk !== serverState?.ownerPublicKey) return;
            for (const channelId of e2eeChannelIds) {
              api.addMembersWithCatchUp(data.server_id, logServerId, channelId).catch(() => {});
            }
          }).catch(() => {});
        }
      }

      // Trigger the steward (T9): fetch + apply the channel's MLS control plane
      // in order. Channel-scoped events only (a server-scoped KeyPackage
      // publication carries channel_id == null and has no group to advance).
      // The steward is cursor-based + idempotent, so firing per event is cheap
      // and never spins; failures (e.g. identity still locked, no key package
      // published yet) are non-fatal and logged by the backend.
      if (data.channel_id != null) {
        const logServerId = stateRef.current.servers[data.server_id]?.logServerId ?? null;
        if (logServerId) {
          api.processMlsControlEvents(data.server_id, logServerId, data.channel_id)
            .then((result) => {
              // Surface the steward's verdict into state (T11 renders T9's
              // result). No active-server filter: a background server's ratchet
              // state is still valid and should render if it becomes active.
              dispatch({
                type: "MLS_STATE",
                serverId: data.server_id,
                payload: {
                  channelId: result.channel_id,
                  confirmed: result.confirmed,
                  outcome: result.outcome as ("advanced" | "equivocation"),
                  reason: result.reason,
                },
              });
            })
            .catch(() => {});
        }
      }
    }).then(safePush);

    listen("server:attachment_redacted", (e) => {
      const data = e.payload as { server_id: string; content_hash: string; by_moderator: boolean };
      if (data.server_id !== activeRef.current) return;
      dispatch({ type: "ATTACHMENT_REDACTED", serverId: data.server_id, payload: { contentHash: data.content_hash, byModerator: data.by_moderator } });
    }).then(safePush);

    listen("server:reaction_added", (e) => {
      const data = e.payload as ReactionAddedPayload;
      const serverId = data.server_id;
      noteTouched(data.server_id, data.channel_id);
      if (serverId !== activeRef.current) return;
      getOwnPk().then((ownPk) => {
        const isMe = ownPk != null && data.public_key === ownPk;
        dispatch({
          type: "REACTION_ADDED",
          serverId,
          payload: {
            channelId: data.channel_id,
            messageId: data.message_id,
            emoji: data.emoji,
            me: isMe,
            fileId: data.file_id,
          },
        });
      });
    }).then(safePush);

    listen("server:reaction_removed", (e) => {
      const data = e.payload as ReactionRemovedPayload;
      const serverId = data.server_id;
      noteTouched(data.server_id, data.channel_id);
      if (serverId !== activeRef.current) return;
      dispatch({
        type: "REACTION_REMOVED",
        serverId,
        payload: {
          channelId: data.channel_id,
          messageId: data.message_id,
          emoji: data.emoji,
          fileId: data.file_id,
        },
      });
    }).then(safePush);

    listen("server:member_banned", (e) => {
      const data = e.payload as { server_id: string; public_key: string; reason?: string };
      window.dispatchEvent(new CustomEvent("farder:banned-list-changed", { detail: { serverId: data.server_id } }));
    }).then(safePush);

    listen("server:member_unbanned", (e) => {
      const data = e.payload as { server_id: string; public_key: string };
      window.dispatchEvent(new CustomEvent("farder:banned-list-changed", { detail: { serverId: data.server_id } }));
    }).then(safePush);

    listen("server:member_timeout_changed", (e) => {
      const data = e.payload as { server_id: string; public_key: string; until_ms: number | null; reason: string | null };
      dispatch({
        type: "MEMBER_TIMEOUT_CHANGED",
        serverId: data.server_id,
        payload: { publicKey: data.public_key, untilMs: data.until_ms, reason: data.reason },
      });
    }).then(safePush);

    // Temporary sessions. `session_updated` only means "re-read the list". `session_ended` reaches the session's
    // temporary members AND its creator: ask the server, and only a person it now refuses ("this session has
    // ended") was a temporary member, whose access is over (the server is closing that connection).
    listen("server:session_updated", (e) => {
      const data = e.payload as { server_id: string };
      window.dispatchEvent(new CustomEvent(SESSIONS_CHANGED, { detail: { serverId: data.server_id } }));
    }).then(safePush);

    listen("server:session_ended", (e) => {
      const data = e.payload as { server_id: string; session_id: number };
      const sid = data.server_id;
      const known = knownSession(sid, data.session_id);
      window.dispatchEvent(new CustomEvent(SESSIONS_CHANGED, { detail: { serverId: sid } }));
      void (async () => {
        let mine = false;
        try {
          await api.listSessions(sid);
        } catch (err) {
          const own = await getOwnPk();
          mine = /session has ended/i.test(String(err))
            || (!!known && !!own && publicKeyToString(known.creator) !== own);
        }
        if (!mine) return;
        const serverName = stateRef.current.serverList.find((s) => s.id === sid)?.name ?? "the server";
        dispatch({ type: "SESSION_ENDED_FOR_ME", serverId: sid, serverName });
        api.voiceLeave().catch(() => {});
        dispatch({ type: "LEAVE_VOICE_CHANNEL", serverId: sid });
        api.disconnectServer(sid).catch(() => {});
        dispatch({ type: "SERVER_REMOVED", serverId: sid });
      })();
    }).then(safePush);

    listen("server:you_were_kicked", (e) => {
      const data = e.payload as { server_id: string };
      const sid = data.server_id;
      // Capture the server name before ejecting it from state.
      const serverName =
        stateRef.current.serverList.find((s) => s.id === sid)?.name ?? "the server";
      // Set the notice flag (carries server name so the dialog works after ejection).
      dispatch({ type: "YOU_WERE_KICKED", serverId: sid, serverName });
      // Immediately disconnect and eject the server from client state.
      // Voice cleanup is best-effort; failure does not block ejection.
      api.voiceLeave().catch(() => {});
      dispatch({ type: "LEAVE_VOICE_CHANNEL", serverId: sid });
      api.disconnectServer(sid).catch(() => {});
      dispatch({ type: "SERVER_REMOVED", serverId: sid });
    }).then(safePush);

    listen("server:you_were_banned", (e) => {
      const data = e.payload as { server_id: string; reason: string | null };
      const sid = data.server_id;
      // Capture the server name before ejecting it from state.
      const serverName =
        stateRef.current.serverList.find((s) => s.id === sid)?.name ?? "the server";
      // Set the notice flag (carries server name so the dialog works after ejection).
      dispatch({ type: "YOU_WERE_BANNED", serverId: sid, serverName, reason: data.reason });
      // Immediately disconnect and eject the server from client state.
      api.voiceLeave().catch(() => {});
      dispatch({ type: "LEAVE_VOICE_CHANNEL", serverId: sid });
      api.disconnectServer(sid).catch(() => {});
      dispatch({ type: "SERVER_REMOVED", serverId: sid });
    }).then(safePush);

    listen("server:audit_event_created", (e) => {
      const data = e.payload as { server_id: string; event: AuditEvent };
      // Cross-component pubsub — AuditLogTab listens for this directly via window event.
      window.dispatchEvent(new CustomEvent("farder:audit-event-created", { detail: data }));
    }).then(safePush);

    listen("server:account_backup_opened", (e) => {
      const { server_id } = e.payload as { server_id: string };
      window.dispatchEvent(new CustomEvent("farder:account-backup-opened", { detail: { serverId: server_id } }));
    }).then(safePush);

    // Sent only to people who can handle reports (Server Settings > Reports).
    listen("server:report_created", (e) => {
      const data = e.payload as { server_id: string; channel_id: number };
      const channel = stateRef.current.servers[data.server_id]?.channels.find((c) => c.id === data.channel_id)?.name;
      const server = stateRef.current.serverList.find((s) => s.id === data.server_id)?.name;
      toast.info(`New report${channel ? ` in #${channel}` : ""}${server ? ` on ${server}` : ""}: see Server Settings > Reports`);
      window.dispatchEvent(new CustomEvent("farder:report-created", { detail: data }));
    }).then(safePush);

    // Somebody asks the owner for leave to keep a copy; the banner (CopyRequestBanner) has the buttons.
    listen("server:copy_asked", (e) => {
      const data = e.payload as { server_id: string; member: string };
      if (data.server_id !== activeRef.current) {
        const who = stateRef.current.servers[data.server_id]?.members.find((m) => publicKeyToString(m.public_key) === data.member);
        const server = stateRef.current.serverList.find((s) => s.id === data.server_id)?.name;
        toast.info(`${who ? memberDisplayName(who.display_name) : "Somebody"} asks to keep a copy of ${server ?? "your server"}. Open the server to answer.`);
      }
      window.dispatchEvent(new CustomEvent("farder:copy-asked", { detail: data }));
    }).then(safePush);
    listen("server:copy_answered", (e) => {
      const data = e.payload as { server_id: string; allowed: boolean };
      const server = stateRef.current.serverList.find((s) => s.id === data.server_id)?.name ?? "the server";
      toast.info(data.allowed ? `The owner allows you to keep a copy of ${server}. It is being saved now.` : `The owner does not want you to keep a copy of ${server}.`);
    }).then(safePush);

    // Before the handlers below, which ask for the list themselves.
    for (const name of MEMBER_EVENTS) listen<{ server_id: string }>(name, (e) => noteChange(membersKey(e.payload.server_id))).then(safePush);

    listen("server:member_joined", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      if (serverId !== activeRef.current && notifPrefs?.notifyOnMemberJoin) {
        api.showNotification("Farder", `${data.display_name ?? "Someone"} joined the server`).catch(() => {});
      }
      if (serverId !== activeRef.current) return;
      // Bridge sends { public_key, display_name } as separate fields, not a MemberInfo object
      // Re-fetch the full member list to get accurate data
      api.getMembers(serverId).then(members => {
        dispatch({ type: "SET_MEMBERS", serverId, payload: members });
      }).catch((e) => console.error("[members] refresh on join failed:", e));
    }).then(safePush);

    listen("server:member_profile_updated", (e) => {
      const data = e.payload as { server_id: string };
      const serverId = data.server_id;
      if (serverId !== activeRef.current) return;
      api.getMembers(serverId).then(members => {
        dispatch({ type: "SET_MEMBERS", serverId, payload: members });
      }).catch((err) => console.error("[members] refresh on profile update failed:", err));
    }).then(safePush);

    listen("server:membership_changed", (e) => {
      const data = e.payload as { server_id: string; public_key: string };
      const serverId = data.server_id;
      // A power may have been granted or taken away: screens that show powers re-ask.
      window.dispatchEvent(new CustomEvent("farder:capabilities-changed", { detail: { serverId } }));
      // Re-fetch my own status (I may have just been approved/denied), the member
      // list, and the pending queue — all derive from the changed log membership.
      api.getMembershipStatus(serverId).then(status => {
        dispatch({ type: "SET_MEMBERSHIP_STATUS", serverId, status: status as "member" | "pending" | "none" });
        // Becoming a member is the moment content stops being blocked. Until
        // this refresh existed, an APPROVED joiner sat with an empty channel
        // list and no categories until they restarted the app: the server had
        // denied the channel fetch while they were pending, and nothing ever
        // asked again. Status and the member list were refreshed here; the
        // channels were not.
        if (status === "member") {
          refreshServerClasses(serverId, dispatch, api);
        }
      }).catch(() => {});
      api.getMembers(serverId).then(members =>
        dispatch({ type: "SET_MEMBERS", serverId, payload: members })).catch(() => {});
      // The approval queue component refetches getPendingMembers on this event (Task 8).

      // A member who joins AFTER an E2EE channel exists is never added by the
      // creation-time add loop, so the owner auto-adds them here. NOTE: there is
      // no server-side owner gate on the add path (the fold authorizes any full
      // member holding a confirmed leaf to author an add-commit); the frontend
      // gate below is the real protection, so keep it. Gate on our own public
      // key matching the per-server `ownerPublicKey`. One pass per event, no
      // poll loop: the add loop is idempotent, so a redundant pass is a no-op.
      const serverState = stateRef.current.servers[serverId];
      const logServerId = serverState?.logServerId ?? null;
      if (!logServerId) return;
      const e2eeChannelIds = (serverState?.channels ?? [])
        .filter(isE2eeChannel)
        .map((c) => c.id);
      if (e2eeChannelIds.length === 0) return;
      getOwnPk().then((ownPk) => {
        if (!ownPk || ownPk !== serverState?.ownerPublicKey) return;
        for (const channelId of e2eeChannelIds) {
          api.addMembersWithCatchUp(serverId, logServerId, channelId).catch(() => {});
        }
      }).catch(() => {});
    }).then(safePush);

    listen("server:permissions_changed", (e) => {
      const data = e.payload as { server_id: string };
      const serverId = data.server_id;
      if (serverId !== activeRef.current) return;
      // A role was assigned/removed (or a role's permissions changed): refresh the
      // member list (member.role_ids) and the server info (the roles themselves) so
      // the change is reflected immediately.
      api.getMembers(serverId).then(members =>
        dispatch({ type: "SET_MEMBERS", serverId, payload: members })).catch(() => {});
      api.getServerInfoV2(serverId).then(info =>
        dispatch({ type: "SERVER_REFRESHED", serverId, payload: info })).catch(() => {});
    }).then(safePush);

    listen("server:member_presence_updated", (e) => {
      const data = e.payload as { server_id: string; public_key: string; presence: Presence | null; availability?: string | null };
      dispatch({
        type: "UPDATE_MEMBER_PRESENCE",
        serverId: data.server_id,
        payload: { publicKey: data.public_key, presence: data.presence, availability: data.availability },
      });
    }).then(safePush);

    listen("server:member_left", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      if (serverId !== activeRef.current && notifPrefs?.notifyOnMemberLeave) {
        api.showNotification("Farder", "A member left the server").catch(() => {});
      }
      if (serverId !== activeRef.current) return;
      // The server says this both when somebody disconnects and when they are gone for good: ask which.
      api.getMembers(serverId).then((members) => dispatch({ type: "SET_MEMBERS", serverId, payload: members }))
        .catch(() => dispatch({ type: "MEMBER_LEFT", serverId, payload: { publicKey: data.public_key as string } }));
    }).then(safePush);

    // A member's data deletion was executed server-side: their messages were
    // anonymized and their files removed. Two things follow from that here.
    // Written out rather than looped over a table: `seam_audit.py` matches the
    // event name as a LITERAL in the listen() call, and a loop hides it — the
    // audit reported both of these as orphan emits, which is the check working.
    listen("server:message_pinned", (e) => {
      const data = e.payload as { server_id: string; channel_id: number; message_id: number };
      noteTouched(data.server_id, data.channel_id);
      if (data.server_id !== activeRef.current) return;
      dispatch({
        type: "MESSAGE_PIN_CHANGED",
        serverId: data.server_id,
        payload: { channelId: data.channel_id, messageId: data.message_id, pinned: true },
      });
    }).then(safePush);

    listen("server:message_unpinned", (e) => {
      const data = e.payload as { server_id: string; channel_id: number; message_id: number };
      noteTouched(data.server_id, data.channel_id);
      if (data.server_id !== activeRef.current) return;
      dispatch({
        type: "MESSAGE_PIN_CHANGED",
        serverId: data.server_id,
        payload: { channelId: data.channel_id, messageId: data.message_id, pinned: false },
      });
    }).then(safePush);

    // A reply typed into the notification pop-up. The pop-up only ASKS; this checks
    // the request against what really exists and sends it the way the message box
    // does (a DM is encrypted first). The answer goes back so the pop-up can say
    // "Sent" or show the error.
    let lastReplyAt = 0;
    listen(REPLY_EVENT, async (e) => {
      const req = e.payload as ReplyRequest;
      const respond = (r: Omit<ReplyResult, "id">) =>
        emit(REPLY_RESULT_EVENT, { id: typeof req?.id === "string" ? req.id : "", ...r }).catch(() => {});
      const now = Date.now();
      if (now - lastReplyAt < MIN_REPLY_GAP_MS) { void respond({ ok: false, error: "Slow down." }); return; }
      lastReplyAt = now;
      // To an app on one's own phone: as it was typed, and never to a Farder server.
      if (isOnPhone(req?.serverId)) {
        try { await answerOnPhone(req.serverId, cleanReplyText(String(req.text))); void respond({ ok: true }); }
        catch (err) { void respond({ ok: false, error: String(err) }); }
        return;
      }
      // A chat from an outside service goes to its connector, never to a Farder server.
      if (isExternal(req?.serverId)) {
        try {
          await connectorHub.send(req.serverId, req.channelId, req.text);
          void respond({ ok: true });
        } catch (err) {
          void respond({ ok: false, error: err instanceof Error ? err.message : String(err) });
        }
        return;
      }
      const server = typeof req?.serverId === "string" ? stateRef.current.servers[req.serverId] : undefined;
      const view: ReplyServerView | undefined = server && {
        channels: server.channels.map((c) => ({ id: c.id, class: c.class })),
        dms: server.dms.map((d) => ({ channel: { id: d.channel.id }, peerKey: peerOf(d) })),
        logServerId: server.logServerId,
      };
      const planned = planReply(req, view);
      if (!planned.ok) { void respond({ ok: false, error: planned.error }); return; }
      // Your own "speak as" setting applies here exactly as it does in the message box.
      const g = getGarble();
      const text = g.enabled ? garbleText(planned.text, makeTransform(g.mode, g.phrase)) : planned.text;
      try {
        await executeReply(planned.plan, req, text, {
          sendMessage: (s, c, t) => api.sendMessage(s, c, t),
          submitEvent: (s, l, c, t, r, caps) => api.submitEvent(s, l, c, t, r, caps),
          sendLocked: (s, peer, t, send) => sendLocked(s, peer, t, [], send),
        });
        void respond({ ok: true });
      } catch (err) {
        void respond({ ok: false, error: String(err) });
      }
    }).then(safePush);

    // --- the edge strip ---------------------------------------------------
    // The strip window announces itself when its page loads: send it the state.
    listen(STRIP_READY_EVENT, () => publishStrip()).then(safePush);
    // A conversation was answered from the strip: it is dealt with.
    listen("strip:replied", (e) => {
      const t = e.payload as { server_id?: unknown; channel_id?: unknown } | null;
      if (t && typeof t.server_id === "string" && typeof t.channel_id === "number") {
        strip.resolve(t.server_id, t.channel_id);
        publishStrip();
      }
    }).then(safePush);
    // A chip or the preview was clicked: show that conversation. The payload comes
    // from another window, so it is checked against what actually exists.
    listen(STRIP_OPEN_EVENT, (e) => {
      const o = parseOpen(e.payload);
      if (!o) return;
      const server = stateRef.current.servers[o.serverId];
      if (!server) return;
      dispatch({ type: "SET_ACTIVE_SERVER", serverId: o.serverId });
      if (o.channelId === null) return;
      // Opening it deals with it, like replying does. (The main window's focus event
      // cleared it only when Farder was NOT already the window in front: the strip never
      // takes focus, so clicking it while Farder was in front left the chip there.)
      if (server.dms.some((d) => d.channel.id === o.channelId) || server.channels.some((c) => c.id === o.channelId)) {
        strip.resolve(o.serverId, o.channelId);
        publishStrip();
      }
      if (server.dms.some((d) => d.channel.id === o.channelId)) {
        dispatch({ type: "OPEN_DM_PANEL", serverId: o.serverId, payload: o.channelId });
      } else if (server.channels.some((c) => c.id === o.channelId)) {
        dispatch({ type: "SELECT_CHANNEL", serverId: o.serverId, payload: o.channelId });
        setPhoneView("chat");
      }
    }).then(safePush);
    // Settings changed (turned on or off).
    listen("strip:settings-changed", (e) => {
      const on = (e.payload as { enabled?: unknown } | null)?.enabled === true;
      stripEnabled = on;
      if (!on) strip.clear();
    }).then(safePush);
    // Looking at Farder means the unread chips have been seen.
    const onFocus = () => { if (stripEnabled) { strip.clear(); publishStrip(); } };
    window.addEventListener("focus", onFocus);
    safePush(() => window.removeEventListener("focus", onFocus));

    // A garble rule or consent changed somewhere on this server: tell whoever is
    // showing garble state (message input banner, settings, member menu) to re-ask.
    listen("server:garble_changed", (e) => {
      const data = e.payload as { server_id: string };
      window.dispatchEvent(new CustomEvent("farder:garble-changed", { detail: { serverId: data.server_id } }));
    }).then(safePush);

    listen("server:member_data_deleted", (e) => {
      const data = e.payload as { server_id: string; public_key: string; public_key_bytes: number[] };
      const serverId = data.server_id;
      if (serverId !== activeRef.current) return;
      // 1. The roster. Without this the deleted member sits in the member list
      //    until the next reconnect.
      dispatch({ type: "MEMBER_LEFT", serverId, payload: { publicKey: data.public_key } });
      // 2. The compliant-client purge. For an encrypted channel the server just
      //    anonymized ciphertext; the readable copy is the one on this device,
      //    so the deletion means nothing end to end unless it goes too.
      void api
        .historyPurgeAuthor(data.public_key_bytes)
        .catch((err) => console.warn("[history] purge author failed:", err));
      // Translations are keyed by message id alone — there is no author index to
      // purge by, so the fail-closed answer is to forget all of them. Cheap to
      // redo, impossible to retract.
      clearTranslations();
    }).then(safePush);

    // Of every server, also one that is only just being opened: its list may be on the way (lib/freshInfo.ts).
    for (const name of PICTURE_EVENTS) listen<{ server_id: string }>(name, (e) => noteChange(e.payload.server_id)).then(safePush);

    listen("server:channel_created", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      if (serverId !== activeRef.current) return;
      dispatch({ type: "CHANNEL_CREATED", serverId, payload: data.channel as ChannelInfo });
    }).then(safePush);

    listen("server:channel_deleted", (e) => {
      const data = e.payload as ChannelDeletedPayload;
      const serverId = data.server_id;
      if (serverId !== activeRef.current) return;
      dispatch({ type: "CHANNEL_DELETED", serverId, payload: { channelId: data.channel_id } });
    }).then(safePush);

    listen("server:category_created", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      if (serverId !== activeRef.current) return;
      dispatch({ type: "CATEGORY_CREATED", serverId, payload: data.category as CategoryInfo });
    }).then(safePush);

    listen("server:category_deleted", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      if (serverId !== activeRef.current) return;
      dispatch({ type: "CATEGORY_DELETED", serverId, payload: { categoryId: data.category_id as number } });
    }).then(safePush);

    listen("server:category_updated", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      if (serverId !== activeRef.current) return;
      dispatch({ type: "CATEGORY_UPDATED", serverId, payload: data.category as CategoryInfo });
    }).then(safePush);

    listen("server:channel_updated", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      if (serverId !== activeRef.current) return;
      dispatch({ type: "CHANNEL_UPDATED", serverId, payload: data.channel as ChannelInfo });
    }).then(safePush);

    listen("server:disconnected", (e) => {
      const data = e.payload as any;
      dispatch({ type: "CONNECTION_LOST", serverId: data.server_id as string });
    }).then(safePush);

    listen("server:dm_created", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      // Every server, not only the one on screen: the buddy list shows them all.
      dispatch({ type: "DM_CREATED", serverId, payload: { channel: data.channel, participant: data.participant } });
    }).then(safePush);

    // A group chat is new or changed, or you are not in it any more: ask how it is now.
    const groupsAgain = (serverId: string) => { api.listDms(serverId).then((dms) => dispatch({ type: "SET_DMS", serverId, payload: dms })).catch((e) => console.warn("[groups] not refreshed:", e)); };
    listen("server:groups_changed", (e) => groupsAgain((e.payload as { server_id: string }).server_id)).then(safePush);
    // Whoever is gone from the server is gone from its groups.
    const someoneLeft = (e: { payload: unknown }) => {
      const { server_id, public_key } = e.payload as { server_id: string; public_key: string };
      if (stateRef.current.servers[server_id]?.dms.some((d) => d.group?.members.some((m) => publicKeyToString(m.public_key) === public_key))) groupsAgain(server_id);
    };
    listen("server:member_left", someoneLeft).then(safePush);
    listen("server:member_banned", someoneLeft).then(safePush);

    listen("server:role_created", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      if (serverId !== activeRef.current) return;
      dispatch({ type: "ROLE_CREATED", serverId, payload: data.role as RoleInfo });
    }).then(safePush);

    listen("server:role_deleted", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      if (serverId !== activeRef.current) return;
      dispatch({ type: "ROLE_DELETED", serverId, payload: { roleId: data.role_id as number } });
    }).then(safePush);

    listen("server:role_updated", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      if (serverId !== activeRef.current) return;
      dispatch({ type: "ROLE_UPDATED", serverId, payload: data.role as RoleInfo });
    }).then(safePush);

    listen("server:typing", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      if (serverId !== activeRef.current) return;
      const channelId = data.channel_id as number;
      const publicKey = data.public_key as string;
      dispatch({ type: "TYPING_STARTED", serverId, payload: { channelId, publicKey, displayName: publicKey } });
      setTimeout(() => {
        dispatch({ type: "TYPING_EXPIRED", serverId, payload: { channelId, publicKey } });
      }, 8000);
    }).then(safePush);

    // Widget events — dropped for background servers like other message-adjacent
    // events; widgets re-hydrate via getPoll/getGiveaway on next mount.
    listen("server:poll_updated", (e) => {
      const data = e.payload as { server_id: string; poll: PollInfo };
      const serverId = data.server_id;
      if (serverId !== activeRef.current) return;
      dispatch({ type: "POLL_UPDATED", serverId, payload: data.poll });
    }).then(safePush);

    listen("server:poll_more_updated", (e) => {
      const data = e.payload as { server_id: string; more: PollMore };
      if (data.server_id === activeRef.current) dispatch({ type: "POLL_MORE", serverId: data.server_id, payload: data.more });
    }).then(safePush);

    listen("server:forum_changed", (e) => {
      const { server_id: serverId, channel_id: channelId, on } = e.payload as { server_id: string; channel_id: number; on: boolean };
      dispatch({ type: "FORUM_CHANGED", serverId, payload: { channelId, on } });
    }).then(safePush);

    listen("server:post_changed", (e) => {
      const { server_id: serverId, channel_id: channelId, thread_id: threadId, closed } = e.payload as { server_id: string; channel_id: number; thread_id: number; closed: boolean };
      dispatch({ type: "POST_CHANGED", serverId, payload: { channelId, threadId, closed } });
    }).then(safePush);

    // An answer in a post we wrote in. It belongs to the forum: that is what gets the mark, and what the pop-up opens.
    listen("server:post_answered", (e) => {
      const { server_id: serverId, channel_id: channelId, message } = e.payload as { server_id: string; channel_id: number; message: MessageInfo };
      const here = stateRef.current.servers[serverId];
      if (here?.threadChannelId === message.channel_id && serverId === activeRef.current && !appIsInBackground()) return;
      dispatch({ type: "POST_ANSWERED", serverId, payload: { channelId } });
      if (serverId !== activeRef.current && !isMuted(notifPrefs, serverId, channelId)) dispatch({ type: "INCREMENT_UNREAD", serverId });
      // A thread that is open on some screen brings the message itself, and that one has been told about.
      if (here?.threadChannelId === message.channel_id) return;
      notifyIfWanted(serverId, { ...message, channel_id: channelId }, message.content, message.channel_id, serverId === activeRef.current && !appIsInBackground());
    }).then(safePush);

    listen("server:card_updated", (e) => {
      const { server_id: serverId, card } = e.payload as { server_id: string; card: CardInfo };
      if (serverId === activeRef.current) dispatch({ type: "CARD", serverId, payload: card });
    }).then(safePush);

    listen("server:giveaway_updated", (e) => {
      const data = e.payload as { server_id: string; giveaway: GiveawayInfo };
      const serverId = data.server_id;
      if (serverId !== activeRef.current) return;
      dispatch({ type: "GIVEAWAY_UPDATED", serverId, payload: data.giveaway });
    }).then(safePush);

    listen("server:event_updated", (e) => {
      const data = e.payload as { server_id: string; event: EventInfo };
      const serverId = data.server_id;
      if (serverId !== activeRef.current) return;
      dispatch({ type: "EVENT_UPDATED", serverId, payload: data.event });
    }).then(safePush);

    // Voice events — dispatched for ALL servers so voice activity is visible across servers
    listen("server:voice_joined", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      noteVoice(serverId, data.channel_id);
      dispatch({ type: "VOICE_JOINED", serverId, payload: {
        channelId: data.channel_id as number,
        publicKey: data.public_key as string,
        displayName: data.display_name as string,
      }});
      // The activity log's live refresh. This event already crossed the wire
      // for the voice roster, so the log view rides on it rather than the
      // server broadcasting a second copy of every join to every admin.
      window.dispatchEvent(new CustomEvent("farder:voice-activity"));
    }).then(safePush);

    // The server took this person out of the voice channel: they may not be in it any more.
    listen<{ channel_id: number }>("voice://put-out", (e) => {
      for (const [sid, v] of Object.entries(stateRef.current.servers)) if (v.currentVoiceChannelId === e.payload.channel_id) {
        const name = v.channels.find((c) => c.id === e.payload.channel_id)?.name;
        dispatch({ type: "LEAVE_VOICE_CHANNEL", serverId: sid });
        toast.info(name ? `You were taken out of ${name}: you may not join it any more.` : "You were taken out of the voice channel: you may not join it any more.");
      }
    }).then(safePush);

    listen("server:voice_left", (e) => {
      const data = e.payload as any;
      const serverId = data.server_id as string;
      noteVoice(serverId, data.channel_id);
      dispatch({ type: "VOICE_LEFT", serverId, payload: {
        channelId: data.channel_id as number,
        publicKey: data.public_key as string,
      }});
      window.dispatchEvent(new CustomEvent("farder:voice-activity"));
    }).then(safePush);

    return () => {
      cancelled = true;
      unlisten.forEach((u) => u());
    };
  }, [dispatch]);
}

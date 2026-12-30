// Forwarding a message (docs/modules/forwarding.md): what of it goes along, and sending it to a conversation.
//
// A forwarded message is an ordinary one whose text begins with a mark, so it works everywhere (locked channels, private chats,
// older apps, which show the mark as words). It does not say whose words they were: nobody could check that.

import { wordsOf } from "./replies";
import * as api from "./tauri-bridge";
import { displayGarble } from "./garble";
import { NOT_FOR_YOU, peerOf, refOf, sendLocked } from "./privateChat";
import type { DmEntry, MessageInfo, SealedAttachmentRef, SealedDecryptEntry } from "./types";
import { isDeletedUser } from "./types";
import type { BuddyEntry } from "./buddy";

const MARK = "\u21aa Forwarded";
const IMAGE_URL = /https?:\/\/[^\s]+\.(?:png|jpg|jpeg|gif|webp)(?:\?[^\s|]*)?/gi;

export const withMark = (text: string): string => (text ? `${MARK}\n${text}` : MARK);
/** The words without the mark, or null when it is not a forwarded message. */
export function unmark(text: string): string | null {
  return text === MARK ? "" : text.startsWith(`${MARK}\n`) ? text.slice(MARK.length + 1) : null;
}

export interface ForwardFile { file_id: number; name: string; key?: SealedAttachmentRef }
export interface Forward {
  server_id: string;
  text: string;
  files: ForwardFile[];
  /** From a private conversation or a locked channel. */
  locked: boolean;
}

/** What can be forwarded of a message: what the reader sees of it. Null: nothing (deleted, not readable, a poll). */
export function forwardOf(serverId: string, m: MessageInfo, own: boolean, sealed: SealedDecryptEntry | undefined, dm: boolean): Forward | null {
  if (isDeletedUser(m.author) || m.widget || m.content === NOT_FOR_YOU) return null;
  let text = m.content, files: ForwardFile[] = (m.attachments ?? []).filter((a) => a.redacted_by_moderator == null).map((a) => ({ file_id: a.file_id, name: a.name, ...(a.key && { key: a.key }) }));
  if (m.is_e2ee && m.sealed != null && text === "") {
    if (sealed?.kind !== "decrypted") return null;
    const keys = sealed.attachments ?? [];
    text = sealed.content;
    files = keys.length === m.attachments.length ? m.attachments.map((a, i) => ({ file_id: a.file_id, name: keys[i].fileName, key: keys[i] })) : [];
  }
  if (m.garble && !own) text = displayGarble(text, m.garble, m.event_hash ?? `m${m.id}`);
  // The picture itself goes along; its address would fetch it once more.
  if (files.length > 0) text = text.replace(IMAGE_URL, "").trim();
  text = wordsOf(text);
  text = unmark(text) ?? text;
  return text || files.length > 0 ? { server_id: serverId, text, files, locked: dm || !!m.is_e2ee } : null;
}

/** The part of a server's state that sending needs. */
export interface Place { logServerId: string | null; dms: DmEntry[] }
export interface OwnSealed { eventHash: string; content: string; attachments: SealedAttachmentRef[] }

/** Sends it (and `note` after it) to one conversation. `sealed` hears what was sent into a locked channel: only this computer can show it. */
export async function deliver(f: Forward, to: BuddyEntry, place: Place, note: string, sealed: (own: OwnSealed) => void): Promise<void> {
  const sid = to.server_id;
  const channelId = to.fresh ? (await api.openDm(sid, to.who!.key)).channel.id : to.channel_id;
  const dm = place.dms.find((d) => d.channel.id === channelId), peer = to.kind === "channel" ? null : dm ? peerOf(dm) : to.who?.key;
  if (peer === undefined) throw new Error("This conversation is not there any more.");
  const files: api.ForwardedFile[] = [];
  for (const x of f.files) files.push(await api.forwardFile(f.server_id, x.file_id, x.key ?? null, sid, channelId, to.encrypted || peer !== null));
  const log = place.logServerId;
  if (to.encrypted && !log) throw new Error("This channel is locked, but the server has no log.");
  const say = async (text: string, with_: typeof files) => {
    if (to.encrypted) {
      const sent = await api.sendSealedMessage(sid, log!, channelId, text, null, with_.map((x) => ({ ...x, key_hex: x.key_hex! })));
      sealed({ eventHash: sent.event_hash, content: text, attachments: with_.map(refOf) });
    } else if (peer !== null) {
      await sendLocked(sid, peer, text, with_.map(refOf), (locked) => api.sendMessage(sid, channelId, locked, undefined, with_.map((x) => x.file_id)));
    } else if (log) {
      await api.submitEvent(sid, log, channelId, text, null, with_.map((x) => ({ contentHash: x.content_hash, declaredType: x.mime_type, size: x.size })));
    } else {
      await api.sendMessage(sid, channelId, text, undefined, with_.map((x) => x.file_id));
    }
  };
  await say(withMark(f.text), files);
  if (note.trim()) await say(note.trim(), []);
}

// Direct messages and group chats: who they are with, and how their text is locked and read (docs/modules/group-chats.md).
//
// Every place that shows or sends private text goes through a `Peer`: the other person's key, or for a group its channel and people.
// What is read here never throws: a line that cannot be read says so.

import * as api from "./tauri-bridge";
import { groupName } from "./buddy";
import { keyed, splitKeys, withKeys } from "./lockedFiles";
import type { DmEntry, MessageInfo, SealedAttachmentRef } from "./types";
import { memberDisplayName, publicKeyToString } from "./types";

/** `vk_...`, or `group:<channel id>:vk_...,vk_...`. */
export type Peer = string;

export const GROUP_MAX = 10;
/** Written before you were in the group (it was not locked for you), or changed on the way. */
export const NOT_FOR_YOU = "Earlier messages are not shown: they were written before you were in this group.";

export function peerOf(d: DmEntry): Peer {
  return d.group ? `group:${d.channel.id}:${d.group.members.map((m) => publicKeyToString(m.public_key)).join(",")}` : publicKeyToString(d.participant.public_key);
}

function groupOf(peer: Peer): { channelId: number; members: string[] } | null {
  const m = /^group:(\d+):(.*)$/.exec(peer);
  return m ? { channelId: Number(m[1]), members: m[2].split(",") } : null;
}
export const isGroupPeer = (peer: Peer): boolean => groupOf(peer) !== null;

/** The other person, or the group's name (without one: its people). */
export function chatName(d: DmEntry): string {
  if (!d.group) return memberDisplayName(d.participant.display_name);
  return groupName(d.group);
}

function lockText(peer: Peer, text: string): Promise<string> {
  const g = groupOf(peer);
  return g ? api.groupEncrypt(g.channelId, g.members, text) : api.dmEncrypt(peer, text);
}

/** The same with files, which were locked before they were uploaded. */
const lockMessage = (peer: Peer, text: string, files: SealedAttachmentRef[]): Promise<string> => lockText(peer, withKeys(text, files));
export const refOf = (f: { key_hex: string | null; file_name: string; mime_type: string }): SealedAttachmentRef => ({ keyHex: f.key_hex!, fileName: f.file_name, mimeType: f.mime_type });

/** What the server answers (groups.rs) when a line is not locked for exactly the people who are in the group now. */
const GROUP_CHANGED = "the people in this group have changed";

/** Lock and send. Somebody may have been added a moment ago, before this app heard of it: then it is locked again for the people there
 *  are now. Every line that is sent or changed goes through here. */
export async function sendLocked<T>(serverId: string, peer: Peer, text: string, files: SealedAttachmentRef[], send: (locked: string) => Promise<T>): Promise<T> {
  for (let tries = 0; ; tries++) {
    try {
      return await send(await lockMessage(peer, text, files));
    } catch (e) {
      const g = groupOf(peer);
      if (!g || tries === 3 || !String(e).includes(GROUP_CHANGED)) throw e;
      const now = (await api.listDms(serverId)).find((d) => d.channel.id === g.channelId);
      if (!now) throw e;
      peer = peerOf(now);
    }
  }
}

/** The text of one message. `author`: who the server says wrote it. */
export async function readText(peer: Peer, author: string, content: string): Promise<string> {
  return splitKeys(await unlock(peer, author, content)).text;
}

async function unlock(peer: Peer, author: string, content: string): Promise<string> {
  const g = groupOf(peer);
  if (g) return content === "" ? "" : api.groupDecrypt(g.channelId, author, content).catch(() => NOT_FOR_YOU);
  // A direct message from before they were locked shows as it is.
  return api.dmDecrypt(peer, content).catch(() => content);
}

export async function readMessage<T extends MessageInfo>(peer: Peer, m: T): Promise<T> {
  const plain = await unlock(peer, publicKeyToString(m.author), m.content), { text, files } = splitKeys(plain);
  // A line that was not locked for you has files you cannot open either.
  return { ...m, content: text, attachments: plain === NOT_FOR_YOU ? [] : keyed(m.attachments ?? [], files) };
}

/** A page of history, newest first. Of what was not written for you only the newest line stays, as a note. */
export async function readPage<T extends MessageInfo>(peer: Peer, page: T[]): Promise<T[]> {
  const all = await Promise.all(page.map((m) => readMessage(peer, m)));
  if (!isGroupPeer(peer)) return all;
  const first = all.findIndex((m) => m.content === NOT_FOR_YOU);
  return all.filter((m, i) => m.content !== NOT_FOR_YOU || i === first);
}

// Files in private conversations (docs/modules/group-chats.md): each is locked before it leaves this computer, and its key, name and
// kind travel inside the locked text of the message. This is that part of the text.

import type { AttachmentInfo, SealedAttachmentRef } from "./types";

/** What an app that does not know this shows. The invisible sign at the end keeps it apart from typed words. */
const MARK = "\n\u{1f512} Locked file, needs a newer Farder\u2063";

export function withKeys(text: string, files: SealedAttachmentRef[]): string {
  return files.length ? text + MARK + JSON.stringify(files.map((f) => [f.keyHex, f.fileName, f.mimeType])) : text;
}

/** The words, and the keys of the files. Anything malformed stays text. */
export function splitKeys(plain: string): { text: string; files: SealedAttachmentRef[] } {
  const at = plain.lastIndexOf(MARK);
  if (at < 0) return { text: plain, files: [] };
  try {
    const list: unknown = JSON.parse(plain.slice(at + MARK.length));
    if (Array.isArray(list) && list.length > 0 && list.every((f) => Array.isArray(f) && f.length === 3 && f.every((x) => typeof x === "string") && /^[0-9a-f]{64}$/.test(f[0]))) {
      return { text: plain.slice(0, at), files: list.map(([keyHex, fileName, mimeType]) => ({ keyHex, fileName, mimeType })) };
    }
  } catch { /* text */ }
  return { text: plain, files: [] };
}

/** The attachments with their keys and real names, in the order they were sent. When the server's list has another length nobody can
 *  say which key belongs to which file: then none is offered. (A key with the wrong file opens nothing.) */
export function keyed(attachments: AttachmentInfo[], files: SealedAttachmentRef[]): AttachmentInfo[] {
  if (files.length === 0) return attachments;
  if (files.length !== attachments.length) return [];
  return attachments.map((a, i) => ({ ...a, name: files[i].fileName, mime_type: files[i].mimeType, key: files[i] }));
}

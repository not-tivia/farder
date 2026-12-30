import { useEffect, useMemo, useRef, useState } from "react";
import { newToHear } from "../lib/aloud";
import { lineText, notYet } from "../lib/buddy";
import { hideSpoilers } from "../lib/spoiler";
import { publicKeyToString, type MessageInfo, type SealedDecryptEntry } from "../lib/types";

/** `text` null: not there yet (still being decrypted). */
export interface HeardLine { id: number; mine: boolean; who: string; text: string | null }

/** Nothing to see: a screen reader reads out what others write in the conversation on screen. `where` says which one; undefined lines: not loaded yet. */
export function LinesAloud({ where, lines }: { where: string; lines: HeardLine[] | undefined }) {
  const heard = useRef<{ where: string; upTo: number | null }>({ where: "", upTo: null });
  const [said, setSaid] = useState<{ id: number; text: string }[]>([]);
  useEffect(() => {
    if (heard.current.where !== where) { heard.current = { where, upTo: null }; setSaid([]); }
    if (!lines) return;
    const { upTo, say, more } = newToHear(heard.current.upTo, lines, (l) => l.text !== null, (l) => l.mine);
    heard.current.upTo = upTo;
    const now = more ? [{ id: -upTo, text: `${more} new messages` }] : say.map((l) => ({ id: l.id, text: `${l.who}: ${hideSpoilers(l.text ?? "")}` }));
    // What was deleted goes from here too. A count has no message of its own.
    const there = new Set(lines.map((l) => l.id)), next = (old: typeof now) => [...old.filter((l) => l.id < 0 || there.has(l.id)), ...now].slice(-5);
    setSaid((old) => now.length || next(old).length !== old.length ? next(old) : old);
  }, [where, lines]);
  return <div className="only-heard" role="log" aria-live="polite" aria-relevant="additions" aria-label="New messages">{said.map((l) => <p key={l.id}>{l.text}</p>)}</div>;
}

export default function NewMessagesAloud({ where, messages, names, ownPk, sealed }: {
  where: string; messages: MessageInfo[] | undefined; names: Record<string, string>; ownPk: string | null; sealed?: Record<number, SealedDecryptEntry>;
}) {
  // Not for `names`: a new object every time, and nothing new to read.
  const lines = useMemo(() => !messages || !ownPk ? undefined : messages.map((m): HeardLine => ({
    id: m.id, mine: publicKeyToString(m.author) === ownPk, who: m.author_name_override ?? names[publicKeyToString(m.author)] ?? "Somebody",
    text: notYet(m, sealed?.[m.id]) ? null : lineText(m, false, sealed?.[m.id]),
  })), [messages, ownPk, sealed]); // eslint-disable-line react-hooks/exhaustive-deps
  return <LinesAloud where={where} lines={lines} />;
}

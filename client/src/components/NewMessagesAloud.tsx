import { useEffect, useRef, useState } from "react";
import { newToHear } from "../lib/aloud";
import { lineText } from "../lib/buddy";
import { hideSpoilers } from "../lib/spoiler";
import { publicKeyToString, type MessageInfo, type SealedDecryptEntry } from "../lib/types";

/** Nothing to see: a screen reader reads out what others write in the conversation on screen. `where` says which one; undefined messages: not loaded yet. */
export default function NewMessagesAloud({ where, messages, names, ownPk, sealed }: {
  where: string; messages: MessageInfo[] | undefined; names: Record<string, string>; ownPk: string | null; sealed?: Record<number, SealedDecryptEntry>;
}) {
  const heard = useRef<{ where: string; upTo: number | null }>({ where: "", upTo: null });
  const [lines, setLines] = useState<{ id: number; text: string }[]>([]);
  useEffect(() => {
    if (heard.current.where !== where) { heard.current = { where, upTo: null }; setLines([]); }
    if (!messages || !ownPk) return;
    const { upTo, say, more } = newToHear(heard.current.upTo, messages, (m) => !m.is_e2ee || m.sealed == null || m.content !== "" || !!sealed?.[m.id], (m) => publicKeyToString(m.author) === ownPk);
    heard.current.upTo = upTo;
    const now = more ? [{ id: upTo, text: `${more} new messages` }]
      : say.map((m) => ({ id: m.id, text: `${m.author_name_override ?? names[publicKeyToString(m.author)] ?? "Somebody"}: ${hideSpoilers(lineText(m, false, sealed?.[m.id]))}` }));
    if (now.length) setLines((old) => [...old, ...now].slice(-5));
    // Not for `names`: a new object every time, and nothing new to read.
  }, [where, messages, ownPk, sealed]); // eslint-disable-line react-hooks/exhaustive-deps
  return <div className="only-heard" role="log" aria-live="polite" aria-relevant="additions" aria-label="New messages">{lines.map((l) => <p key={l.id}>{l.text}</p>)}</div>;
}

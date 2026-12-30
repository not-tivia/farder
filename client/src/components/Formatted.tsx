import { Fragment, useMemo, type ReactNode } from "react";
import { open as openExternal } from "@tauri-apps/plugin-shell";
import { format, type Node } from "../lib/format";
import { toast } from "../lib/toast";
import Icon from "./Icon";
import { Spoiler } from "./Spoiler";

/** The address as a browser reads it: letters of another alphabet that look like ours become visible in it. */
function reads(url: string): string {
  try { return new URL(url).href; } catch { return url; }
}

function draw(n: Node, words: (text: string) => ReactNode): ReactNode {
  switch (n.kind) {
    case "text": return words(n.text);
    case "link": return <a className="message-link" href={n.text} title={reads(n.text)} onClick={(e) => { e.preventDefault(); e.stopPropagation(); void openExternal(n.text).catch(() => toast.error("This link could not be opened.")); }}>{n.text}</a>;
    case "code": return <code className="message-code">{n.text}</code>;
    case "block": return <span className="message-block">
      <button className="message-block-copy" aria-label="Copy the code" title="Copy the code" onClick={() => void navigator.clipboard.writeText(n.text).then(() => toast.success("Copied"), () => toast.error("That could not be copied."))}><Icon name="copy" /></button>
      <code tabIndex={0} aria-label={n.lang ? `Code, ${n.lang}` : "Code"}>{n.text}</code></span>;
    case "covered": return <Spoiler>{drawAll(n.inside, words)}</Spoiler>;
    case "bold": return <strong>{drawAll(n.inside, words)}</strong>;
    case "slanted": return <i>{drawAll(n.inside, words)}</i>;
    case "under": return <u>{drawAll(n.inside, words)}</u>;
    case "struck": return <s>{drawAll(n.inside, words)}</s>;
    case "quote": return <span className="message-quote" role="blockquote">{drawAll(n.inside, words)}</span>;
    case "item": return <span className="message-item">{drawAll(n.inside, words)}</span>;
    case "head": return <span className={`message-head level${n.level}`} role="heading" aria-level={n.level + 2}>{drawAll(n.inside, words)}</span>;
  }
}

/** `words` draws the pieces that are only words, in their order (mentions, emoji). */
export const drawAll = (nodes: Node[], words: (text: string) => ReactNode): ReactNode[] => nodes.map((n, i) => <Fragment key={i}>{draw(n, words)}</Fragment>);

const asTyped = (text: string): ReactNode => text;
/** Words with their signs, without mentions and emoji. */
export default function Formatted({ text }: { text: string }) {
  const nodes = useMemo(() => format(text), [text]);
  return <>{drawAll(nodes, asTyped)}</>;
}

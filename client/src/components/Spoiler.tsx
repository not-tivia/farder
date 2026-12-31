import { useState, type ReactNode } from "react";
import Icon from "./Icon";
import { spoilerParts } from "../lib/spoiler";

/** Covered words: a click (or Enter) shows them, another covers them again. Covered, they cannot be selected, copied or clicked. */
export function Spoiler({ children }: { children: ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <span
      className={`spoiler${open ? " open" : ""}`}
      role="button"
      tabIndex={0}
      aria-expanded={open}
      aria-label={open ? undefined : "Spoiler, click to show it"}
      title={open ? undefined : "Spoiler: click to show it"}
      onClick={() => setOpen(!open)}
      onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); setOpen(!open); } }}
    ><span>{children}</span></span>
  );
}

/** Plain text with its spoilers. */
export function SpoilerText({ text }: { text: string }) {
  return <>{spoilerParts(text).map((p, i) => (p.covered ? <Spoiler key={i}>{p.text}</Spoiler> : <span key={i}>{p.text}</span>))}</>;
}

/** Covered pictures and files. They are not even fetched before the click. */
export function SpoilerFiles({ covered, count, children }: { covered: boolean; count: number; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  if (!covered || open) return <>{children}</>;
  return <button className="spoiler-files" onClick={() => setOpen(true)}><Icon name="eye" slot="spoiler" />{count > 1 ? `Spoiler: ${count} files. Click to show them` : "Spoiler. Click to show it"}</button>;
}

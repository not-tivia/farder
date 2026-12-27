import type { ReactNode } from "react";

/** Details most people never need: one quiet line that opens. What somebody must know BEFORE they switch something on stays outside. */
export default function More({ children, label = "More about this" }: { children: ReactNode; label?: string }) {
  return <details className="settings-more"><summary>{label}</summary><div>{children}</div></details>;
}

import type { ReactNode } from "react";
import Dialog from "./Dialog";

/**
 * Confirmation for an irreversible action.
 *
 * Its job is not "are you sure" — people click through that — but **stating what
 * is actually lost**, which is why `consequence` is a required prop rather than
 * an optional flourish.
 *
 * Built for the encryption actions (sub-5b G4) and always general: retiring a
 * device, resetting a channel, deleting a channel and everything in it. The
 * encryption side of the app used it from the start while the older UI deleted
 * channels, roles and categories from a context menu on a single click, with the
 * error swallowed — so a failed delete looked exactly like a successful one.
 */
export function ConfirmDialog({
  title,
  consequence,
  confirmLabel,
  busy,
  error,
  onCancel,
  onConfirm,
}: {
  title: string;
  /** What this irreversibly costs, in plain language. Required on purpose. */
  consequence: ReactNode;
  confirmLabel: string;
  busy?: boolean;
  error?: string | null;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  return (
    <Dialog title={title} onClose={busy ? undefined : onCancel} width={420}>
        <div style={{ fontSize: 12, lineHeight: 1.5, marginBottom: 14 }}>{consequence}</div>
        {error && (
          <div role="alert" style={{ fontSize: 12, marginBottom: 10, color: "var(--f-danger)" }}>
            {error}
          </div>
        )}
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <button className="xp-button quiet" onClick={onCancel} disabled={busy}>
            Cancel
          </button>
          <button className="xp-button" onClick={onConfirm} disabled={busy}>
            {busy ? "Working…" : confirmLabel}
          </button>
        </div>
    </Dialog>
  );
}

/** Previous name, kept so the encryption call sites read as they always did. */
export const E2eeConfirmDialog = ConfirmDialog;

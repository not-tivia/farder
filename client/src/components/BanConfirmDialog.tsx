import { useState } from "react";
import Dialog from "./Dialog";

interface Props {
  targetName: string;
  onCancel: () => void;
  onConfirm: (reason: string) => void;
}

export default function BanConfirmDialog({ targetName, onCancel, onConfirm }: Props) {
  const [reason, setReason] = useState("");

  return (
    <Dialog title={<>Ban {targetName}?</>} onClose={onCancel} width={400}>
        <p style={{ fontSize: 11, color: "var(--xp-text-muted, #666)" }}>
          They won't be able to rejoin with this identity.
        </p>
        <label style={{ fontSize: 11, display: "block", marginTop: 8, marginBottom: 4 }}>
          Reason (optional)
        </label>
        <textarea
          value={reason}
          onChange={(e) => setReason(e.target.value)}
          maxLength={200}
          rows={3}
          style={{ width: "100%", font: "inherit", boxSizing: "border-box" }}
        />
        <div style={{ fontSize: 9, color: "var(--xp-text-muted, #888)", textAlign: "right" }}>
          {reason.length}/200
        </div>
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 6, marginTop: 12 }}>
          <button className="xp-button quiet" onClick={onCancel}>
            Cancel
          </button>
          {/* Themed button; the danger is said in the theme's own red, not a fixed colour. */}
          <button
            className="xp-button"
            onClick={() => onConfirm(reason.trim())}
            style={{ fontWeight: 600 }}
          >
            Ban
          </button>
        </div>
    </Dialog>
  );
}

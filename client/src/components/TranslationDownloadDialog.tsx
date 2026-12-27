// client/src/components/TranslationDownloadDialog.tsx

import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { displayName } from "../lib/translation/lang";
import type { DownloadProgress } from "../lib/translation/types";
import Dialog from "./Dialog";

interface Props {
  pair: { src: string; trg: string };
  onConfirm: () => void;
  onCancel: () => void;
  inProgress: boolean;  // true once user accepted; show progress instead of confirm
}

export function TranslationDownloadDialog({ pair, onConfirm, onCancel, inProgress }: Props) {
  const [progress, setProgress] = useState<DownloadProgress | null>(null);

  useEffect(() => {
    if (!inProgress) return;
    const unlistenP = listen<DownloadProgress>("translation:progress", (evt) => {
      const p = evt.payload;
      if (p.pair.src === pair.src && p.pair.trg === pair.trg) {
        setProgress(p);
      }
    });
    return () => { unlistenP.then((u) => u()); };
  }, [inProgress, pair.src, pair.trg]);

  return (
    <Dialog title="Download translation model?" width={440} zIndex={1000}>
        <p>
          Downloading the {displayName(pair.src)} ↔ {displayName(pair.trg)} model from
          Mozilla's servers (storage.googleapis.com).
        </p>
        <p style={{ fontSize: "0.9em", color: "var(--xp-text-muted, #666)" }}>
          Mozilla will see your IP address and the language pair you're requesting.
        </p>
        <p style={{ fontSize: "0.9em", color: "var(--xp-text-muted, #666)" }}>
          Once downloaded, all translation runs entirely on your device — no chat
          content is ever sent anywhere.
        </p>
        {inProgress && progress && (
          <div style={{ margin: "12px 0" }}>
            <div>{progress.stage}: {progress.message ?? ""}</div>
            <progress
              value={progress.bytes_done}
              max={progress.bytes_total || 1}
              style={{ width: "100%" }}
            />
          </div>
        )}
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end", marginTop: 16 }}>
          <button className="xp-button quiet" onClick={onCancel} disabled={inProgress}>Cancel</button>
          <button className="xp-button" onClick={onConfirm} disabled={inProgress}>Download</button>
        </div>
    </Dialog>
  );
}


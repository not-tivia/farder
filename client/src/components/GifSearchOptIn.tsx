import Dialog from "./Dialog";

interface Props {
  onCancel: () => void;
  onEnable: () => void;
}

export default function GifSearchOptIn({ onCancel, onEnable }: Props) {
  return (
    <Dialog title="Enable GIF search?" onClose={onCancel} width={420}>
        <p style={{ fontSize: 11, lineHeight: 1.5 }}>
          GIF search uses Tenor (owned by Google). When enabled, Tenor will see your search terms and your IP address. NSFW content is filtered out by default.
        </p>
        <p style={{ fontSize: 11, color: "var(--xp-text-muted, #666)" }}>
          You can disable this anytime in Settings → GIF Search.
        </p>
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 6, marginTop: 16 }}>
          <button className="xp-button quiet" onClick={onCancel}>
            Cancel
          </button>
          <button className="xp-button" onClick={onEnable}>
            Enable
          </button>
        </div>
    </Dialog>
  );
}

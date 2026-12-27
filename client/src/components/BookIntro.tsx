import Dialog from "./Dialog";

interface Props {
  onDismiss: () => void;
}

export default function BookIntro({ onDismiss }: Props) {
  return (
    <Dialog title="Welcome to your Reaction Book" onClose={onDismiss} width={460} zIndex={3000}>
        <p>
          Upload images here, then react with them on any server. Right-click any image in chat to save it directly to your book.
        </p>
        <p style={{ fontSize: 11, color: "var(--xp-text-muted, #666)" }}>
          Items are stored locally on your machine and uploaded to a server only when you actually use them there.
        </p>
        <div style={{ display: "flex", justifyContent: "flex-end", marginTop: 16 }}>
          <button className="xp-button" onClick={onDismiss}>
            Got it
          </button>
        </div>
    </Dialog>
  );
}

import Dialog from "./Dialog";

interface Props {
  onDismiss: () => void;
}

export default function CustomizerIntro({ onDismiss }: Props) {
  return (
    <Dialog title="Welcome to the Customizer" onClose={onDismiss} width={460} zIndex={3000}>
        <p>
          Pick a region from the list, change its background color, drop in an image, or change the text color.
          Hit <strong>Save</strong> when you're done. Use <strong>Undo</strong> if you change your mind.
        </p>
        <p style={{ fontSize: 11, color: "var(--xp-text-muted, #666)" }}>
          Your edits go into a new theme — built-in themes are never modified.
        </p>
        <div style={{ display: "flex", justifyContent: "flex-end", marginTop: 16 }}>
          <button className="xp-button" onClick={onDismiss}>
            Got it
          </button>
        </div>
    </Dialog>
  );
}

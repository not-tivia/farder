interface Props {
  label: string;
  keyLabel: string;
  capturing?: boolean;
  onRebind: () => void;
  onClear?: () => void;
}

/** A row showing the current key as a chip, with a button to choose another and, where it may be empty, one to take it away. */
export default function KeybindRow({ label, keyLabel, capturing, onRebind, onClear }: Props) {
  return (
    <div className="settings-keybind">
      <span className="settings-keybind-label">{label}</span>
      <kbd className="settings-kbd">{keyLabel}</kbd>
      <button type="button" className="settings-btn" aria-label={`Change the key: ${label}`} onClick={onRebind}>
        {capturing ? "Press a key..." : "Change"}
      </button>
      {onClear && <button type="button" className="settings-btn" aria-label={`Remove the key: ${label}`} onClick={onClear}>Remove</button>}
    </div>
  );
}

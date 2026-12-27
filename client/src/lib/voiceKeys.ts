// The keys for talking, muting and deafening (docs/modules/voice-keys.md): their names, and reading one from the keyboard or
// mouse. No Tauri in here, so it can be tested. The rules for which keys exist are in `voice/keys.rs`; it has the last word.

const NAMES: Record<string, string> = {
  Backquote: "` (left of 1)", Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]", Semicolon: ";", Quote: "'", Backslash: "\\", Comma: ",", Period: ".", Slash: "/",
  IntlBackslash: "the key next to left Shift", ControlLeft: "Left Ctrl", ControlRight: "Right Ctrl", ShiftLeft: "Left Shift", ShiftRight: "Right Shift", AltLeft: "Left Alt", AltRight: "Right Alt",
  CapsLock: "Caps Lock", ArrowLeft: "Left arrow", ArrowRight: "Right arrow", ArrowUp: "Up arrow", ArrowDown: "Down arrow", PageUp: "Page Up", PageDown: "Page Down",
  Mouse3: "Mouse wheel button", Mouse4: "Mouse side button (back)", Mouse5: "Mouse side button (forward)",
};

/** `Ctrl+KeyM` as a person would say it. */
export function keyName(binding: string | null | undefined): string {
  if (!binding) return "None";
  const parts = binding.split("+"), key = parts.pop()!;
  return [...parts, NAMES[key] ?? key.replace(/^(Key|Digit)(?=.$)/, "").replace(/^Numpad/, "Numpad ")].join("+");
}

const MOD = /^(Control|Shift|Alt)(Left|Right)$/;
interface KeyLike { code: string; ctrlKey: boolean; shiftKey: boolean; altKey: boolean }
const mods = (e: Omit<KeyLike, "code">) => (e.ctrlKey ? "Ctrl+" : "") + (e.shiftKey ? "Shift+" : "") + (e.altKey ? "Alt+" : "");

/** Key pressed: the finished choice, or null while only Ctrl, Shift or Alt is down (more may follow). */
export const chosenOnDown = (e: KeyLike): string | null => (MOD.test(e.code) || !e.code ? null : mods(e) + e.code);
/** Key let go: Ctrl, Shift or Alt on its own is a choice too. */
export const chosenOnUp = (e: KeyLike): string | null => (MOD.test(e.code) ? e.code : null);
/** Mouse pressed: the wheel and the side buttons. The two main buttons are needed for everything else. */
export function chosenOnMouse(e: Omit<KeyLike, "code"> & { button: number }): string | null {
  const name = ({ 1: "Mouse3", 3: "Mouse4", 4: "Mouse5" } as Record<number, string>)[e.button];
  return name ? mods(e) + name : null;
}

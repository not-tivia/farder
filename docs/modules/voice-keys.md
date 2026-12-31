# Voice keys

> **File(s):** `client/src-tauri/src/voice/keys.rs`, `client/src/lib/voiceKeys.ts`, `client/src/lib/typing.ts`, `client/src/hooks/useVoiceKeys.ts`, `client/src/components/HoldToTalk.tsx`, `client/src/components/settings/VoiceKeySettings.tsx`
> **Last reviewed:** 2026-12-27

Hold a key to talk, press one to mute, press one to deafen: also while a game is in front. Settings > Voice > Keys.

## How it works

- **Only during a call, only the chosen keys.** Every 10 ms `run` asks Windows "is this key down now?" (`GetAsyncKeyState`, top bit only).
  No keyboard hook, nothing inside the game, no other key is looked at, and the game still gets the key.
- **Every failure means "not down"**, so a failure closes the microphone. Talking follows the key as it is, not press and release messages: a missed release cannot leave it open.
- **200 ms more** after letting go (`TAIL`), or the last word is cut off.
- **Mute and deafen** act once per press and play two notes (`voice://key`, `useCalls.ts`): down is off, up is on. In a game nobody sees the button.
- **Letters while typing:** with the cursor in a text box of Farder (`voice_typing`), keys that write something are ignored while Farder is in front. In other programs they count; the settings say so.
- **A combination** (`Ctrl+Shift+KeyM`) needs all its keys and does not mind others, so talking works while Shift is held to run.
- **Names** are `KeyboardEvent.code` (a place on the keyboard) plus `Mouse3` to `Mouse5`. Places become key codes through the language in use (`MapVirtualKeyW`).
- **The talk button** in the voice bar and the call bar can be held with the mouse; it goes the same way (`voice_hold_talk`).
- Switching between Open Mic and Push to Talk works during a call (`VoiceController::set_mode`).
- The speaking ring stays dark for what is said without the key, because nobody hears it.

## Programs that run as administrator

Windows hides the keyboard from ordinary programs while such a program is in front. Farder looks once a second; after four times in a row the bar names the program
(`VoiceState.keys_blocked`) until a chosen key is seen after all or the call ends. If Windows will not say anything about a program, nothing is shown.

## Outside Windows

On Linux with X11 the keys work everywhere too, the state of the keyboard being asked the same way (`x11::key_down`). Under Wayland, and on other
systems, `everywhere()` is false: the talk key is heard in Farder's own window only (`ChannelSidebar.tsx`), and there are no mute and deafen keys.

## Tests

Unit tests in `keys.rs`, `voice/mod.rs` and `voicekeys.test.mjs`. The self-test never presses or reads real keys: under it, `held-keys.txt` in the app's data folder names the keys that are "down" (`pretended`).
Not covered by any automatic test: a real key press, a real game, a program that runs as administrator.

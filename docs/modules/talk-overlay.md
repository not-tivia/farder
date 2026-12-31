# Who is talking, on top of a game

> **File(s):** `client/src-tauri/src/talk_overlay.rs`, `client/src/components/TalkOverlay.tsx`, `client/src/lib/talk.ts`, `client/src/hooks/useTalkNames.ts`, `client/src/components/settings/TalkOverlaySettings.tsx`

A small see-through window with the picture and name of everybody who is talking right now, yourself too (so you see that push-to-talk
works). In voice channels and private calls. Settings > Voice > "Show who is talking".

- **On top of games** (the default): during a call, while the window in front covers a whole screen and has no title bar
  (`popup_place.rs`, the same rule as for pop-ups; full-screen video counts). **During every call**, or **never**.
- **Where:** one of six spots, top left without a choice, on the screen the game is on; or dragged anywhere ("Drag it into place" shows a
  sample). Kept as `talk_overlay` in `settings.json`, in shares of the screen like the pop-ups' place, but separate from it.
- At most six names, then "and N more". A name stays for a second after the last word.

## How it works

- `run` in Rust is the only one that makes and destroys the window (label `talk`, `index.html?talk=1`): it exists only during a call, or while
  the sample is up. Then it looks every 0.7 seconds whether a game fills a screen.
- The page hears WHO talks from the voice engine itself (`voice://state-changed`, `peer-speaking`, `local-speaking`), so it does not depend on
  the main window, which sleeps behind a game. The main window only sends names and picture hashes (`talk:people`), when they change and when
  the page asks (`talk:ready`).
- The page measures what it shows and calls `talk_layout`; Rust sizes, places, shows or hides the window.
- Clicks go through it and it never takes the keyboard, except while the sample is up. Nothing is put into the game, and nothing in it is read.

## Limits

- On Linux the window is not managed by the desktop while the names show, or a full-screen game would cover it (`linux::over_games`).
- Above a game in EXCLUSIVE full-screen Windows shows no other window at all. Borderless or windowed full-screen works.
- Whoever watches your whole shared screen sees the names too; sharing only the game's window does not include them.
- Not on phones.

Tests: `client/tests/talk.test.mjs`, `cargo test talk_overlay`, self-test `voice` (as "during every call"). On top of a real game: UNVERIFIED.

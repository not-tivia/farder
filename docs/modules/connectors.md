# Outside chat connectors

**What it does:** lets chats from other services appear in the buddy list and open
in the normal chat windows: **Signal** (`signal.md`) and one pretend service ("Test", an echo
bot), both switched on in Settings -> Buddy list.

**Files:** `client/src/lib/connectors/`: `types.ts` (the `Connector` interface),
`hub.ts` (pure: holds connectors, builds buddy rows and `ChatState`, read marks,
checked send), `testConnector.ts`, `signal.ts`, `index.ts` (the main window's hub and the
on/off switch).

## How it connects

- A conversation is addressed like a Farder one: server id `ext:<connector>`,
  channel id a number the hub hands out for the session. `buddy.rs` needs no change.
- `useSmallWindows` puts `hub.buddyEntries()` above the Farder entries, builds
  outside `ChatState`s from the hub, and republishes when the hub changes.
- The `notify:reply` listener in `useServerEvents.ts` hands `ext:` sends to
  `hub.send`. They never reach `sendMessage` or a Farder server.

- A connector may keep more itself: `last` (order), `read` with `markRead`, and `quiet` (only the search shows the chat).
- An outside chat's window has the class `outside`: own messages right, in another tint (every theme).

## Adding a service

Implement `Connector` and `hub.add` it. Keep its login and messages on this
computer. Every chat window says the chat is not protected by Farder's encryption.

A connector that loads a service's web page must do so in a window whose label
matches nothing in `capabilities/default.json`, so the page gets no Tauri commands.

## Tested

`node --test scripts/selftest/connectors.test.mjs` (the hub, no window) and the window self-test's `connectors` scenario
(settings, list, chat window, and that a line sent there never reaches the Farder server).

## Limits

- Outside chats show only in the buddy list and chat windows, not the main window or the edge strip. Pop-ups are the
  connector's own work (Signal has them, `signal.rs`).
- Messages and read marks are held in memory and are gone when Farder closes.
- The garble ("speak as") setting is not applied to outside chats.

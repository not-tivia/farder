# Signal

**What it does:** Settings -> Buddy list -> "Show Signal in the buddy list" links Farder to the person's phone, as Signal's own program for computers is.
Their Signal people and groups are rows in the buddy list and open in Farder's own chat windows (own messages right, in another tint).
Off by default. Windows and Linux on 64-bit Intel/AMD only.

**Files:** `client/src-tauri/src/signal.rs` (everything but the drawing), `client/src/lib/connectors/signal.ts` (`connectors.md`),
`components/settings/SignalSettings.tsx`, `SquareCode.tsx`.

## How it works

- Signal has no website and no offer for other apps. The Signal part is done by **signal-cli** (GPL-3, not made by Signal) with a Java
  runtime (Temurin 25), both downloaded from their makers' GitHub pages when the switch is first turned on: 190 MB, 310 MB unpacked,
  into `<account's data folder>/signal/engine-<version>`. **Each file must have the SHA-256 written in `ENGINE`**, or it is thrown away.
- Farder starts it without a window and talks JSON-RPC, a line per message, over its input and output (no port). It ends with Farder. About 160 MB of memory.
- Linking: `startLink` gives an address, shown as a QR code; `finishLink` waits until the phone has scanned it. Then the program starts afresh and receives.
- `Book` holds the chats: contacts and groups by name, new messages, edits, deletions (only by their writer), disappearing messages (gone at the latest
  their time after arrival), own messages from the phone. The 5 newest and whoever has something new are listed, the search finds everybody.
- A pop-up comes 1.2 s after a message unless its chat window has shown it by then. A click opens the chat (`signal:open`).

## What is kept

The link's keys, contacts and groups: `signal/account`, **not encrypted by Farder**. The order of the list (ids and times) is in the settings. Messages: in memory only.
**Unlink** deletes the keys; the phone lists "Farder" until it is removed there. signal-cli's own log is not kept, as it can hold names and numbers.

## Limits

- No older messages; after a restart the windows are empty until somebody writes. No "Always" and no number of recent people to choose yet.
- Pictures, files, stickers and polls are only named; no reactions, replies, typing signs or calls (a call is announced).
- Reading here is not told to the phone or the other person. If somebody's safety number changed, sending says so and it must be looked at on the phone.
- Signal changes its service now and then and an old signal-cli stops working: raise `ENGINE` (addresses, SHA-256, sizes) and `ENGINE_NAME` together.

## Tested

`cargo test --lib signal` (what each message does); the self-test's `web-chat` scenario with `signal-stand-in.mjs` in place of the program
(`FARDER_TEST_SIGNAL`, debug builds under the self-test only); and, only when asked for, `the_real_helper_...` (Windows): the real download, start and a real
code to scan. **Not tried yet: a real phone.**

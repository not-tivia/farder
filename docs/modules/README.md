# Module docs index

Per-module documentation for Farder. Start with the top-level
[`ARCHITECTURE.md`](../../ARCHITECTURE.md) for the system map, then read the
module relevant to what you're touching. New docs use
[`_TEMPLATE.md`](_TEMPLATE.md). Keeping these current is required — see the
"Documentation discipline" section in [`CLAUDE.md`](../../CLAUDE.md).

## Tauri client backend (`client/src-tauri/src/`)
- [`tauri-commands.md`](tauri-commands.md) — every `#[tauri::command]`, grouped by area, + the `invoke()` seam.
- [`translation-names.md`](translation-names.md) — channel names, topics and events in the reader's language.
- [`accounts.md`](accounts.md) — several accounts on one computer: folders, switching, logging out.
- [`tauri-bridge.md`](tauri-bridge.md) — the server-event → UI-event bus (`bridge.rs`) and `send_request`.
- [`tauri-voice.md`](tauri-voice.md) — the local voice engine (`VoiceController`, audio pipeline, cpal device layer).
- [`camera.md`](camera.md) — cameras in calls.
- [`copies.md`](copies.md) — "Keep a copy of this server on my computer", for when the host is off.
- [`stand-in.md`](stand-in.md) — writing on such a copy while the host is off, and how the host gets it all afterwards.
- [`server-safety.md`](server-safety.md) — what the server does by itself: slow mode, the limit on floods, the word filter; hiding a message, undoing a delete, answering a report.
- [`forums.md`](forums.md) — channels shown as a list of posts with a title, and the threads under messages.
- [`server-setup.md`](server-setup.md) — a server's roles and channels as a file, for another server.
- [`statistics.md`](statistics.md) — how busy a server is: what is counted, for whom, and that nothing is stored for it.
- [`levels.md`](levels.md) — levels for writing: what counts, what is kept, roles for a level, not being counted.
- [`helpers.md`](helpers.md) — what the server does by itself instead of bots: greeting, roles on joining, menus where people pick roles; cards with buttons.
- [`games.md`](games.md) — dice, a coin, and small games for two in a channel.
- [`rules.md`](rules.md) — "when this happens, do that": rules people put together themselves, and what a rule may never do.
- [`direct-calls.md`](direct-calls.md) — a call between two that goes past the server; off by default.
- [`group-chats.md`](group-chats.md) — private conversations of up to ten people.
- [`text-format.md`](text-format.md) — bold, code, quotes, lists, links in messages.
- [`spoilers.md`](spoilers.md) — covered words and pictures; one picture over the whole window.
- [`forwarding.md`](forwarding.md) — passing a message on to another conversation.
- [`soundboard.md`](soundboard.md) — short sounds played into a call.

## Server (`crates/farder-server/`)
- [`server-handlers.md`](server-handlers.md) — request dispatch, per-request permissions + DB effects + event broadcasts.
- [`updates.md`](updates.md) — new versions: pushed and optional releases, the three settings, signing, making a release.
- [`sessions.md`](sessions.md) — temporary sessions (server side, step 1): the gate, the scoping, create / end / keep.
- [`server-connection.md`](server-connection.md) — QUIC connection lifecycle, broadcast, voice media relay, DB schema.
- [`server-permissions.md`](server-permissions.md) — auth + the permission model (flags, role resolution, overrides).
- [`server-widgets.md`](server-widgets.md) — interactive message widgets and the shared sweeper: polls, giveaways, RSVP event cards, personal reminders (`polls.rs`, `giveaways.rs`, `channel_events.rs`, `reminders.rs`, `widgets.rs`).
- [`server-system-identity.md`](server-system-identity.md) — the server's own lazily-created "Farder" keypair: DM senders (`send_bot_dm_as` / `send_system_dm`) and the four roster-exclusion points.

## Shared crates
- [`phone.md`](phone.md) — the app on an Android phone: what works, what is left out, going back, files, building, the test.
- [`phone-notes.md`](phone-notes.md) — other apps' notifications on the phone, shown on the computer and answered from there: what is passed on, how it is sealed.
- [`linux.md`](linux.md) — the app on Linux: what works under X11 and Wayland, the files behind it, building the packages, the tests.
- [`protocol.md`](protocol.md) — the wire contract: `ServerRequest` / `ServerResponse` / `ServerEvent` catalogs + shared structs.
- [`crypto.md`](crypto.md) — identity (Ed25519), DM E2EE (X25519 + AES-GCM), voice media key wrapping.

## Frontend (`client/src/`)
- [`frontend-bridge.md`](frontend-bridge.md) — the typed `invoke()` wrappers (`tauri-bridge.ts`) + shared TS types.
- [`frontend-state.md`](frontend-state.md) — `ServerContext` reducer, `useServerEvents`, `useVoice`.
- [`frontend-hooks.md`](frontend-hooks.md) — the hooks: the five mounted in `App.tsx` (and why their ORDER matters), plus the per-component data-fetching ones.
- [`frontend-toast.md`](frontend-toast.md) — app-wide toast notifications (`toast.error/success/info`).

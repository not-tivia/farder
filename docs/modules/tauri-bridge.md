# Tauri bridge (server ↔ frontend)

> **File(s):** `client/src-tauri/src/bridge.rs`
> **Layer:** Tauri bridge
> **Last reviewed:** 2026-06-14

## Purpose

`bridge.rs` is the seam between the `farder-server` (over QUIC) and the React
UI. It does two things: (1) **`send_request`** sends a `ServerRequest` to a
connected server and awaits its `ServerResponse` (used by almost every
`#[tauri::command]`); (2) **`dispatch_event`** receives each `ServerEvent`
pushed by a server and either re-emits it to the webview as a `server:*` Tauri
event, or routes it into the local `VoiceController`. It is the single source of
truth for the server-event → UI-event mapping.

---

## Public interface

### `send_request(state, server_id, request) -> Result<ServerResponse>`

**What it does:** looks up the connected server by `server_id`, registers a
pending-response slot keyed by a request id, sends the `ServerRequest` over the
QUIC connection, and awaits the matching `ServerResponse`.
**Returns:** the `ServerResponse`, or an error if the server isn't connected /
the response channel closed.
**Side effects:** inserts/removes an entry in the connection's
`pending_requests` map; network I/O.
**Connects to:** called by ~all command handlers in `commands.rs` (e.g.
`get_members`, `send_message`, `join_voice`). The `pending_requests` map is a
`std::sync::Mutex` — the lock is held only for the insert/remove, never across
an `.await`.

### `dispatch_event(app, server_id, event)`

**What it does:** matches a `ServerEvent` and emits the corresponding `server:*`
Tauri event (with `server_id` added to the payload), OR — for voice media
events — spawns a task that calls the `VoiceController`. Unmapped variants fall
through to `Ok(())` (no-op).
**Side effects:** emits a webview event, or mutates `VoiceController` state.
**Connects to:** the per-server event-reader loop (top of `bridge.rs`); the
frontend listeners in `client/src/hooks/useServerEvents.ts`; the
`VoiceController` in `voice/mod.rs`.

---

## Events emitted (the catalog)

Every row is a contract: a server event → a Tauri event name → a JSON payload →
a frontend listener. Public keys are emitted as their `.to_string()` form
(`"vk_<hex>"`), which matches `publicKeyToString()` on the TS side.

| `ServerEvent` | Tauri event | Payload (besides `server_id`) | Frontend listener |
|---|---|---|---|
| `NewMessage` | `server:new_message` | `message` | `useServerEvents` → `NEW_MESSAGE` |
| `MessageEdited` | `server:message_edited` | `message_id, channel_id, new_content, edited_at` | `MESSAGE_EDITED` |
| `MessageDeleted` | `server:message_deleted` | `message_id, channel_id` | `MESSAGE_DELETED` |
| `MessageRestored` | `server:message_restored` | `message` | `MESSAGE_RESTORED` (put back in its place; a private one is unlocked first) |
| `AttachmentRedacted` | `server:attachment_redacted` | `content_hash, by_moderator` | `ATTACHMENT_REDACTED` |
| `ReactionAdded` | `server:reaction_added` | `message_id, channel_id, emoji, public_key, file_id` | `REACTION_ADDED` |
| `ReactionRemoved` | `server:reaction_removed` | (same) | `REACTION_REMOVED` |
| `MemberJoined` | `server:member_joined` | `public_key, display_name` | `getMembers` refresh |
| `MessagePinned` | `server:message_pinned` | `message_id`, `channel_id` | `MESSAGE_PIN_CHANGED` (`pinned: true`) |
| `MessageUnpinned` | `server:message_unpinned` | `message_id`, `channel_id` | `MESSAGE_PIN_CHANGED` (`pinned: false`) |
| `MemberLeft` | `server:member_left` | `public_key` | `MEMBER_LEFT` |
| `GarbleChanged` | `server:garble_changed` | `server_id`, `target` | `useServerEvents` re-dispatches the DOM event `farder:garble-changed`; `useGarbleState` re-asks `get_garble_state`. A bare pointer by design: the client re-asks rather than trusting a server-shaped summary. v2-only. |
| `SessionUpdated` | `server:session_updated` | `server_id`, `session` | `useServerEvents` dispatches `farder:sessions-changed`; `useSessions` re-asks `list_sessions`. v2-only. |
| `SessionEnded` | `server:session_ended` | `server_id`, `session_id` | `useServerEvents` re-asks `list_sessions`: refused ("this session has ended", or the server closed the connection of a non-creator) means this person was a temporary member, so `SESSION_ENDED_FOR_ME` shows "The session ... has ended" and the server is removed. Otherwise it only refreshes. v2-only. |
| `MembershipChanged` (also sent for `PermissionGranted` / `PermissionRevoked`) | `server:membership_changed` | `public_key` | `useServerEvents` also dispatches the DOM event `farder:capabilities-changed`, which the Powers tab and `useGarbleState` listen for. |
| `MemberDataDeleted` | `server:member_data_deleted` | `public_key`, `public_key_bytes` | `MEMBER_LEFT` **plus** `historyPurgeAuthor(public_key_bytes)`. Distinct from `MemberLeft`: leaving is reversible and leaves the member's messages standing, while this says the sweep anonymized them — the only signal that tells a client to drop its own decrypted copies. The raw bytes ride along because the purge matches on the blind index over them. v2-only (a variant added after v1 shipped cannot be decoded by an old client). |
| `MemberBanned` / `MemberUnbanned` | `server:member_banned` / `_unbanned` | `public_key[, reason]` | banned-list refresh |
| `MemberTimeoutChanged` | `server:member_timeout_changed` | `public_key, until_ms, reason` | `MEMBER_TIMEOUT_CHANGED` |
| `YouWereKicked` / `YouWereBanned` | `server:you_were_kicked` / `_banned` | `[reason]` | `YOU_WERE_KICKED` / `_BANNED` |
| `AuditEventCreated` | `server:audit_event_created` | `event` | audit log tab |
| `ChannelCreated/Updated/Deleted` | `server:channel_*` | `channel` / `channel_id` | channel reducers |
| `CategoryCreated/Updated/Deleted` | `server:category_*` | `category` / `category_id` | category reducers |
| `RoleCreated/Updated/Deleted` | `server:role_*` | `role` / `role_id` | role reducers |
| `TypingStarted` | `server:typing` | `channel_id, public_key` | `TYPING_STARTED` (8s expiry) |
| `DmCreated` | `server:dm_created` | `channel, participant` | DM list |
| `MemberProfileUpdated` | `server:member_profile_updated` | `public_key, profile_hash` | `useServerEvents` → `getMembers` refresh (roster re-fetch so new `profile_hash` propagates to all member list consumers) |
| `MemberPresenceUpdated` | `server:member_presence_updated` | `public_key, presence, availability` | `useServerEvents` → `UPDATE_MEMBER_PRESENCE` (updates `member.presence` in `ServerContext`; `null` clears it) |
| `MediaJoined` | `server:voice_joined` | `channel_id, public_key, display_name` | `VOICE_JOINED` (roster) |
| `MediaLeft` | `server:voice_left` | `channel_id, public_key` | `VOICE_LEFT` (roster) |
| `StreamCallIncoming` | `server:call_incoming` | `{ server_id, channel_id, caller, caller_name }` | a private call rings (`calls.md`) |
| `CopyAsked` | `server:copy_asked` | `{ server_id, member }` | to the owner: a member asks to keep a copy; `useServerEvents.ts`, `CopyRequestBanner` (`copies.md`) |
| (from `outbox.rs`) | `held:refused` | `{ server_id }` | the host did not take a message written while it was off; `RefusedMessagesBanner` (`stand-in.md`) |
| `CopyDoors` | `copy:changed` | `{ server_id }` | whose copies can be read while the host is off; the Rust side remembers them (`copies::doors_changed`) |
| `CopyAnswered` | `server:copy_answered` | `{ server_id, allowed }` | the owner answered; `useServerEvents.ts`, `KeepCopySection`. The Rust side starts or stops copying by itself |
| `CallLetter` | none | | Goes to `direct_call::on_letter`. When the line comes or goes: `voice://direct` `{ server_id, channel_id, on }` to `useCalls.ts` |
| (none) | `copy:changed` | `{ server_id }` | the copy on this computer changed (progress, saved, deleted); `KeepCopySection` asks again |
| `StreamCallEnded` | `server:call_ended` | `{ server_id, channel_id }` | the other one left, gave up or declined |
| `MembershipChanged` | `server:membership_changed` | `public_key` | `useServerEvents` → `membership_changed` listener re-fetches caller's membership status, member list, and pending queue |
| `PollMoreUpdated` | `server:poll_more_updated` | `more` (`PollMore`) | `useServerEvents` → `POLL_MORE` |
| `PollUpdated` | `server:poll_updated` | `poll` (`PollInfo` — counts/closed state, never voter identities) | `useServerEvents` → `POLL_UPDATED` (dropped for background servers; widgets re-hydrate via `getPoll` on next mount) |
| `ForumChanged` | `server:forum_changed` | `channel_id`, `on` | `useServerEvents` → `FORUM_CHANGED` |
| `PostChanged` | `server:post_changed` | `channel_id`, `thread_id` (0: the list), `closed` | `useServerEvents` → `POST_CHANGED`; `ForumView` asks again |
| `PostAnswered` | `server:post_answered` | `channel_id` (the forum), `message` | `useServerEvents` → `POST_ANSWERED`, and a pop-up |
| `CardUpdated` | `server:card_updated` | `card` (`CardInfo`) | `useServerEvents` → `CARD` (dropped for background servers; `CardWidget` asks again when it is shown) |
| `GiveawayUpdated` | `server:giveaway_updated` | `giveaway` (frontend JSON shape via `commands::giveaway_json` — `winner` as `"vk_<hex>"` string/null, `entry_count`, `status`; never entrant identities) | `useServerEvents` → `GIVEAWAY_UPDATED` (dropped for background servers; widgets re-hydrate via `getGiveaway` on next mount) |
| `EventUpdated` | `server:event_updated` | `event` (`EventInfo`, plain serde — no remapping, it has no optional `PublicKey`; carries counts + the display-name roster capped at 10 per option, never attendee public keys, never the per-viewer `my_rsvp`) | `useServerEvents` → `EVENT_UPDATED` (dropped for background servers; widgets re-hydrate via `getEvent` on next mount) |
| `SealedMessage` | `server:sealed_message` | `channel_id, message` (`MessageInfoV2` — sealed row) | `useServerEvents` → `ADD_OR_UPDATE_MESSAGE` (active server; flattened via `flattenMessageInfoV2`) |
| `SealedMessageEdited` | `server:sealed_message_edited` | `channel_id, message` (`MessageInfoV2` — whole replacement row) | `useServerEvents` → `ADD_OR_UPDATE_MESSAGE` (active server) |
| `MessageTombstoned` | `server:message_tombstoned` | `channel_id, message_id` | `useServerEvents` → `MESSAGE_DELETED` (active server) |
| `MlsControlEvent` | `server:mls_control_event` | `channel_id` (`null` for server-scoped), `event_hash`, `payload_type` | `useServerEvents` → `MLS_CONTROL_EVENT` (all servers — the steward T9 drains the queue) |
| `ChannelCreatedV2` | `server:channel_created_v2` | `channel` (`ChannelInfoV2` — with `class`) | `useServerEvents` → `CHANNEL_CREATED` (active server; flattened via `flattenChannelInfoV2`) |

**`server:member_presence_updated` payload fields:**
- `server_id` — the server this event came from (added by `dispatch_event`, common to all `server:*` events).
- `public_key` — `"vk_<hex64>"` string (the member whose presence changed). Always the authenticated sender's key; the server never accepts a client-supplied key.
- `availability` — `"away"`, `"busy"` or `null` (online).
- `presence` — a `Presence` JSON object `{ kind: "Music"|"Game"|"Ticker", details: string, state: string|null }`, or `null` to clear. `null` is sent on: explicit clear (`UpdatePresence{None}`), member disconnect, or settings toggled off. For `kind: "Ticker"` (server-managed bots), the bot's member entry also has `is_bot: true`. Two sub-formats:
  - **`crypto_ticker` bots:** `details` is a formatted price string (e.g. `"$67432.00 ▲2.10%"`); `state` is `"24h"` (the change-window label).
  - **`custom_api` bots:** `details` is the extracted value with optional unit (e.g. `"102,433 players"` or `"42.00"`); `state` is `null`. When the bot's fetch or extraction fails, `details` is `"unavailable"`.

## Local events (not from the server — emitted directly by Tauri commands)

These events are emitted by Tauri commands (not routed through `dispatch_event`)
and consumed by frontend components rather than `useServerEvents.ts`.

| Event name | Emitted by | Payload | Consumer |
|---|---|---|---|
| `"screenshare:frame"` | `start_screenshare_preview` encode thread (`screenshare.rs`) | `{ data: string, key: boolean, ts: number }` | `ScreensharePreview.tsx` → WebCodecs `VideoDecoder` → `<canvas>` |
| `"voice://peer-video-frame"` | Video recv task inside `on_peer_video_track_enabled` (`voice/mod.rs`) | `{ session: string, pubkey: string, data: string, key: boolean, seq: number }` | `ScreenShareStage` viewer → WebCodecs `VideoDecoder` (gated on `watching`) |
| `"voice://self-video-frame"` | `start_screen_share` encode loop / `run_encode_loop` sink (`voice/mod.rs`) | `{ data: string, key: boolean, seq: number }` | `ScreenShareStage` self-preview (the sharer's own stream) |
| `"voice://peer-video-sharing"` | `on_peer_track_enabled` / `on_peer_track_disabled` (Video) (`voice/mod.rs`) | `{ pubkey: string, sharing: boolean }` | Phase E `useVoice` → `sharingPeers` set → LIVE badge in `ChannelSidebar` |
| `"voice://peer-sound-sharing"` | `on_peer_screen_audio_track_enabled` / `on_peer_track_disabled` (ScreenAudio) (`voice/mod.rs`) | `{ pubkey: string, sharing: boolean }` | `useVoice` → `soundPeers` set → SOUND badge and "Shared sound" slider |

**`screenshare:frame` payload fields:**
- `data` — Base64-encoded Annex-B H.264 frame. Annex-B means start-code-prefixed NALs (`0x00 0x00 0x00 0x01`), with SPS/PPS inline before each IDR. The WebCodecs `VideoDecoder` must be configured WITHOUT a `description` to accept Annex-B input.
- `key` — `true` if the frame is an IDR or I keyframe. The consumer must not decode delta frames (`key: false`) until the first keyframe has been received.
- `ts` — Capture timestamp in **milliseconds** (monotonic since capture started). The WebCodecs API expects `EncodedVideoChunk.timestamp` in **microseconds**; multiply by 1000 before passing to the decoder.

**`voice://peer-video-frame` payload fields:**
- `session` — Hex-encoded `session_id` of the sending peer (lower-case, 32 hex chars). Use this to route the frame to the correct per-peer `VideoDecoder` instance — one decoder per session, never shared.
- `pubkey` — Sending peer's public key as `vk_` + 64 lowercase hex chars of the sender's 32-byte public key (matches `publicKeyToString()` in the frontend). Lets the viewer label the tile and clean it up by identity rather than only by transient session id.
- `data` — Base64-encoded H.264 Annex-B NAL byte stream. SPS/PPS are inline before each IDR. Configure the WebCodecs `VideoDecoder` WITHOUT a `description` (Annex-B input, not AVCC).
- `key` — `true` if this is an IDR/keyframe. Gate delta frames until the first keyframe has been received (key-first invariant).
- `seq` — Frame sequence number from the inner AEAD header (u64). Monotonically increasing per sender. Can be used to detect gaps and request a keyframe (Phase C2).

This event is emitted per decrypted video frame by the controller's video recv task (one task per peer, spawned by `on_peer_video_track_enabled`). It is NOT emitted by the server bridge — the frame is decrypted on the receiver, then forwarded to the webview. See `docs/modules/voice-video-transport.md` for the full transport reference.

**`voice://self-video-frame` payload fields:**
- `data` — Base64-encoded H.264 Annex-B frame — the **same** encoded bytes handed to `VideoSender::send` for the peer path (single capture, not a second one).
- `key` — `true` if this is an IDR/keyframe; gate delta frames until the first keyframe (same key-first invariant as the peer path).
- `seq` — the frame's capture `timestamp_ms` (used for ordering/labeling only, not the peer path's AEAD inner-header `seq`).

Emitted **locally** by the `start_screen_share` encode loop (`run_encode_loop`'s sink in `voice/mod.rs`) for every encoded frame while you are sharing, *in addition to* sealing+sending it to peers. It carries no `session`/`pubkey` (it is the local client's own frame). Consumed by `ScreenShareStage` so the sharer sees exactly what is being transmitted. See `docs/modules/voice-video-transport.md`.

**`voice://peer-video-sharing` payload fields (Phase E):**
- `pubkey` — Sharing peer's public key (`vk_` + 64 lowercase hex chars).
- `sharing` — `true` when that peer's Video track is enabled, `false` when disabled. Emitted by the controller on video track enable/disable so the UI knows who is live without waiting for the first decoded frame. `useVoice` maintains a `sharingPeers` set from it (drives the LIVE badge); the backend never emits it for the local client, so the set only ever contains *other* peers.

---

## Events routed to the VoiceController (not emitted to the UI)

These spawn a task that calls a `VoiceController` method instead of emitting a
webview event. The controller then emits its own `voice://*` events.

| `ServerEvent` | Controller call | Effect |
|---|---|---|
| `StreamKeyOffer` | `on_stream_key_offer(session_id, kind, sender, wrapped_key)` | unwrap and stash the peer's wrapped per-call key (keyed by `(session_id, kind)`) |
| `TrackEnabled` (Audio) | `on_peer_track_enabled(session_id, pk, TrackKind::Audio)` | register the peer's audio ring (pk looked up via `peer_pubkey_for`) |
| `TrackEnabled` (Video) | `on_peer_track_enabled(session_id, pk, TrackKind::Video)` | register dispatcher route + spawn video recv task; emits `voice://peer-video-frame` per frame |
| `TrackDisabled` (Audio) | `on_peer_track_disabled(session_id, TrackKind::Audio)` | drop the peer's ring and audio recv task |
| `TrackDisabled` (Video) | `on_peer_track_disabled(session_id, TrackKind::Video)` | abort the video recv task and unregister the dispatcher route |
| `StreamLeft` | `on_peer_stream_left(session_id)` | remove the peer |
| `TrackActivityChanged` | nothing | no server sends it; who talks is heard from their sound (`VoiceController::notice_talking`) |
| `StreamStateChanged` | `on_peer_stream_state(session_id, muted, deafened)` | peer mute/deafen |
| `StreamJoined` | `on_peer_stream_joined(session_id, muted, deafened)` | seed a late-registered peer's mute/deafen |

## Integration map

- **`commands.rs`** — calls `send_request` for the request/response direction.
- **`useServerEvents.ts`** — registers a `listen("server:*", …)` for each event
  above and dispatches into `ServerContext`. If an event isn't emitted here, the
  listener is dead code.
- **`voice/mod.rs`** (`VoiceController`) — receives the media events.

## Known gotchas

- **Silent drops:** a `ServerEvent` matched to `=> Ok(())` (or caught by the
  final `_ => Ok(())`) is silently discarded — the frontend never hears it. This
  is exactly how the voice roster broke (`MediaJoined`/`MediaLeft` were dropped).
  When you add a server event the UI needs, you MUST add an `emit` arm here AND a
  `listen` in `useServerEvents.ts` AND a reducer case in `ServerContext`.
- **Public-key form:** emit pubkeys via `public_key.to_string()` so they match
  the `getVoiceState`/member snapshots the UI already stores (`"vk_<hex>"`).
  Emitting the raw serde `{bytes}` object would break the UI's string compares.
- **`pending_requests` is a `std::sync::Mutex`:** never hold its guard across an
  `.await`, or you'll deadlock the event-reader task.

## When the connection is gone

`send_request` answers a failed write with `bridge::NOT_CONNECTED` ("Not connected to this server right now (it may be
off, or the connection dropped). Farder keeps trying to reconnect; try again in a moment."), never the raw "failed to
write request frame". The reader task notices a dead connection itself (keep-alive 15 s) and emits `server:disconnected`,
which starts AppShell's reconnect loop. Test: `ubuntu-suite.sh offline`.

# Frontend bridge (TS invoke wrappers + shared types)

> **File(s):** `client/src/lib/tauri-bridge.ts`, `client/src/lib/types.ts`
> **Layer:** Tauri bridge
> **Last reviewed:** 2026-07-04

## Purpose

These two files are the TypeScript side of the frontend ↔ Tauri seam. `tauri-bridge.ts` exports one typed async wrapper per Rust command, replacing raw `invoke("string")` calls with named functions that carry parameter and return types. `types.ts` owns all shared TS interfaces (the shapes Rust hands back as JSON) plus two helpers for working with public keys. Together they define the complete contract the UI code can rely on; nothing about actual IPC mechanics or Rust-side logic lives here.

---

## Serialization gotchas

Before reading the individual functions, internalize these two rules — they affect almost every interface:

1. **Public keys arrive as `{ bytes: number[] }`, not strings.** Rust's serde serializes `PublicKey` as a JSON object `{ "bytes": [0, 1, …, 31] }` (a 32-element byte array). The UI must call `publicKeyToString()` to turn this into the `"vk_<hex>"` string it uses as React keys and for string comparisons. Passing the raw `{ bytes }` object to equality checks or as a command argument will silently fail.

2. **`publicKeyToString()` is the single normalizer.** Every place in the UI that stores or compares a public key should go through this function. The Tauri bridge (Rust `bridge.rs`) emits keys in `"vk_<hex>"` form too, so event payloads and snapshot results are consistent as long as you normalize on both sides.

---

## Key interfaces (types.ts)

### `ChannelInfo`

Describes a channel as returned by the server. `channel_type` is one of `"Text" | "Announcement" | "Thread" | "Dm" | "Voice"`. `thread_parent_message_id` is non-null only for `Thread` channels — it identifies the message the thread was spawned from.

### `CategoryInfo`

A named group that channels are nested under. Only `id`, `name`, and `position`.

### `RoleInfo`

A server role. `permissions` is a bitmask (the Rust `Permissions` bitfield serialized as a plain integer). `color` is a CSS hex string or null.

### `MemberInfo`

A server member. `public_key` is a `{ bytes: number[] }` object — call `publicKeyToString()` before using it as a key or passing it to a command. `timeout_until` is a Unix-ms timestamp or null; non-null means the member is currently timed out. `is_bot` is `true` for server-managed crypto-ticker bots and defaults to `false` (or `undefined` from older servers) for human members — gate the BOT badge and suppress human-only context-menu actions on it. `presence` now also carries `kind: "Ticker"` for bots (see `PresenceKind`).

### `MessageInfo`

A single message. `author` is also a `{ bytes: number[] }` public key. `reactions` is an array of `ReactionGroup` entries, each grouped by `emoji` plus an optional `file_id` for custom-emoji reactions. `thread_id` points to the `Thread` channel created for this message, if any. `attachments` is an `AttachmentInfo[]`. For webhook-posted messages, `author_name_override` carries the webhook display name (the per-delivery `username` or the webhook's registered name); it is `null` or absent on all normal member messages. The `Message` component uses this field to display the author name. `author_badge` is a data-driven label displayed next to the author name for non-member posts: `"WEBHOOK"` for messages posted by an incoming webhook, `"BOT"` for messages posted by a slash command. `null` or absent on all normal member messages. The `Message` component should render the badge text when present. `widget?: string | null` is server-written JSON (`{"type":"poll"|"giveaway"|"event","id":<number>}`) marking the message as an interactive widget card; `Message.tsx` parses it as untrusted (try/catch + numeric-id check) and mounts `PollWidget`/`GiveawayWidget`/`EventWidget`, falling back to plain `content` on any parse failure.

### `CommandInfo`

A slash-command summary as returned by `listCommands()`. **Safe fields only** — `url_template` and `body_text` are never sent to clients.

| Field | Type | Notes |
|---|---|---|
| `id` | `number` | Server-assigned command id (use for `deleteCommand`). |
| `trigger` | `string` | The trigger word (without `/`). Always lowercase. |
| `description` | `string` | Short human-readable description shown in the autocomplete menu. |
| `takes_arg` | `boolean` | `true` for `"api"`, `"poll"`, `"giveaway"`, `"event"`, and `"reminder"` commands (trailing input expected); `false` for `"text"` commands. Used by the autocomplete UI to indicate whether trailing input is expected. |
| `kind` | `string` | The command kind (`"text"` \| `"api"` \| `"poll"` \| `"giveaway"` \| `"event"` \| `"reminder"`; empty string from an old server that predates the field). The four builder-form kinds (`poll`/`giveaway`/`event`/`reminder`) make `MessageInput` open `PollBuilderModal`/`GiveawayBuilderModal`/`EventBuilderModal`/`ReminderBuilderModal` instead of raw text entry. |

### `PollInfo` (types.ts)

Live poll state (shared fields only — no voter identities). `creator` is a `{ bytes: number[] }` public key (same shape as `MessageInfo.author` — use `publicKeyToString` for creator-is-me checks). `counts: number[]` aligns index-for-index with `options: string[]`; `created_at`/`closes_at` are unix **seconds** (`closes_at: number | null` — `null` = untimed); `closed: boolean` is the terminal flag.

### `GiveawayInfo` (types.ts)

Live giveaway state (shared fields only — `entry_count`, never an entrant list). `creator` is `{ bytes: number[] }`; `status` is the union `"open" | "ended" | "cancelled"`; `ends_at` is unix seconds; `winner: string | null` is already a `"vk_<hex>"` string (the Tauri layer converts it via `commands::giveaway_json`); `winner_name: string | null` is the server-resolved display name.

### `PollState` / `GiveawayState` (tauri-bridge.ts)

Returned by `getPoll(serverId, pollId)` / `getGiveaway(serverId, giveawayId)`: `{ poll: PollInfo; my_vote: number | null }` and `{ giveaway: GiveawayInfo; my_entered: boolean }`. The `my_*` field is self-only data for the requester. The other seven widget wrappers (`votePoll(serverId, pollId, optionIndex)`, `retractVote`, `closePoll`, `enterGiveaway`, `leaveGiveaway`, `cancelGiveaway`, `rerollGiveaway`) return `void` — updated state arrives via the `server:poll_updated` / `server:giveaway_updated` events. `listActiveWidgets(serverId, channelId)` returns `{ polls: PollInfo[]; giveaways: GiveawayInfo[]; events: EventInfo[] }` — the channel's OPEN widgets for the active-widgets bar, shared state only (no `my_*` fields; each list oldest-first, 20 combined server-side). See `tauri-commands.md` Group 26.

### `EventInfo` / `EventState` / `ReminderInfo` (types.ts)

`EventInfo` is live event-card state: `creator` is `{ bytes: number[] }`; `starts_at` is absolute unix seconds (**no timezone travels with it** — every client renders it in its own local time); `status` is the union `"upcoming" | "started" | "cancelled"`; `remind_lead: number | null` is the lead-DM offset in seconds (900 / 3600 / 86400). The attendee roster is `going_names` / `maybe_names` / `no_names` — **server-resolved display names only, never public keys**, capped at 10 per option, with `going_count` / `maybe_count` / `no_count` carrying the true totals so the UI can render "and N more". `EventState { event: EventInfo; my_rsvp: string | null }` is returned by `getEvent(serverId, eventId)`; `my_rsvp` is self-only and never rides in the `server:event_updated` broadcast. The four interaction wrappers (`rsvpEvent(serverId, eventId, response)`, `clearRsvp`, `cancelEvent`, `editEvent(serverId, eventId, title, description, location, startsAt, remindLead)`) return `void` — updated state arrives via `server:event_updated`.

`ReminderInfo { id, text, due_at, created_at, channel_id }` is one of **my own** pending reminders, from `listMyReminders(serverId)`; `cancelReminder(serverId, reminderId)` returns `void`. Both are owner-scoped by the connection key server-side; reminder text is never broadcast and posts nothing. See `tauri-commands.md` Group 27.

### `AttachmentInfo` (types.ts)

A single attachment as returned inside `MessageInfo.attachments`.

| Field | Type | Notes |
|---|---|---|
| `id` | `number` | `message_attachments.id` row key. |
| `file_id` | `number` | Server-side file ID (used with `downloadFile`). |
| `name` | `string` | Original filename. |
| `size` | `number` | Bytes. |
| `mime_type` | `string` | MIME, e.g. `"image/png"`. |
| `width` | `number \| null` | Image/video width, or `null`. |
| `height` | `number \| null` | Image/video height, or `null`. |
| `duration_secs` | `number \| null` | Audio/video duration, or `null`. |
| `content_hash` | `string \| undefined` | Hex SHA-256 of the file bytes. Present on mesh-mode servers (set at upload / cap derivation). Used to call `redactAttachment`. |
| `redacted_by_moderator` | `boolean \| null \| undefined` | Redaction state: `null` = not redacted (live); `false` = removed by the original uploader; `true` = taken down by a moderator. `undefined` means the server hasn't emitted a value (legacy server or not yet redacted). The `ATTACHMENT_REDACTED` reducer sets this field live on a matching `content_hash`. |

The UI renders a placeholder (`Removed by the uploader` / `Removed by a moderator`) when `redacted_by_moderator != null`.

### `BannedMember`

Returned by `listBanned()`. `public_key` is again `{ bytes: number[] }`. `ban_reason` is optional (the member may have been banned without a reason). `banned_at` is Unix ms.

### `BotAlertInfo` (types.ts)

A price alert as returned by `listBotAlerts()`. The internal `armed` flag is not exposed.

| Field | Type | Notes |
|---|---|---|
| `id` | `number` | Server-assigned alert id (use this for `removeBotAlert`). |
| `metric` | `string` | `"price_usd"` or `"change_24h"`. |
| `comparator` | `string` | `"above"` or `"below"`. |
| `threshold` | `number` | Threshold value (f64 on the Rust side). |

### `ConnectResult`

Returned by `connectServer()` and `getServerInfo()`. Contains the initial snapshot: `channels`, `categories`, `roles`, and `owner_public_key` (also `{ bytes }`, may be null for servers whose owner is unknown to the client).

### `DmEntry`

An entry in the DM list. Bundles a `ChannelInfo` (the DM channel), a `MemberInfo` (the other participant), and optionally the most recent `MessageInfo`.

### `VoiceMember` (tauri-bridge.ts)

The roster entry returned by `getVoiceState()`. `public_key` is `{ bytes: number[] }` — this is the older roster command; the newer voice pipeline uses `VoicePeer` instead.

### `VoicePeer` (tauri-bridge.ts)

A peer inside an active voice call, returned as part of `VoiceState`. `pubkey` is also `{ bytes: number[] }`. `speaking`, `muted`, `deafened` are live state from the voice controller.

### `VoiceState` (tauri-bridge.ts)

Top-level snapshot of the local voice pipeline. `channel_id` is a raw `number[] | null` (16 bytes, the controller's `ChannelId`), not a server channel integer. It is null when no call is active.

### `AuditEvent` (tauri-bridge.ts)

`actor` and `target` are both `{ bytes: number[] }` public keys. `target` may be null (e.g. a server-settings change with no individual target). `metadata` is a freeform JSON object whose shape depends on `action`.

### `NotificationPrefs` (tauri-bridge.ts)

User notification settings persisted locally (not on-server). `dmAllowedUsers` and `mutedUsers` hold `"vk_<hex>"` strings — they are already normalized.

### `InviteResult` (tauri-bridge.ts)

Returned by `createInvite()`. `code` is the raw invite token; `link` and `deep_link` are ready-to-share URL strings.

### `DownloadResult` (tauri-bridge.ts)

Returned by `downloadFile()`. `data_url` is a base64 data URL for in-app preview (may be null if the file is too large or binary-only). `saved_path` is non-null if the file was also written to disk.

### `FavoriteEntry` (tauri-bridge.ts)

A locally-saved file favorite. `favorited_at` is Unix ms. `data_url` is always present (favorites are stored with inline data). `source_server` is the server ID the file came from.

### `ThemeMeta` / `ActiveTheme` (tauri-bridge.ts)

Theme catalog entry vs the currently-applied theme. `source: "builtin" | "user"` distinguishes shipped themes from user-created ones. `ActiveTheme.css` is the full stylesheet text.

### `ManagedServer` / `TemplateInfo` (tauri-bridge.ts)

Metadata for a locally-hosted server (port, data dir, template, privacy mode) and for a server template available at creation time.

### `UploadOutcome` (tauri-bridge.ts)

Returned by `uploadFile()`. Carries all the fields needed to post an attachment on both paths:

| Field | Type | Use |
|---|---|---|
| `fileId` | `number` | Legacy attachment ID — pass in `attachmentIds` to `sendMessage`. |
| `contentHash` | `string` | SHA-256 hex of the file content — used as the cap `contentHash` in `submitEvent`. |
| `declaredType` | `string` | MIME type as reported by the server — used as the cap `declaredType` in `submitEvent`. |
| `size` | `number` | File size in bytes — used as the cap `size` in `submitEvent`. |

### `AttachmentCapInput` (tauri-bridge.ts)

Input shape for the `attachments` parameter of `submitEvent()`. One entry per staged file attachment.

| Field | Type |
|---|---|
| `contentHash` | `string` |
| `declaredType` | `string` |
| `size` | `number` |

(`uploader` is NOT included here — `submit_event` in `commands.rs` stamps it from the caller's identity.)

### `WebhookInfo` (types.ts)

A webhook record returned by `listWebhooks()`. Tokens are never returned here — they are write-only after creation/rotation.

| Field | Type | Notes |
|---|---|---|
| `id` | `number` | Server-assigned webhook id. Use this for `deleteWebhook` and `regenerateWebhookToken`. |
| `channel_id` | `number` | The channel this webhook posts into. |
| `name` | `string` | Display name registered at creation time. |

### `WebhookTokenResult` (types.ts)

Returned by `createWebhook()` and `regenerateWebhookToken()`. The `token` field is shown **once** (write-only in the DB after this response); store it immediately.

| Field | Type | Notes |
|---|---|---|
| `id` | `number` | Webhook row id. |
| `token` | `string` | 64-hex (256-bit) secret. Used to build the ingest URL; never returned by the API again. |
| `server_id_hex` | `string \| null` | Relay routing id. Build the ingest URL as `<RELAY_WEBHOOK_BASE>/webhook/<server_id_hex>/<token>`. `null` for direct (non-relay) servers. |

### `EmbedKind` / `EmbedMedia` / `LinkEmbed` / `EmbedOutcome` (`lib/linkEmbed.ts`)

Mirror types for `farder_protocol::messages` embed types. `EmbedKind` is a string
union: `"Tweet" | "Video" | "Image" | "Audio" | "Article"`. `EmbedMedia` carries
`url`, `mime`, `width`/`height` (nullable), and `playable_inline: boolean`.
`LinkEmbed` carries `provider`, `kind`, `url`, and nullable `title`, `author`,
`description`, `thumbnail`, `media` (an `EmbedMedia`), and `duration_secs`.

`EmbedOutcome` mirrors serde's external tagging:
- `{ Embed: LinkEmbed }` — a successful embed.
- `"Unsupported"` — allowlisted host, but the URL shape isn't handled by an adapter.
- `"Unavailable"` — non-allowlisted, rate-limited, timed out, or no relay configured.

---

## Helper functions (types.ts)

### `publicKeyToString(pk: { bytes: number[] }): string`

**What it does:** converts a serde-deserialized public key object into the canonical `"vk_<hex>"` string used everywhere in the UI as an identifier.
**Returns:** `"vk_" + hex` where each byte is zero-padded to two hex digits.
**Use whenever:** comparing two public keys, using one as a React key, logging, or passing one as a string argument to a Tauri command.

### `isDeletedUser(pk: { bytes: number[] }): boolean`

**What it does:** returns true if the public key is all-zero bytes (the sentinel value `DELETED_USER_KEY`). The server uses this placeholder for messages whose author has deleted their account.
**Returns:** `true` / `false`.
**Use whenever:** rendering an author field — show a "Deleted user" label instead of looking up the key.

---

## invoke() wrappers by area

All functions are `async` and throw on Tauri/Rust error. Every `serverId` is the opaque string ID assigned at connect time.

---

### Server management

| Function | Rust command | What it does |
|---|---|---|
| `connectServer(address, inviteCode?, setupToken?)` | `connect_server` | Establishes a QUIC connection to a server. Returns `ConnectResult` with the initial channel/category/role snapshot. `inviteCode` is required for private servers; `setupToken` is used for first-time owner setup. |
| `disconnectServer(serverId)` | `disconnect_server` | Drops the QUIC connection and cleans up local state. |
| `listServers()` | `list_servers` | Returns all currently-connected servers as `{ id, name }[]`. |
| `getSavedServers()` | `get_saved_servers` | Returns servers saved to disk (auto-reconnect list). |
| `restartLocalServers()` | `restart_local_servers` | Restarts all locally-managed Farder server processes and returns the updated list. |
| `getServerInfo(serverId)` | `get_server_info` | Re-fetches the server snapshot (same shape as `ConnectResult`) without re-connecting. |

---

### Identity and profile

| Function | Rust command | What it does |
|---|---|---|
| `generateKeypair()` | `generate_keypair` | Generates a new Ed25519 keypair, persists it, and returns the public key as a `"vk_<hex>"` string. |
| `loadIdentity()` | `load_identity` | Loads the existing keypair from disk. Returns the public key string or null if none is saved. |
| `getPublicKey()` | `get_public_key` | Returns the current public key string, or null. |
| `setDisplayName(name)` | `set_display_name` | Persists the display name locally; the server learns it on next connect or profile update. |
| `getDisplayName()` | `get_display_name` | Returns the stored display name or null. |
| `setBio(bio)` | `set_bio` | Keeps my text about me and sends it to my servers. |
| `getBio()` | `get_bio` | Returns the stored bio or null. |
| `setProfileColor(color)` | `set_profile_color` | Keeps the colour of my profile card and sends it to my servers. |
| `getProfileColor()` | `get_profile_color` | Returns the stored color or null. |
| `getAbout(serverId, publicKey)` | `get_about` | What a member says about themselves: text, colour, and since when we write. |
| `getDeletedChannels(serverId)` / `settleDeletedChannel(serverId, channelId, erase)` | `get_deleted_channels` / `settle_deleted_channel` | Deleted channels that can come back; bring one back or erase it. |
| `getLastServer()` | `get_last_server` | Returns the ID of the last-connected server (for auto-select on startup). |
| `pickFile()` | `pick_file` | Opens the OS file-picker dialog. Returns the selected file path or null if the user cancelled. |
| `setAvatar(filePath)` | `set_avatar` | Encodes the file at `filePath` and stores it as the local user avatar. Returns a data URL. |
| `getAvatar()` | `get_avatar` | Returns the stored avatar data URL, or null. |
| `setServerAvatar(serverId, filePath)` | `set_server_avatar` | Same as `setAvatar` but scoped to a server (server-icon override). Returns a data URL. |
| `getServerAvatar(serverId)` | `get_server_avatar` | Returns the server icon data URL, or null. |

---

### Channels and categories

| Function | Rust command | What it does |
|---|---|---|
| `createChannel(serverId, name, channelType, categoryId?)` | `create_channel` | Creates a channel. `channelType` is a string matching the Rust enum variant, e.g. `"Text"` or `"Voice"`. |
| `updateChannel(serverId, channelId, opts)` | `update_channel` | Updates any combination of name, topic, nsfw, slow-mode, category assignment, and position. The `setCategory` flag is set internally when `opts.categoryId` is provided, to distinguish "move to category" from "leave category unchanged". |
| `deleteChannel(serverId, channelId)` | `delete_channel` | Deletes the channel and all its messages. |
| `createCategory(serverId, name)` | `create_category` | Creates a new category group. |
| `updateCategory(serverId, categoryId, opts)` | `update_category` | Updates category name and/or position. |
| `deleteCategory(serverId, categoryId)` | `delete_category` | Deletes the category (channels inside are moved to uncategorized). |
| `subscribeChannels(serverId, channelIds)` | `subscribe_channels` | Tells the server which channel IDs the client wants `NewMessage` events for. Must be called after connect and after navigating to a channel. |
| `setChannelOverride(serverId, channelId, roleId, allow, deny)` | `set_channel_override` | Sets a role-based permission override on a channel. `allow` and `deny` are bitmasks. |

---

### Messages

| Function | Rust command | What it does |
|---|---|---|
| `sendMessage(serverId, channelId, content, replyTo?, attachmentIds?)` | `send_message` | Posts a message on the **legacy path** (non-mesh servers, URL-fetched images, inline-emoji attachments). `replyTo` is a message ID to thread-reply to; `attachmentIds` are file IDs previously uploaded with `uploadFile`. Returns `SendMessageResult` with the assigned `id` and `timestamp`. |
| `submitEvent(serverId, logServerId, channelId, content, replyTo?, attachments?)` | `submit_event` | Posts a signed `MessagePosted` event on the **mesh/log path** (mesh-mode servers only). `serverId` is the connection key; `logServerId` is the genesis hash. `attachments` is an `AttachmentCapInput[]` (default `[]`) — only staged-file attachments with a known content hash belong here. **URL-fetched images** (via `fetchUrl`) and **inline-emoji** attachments have no client-known content hash and must remain on the legacy `sendMessage` path. Returns `{ event_hash: string, timestamp: number }`. |
| `fetchHistory(serverId, channelId, beforeId?, limit?)` | `fetch_history` | Returns messages older than `beforeId` (null = latest), up to `limit` (null = server default). Used for infinite-scroll pagination. |
| `sendSealedMessage(serverId, logServerId, channelId, content, replyTo?, attachments?)` | `send_sealed_message` | Seals + submits one E2EE channel message (T10). `replyTo` is an event-hash ref (null = top-level). `attachments` are `SealedAttachmentInput`s exactly as `uploadSealedFile` returned them; `content` may be empty ONLY when there is one (a voice message is that case). Returns `{ event_hash, epoch }`. Used by `MessageInput.handleSend` when the current channel is E2EE — the legacy `fetchUrl`/DM/emoji paths are still excluded for this branch. |
| `uploadSealedFile(serverId, channelId, filePath)` | `upload_sealed_file` | Seals a local file and uploads the CIPHERTEXT (sub-6 W1). Refuses before any upload if the file fails the client-side policy. Returns `SealedUploadOutcome { file_id, content_hash, size, key_hex, file_name, mime_type }`, whose `file_name` is the sanitized one. What the server stores is a uniform `attachment.bin` of `application/octet-stream`. |
| `downloadSealedFile(serverId, fileId, keyHex, claimedName, claimedMime)` | `download_sealed_file` | Fetches, opens and policy-checks one sealed attachment (sub-6 W3). `claimedName`/`claimedMime` come from inside the message ciphertext and are untrusted. Returns `SealedDownloadResult`: `{ kind: "opened", ... }` with the SANITIZED name and the SNIFFED type, or `{ kind: "refused", reason }`. `Message.tsx`'s `SealedAttachmentDisplay` opens image/audio claims on sight (a claim that disagrees with the bytes is refused before anything renders) and requires a click for anything else, because a non-inline type is written to disk. |
| `getDeletionStatus(serverId)` | `get_deletion_status` | Whether you have a pending "delete my data" request on that server, and when it executes. Typed as `DeletionStatus` (it used to return `any`). Rendered by the "Delete My Data" section of Privacy & Data, which is the only way to reach `requestDeletion` / `cancelDeletion` — the whole flow shipped server-side with no UI. |
| `listBlocked(serverId)` | `list_blocked` | Your own block list on that server, newest first, as `BlockedUserInfo { public_key, display_name, blocked_at }`. `display_name` is null once the member has left. Rendered by the "Blocked Members" section of Privacy & Data, which is the only way to undo a block. |
| `historySearch(channelId, query, limit)` | `history_search` | Substring search over one channel's locally stored (decrypted) history. The server's FTS index never contains sealed rows, so this is the only way to search an encrypted channel; `MessageSearchOverlay` merges these hits with the server's and marks them as device-local. |
| `decryptSealedMessage(serverId, logServerId, channelId, ciphertext)` | `decrypt_sealed_message` | Opens ONE sealed ciphertext (T10). **Call exactly once per sealed message and cache the result** (the ratchet is consumed on open). Returns `SealedDecryptResult`: `{ kind: "decrypted", envelope: { content, attachment_keys, filenames, mimes } }` or `{ kind: "undecryptable", reason }`. Driven only by `useSealedDecrypt`. |
| `editMessage(serverId, messageId, newContent)` | `edit_message` | Replaces message content. Server records `edited_at`. |
| `deleteMessage(serverId, messageId)` | `delete_message` | Permanently deletes a message. |
| `searchMessages(serverId, query, channelId?, limit?, filter?)` | `search_messages` | Full-text search. `channelId` scopes the search to one channel; null searches every channel the caller may read. `filter` (`lib/searchFilter.ts`: `toFilter` makes it of what is chosen, `fits` applies it to this computer's copy of encrypted channels) adds the writer, the days and "with a file". |
| `sendTyping(serverId, channelId)` | `send_typing` | Sends a typing indicator. Call at most once per ~3 s; the server broadcasts `TypingStarted` which expires after 8 s on the client. |

---

### Files and attachments

| Function | Rust command | What it does |
|---|---|---|
| `uploadFile(serverId, channelId, filePath)` | `upload_file` | Uploads a local file and returns `Promise<UploadOutcome>`. `UploadOutcome.fileId` can be passed to `sendMessage` (legacy path); `contentHash`/`declaredType`/`size` are the cap fields for `submitEvent` (mesh path). |
| `fetchUrl(serverId, url, channelId)` | `fetch_url` | Asks the server to fetch a URL and store it as a file, returning a `file_id`. Used for link-preview attachments. |
| `downloadFile(serverId, fileId)` | `download_file` | Downloads a file by ID. Returns `DownloadResult` with an inline data URL and optional saved-to-disk path. |
| `redactAttachment(serverId, logServerId, contentHash)` | `redact_attachment` | Builds and submits a signed `AttachmentRedacted` event to the mesh log, permanently removing the attachment's bytes from the server. `serverId` is the connection key (address); `logServerId` is the genesis hash. `contentHash` is the hex SHA-256 from `AttachmentInfo.content_hash`. Returns `{ event_hash: string, timestamp: number }`. Gate in the UI: show only on mesh servers (`logServerId` non-null), only when `redacted_by_moderator == null`, and only to the uploader (`isOwnMessage`) or a member holding `canKick` (`KICK_MEMBERS` permission). |
| `addFavorite(serverId, fileId, originalUrl?)` | `add_favorite` | Saves a file to the local favorites store. Returns `FavoriteEntry`. |
| `listFavorites()` | `list_favorites` | Returns all locally-saved favorites (cross-server). |
| `removeFavorite(id)` | `remove_favorite` | Removes a favorite by its UUID. |

---

### Reactions and threads

| Function | Rust command | What it does |
|---|---|---|
| `addReaction(serverId, messageId, emoji, fileId?)` | `add_reaction` | Adds an emoji reaction to a message. `fileId` is provided for custom-emoji reactions (the emoji name alone is not enough to render them). |
| `removeReaction(serverId, messageId, emoji, fileId?)` | `remove_reaction` | Removes the current user's reaction. Same `fileId` rule applies. |
| `createThread(serverId, messageId, name?)` | `create_thread` | Creates a `Thread` channel parented to `messageId`. `name` defaults to a server-chosen label if omitted. |

---

### Members and moderation

| Function | Rust command | What it does |
|---|---|---|
| `getMembers(serverId)` | `get_members` | Returns the full member roster as `MemberInfo[]`. |
| `kickMember(serverId, memberKey, logServerId)` | `kick_member` | Kicks a member (they can rejoin). `memberKey` is a `"vk_<hex>"` string. `logServerId` is the mesh log server ID or `null` for legacy servers; when non-null also emits `MemberRemoved` to the event log. |
| `banMember(serverId, memberKey, logServerId, reason?)` | `ban_member` | Bans a member with an optional reason. `logServerId` non-null also emits `MemberBanned` to the event log, preventing rejoin via the log ban gate. |
| `unbanMember(serverId, memberKey, logServerId)` | `unban_member` | Removes a ban. `logServerId` non-null also emits `MemberUnbanned` to the event log. |
| `listBanned(serverId)` | `list_banned` | Returns `BannedMember[]`. Public keys are `{ bytes }` objects — normalize before use. |
| `timeoutMember(serverId, memberKey, untilMs, reason)` | `timeout_member` | Mutes a member until `untilMs` (Unix ms). `reason` may be null. |
| `removeTimeout(serverId, memberKey)` | `remove_timeout` | Clears an active timeout immediately. |
| `listAuditEvents(serverId, beforeId, limit)` | `list_audit_events` | Paginates the server audit log. `beforeId` null = newest first. `actor`/`target` in each `AuditEvent` are `{ bytes }` objects. |
| `assignRole(serverId, memberKey, roleId)` | `assign_role` | Adds a role to a member. |
| `removeRole(serverId, memberKey, roleId)` | `remove_role` | Removes a role from a member. |
| `copyRole(serverId, roleId)` | `copy_role` | A second role like this one, with what is set for it in single channels. |
| `leaveServer(serverId, logServerId)` | `leave_server` | Stops being a member; `LeaveServer.tsx` then takes the server off the list. |
| `getSetup(serverId)` / `saveSetup(serverId)` / `addSetup(serverId, setup, everybody, look)` | `get_setup` / `save_setup` / `add_setup` | A server's roles and channels as text (`server-setup.md`). |
| `listForums(serverId)` / `createForum(serverId, name, categoryId?)` / `setForum(serverId, channelId, on)` | `list_forums` / `create_forum` / `set_forum` | Forum channels (`forums.md`). |
| `listPosts(serverId, channelId, newest, skip, limit, label?)` / `setPostClosed(serverId, threadId, closed)` | `list_posts` / `set_post_closed` | The posts of one. |
| `getForum(serverId, channelId)` / `changeForum(serverId, channelId, forum)` / `getPost(serverId, threadId)` / `labelPost(serverId, messageId, labels)` / `followPost(serverId, threadId, on)` | `get_forum` / `change_forum` / `get_post` / `label_post` / `follow_post` | Labels, who starts posts, following. |
| `getHelpers(serverId)` / `setHelper(serverId, change)` | `get_helpers` / `set_helper` | What the server does by itself, one helper at a time (`helpers.md`). |
| `getCard` / `pressCard(serverId, cardId, button, answers?)` | `get_card` / `press_card` | A message of the server with buttons; `mine` are the ones that are on for us. |
| `getJoinQuestions(serverId)` / `answerJoinQuestions(serverId, answers)` | `get_join_questions` / `answer_join_questions` | For somebody who waits to be let in; `answered` is empty until they have answered. |
| `getCheck(serverId)` / `passCheck(serverId, answer)` | `get_check` / `pass_check` |
| `getJoinAnswers(serverId)` | `get_join_answers` | For who decides about them. |
| `postCard(serverId, channelId, card, cardId?)` | `post_card` | Posts a menu of roles, a suggestion box or a ticket desk; changes a menu. |
| `makePlan(serverId, channelId, what, every, times)` / `listPlans(serverId)` / `stopPlan(serverId, id)` | `make_plan` / `list_plans` / `stop_plan` | What the server does again and again; `times` from `timesFor` (`lib/repeat.ts`). |
| `listFollows(serverId)` / `addFollow(serverId, follow)` / `removeFollow(serverId, id)` / `setTwitchKey(serverId, clientId, secret)` | `list_follows` / `add_follow` / `remove_follow` / `set_twitch_key` | Alerts for new videos and live streams. |
| `listRules(serverId)` / `saveRule(serverId, id, rule)` / `switchRule(serverId, id, on)` / `removeRule(serverId, id)` | `list_rules` / `save_rule` / `switch_rule` / `remove_rule` | Rules people make themselves (`rules.md`). Used by `Rules.tsx`. |
| `getMessageLog(serverId, before?)` / `getKeptDays(serverId)` | `get_message_log` / `get_kept_days` | Edited and deleted messages, for moderators; for how many days they are kept (0: not). |
| `listTickets(serverId)` / `setTicket(serverId, channelId, open)` | `list_tickets` / `set_ticket` | Group chats with those who help; closing one and opening it again. |
| `createRole(serverId, name, permissions, color?)` | `create_role` | Creates a new role. `permissions` is an integer bitmask. |
| `deleteRole(serverId, roleId)` | `delete_role` | Deletes a role and strips it from all members. |
| `updateRole(serverId, roleId, patch)` | `update_role` | Partially updates a role. `patch` fields (`name`, `permissions`, `color`, `position`, `hoist`) are all optional; omitted fields are sent as `null` and left unchanged server-side. |

---

### Direct messages

| Function | Rust command | What it does |
|---|---|---|
| `openDm(serverId, targetKey)` | `open_dm` | Opens or retrieves an existing DM channel with `targetKey` (`"vk_<hex>"`). Returns the `ChannelInfo` and the `MemberInfo` for the other participant. |
| `listDms(serverId)` | `list_dms` | Returns all DM conversations as `DmEntry[]`, each including the last message for preview. |
| `blockUser(serverId, targetKey)` | `block_user` | Blocks a user; they can no longer send DMs. |
| `unblockUser(serverId, targetKey)` | `unblock_user` | Removes a block. |

---

### DM end-to-end encryption

| Function | Rust command | What it does |
|---|---|---|
| `dmEncrypt(theirPublicKey, plaintext)` | `dm_encrypt` | Encrypts a plaintext string for a DM peer using AES-256-GCM with a key derived from the X25519 handshake. Returns a hex-encoded ciphertext with the nonce prepended. |
| `dmDecrypt(theirPublicKey, ciphertextHex)` | `dm_decrypt` | Decrypts a hex-encoded DM ciphertext. Throws if decryption fails (wrong key, tampered data, or if the message was sent in plaintext). |

---

### Voice presence (channel roster)

These are the older, lighter commands that track who is in a voice channel according to the server. They do not drive the audio pipeline.

| Function | Rust command | What it does |
|---|---|---|
| `joinVoice(serverId, channelId)` | `join_voice` | Registers the client in the server's voice-channel roster (broadcasts `MediaJoined`). Does not open any audio stream. |
| `leaveVoice(serverId, channelId)` | `leave_voice` | Removes the client from the roster (broadcasts `MediaLeft`). |
| `getVoiceState(serverId, channelId)` | `get_voice_state` | Returns the current channel roster as `VoiceMember[]`. Keys are `{ bytes }` objects. |

---

### Voice engine (local audio pipeline)

These commands drive the `VoiceController` (the local Opus/QUIC audio subsystem). They are distinct from the roster commands above — calling `voiceJoin` also calls `joinVoice` internally; calling `leaveVoice` without `voiceLeave` leaves the pipeline running.

| Function | Rust command | What it does |
|---|---|---|
| `voiceJoin(serverId, channelId)` | `voice_join` | Opens the QUIC stream session, derives and wraps the per-call key, and starts the audio send/mix/recv tasks. Also registers in the server roster. |
| `voiceLeave()` | `voice_leave` | Tears down the local pipeline and unregisters from the roster. No `serverId` needed — only one call can be active at a time. |
| `voiceSetMute(muted)` | `voice_set_mute` | Mutes/unmutes the local microphone on the audio pipeline. |
| `voiceSetDeafen(deafened)` | `voice_set_deafen` | Deafens/undeafens (also mutes mic while deafened). |
| `voiceGetState()` | `voice_get_state` | Returns the full `VoiceState` snapshot: active channel, mute/deafen flags, transmit state, and the `VoicePeer[]` roster. |
| `voiceHoldTalk(on)` | `voice_hold_talk` | The talk button on screen is held down or let go. |
| `voiceSetPeerVolume(pubkeyHex, volume)` | `voice_set_peer_volume` | Sets per-peer playback volume (0.0–2.0). `pubkeyHex` is a `"vk_<hex>"` string. |

---

### Voice settings

| Function | Rust command | What it does |
|---|---|---|
| `getVoiceMode()` | `get_voice_mode` | `"OpenMic"` or `"PushToTalk"`. |
| `setVoiceMode(mode)` | `set_voice_mode` | Persists the voice mode. |
| `getSoundCleaning()` / `setSoundCleaning(cleaning)` | `get_sound_cleaning` / `set_sound_cleaning` | Noise, echo and volume clean-up, noise gate, clean-up of others (`voice-cleaning.md`). |
| `getVoiceKeys()` | `get_voice_keys` | The keys for talking, muting and deafening, and whether they work in front of other programs (`voice-keys.md`). |
| `setVoiceKey(which, key)` | `set_voice_key` | Chooses one of them; `null` takes it away. |
| `getPeerVolumes()` | `get_peer_volumes` | Returns a map of `"vk_<hex>" → volume` for all peers with a custom volume. |

---

### Audio recording / playback helpers

| Function | Rust command | What it does |
|---|---|---|
| `saveTempAudio(data)` | `save_temp_audio` | Writes a base64-encoded audio blob to a temp file. Returns the file path (used by the voice-message UI). |
| `startRecording()` | `start_recording` | Begins local microphone recording (independent of the voice pipeline). |
| `stopRecording()` | `stop_recording` | Stops recording and returns the path to the recorded file. |

---

### Notifications

| Function | Rust command | What it does |
|---|---|---|
| `showNotification(title, body)` | `show_notification` | Triggers a native OS notification. |
| `getNotificationPrefs()` | `get_notification_prefs` | Returns the locally-persisted `NotificationPrefs`. |
| `saveNotificationPrefs(prefs)` | `save_notification_prefs` | Persists the full prefs object. |

---

### Local server management

| Function | Rust command | What it does |
|---|---|---|
| `createLocalServer(name, template, privacy, iconPath?)` | `create_local_server` | Spawns a new local Farder server process and returns its connection result. `template` selects the channel/role preset; `privacy` is `"public"` or `"private"`. |
| `stopLocalServer(port)` | `stop_local_server` | Stops the local server running on `port`. |
| `getLocalServers()` | `get_local_servers` | Returns metadata for all locally-managed servers. |
| `listTemplates()` | `list_templates` | Returns available server templates (`TemplateInfo[]`). |

---

### Account deletion

| Function | Rust command | What it does |
|---|---|---|
| `requestDeletion(serverId)` | `request_deletion` | Initiates a deletion request on the server (may enter a grace period). |
| `cancelDeletion(serverId)` | `cancel_deletion` | Cancels a pending deletion request within the grace period. |
| `getDeletionStatus(serverId)` | `get_deletion_status` | Returns the current deletion status. Return type is `any` (untyped — the shape is server-defined). |

---

### Invites

| Function | Rust command | What it does |
|---|---|---|
| `createInvite(serverId, logServerId, maxUses?, requiresApproval?)` | `create_invite` | Creates an invite link. `logServerId` is the genesis hash for log/mesh-mode servers, or `null` for legacy servers. `maxUses` null = unlimited. `requiresApproval` (default `false`) — when `true`, emits `InviteCreated` with `requires_approval: true` so joiners must be approved. Returns `InviteResult` with the code and share-ready URLs. |
| `joinLogServer(serverId, logServerId, inviteCode)` | `join_log_server` | Emits a self-signed `MemberJoined` event so the joiner becomes a recognized log member who can post. `serverId` is the connection address (routes the request); `logServerId` is the genesis hash (stamps events and keys the device chain). Idempotent — returns immediately if already joined. Called automatically after a successful `connectServer` when an invite code was used and the server is mesh-mode (`result.server_id` is present). |
| `approveMember(serverId, logServerId, member)` | `approve_member` | Emit a signed `MemberApproved` event for the target member (hex pubkey). Requires approver identity to be unlocked. `serverId` routes the request; `logServerId` is the genesis hash for chain stamping. |
| `denyMember(serverId, logServerId, member)` | `deny_member` | Emit a signed `MemberRemoved` event to deny or remove a pending member. Same ID convention as `approveMember`. |
| `getMembershipStatus(serverId)` | `get_membership_status` | Returns `"member"` \| `"pending"` \| `"none"` for the caller's status on this server. Allowed for non-members so a pending joiner can poll. |
| `getPendingMembers(serverId)` | `get_pending_members` | Returns `MemberInfo[]` of members awaiting approval. Gated server-side to approvers (KICK\_MEMBERS) and the owner. |
| `addBot(serverId, coinId, label)` | `add_bot` | Registers a new crypto-ticker bot on the server. `coinId` is a CoinGecko coin id (e.g. `"bitcoin"`); `label` is the display name (e.g. `"BTC"`). Owner-gated server-side. The bot appears in the member roster with `is_bot: true` and starts showing a live `Presence { kind: "Ticker" }` within ~60 s. Returns `void`. |
| `removeBot(serverId, botPublicKey)` | `remove_bot` | Removes a bot by its `"vk_<hex>"` public key (use `publicKeyToString(member.public_key)` from the roster). Owner-gated server-side. Cascades: all alerts and subscriptions for this bot are deleted. Returns `void`. |

---

### Bot price alerts and subscriptions

These six functions are the TypeScript wrappers for the alert/subscription Tauri commands. All call `invoke("...")` through `client/src/lib/tauri-bridge.ts`. Alert management (`addBotAlert`, `removeBotAlert`, `listBotAlerts`) is MANAGE_SERVER-gated; subscription management (`subscribeBot`, `unsubscribeBot`, `listMySubscriptions`) is open to any authenticated member.

| Function | Rust command | What it does |
|---|---|---|
| `addBotAlert(serverId, botPublicKey, metric, comparator, threshold)` | `add_bot_alert` | Adds a price alert for a bot. `metric` must be `"price_usd"` or `"change_24h"`; `comparator` must be `"above"` or `"below"`. Owner/MANAGE_SERVER-gated. Returns `Promise<void>`. |
| `removeBotAlert(serverId, alertId)` | `remove_bot_alert` | Removes a single alert by its numeric `id` (as returned by `listBotAlerts`). Owner/MANAGE_SERVER-gated. Returns `Promise<void>`. |
| `listBotAlerts(serverId, botPublicKey)` | `list_bot_alerts` | Returns `Promise<BotAlertInfo[]>` — all configured alerts for the given bot. The internal `armed` flag is not included. Owner/MANAGE_SERVER-gated. |
| `subscribeBot(serverId, botPublicKey)` | `subscribe_bot` | Subscribes the authenticated user to alert DMs for the given bot. Idempotent. Any member. Returns `Promise<void>`. |
| `unsubscribeBot(serverId, botPublicKey)` | `unsubscribe_bot` | Unsubscribes the authenticated user. No-op if not subscribed. Any member. Returns `Promise<void>`. |
| `listMySubscriptions(serverId)` | `list_my_subscriptions` | Returns `Promise<string[]>` — the `"vk_<hex>"` public keys of all bots the authenticated user is subscribed to. Any member. |

**Alert DM delivery:** when an alert fires during the poll cycle, the server calls `bots::send_bot_dm`, which delivers an E2EE DM from the bot to each subscriber via `EventTarget::Members([recipient])`. The recipient receives a `DmCreated` event (if new) followed by a `NewMessage` event — the same path as a human-to-human DM. The client decrypts it with the normal `dmDecrypt(botPublicKey, ciphertextHex)` path.

---

### Slash commands

Four wrappers for managing and invoking server-configured slash commands. `listCommands` and `runCommand` are available to any member; `addCommand` and `deleteCommand` are MANAGE_SERVER-gated on the server side.

| Function | Rust command | What it does |
|---|---|---|
| `listCommands(serverId)` | `list_commands` | Returns `Promise<CommandInfo[]>` — the safe-field list of all commands on the server (no `url_template` or `body_text`). |
| `addCommand(serverId, name, trigger, description, kind, bodyText?, urlTemplate?, valuePath?, responseTemplate?, unit?)` | `add_command` | Registers a new slash command. `kind` is `"text"` or `"api"`; `bodyText` required for text commands, `urlTemplate`+`valuePath` required for api commands. Returns `Promise<void>`. |
| `deleteCommand(serverId, id)` | `delete_command` | Deletes a command by id. Returns `Promise<void>`. |
| `runCommand(serverId, trigger, channelId, args)` | `run_command` | Invokes a command. On success the server posts the bot message (with `author_badge = "BOT"`) to `channelId` via `NewMessage`. On failure throws with the server's reason string — the caller shows this locally; no channel post occurs. Returns `Promise<string \| null>`: a non-null string is an **invoker-only notice that posted nothing** (the `"reminder"` kind's confirmation), shown as a local toast; `null` for the posting kinds. Callers that post can discard it. |

**Slash command flow in `MessageInput`:** when the user types `/`, `listCommands` has already been called on server connect and the result stored in component state. Filtering by the typed prefix populates the `mention-autocomplete` dropdown. On send, if the text matches a known trigger the client calls `runCommand`; if the trigger is unknown the message is sent as a normal message. Errors from `runCommand` are shown in a local error string, never posted to the channel. A non-null **resolved** value is a `Notice` (the `"reminder"` kind) and is shown via `toast.success` — the typed power-user path must do this too, not just the builder, or `/remind 90m foo` empties the box with **zero** feedback and the user re-runs it.

**Replies on log servers:** `MessageInput` looks the reply target up in state by numeric id (`chooseReplyTarget`, `lib/replyTarget.ts`) and passes its `event_hash` as `reply_to` to `submitEvent`. If the target has no `event_hash` (a row from before the log) the message is posted top-level and `toast.info` says it was too old to reply to. The sealed (E2EE) path still posts replies top-level (TODO #19).

**Builder forms for structured kinds:** commands whose `CommandInfo.kind` is `"poll"`, `"giveaway"`, `"event"` or `"reminder"` get a form instead of raw pipe/token syntax. Two interception points in `MessageInput`, both funneling into a `builder` state slot (`{ kind: "poll" | "giveaway" | "event" | "reminder"; trigger }`): (a) `insertCommand` — selecting the command from the `/` autocomplete (mouse or Tab/Enter) opens the matching modal instead of inserting the trigger text; (b) `handleSend` — a matched builder-kind command with an **empty** arg string opens the builder instead of sending (non-empty args keep the direct `runCommand` power-user path). The modals validate client-side (mirroring the server parse rules: poll question 1–256 chars, 2–10 unique options, optional duration token; giveaway prize 1–200 chars, required duration). Duration is chosen from presets (30m…7d) or a "Custom…" entry that reveals an amount (1–9999) + unit (minutes/hours/days) row and builds the exact `\d{1,4}(m|h|d)` server token; the modals clamp custom combos client-side to the server's 1m–30d bounds (`MIN_DURATION_SECS`/`MAX_DURATION_SECS`) with an inline "Duration must be between 1 minute and 30 days" error — the server still re-validates from scratch, strip literal `|` from poll question/option fields (pipe is the server's segment delimiter), build the exact arg syntax (`<question> | <opt> | <opt>[ | <token>]` / `<token> <prize>`), and call `runCommand` themselves. Server errors (usage, rate limit, the giveaway MANAGE_SERVER refusal) render inline in the modal, which stays open; on success the modal closes and the input is cleared if it still holds the slash text. All four modals reuse the `modal-*`/`connect-*` classes — no new CSS. **`handleBuilderCreated(notice?: string | null)`** is the shared success callback: poll/giveaway/event call it with no argument, the reminder modal passes the server's `Notice` string through and it is shown via `toast.success` — the only confirmation a reminder ever gets, since it posts nothing.

**Shareable widget links (client-only — no new server surface):** every widget card carries a `.widget-copy-link` button (icon `link`) (PollWidget footer, GiveawayWidget meta row, EventWidget footer) that copies `farder://widget/poll/<channel_id>/<poll_id>` / `farder://widget/giveaway/<channel_id>/<giveaway_id>` / `farder://widget/event/<channel_id>/<event_id>` to the clipboard (`navigator.clipboard` + toast, same idiom as invite links — no Tauri plugin). `Message.tsx` detects these links (`WIDGET_LINK_REGEX` / `parseWidgetLink`, ids gated by `Number.isSafeInteger`; malformed links stay plain text) and renders (a) a `.widget-link-pill` in the text (📊 "Poll link" / 🎉 "Giveaway link" / 📅 "Event link"; click = copy) and (b) up to 3 deduped `LinkedWidgetCard`s below the message (`.linked-widget-embeds`). Because widget links also match `INVITE_REGEX`'s `farder://` alternative, `isInviteLink` and the invite-embeds pass explicitly exclude the `farder://widget/` **and** `farder://channel/` prefixes. `LinkedWidgetCard` mounts the same interactive `PollWidget`/`GiveawayWidget`/`EventWidget`, fetching via the shipped `getPoll`/`getGiveaway`/`getEvent` reads; a fetch failure (nonexistent id or a channel the viewer can't see — the server answers both opaquely) or a channel-id mismatch with the link renders the compact `.linked-widget-unavailable` card, so links are not an existence/content oracle. The link's `channel_id` is never sent to the server. **Refetch discipline:** `PollWidget`/`GiveawayWidget`/`EventWidget` take an optional `refetch?: "mount" | "interval"` prop — `undefined` keeps the shipped fetch-if-absent behavior, `"mount"` always fetches once on mount (fresh counts/roster + per-viewer `my_vote`/`my_entered`/`my_rsvp`), `"interval"` adds a refetch after each own interaction ack plus a 20 s interval. `LinkedWidgetCard` passes `"mount"` when the link targets the message's own channel (live `PollUpdated`/`GiveawayUpdated`/`EventUpdated` events cover it) and `"interval"` otherwise (cross-channel/DM cards get no broadcasts and stay ≤20 s stale).

**Active-widgets bar:** `ActiveWidgetsBar.tsx`, rendered by `ChatPanel` between the channel header and the message list whenever a channel (including a DM) is shown. On channel switch/reconnect it calls `listActiveWidgets` and dispatches `ACTIVE_WIDGETS` (errors dispatch empty lists — the bar hides; the opaque "channel not found" is never surfaced). Renders one `.widget-chip` per open widget inside a horizontal `.active-widgets-bar` (icon — 📊/🎉/📅 — + question/prize/event title with CSS ellipsis + `.widget-chip-time` time-left re-derived on a 30 s tick — "no end" for untimed polls, "ending…" past due; chips interleave in creation order by `message_id`, the one monotonic sequence both infos carry). Clicking a chip toggles a single `.widget-chip-dropdown` anchored via `useClickAnchoredPosition`, hosting the full `PollWidget`/`GiveawayWidget`/`EventWidget` with `refetch="mount"` (live events keep the subscribed channel fresh; the mount fetch pulls per-viewer `my_vote`/`my_entered`/`my_rsvp`). Outside-click/Esc closes and unmounts the dropdown; a chip removed live (close/end/cancel/start via `POLL_UPDATED`/`GIVEAWAY_UPDATED`/`EVENT_UPDATED` reducer maintenance) leaves an already-open dropdown up until dismissed.

**Event cards (`EventWidget.tsx`):** mounted by `Message.tsx` for `{"type":"event"}` widget JSON, by `LinkedWidgetCard` for `farder://widget/event/...` links, and by the chip dropdown. Props are identical in contract to `PollWidget` (`serverId`, `eventId`, `onUnavailable?`, `refetch?`). It fetches via `getEvent` behind the shipped `fetchedRef` mount guard and dispatches `EVENT_STATE` (so the later `EVENT_MY_RSVP` patches land on a hydrated id). Renders 📅 title, the start rendered with `toLocaleString()` plus a relative `.event-when-rel` hint on a 30 s tick, optional 📍 location and description, three `.event-rsvp-btn`s (Going / Maybe / Can't make it — the current one carries `.event-rsvp-btn--mine`; pressing your own answer calls `clearRsvp`, the poll-retract idiom), and the `.event-attendees` roster (per-option count + up to ten server-resolved names + "and N more"). `started` shows `.event-happening` ("Happening now", then simply "Started" — the local time is never repeated there, `.event-when` below renders it exactly once) and disables the buttons; `cancelled` shows `.event-cancelled` with a struck-through title. Creator/MANAGE_SERVER viewers also get **Edit** (opens `EventBuilderModal` in edit mode) and **Cancel** — the server re-checks both regardless. Interaction errors surface inline in `.error-text`; the next `EventUpdated`/refetch self-corrects.

**Event builder (`EventBuilderModal.tsx`):** one modal for both create and edit (`trigger` = create via `runCommand`, `editing: EventInfo` = edit via `editEvent`), reusing the `PollBuilderModal` scaffolding (zero new CSS). Fields: title, date, time, location, description, reminder lead (None / 15m / 1h / 1d). **Timezone handling:** `new Date(`${date}T${time}`)` has no `Z`/offset, so JS parses it as **local** time; only that absolute unix second travels (`@<unix>` in create mode, `starts_at` in edit mode) and every viewer renders it with `toLocaleString()` — nothing timezone-shaped is stored or transmitted. Client checks (`now + 60 < startsAt <= now + 365 d`, length caps, `stripPipes` on every free-text field because the create grammar is pipe-delimited and positional) mirror the server, which re-validates from scratch.

**Reminder builder (`ReminderBuilderModal.tsx`):** props `{ serverId, channelId, trigger, onClose, onCreated(notice: string | null) }`. Two fields only — a duration `<select>` (15m / 30m / 1h / 3h / 1d / 3d / 7d / **Custom…**, default `1h`) with the shared custom amount+unit row, and a required `<textarea>` (≤500 chars, live `{n}/500` counter). Submits `runCommand(serverId, trigger, channelId, `${token} ${text}`)` and hands the resolved `Notice` text to `onCreated`. **No pipe-stripping** — unlike the poll and event grammars, the reminder grammar splits on the first whitespace only, so the text is taken verbatim. It reuses `PollBuilderModal`'s `resolveDurationToken` logic and the same 1 m–30 d clamp (`MIN_DURATION_SECS`/`MAX_DURATION_SECS`) with the identical inline error; the server re-validates from scratch and additionally enforces the 20-outstanding-per-member cap, whose refusal renders inline like any other server error.

**Reminders settings panel (`settings/MyReminders.tsx`):** a `SettingsModal` section (`SectionId "reminders"`, nav label "Reminders") mirroring `AlertSubscriptions.tsx` exactly, so it adds **zero new CSS**: `useActiveServerId()` → a `useEffect` calling `listMyReminders` into local state → `.settings-panel` / `.settings-panel-title` / `.error-text` / `SettingsSection label="Upcoming reminders"` → one `.organizer-row` per reminder whose `.organizer-name` is `text · toLocaleString(due_at * 1000)` and whose `.organizer-actions > .organizer-btn.organizer-delete` calls `cancelReminder` and drops the row locally. Muted `var(--xp-text-muted)` empty ("You have no upcoming reminders.") and disconnected ("Connect to a server to manage reminders.") states. There is no live event for reminders — the list is a point-in-time read, refreshed by reopening the panel.

**Bots tab command kinds (`BotsTab.tsx`):** the Add Command `kind` `<select>` offers `text` / `api` / `Poll` / `Giveaway` / `Event` / `Reminder`. The four widget kinds share the `isWidgetKind` branch — they take **no** extra fields, so the Add button enables on name + trigger + description alone and the response-template/unit inputs are sent as `null`. Each shows a muted usage hint instead of inputs: Event — `/<trigger> Title | 3d [| location] [| description] [| remind 1h]` ("or just pick it from \"/\" to open the form"); Reminder — `/<trigger> 90m take the pizza out` ("private, nothing is posted").

**Channel links:** `farder://channel/<id>` (emitted by the reminder DM's link-back) renders as a `.widget-link-pill` labelled `Go to #<name>` — name from the client's channel list, unknown ids fall back to "Open channel" — whose click dispatches `SELECT_CHANNEL`. Like widget links it matches `INVITE_REGEX`'s `farder://` alternative, so `isInviteLink` and the invite-embeds pass exclude the `farder://channel/` prefix (without that guard a reminder DM renders a bogus join card).

---

### Incoming webhooks

Four wrappers for managing incoming channel webhooks, plus `relayWebhookBase()`. The four management calls are MANAGE_SERVER-gated on the server side. The ingest URL for a relay-backed server is built as `<base>/webhook/<server_id_hex>/<token>`, where `base` comes from `relayWebhookBase()` — the backend's compiled-in default relay on port 8080. It used to be a hardcoded constant in `ChannelSettingsDialog.tsx`; it is now derived, so `client/src-tauri/src/default_relay.rs` is the single place a relay move is recorded.

| Function | Rust command | What it does |
|---|---|---|
| `relayWebhookBase()` | `relay_webhook_base` | Returns `Promise<string \| null>` — the ingest base URL (`http://<default-relay-ip>:8080`), or `null` when the build has no default relay. |
| `createWebhook(serverId, channelId, name)` | `create_webhook` | Creates a webhook for the given channel. Returns `Promise<WebhookTokenResult>` — the token is shown once. |
| `listWebhooks(serverId, channelId)` | `list_webhooks` | Returns `Promise<WebhookInfo[]>` for the channel; no tokens. |
| `deleteWebhook(serverId, id)` | `delete_webhook` | Deletes a webhook by id. Returns `Promise<void>`. |
| `regenerateWebhookToken(serverId, id)` | `regenerate_webhook_token` | Rotates the token. Returns `Promise<WebhookTokenResult>` with the new token. |

**Webhook messages in the UI:** `MessageInfo.author_name_override` is non-null on messages posted by a webhook. `Message.tsx` uses it as the display name and renders a `WEBHOOK` badge (`className="message-webhook-badge"`). No member-roster lookup is performed for the author public key (it is a per-webhook synthetic key, not a roster member).

---

### Rich link embeds (Phase 6)

These four functions speak to the relay's embed fetch proxy (phase two). No
server session or identity is required — each opens a throwaway QUIC connection
to the default relay. See `docs/modules/relay-embed.md` for the relay-side
protocol reference.

| Function | Rust command | What it does |
|---|---|---|
| `getLinkEmbed(url)` | `get_link_embed` | Asks the relay to resolve an external URL and return `EmbedOutcome`. Hits a 5-minute client-side cache before opening a connection. Returns `{ Embed: LinkEmbed }`, `"Unsupported"`, or `"Unavailable"`. |
| `getProxiedMedia(url)` | `get_proxied_media` | Streams a media asset (image or direct video) through the relay, returning `{ content_type, data_base64 }`. The caller wraps `data_base64` in a `Blob` URL for rendering; no CDN is ever contacted from the client. |
| `getDataSaverEmbeds()` | `get_data_saver_embeds` | Returns `true` if data-saver mode is enabled (embeds do not auto-load). |
| `setDataSaverEmbeds(enabled)` | `set_data_saver_embeds` | Persists the data-saver embed setting to `settings.json`. |

---

### Themes

| Function | Rust command | What it does |
|---|---|---|
| `listThemes()` | `list_themes` | Returns all available themes (built-in and user). |
| `loadThemeCss(id)` | `load_theme_css` | Returns the raw CSS text for a theme by ID. |
| `getActiveTheme()` | `get_active_theme` | Returns the currently-applied theme as `ActiveTheme` (id + CSS). |
| `setActiveTheme(id)` | `set_active_theme` | Persists and applies a theme by ID. |
| `openThemesFolder()` | `open_themes_folder` | Opens the user themes directory in the OS file manager. |
| `forkTheme(baseId, newId, name)` | `fork_theme` | Copies a built-in or user theme to a new editable user theme. Returns the initial CSS. |
| `saveUserTheme(id, css)` | `save_user_theme` | Overwrites the CSS for a user-owned theme. |
| `addThemeAsset(themeId, sourcePath, targetFilename)` | `add_theme_asset` | Copies a file (image, font) into the theme's asset directory. Returns the relative asset URL for use in CSS. |
| `deleteUserTheme(id)` | `delete_user_theme` | Permanently removes a user theme. |
| `renameUserTheme(id, newName)` | `rename_user_theme` | Renames a user theme. |
| `readIconPicture(path)` | `read_icon_picture` | A picture file for one of Farder's icons, as a `data:` address. |
| `getThemeOrder()` | `get_theme_order` | Returns the display order of theme IDs. |
| `setThemeOrder(ids)` | `set_theme_order` | Persists a new display order. |

---

## State it owns

Neither file owns runtime state. They are pure function/type modules; all mutable state lives in the Rust commands or in React context.

---

## Integration map

- **`client/src-tauri/src/commands.rs`** — every Rust `#[tauri::command]` named in the tables above. The `invoke("command_name")` string must match exactly.
- **`client/src-tauri/src/bridge.rs`** — receives `ServerEvent`s and re-emits them as `"server:*"` Tauri events; this file is the source of the pubkey-as-string convention (`"vk_<hex>"`) that `publicKeyToString()` produces.
- **`client/src/hooks/useServerEvents.ts`** — registers `listen("server:*", …)` listeners for the events bridged from Rust; relies on `publicKeyToString()` matching the form bridge.rs emits.
- **`client/src/contexts/ServerContext.tsx`** (and related) — imports and calls these wrapper functions; receives the typed return values.

---

## Known gotchas

- **`invoke()` is untyped at runtime.** TypeScript types here are best-effort; if a Rust command is renamed or its parameter names change (Tauri maps camelCase JS names to snake_case Rust names automatically), the call silently returns an error at runtime. There is no compile-time check that the command is registered in `generate_handler!`.
- **All `{ bytes }` public keys must be normalized.** Forgetting `publicKeyToString()` before a string comparison or React key is the most common class of bug in this layer. `BannedMember.public_key`, `MemberInfo.public_key`, `MessageInfo.author`, `AuditEvent.actor/target`, `VoiceMember.public_key`, and `VoicePeer.pubkey` all arrive as byte objects.
- **`VoiceMember` vs `VoicePeer`:** `VoiceMember` is from `getVoiceState()` (server roster, older path); `VoicePeer` is from `voiceGetState()` (local audio pipeline). They look similar but carry different fields and are not interchangeable.
- **`updateChannel` and `setCategory`:** the `setCategory` boolean is derived internally from whether `opts.categoryId` was provided. Passing `categoryId: null` explicitly removes a channel from its category only if `setCategory` is true — which it will be. Omitting `categoryId` from `opts` entirely leaves the category unchanged.
- **`getDeletionStatus` returns `any`.** The return type has never been typed. Do not destructure it without a guard.
- **`voiceLeave` takes no arguments.** Only one call session can be active at a time; the controller tracks the active session internally.

# Tauri command layer

> **File(s):** `client/src-tauri/src/commands.rs`, `client/src-tauri/src/themes.rs`, `client/src-tauri/src/tenor.rs`, `client/src-tauri/src/translation.rs`, `client/src-tauri/src/book.rs`
> **Layer:** Tauri command
> **Last reviewed:** 2026-07-03

## Purpose

This layer exposes all Rust functionality to the React frontend as Tauri
commands (`#[tauri::command]`). Every command is registered in
`generate_handler!` in `client/src-tauri/src/main.rs` and called from the
frontend via `invoke("command_name", { ...args })`, almost always through the
typed wrappers in `client/src/lib/tauri-bridge.ts`. Commands that talk to a
server always route through `bridge::send_request`, which sends a
`ServerRequest` over the QUIC connection and returns a `ServerResponse`.
Commands that are purely local (identity, settings, audio) never touch the
network.

---

## Command ↔ invoke seam — gotchas

> This seam has shipped broken features before (voice-channel join). Read this
> section before touching any command.

There are **three places** that must all agree on the same snake_case name:

1. The `invoke("X")` call in `tauri-bridge.ts` (plain string — not type-checked).
2. The `#[tauri::command] pub fn X(...)` in the relevant `.rs` file.
3. The `commands::X` (or `themes::X`, `book::X`, etc.) entry in the
   `generate_handler!` list in `main.rs`.

If any one of the three is missing or misspelled, the command silently fails at
runtime with a "command not found" error. The Rust compiler does **not** catch
this.

**How to audit:**

```bash
# All invoke names used in TypeScript:
grep -h 'invoke(' client/src/lib/tauri-bridge.ts | grep -oP '(?<=invoke[(<][^"]*")[^"]+' | sort -u

# All names registered in generate_handler!:
grep -oP '(?<=commands::|themes::|tenor::|translation::|book::)\w+' \
  client/src-tauri/src/main.rs | sort -u

# Diff the two lists. Every invoke name must appear in the handler list.
```

A zero-diff means no drift. Add this check to any CI that touches commands.

**Naming rule:** Rust function names use `snake_case`; Tauri converts them to
the same string for `invoke`. The TypeScript wrappers use `camelCase` function
names that call `invoke("snake_case_name")`. These two namespaces are
independent — what matters for the seam is only the string inside `invoke(...)`.

---

## Testing: isolating the data folder

Client-crate tests that point `FARDER_DATA` at a temp dir (themes, book, history,
device, profile_sync, translation, voice settings) hold the single shared
`crate::test_env::lock()` (defined in `lib.rs`) for their whole body. We chose
the shared lock over `_in(dir)` function variants because it changes no
production signatures. Any new test that sets or reads `FARDER_DATA` must take it. The same lock covers
the other process-wide variables tests set: `FARDER_DISPLAY_BACKEND` (voice
screen-share controller tests in `voice/mod.rs`), `FARDER_AUDIO_BACKEND` and
`FARDER_MOCK_AUDIO_HZ` (`audio.rs`). Lock choice (not passing the backend in) keeps
production signatures unchanged. Any test calling `set_var`/`remove_var` must take it.

The display mock tests (`display.rs`) assert behaviour with generous bounds
(frames keep arriving, never faster than the configured fps; stop returns in
well under 3s), not tight wall-clock timing.

## Group 1 — Identity

These commands manage the local cryptographic identity keypair stored in
`<data dir>/identity.key`. They never contact a server. All five live in
`client/src-tauri/src/identity.rs` (logic on `IdentityStore`). The private
key never crosses the Tauri boundary — only the public key and recovery
phrase are returned to the frontend.

---

### `identity_status() -> IdentityStatus`

**What it does:** classifies `<data dir>/identity.key` by file length without
decrypting: `"none"` (file absent), `"plaintext"` (legacy 32-byte key that
needs migration), or `"encrypted"` (current format). Drives which screen the
IdentityGate shows.
**Side effects:** none (read-only disk check).
**invoke name:** `"identity_status"` → `identityStatus()`.

---

### `create_identity(pin) -> { public_key, recovery_phrase }`

**What it does:** generates a fresh Ed25519 identity, encrypts it under a
4-digit PIN (Argon2id + AES-256-GCM), writes the blob to
`<data dir>/identity.key`, loads the key into `AppState`, and returns the
public key plus a 24-word BIP39 recovery phrase.
**Parameters:** `pin` — 4-digit PIN string.
**Returns:** `{ public_key: "vk_<hex>", recovery_phrase: "<24 words>" }`.
**Side effects:** writes `identity.key`; mutates `AppState::signing_key_bytes`.
Async — crypto runs off the UI thread.
**invoke name:** `"create_identity"` → `createIdentity(pin)`.

---

### `unlock_identity(pin) -> public_key`

**What it does:** decrypts the stored identity blob with the PIN, loads the
key into `AppState`, and returns the public key.
**Parameters:** `pin` — 4-digit PIN string.
**Returns:** `"vk_<hex>"` on success; errors with `IncorrectPin` on a wrong PIN
(no lockout).
**Side effects:** mutates `AppState::signing_key_bytes`.
**invoke name:** `"unlock_identity"` → `unlockIdentity(pin)`.

---

### `migrate_plaintext_identity(pin) -> { public_key, recovery_phrase }`

**What it does:** one-time migration — reads the legacy plaintext 32-byte key,
re-stores it encrypted under the PIN (key value preserved), loads it into
`AppState`, and returns the public key plus a 24-word BIP39 recovery phrase.
**Parameters:** `pin` — 4-digit PIN string.
**Returns:** `{ public_key: "vk_<hex>", recovery_phrase: "<24 words>" }`.
**Side effects:** overwrites `identity.key` with the encrypted blob; mutates
`AppState::signing_key_bytes`.
**invoke name:** `"migrate_plaintext_identity"` → `migratePlaintextIdentity(pin)`.

---

### `restore_identity(phrase, pin) -> public_key`

**What it does:** rebuilds the Ed25519 key from a 24-word BIP39 recovery
phrase, re-stores it encrypted under a new PIN, and loads it into `AppState`.
**Parameters:** `phrase` — 24-word BIP39 phrase; `pin` — new 4-digit PIN.
**Returns:** `"vk_<hex>"` on success; errors with `InvalidPhrase` on a bad
checksum or unknown words.
**Side effects:** writes `identity.key`; mutates `AppState::signing_key_bytes`.
**invoke name:** `"restore_identity"` → `restoreIdentity(phrase, pin)`.
A key file that is already there is first copied to a new `old-account-<time>-<n>/`; if it was ANOTHER account, its device key, message history and per-server state move there too (also for `account_backup_restore`).

---

### Several accounts: `list_accounts`, `switch_account`

See `accounts.md`. Used by `AccountMenu` (your name at the bottom) and `AccountPicker` (PIN screen, "no servers yet").

| Command → bridge | |
|---|---|
| `list_accounts() -> { accounts: [{ id, name, current }], hosting }` → `listAccounts` | accounts with a key on this computer; `hosting` = the open one hosts servers here |
| `switch_account(id \| null)` → `switchAccount` | closes Farder and opens it at that account's PIN screen; null = a new account; the open account's own id = log out |

### Account recovery: `show_recovery_phrase`, `account_backup_*`

Design and limits: [`account-recovery-design.md`](../account-recovery-design.md). UI: Settings > Account recovery,
`AccountBackupBanner`, and "Restore with my authenticator app" on the sign-in screen.

| command (`invoke name` → bridge) | what it does |
|---|---|
| `show_recovery_phrase(pin) -> String` → `showRecoveryPhrase` | the 24 words again; checks the PIN against the key file |
| `account_backup_may_ask(server_id) -> bool` → `accountBackupMayAsk` | whether to look by itself after connecting: false for a server that was asked and never answered (too old) |
| `account_backup_status(server_id) -> { recovery_name, created_at, last_opened, warning }` → `accountBackupStatus` | asks the server and compares with what this computer remembers; `warning` = `opened` / `missing` / `changed` / null |
| `account_backup_acknowledge(server_id)` → `accountBackupAcknowledge` | the warning was read: remember how it is now |
| `account_backup_prepare(server_id, pin) -> { recovery_name, words, secret, qr }` → `accountBackupPrepare` | makes everything and locks the copy; sends nothing |
| `account_backup_save(server_id, code)` → `accountBackupSave` | sends the prepared copy with a current code |
| `account_backup_remove(server_id, pin)` → `accountBackupRemove` | the server forgets the copy |
| `account_backup_fetch(link, recovery_name, code)` → `accountBackupFetch` | signed out: gets the copy into the app's memory (never to the screen) |
| `account_backup_restore(words, pin) -> public_key` → `accountBackupRestore` | opens it, writes `identity.key` under the new PIN and signs in. Wrong words can be retried without a new code |

---

### `get_public_key(state) -> Option<String>`

**What it does:** derives the public key from the currently loaded signing key
bytes without touching disk.
**Returns:** `"vk_<hex>"` or `null` if no key is loaded.
**Side effects:** none.
**invoke name:** `"get_public_key"` → `getPublicKey()`.

---

## Group 2 — Local profile (display name, bio, color, avatar)

All commands in this group read/write `~/.farder/profile.json` (JSON blob) or
`~/.farder/avatar.png`. None contact a server.

---

### `set_display_name(name) -> Result<(), String>` / `get_display_name() -> Option<String>`

**What it does:** persists / reads the `display_name` field in `profile.json`.
**invoke names:** `"set_display_name"` / `"get_display_name"`.

---

### `set_bio(state, bio)` / `get_bio()`, `set_profile_color(state, color)` / `get_profile_color()`

**What they do:** keep what I say about myself (up to 1000 characters) and the colour of my profile card (`"#rrggbb"`) in `profile.json` (`bio`, `banner_color`, `about_at`: when), and send both, signed, to every server I am in (`profile_sync::sync_about`, [`profile-sync.md`](profile-sync.md)). Reading is local.
**invoke names:** `"set_bio"` / `"get_bio"`, `"set_profile_color"` / `"get_profile_color"`.

---

### `set_pronouns(state, pronouns)` / `get_pronouns()`, `set_banner(state, file_path) -> Result<Option<String>, String>` / `get_banner()`

**What they do:** the same for the pronouns (up to 40 characters, `profile.json`) and the picture on top of the card (`banner.jpg`). `set_banner` makes it from any picture file (`profile_sync::as_banner`), or takes it away when `file_path` is null; both commands answer with a data address.
**invoke names:** `"set_pronouns"` / `"get_pronouns"`, `"set_banner"` / `"get_banner"`.

---

### `get_about(state, server_id, public_key) -> Result<AboutView, String>`

**What it does:** what a member says about themselves: `{ text, colour, pronouns, banner, writing_since }`, only if they signed it; all empty from a server before protocol 20. `writing_since` is the time of the first private message between them and me there.
**Side effects:** sends `ServerRequest::GetAbout`.
**invoke name:** `"get_about"` → `getAbout(serverId, publicKey)`.

---

### `get_deleted_channels(state, server_id) -> Result<Vec<DeletedChannel>, String>` / `settle_deleted_channel(state, server_id, channel_id, erase) -> Result<(), String>`

**What they do:** the deleted channels that can still come back (empty from a server before protocol 20), and bringing one back or, with `erase`, having it erased now ([server-safety.md](server-safety.md)).
**Side effects:** send `GetDeletedChannels`, `RestoreChannel` or `EraseChannel`.
**invoke names:** `"get_deleted_channels"` → `getDeletedChannels(serverId)`; `"settle_deleted_channel"` → `settleDeletedChannel(serverId, channelId, erase)`.

---

### `set_avatar(file_path) -> Result<String, String>` / `get_avatar() -> Option<String>`

**What it does:** `set_avatar` reads an image from `file_path`, validates it
(magic-byte sniff: PNG/JPEG/GIF/WebP only; max 2 MB via `profile_sync::validate_avatar_bytes`),
writes it to `~/.farder/avatar.png`, then spawns a background task that calls
`push_profile_everywhere` to push the updated profile to every connected server.
Returns a magic-sniffed data URL. `get_avatar` reads the stored file and returns
a data URL, or `null` if none exists.
**Returns (`set_avatar`):** `"data:<mime>;base64,<b64>"` — MIME type inferred
from magic bytes (PNG/JPEG/GIF/WebP; falls back to `application/octet-stream`).
**Side effects:** disk write to `~/.farder/avatar.png`; spawns a tokio task that
calls `push_profile_everywhere` (network I/O to every connected server).
**invoke names:** `"set_avatar"` / `"get_avatar"`.

---

### `set_server_avatar(server_id, file_path) -> Result<String, String>` / `get_server_avatar(server_id) -> Option<String>`

**What it does:** stores / retrieves a per-server icon in
`~/.farder/server_avatars/<safe_name>.png`, where `safe_name` replaces `:`, `.`,
and `/` with `_` to produce a safe filename.
**Returns (`set_server_avatar`):** `"data:image/png;base64,<b64>"`.
**invoke names:** `"set_server_avatar"` / `"get_server_avatar"`.

---

## Group 2b — Profile sync (status, per-server avatar override, member profile fetch)

These commands are part of the profile-sync feature. They interact with
`profile_sync.rs`, which builds signed profiles and pushes them to servers.

---

### `get_profile_status() -> Option<String>`

**What it does:** reads the `"status"` field from `~/.farder/profile.json` and
returns it, or `null` if unset.
**Side effects:** none (read-only disk access).
**invoke name:** `"get_profile_status"` → `getProfileStatus()`.

---

### `set_profile_status(status) -> Result<(), String>`

**What it does:** writes `status` (trimmed; `null` or empty string clears it) to
the `"status"` field in `~/.farder/profile.json`, then spawns a background task
that calls `push_profile_everywhere` to propagate the change to every connected
server.
**Parameters:** `status` — optional string, max 128 characters (after trimming).
**Returns:** `Ok(())` on success; errors if the string exceeds 128 chars or the
file write fails.
**Side effects:** disk write to `~/.farder/profile.json`; spawns a tokio task
for `push_profile_everywhere` (network I/O).
**invoke name:** `"set_profile_status"` → `setProfileStatus(status)`.

---

### `set_server_avatar_override(server_id, file_path) -> Result<String, String>`

**What it does:** reads the image at `file_path`, validates it (PNG/JPEG/GIF/WebP
by magic bytes, max 2 MB), writes it to
`~/.farder/profile_overrides/<safe_server_id>.img`, then synchronously calls
`push_profile` to push the updated profile to that server. The per-server
override takes precedence over the global avatar for that server only.
**Parameters:** `server_id` — server address string; `file_path` — local image path.
**Returns:** magic-sniffed data URL of the saved image; errors if validation
fails or the server sync fails (override is still saved locally in the latter
case — the error message says so).
**Side effects:** disk write to `profile_overrides/`; synchronous
`push_profile` call (network I/O).
**invoke name:** `"set_server_avatar_override"` → `setServerAvatarOverride(serverId, filePath)`.

---

### `clear_server_avatar_override(server_id) -> Result<(), String>`

**What it does:** deletes `~/.farder/profile_overrides/<safe_server_id>.img`
(no-op if absent) and calls `push_profile` to push the profile without an
override (i.e. the global avatar or no avatar) to that server.
**Side effects:** disk delete; synchronous `push_profile` (network I/O).
**invoke name:** `"clear_server_avatar_override"` → `clearServerAvatarOverride(serverId)`.

---

### `get_server_avatar_override(server_id) -> Option<String>`

**What it does:** reads `~/.farder/profile_overrides/<safe_server_id>.img` and
returns a magic-sniffed data URL, or `null` if no override is set.
**Side effects:** none (read-only disk access).
**invoke name:** `"get_server_avatar_override"` → `getServerAvatarOverride(serverId)`.

---

### `get_member_profile(server_id, public_key, profile_hash) -> Result<Option<MemberProfileView>, String>`

**What it does:** resolves a member's profile by its hash. Checks the on-disk
cache (`~/.farder/profile_cache/<hash>`) first; on a hit it re-verifies the
signature and public-key binding before returning (corrupt or wrong-key entries
are deleted and re-fetched). On a miss, sends
`ServerRequest::GetMemberProfile { member_key }` to the server, then verifies
the returned blob (signature, key match, hash match) before writing it to the
cache and returning.
**Parameters:**
- `server_id` — server to query if the cache misses.
- `public_key` — the member's public key string (`"vk_<hex>"`).
- `profile_hash` — 64-char lowercase hex SHA-256 hash; `null` returns `null`
  immediately.
**Returns:** `{ avatar_data_url: string | null, status: string | null }` or
`null` if the server has no profile for that member. Errors on signature or hash
mismatch.
**Side effects:** may write to `~/.farder/profile_cache/` (on network fetch) or
delete a corrupt entry; sends one `GetMemberProfile` request (network I/O) on
cache miss.
**Connects to:** `farder_crypto::profile::SignedProfile::from_bytes` + `verify()`;
the in-process JS cache in `useMemberProfile.ts` (module-level `Map`) which
deduplicates concurrent requests for the same hash.
**invoke name:** `"get_member_profile"` → `getMemberProfile(serverId, publicKey, profileHash)`.

---

## Group 3 — Server connection

Commands that establish, query, and tear down connections to Farder servers.

---

### `connect_server(app, state, address, invite_code, setup_token) -> Result<ConnectResult, String>`

**What it does:** establishes a QUIC connection to `address`, authenticates
with the stored keypair (optionally with `invite_code` or `setup_token`),
spawns the event-reader loop and the media-datagram loop, inserts the
`ServerConnection` into `AppState::servers`, and sends `ServerRequest::GetServerInfo`
to get initial channel/category/role data. A connection to the same server that was there before is closed
(`ServerConnection::end`): a server serves every connection of a person, so two of them would make this app count everything twice.
**Parameters:**
- `address` — `"<ip>:<port>"` string, parsed to `SocketAddr`.
- `invite_code` — required when joining for the first time; `null` if already a member.
- `setup_token` — first-run claim token used to become owner of a fresh server.

**Returns:** `ConnectResult { server_name, member_count, channels, categories, roles, owner_public_key }`.
**Side effects:** registers `ServerConnection` in `AppState::servers`; spawns two
`tokio` tasks (event reader + datagram loop); saves address to `settings.json`
(`address` key) and to `servers.json`; starts event relay to the webview via
`bridge::spawn_event_reader`.
**ServerRequest sent:** `GetServerInfo`.
**invoke name:** `"connect_server"` → `connectServer()`.

---

### `disconnect_server(state, server_id) -> Result<(), String>`

**What it does:** removes the `ServerConnection` from `AppState::servers`,
ends it (`ServerConnection::end`: stops the event reader, closes the connection, lets open requests fail now), and removes the entry from `servers.json`.
**Side effects:** closes the connection; mutates `servers.json`.
**invoke name:** `"disconnect_server"` → `disconnectServer()`.

---

### `list_servers(state) -> Vec<ServerEntry>`

**What it does:** returns all currently connected servers (live in-memory map,
not the disk list).
**Returns:** `[{ id: string, name: string }]`.
**invoke name:** `"list_servers"` → `listServers()`.

---

### `get_saved_servers() -> Vec<ServerEntry>`

**What it does:** reads `servers.json` from disk and returns the persisted list.
**invoke name:** `"get_saved_servers"` → `getSavedServers()`.

---

### `get_server_info(state, server_id) -> Result<ConnectResult, String>`

**What it does:** re-fetches server metadata for an already-connected server.
**ServerRequest sent:** `GetServerInfo`.
**invoke name:** `"get_server_info"` → `getServerInfo()`.

---

### `save_last_server(address) -> Result<(), String>` / `get_last_server() -> Option<String>`

**What it does:** persists / reads the `"address"` key in `settings.json`, used
to pre-fill the connect dialog on next launch. `connect_server` calls
`save_last_server` automatically.
**invoke names:** `"save_last_server"` (no TS wrapper — called internally) /
`"get_last_server"` → `getLastServer()`.

---

## Group 4 — Channels and categories

Admin commands that create, update, delete, and reorder channels and categories.
All send a `ServerRequest` and expect `ServerResponse::Ok` or an error.

---

### `create_channel(state, server_id, name, channel_type, category_id) -> Result<(), String>`

**What it does:** creates a new channel of type `"Text"`, `"Announcement"`, or
`"Voice"`. Unknown types default to `Text`.
**Parameters:** `channel_type` — one of `"Text"`, `"Announcement"`, `"Voice"`.
**ServerRequest:** `CreateChannel { name, channel_type, category_id, position: None }`.
**invoke name:** `"create_channel"` → `createChannel()`.

---

### `create_e2ee_channel(state, server_id, log_server_id, name) -> Result<CreateE2eeChannelResult, String>`

**What it does:** the owner-side create + bootstrap for an encrypted channel.
Submits `ChannelCreated { class: E2ee }` as a LOG event (never
`ServerRequest::CreateChannel`), mints the on-disk MLS store + one-member group,
publishes the owner's KeyPackage, then bootstraps the owner's own leaf so the
channel is addable. This rung the server only accepts `kind == "text"` with no
parent, so the command hardcodes those and the create form disables the type +
category selects when "Encrypted" is checked.
**Parameters:** `server_id` — the connection key (address) that routes the
request; `log_server_id` — the genesis hash that stamps the events and keys the
per-(server, device) chain.
**Returns:** `CreateE2eeChannelResult { channel_id: u64, class: String, event_hash: String }`.
**Side effects:** advances + persists the device chain (`device_state.json`)
after each accepted event (mirrors `submit_event`); persists a per-channel MLS
resume record at `servers/<log_server_id>/mls/<channel_id>.mls_state.json`
(`{ generation, epoch, store_instance_hash, confirmed }`) for T9/T10.
**invoke name:** `"create_e2ee_channel"` → `createE2eeChannel()` in
`client/src/lib/tauri-bridge.ts`.

---

### `add_members_to_e2ee_channel(state, server_id, log_server_id, channel_id) -> Result<AddMembersResult, String>`

**What it does:** adds every current server member's device to an E2EE channel's
MLS group (the steward side of the membership bridge). Lists members via
`GetMembers`, excludes the owner, enumerates each member's devices from their
`DeviceAuthorized` events, then per `(identity, device)` calls the crate's
`fetch_key_packages` → `decode_key_package` (fails closed on non-farder
credentials) → `add_member`, which submits the `MlsCommit` + `MlsWelcome`.
Also invoked automatically at the end of `create_e2ee_channel`.
**Parameters:** `server_id` — the connection key (address); `log_server_id` —
the genesis hash keying the device chain; `channel_id` — the E2EE channel id.
**Returns:** `AddMembersResult { added: [{ identity, device, epoch }], skipped:
[{ identity, device, reason }], catch_up_needed }`. A member with no key package (or a
non-farder one) is skipped, not an error. Adds are staged and applied only once the
server accepts them, so a refused add (`CommitRefused`, usually another commit won the
epoch) changes nothing: the pass stops there with `catch_up_needed: true`, and the
frontend's `addMembersWithCatchUp` applies the winning commit
(`process_mls_control_events`) and runs the add once more. It never loops. If an add's
ANSWER is lost (`E2eeError::AddAnswerLost`), the add stays staged, the Welcome is saved to
`servers/<log_server_id>/mls/<channel_id>.pending_welcome.json` (`mls_state::PendingAddWelcome`),
the member is reported skipped with `catch_up_needed: true`, and the pass stops. The next
`process_mls_control_events` (or sealed send) settles the commit from the log
(`settle_leftover_refresh`): accepted -> the saved Welcome is submitted once
(`submit_unsent_welcome`, which refuses unless the log's commit is ours and declares that
member) and the file deleted; lost the epoch / never arrived -> deleted unsent.
**Side effects:** advances + persists the device chain and
`servers/<log_server_id>/mls/<channel_id>.mls_state.json` after each accepted
commit (updating the record, never rebuilding it).
**invoke name:** `"add_members_to_e2ee_channel"` →
`addMembersToE2eeChannel()` in `client/src/lib/tauri-bridge.ts`.

---

### `publish_own_key_package(state, server_id, log_server_id, channel_id) -> Result<PublishOwnKeyPackageResult, String>`

**What it does:** publishes THIS device's KeyPackage for an E2EE channel so a
steward can add it to the group. Creates (or resumes) the joiner MLS store,
publishes via the crate's `publish_key_package`, and records a
`confirmed: false` resume point. A member calls this when it opens an E2EE
channel it is not yet a confirmed member of (T9/T10 wire the trigger).
**Parameters:** as `add_members_to_e2ee_channel`.
**Returns:** `PublishOwnKeyPackageResult { channel_id, event_hash, skipped }`. `skipped: true` (and an
empty `event_hash`) when this device is already a confirmed member or the channel is poisoned: the
command refuses to publish over that state, checked under the device-chain lock (2026-11-26; callers
include the steward and the new-channel early publish in `useServerEvents.ts`, and a Welcome can land
between their `process` and this call).
**Side effects:** advances + persists the device chain; persists
`servers/<log_server_id>/mls/<channel_id>.mls_state.json` with
`{ generation: 0, epoch: 0, store_instance_hash, confirmed: false }`.
**invoke name:** `"publish_own_key_package"` → `publishOwnKeyPackage()` in
`client/src/lib/tauri-bridge.ts`.

---

### `process_mls_control_events(state, server_id, log_server_id, channel_id) -> Result<ProcessMlsControlEventsResult, String>`

**What it does:** the receive-side steward (T9). Advances one E2EE channel's MLS
group to the server's current control-plane state: resumes the on-disk store +
group (`resume_store` + `MlsChannelGroup::load`), fetches outstanding
`MlsCommit`/`MlsWelcome`/`MlsLeafConfirmed`/`MlsGroupReset` events from the
cursor recorded in `mls_state.json` via `fetch_mls_control_exhaustive`, applies
each `MlsCommit` **in order** through the crate's two receive-side gates
(Gate 1 `process_commit_checked`, Gate 2 leaf-binding via `build_cert_resolver`
over `fetch_device_certs`), and on a `MlsWelcome` addressed to this device runs
`join_channel` + `confirm_leaf` so the member becomes a confirmed leaf ("waiting
for keys" → confirmed, enabling T10's send). Persists the advanced
epoch/generation/cursor after each accepted step. A
`LeafBindingFailure` is terminal (4a finding F4): the impostor leaf is already
merged and cannot be rolled back, so the group is POISONED — the command
persists a `poisoned` flag and returns `outcome: "equivocation"`, never
retrying or continuing.
**Parameters:** `server_id` — the connection key (address); `log_server_id` —
the genesis hash keying the device chain; `channel_id` — the E2EE channel id.
**Returns:** `ProcessMlsControlEventsResult { channel_id, outcome, reason,
processed, epoch, generation, confirmed, cursor, leaves_gained, leaves_lost }`.
`leaves_gained` / `leaves_lost` (sub-5b K5) are the `(identity, device)` pairs
whose read access changed during this run, diffed from the group's **actual**
leaf view before and after — the fact the in-channel transparency notice is made
of. Never derived from a commit's declared adds: a notice built from declared
data is a notice an attacker writes. `outcome` is `"advanced"`
(normal, possibly zero steps) or `"equivocation"` (poisoned; `reason` set).
**Side effects:** persists `servers/<log_server_id>/mls/<channel_id>.mls_state.json`
(`generation`, `epoch`, `confirmed`, `cursor`, `poisoned`); on a confirmed
Welcome also advances + persists the device chain (`device_state.json`).
**Trigger:** invoked on channel open (draining the queue) and on each incoming
`server:mls_control_event` — see `client/src/hooks/useMlsSteward.ts` and
`client/src/hooks/useServerEvents.ts`.
**invoke name:** `"process_mls_control_events"` → `processMlsControlEvents()` in
`client/src/lib/tauri-bridge.ts`.

---

### `upload_sealed_url(state, server_id, channel_id, url) -> Result<SealedUploadOutcome, String>`

**What it does:** Fetches the picture behind a link on this computer (http/https, at most 25 MB, only PNG, JPEG, GIF, WebP), locks it and
uploads it like `upload_sealed_file`. For private conversations, whose links the server must not see.
**invoke name:** `"upload_sealed_url"` → `uploadSealedUrl()`.

---

### `forward_file(state, from_server, file_id, key, to_server, to_channel, seal) -> Result<ForwardedFile, String>`

**What it does:** fetches an attachment and uploads it for another conversation, also on another server (`forwarding.md`). `key`
(`keyHex`, `fileName`, `mimeType`): it comes out of an encrypted channel and passes the same checks as when it is opened. `seal`: it
goes into one. It stays in memory; nothing is saved on this computer.
**invoke name:** `"forward_file"` → `forwardFile()`.

---

### `send_sealed_message(state, server_id, log_server_id, channel_id, content, reply_to, attachments) -> Result<SendSealedMessageResult, String>`

**What it does:** seals + submits one E2EE channel message (T10). Runs under
`run_e2ee` (spawn_blocking + nested runtime) because the vertical holds
`&FarderMlsStore` across awaits. Resumes the on-disk store + group, refuses a
poisoned group (F4), then calls the crate's proven `send_sealed` (build the
`MessageEnvelope` — carrying any attachments' keys, real names and real MIMEs
INSIDE the ciphertext — enforce the client-side caps, seal against the current
epoch, submit `MessagePostedE2ee` with the caps describing the uploaded
ciphertext). On a bare
`"stale-epoch"` rejection it runs the crate's bounded `send_sealed_resync`
(fetch winning commits → apply through the two gates with a roster-built
`VerifiedCertResolver` → re-seal → resubmit) and persists the advanced
control-plane cursor. Never hand-rolls an MLS path.
**Parameters:** `server_id` — the connection key (address) that routes the
request; `log_server_id` — the genesis hash that stamps the events and keys the
device chain; `channel_id` — the E2EE channel id; `content` — the message text;
`reply_to` — an optional event-hash ref (`null` for a top-level post; legacy
numeric replies are not mapped yet); `attachments` — zero or more
`SealedAttachmentInput { content_hash, size, key_hex, file_name, mime_type }`
exactly as `upload_sealed_file` returned them (omit or pass `[]` for text-only).
The cap's uploader is filled in from this identity rather than taken from the
caller: the server validates a cap against the blob's `uploaded_by`, so any other
value could only build an event that never materializes an attachment. A key that
is not 32 bytes of hex is refused rather than resized — a wrong-length key would
seal a message whose file nobody, including the sender, could ever open.
**Empty `content` is allowed only when there is an attachment** (a voice message
is exactly that case).
**Returns:** `SendSealedMessageResult { event_hash, epoch }`.
**Side effects:** advances + persists the device chain (`device_state.json`) on
acceptance; on resync persists the advanced epoch/cursor to
`servers/<log_server_id>/mls/<channel_id>.mls_state.json`.
**invoke name:** `"send_sealed_message"` → `sendSealedMessage()` in
`client/src/lib/tauri-bridge.ts`.

---

### `decrypt_sealed_message(state, server_id, log_server_id, channel_id, ciphertext) -> Result<DecryptSealedMessageResult, String>`

**What it does:** opens ONE sealed ciphertext (T10). Resumes the on-disk store +
group and calls the crate's `receive_sealed` **exactly once**; the ciphertext is
taken by value and the returned `SealedOutcome` carries the bytes in neither
variant, so a re-open is structurally impossible (the ratchet is consumed on
open — 4a). Returns a tag-discriminated `DecryptSealedMessageResult`: either
`{ kind: "decrypted", envelope: MessageEnvelope }`,
`{ kind: "undecryptable", reason: String }` or `{ kind: "not_ready", reason: String }`.
A missing store / poisoned group surface as `undecryptable`, never a command error, so the
frontend renders a fail-closed state rather than garbage. **No local group YET** (this device's
Welcome not processed) is `not_ready`: nothing was opened and no key consumed, so
`useSealedDecrypt` does not cache it and opens the row again when the channel's `mlsStates`
entry changes (2026-11-26: seen live, the first message after a member was added arrived a
moment before that member's Welcome and used to show "couldn't decrypt" forever). Deliberately NOT
`run_e2ee`: decryption is a local, read-only open that needs only the device
subkey + on-disk store (not device authorization). **Since sub-7a H1 it DOES
require the identity to be unlocked**, because the device subkey is now wrapped
at rest under an identity-derived key; a locked identity returns
`{ kind: "undecryptable", reason: "identity is locked" }` rather than an error,
matching how this command reports every other local failure. Reading sealed
history while the app was locked was a hole in the property the PIN exists to
provide. It
still holds `device_chain_lock` so the synchronous open cannot race a concurrent
send/steward write to the same sqlite store.
**Parameters:** `server_id` — the connection key (diagnostics only; the store is
keyed by `log_server_id`); `log_server_id` — the genesis hash keying the
per-channel store; `channel_id` — the E2EE channel id; `ciphertext` — the sealed
bytes (the row's `sealed` field).
**Returns:** `DecryptSealedMessageResult` (see above).
**Side effects:** consumes that generation's decryption key (forward secrecy) —
irreversible. Decrypted content is returned to the caller and held in frontend
memory only (D4), never persisted to disk in 4b.
**invoke name:** `"decrypt_sealed_message"` → `decryptSealedMessage()` in
`client/src/lib/tauri-bridge.ts`.

---

### `create_category(state, server_id, name) -> Result<(), String>`

**ServerRequest:** `CreateCategory { name, position: None }`.
**invoke name:** `"create_category"` → `createCategory()`.

---

### `delete_channel(state, server_id, channel_id) -> Result<(), String>`

**ServerRequest:** `DeleteChannel { channel_id }`.
**invoke name:** `"delete_channel"` → `deleteChannel()`.

---

### `delete_category(state, server_id, category_id) -> Result<(), String>`

**ServerRequest:** `DeleteCategory { category_id }`.
**invoke name:** `"delete_category"` → `deleteCategory()`.

---

### `update_channel(state, server_id, channel_id, name, topic, nsfw, slow_mode_secs, category_id, set_category, position) -> Result<(), String>`

**What it does:** updates any combination of channel fields. Category
membership uses a two-flag encoding to distinguish "don't change category"
from "explicitly uncategorize":

- `set_category=true` + `category_id=Some(x)` → move to category `x`.
- `set_category=true` + `category_id=None` → remove from any category.
- `set_category=false` (or absent) → leave category unchanged.

The TypeScript wrapper (`updateChannel`) handles this automatically by setting
`setCategory = opts.categoryId !== undefined`.
**ServerRequest:** `UpdateChannel { ... }` (note: `retention_secs` is always `None`).
**invoke name:** `"update_channel"` → `updateChannel()`.

---

### `update_category(state, server_id, category_id, name, position) -> Result<(), String>`

**ServerRequest:** `UpdateCategory { category_id, name, position }`.
**invoke name:** `"update_category"` → `updateCategory()`.

---

### `set_message_hidden(state, server_id, message_id, hidden) -> Result<(), String>` / `list_hidden_messages(state, server_id) -> Result<Vec<HiddenMessage>, String>`

Take a message out of sight or put it back, and what moderators hid (`{ message, hidden_by, hidden_at }`); `server-safety.md`. An older server
answers with an error.
**invoke names:** `"set_message_hidden"` → `setMessageHidden()` (`lib/deleteMessage.ts`, `Message.tsx`, `ReportsTab.tsx`), `"list_hidden_messages"` →
`listHiddenMessages()` (`HiddenMessages.tsx`).

### `get_word_filter(state, server_id) -> Result<WordFilter, String>` / `set_word_filter(state, server_id, filter)`

What members of this server may not write: `{ words, links, invites }` (`server-safety.md`). `set_word_filter` replaces all of it and answers with
how it was stored (trimmed, no doubles). Needs MANAGE_SERVER; an older server answers with an error.
**invoke names:** `"get_word_filter"` → `getWordFilter()`, `"set_word_filter"` → `setWordFilter()`. Used by `WordFilterTab.tsx`.

### `get_helpers(state, server_id) -> Result<Helpers, String>` / `set_helper(state, server_id, change)`

What the server does by itself (`helpers.md`). `set_helper` changes one of them (`{ Welcome: { channel, text, private_text, goodbye, roles } }`) and answers
with all, as they are stored. Needs MANAGE_SERVER; an older server answers with an error.
**invoke names:** `"get_helpers"` → `getHelpers()`, `"set_helper"` → `setHelper()`. Used by `HelpersTab.tsx`.

### `get_statistics(state, server_id, days: u32, ahead: i32) -> Result<Statistics, String>`

How busy the server was in the last `days` days (`statistics.md`). `ahead`: minutes by which this PC's clock is before UTC. Needs MANAGE_SERVER and protocol 25.
`getStatistics` (fills in `ahead`). Used by `StatisticsTab.tsx`.

### `get_levels(state, server_id, about: Option<String>) -> Result<Levels, String>` / `hide_my_level(state, server_id, hidden) -> Result<(), String>`

The list of levels (`levels.md`): the first hundred, the place of `about` (`"vk_..."`; none: oneself), and whether we asked not to be counted. A server before
protocol 24 answers as if levels were off. `getLevels`, `hideMyLevel`. Used by `LevelsDialog.tsx` and `UserProfilePopup.tsx`.

### `get_check(state, server_id) -> Result<{ needed, text, question }, String>` / `pass_check(state, server_id, answer)`

**What they do:** what I have to do on this server before I can write, and my answer ([server-safety.md](server-safety.md)). `needed` is false when there is nothing to do, also on a server before protocol 28. A wrong answer is an error.
**Side effects:** send `GetCheck` / `PassCheck`.
**invoke names:** `"get_check"` → `getCheck()`, `"pass_check"` → `passCheck()`. Used by `NewcomerCheck.tsx`.

---

### `get_join_questions(state, server_id) -> Result<{ text, questions, answered }, String>` / `answer_join_questions(state, server_id, answers)`

For somebody whose joining waits for approval: what the server asks, and our answers (one for each question).
**invoke names:** `"get_join_questions"` → `getJoinQuestions()`, `"answer_join_questions"` → `answerJoinQuestions()`. Used by `JoinQuestions.tsx`.

### `get_join_answers(state, server_id) -> Result<Vec<JoinAnswer>, String>`

What the people who wait have answered. Needs KICK_MEMBERS.
**invoke name:** `"get_join_answers"` → `getJoinAnswers()`. Used by `PendingApprovals.tsx`.

### `get_card(state, server_id, card_id) -> Result<CardAnswer, String>` / `press_card(state, server_id, card_id, button, answers)`

A message of the server with buttons, and pressing one. `CardAnswer`: `{ card, mine, said, go_to }`, where `mine` are the buttons that are on for us.
**invoke names:** `"get_card"` → `getCard()`, `"press_card"` → `pressCard()`. Used by `CardWidget.tsx`.

### `post_card(state, server_id, channel_id, card, card_id) -> Result<CardAnswer, String>`

Posts a card with buttons (`{ Roles: ... }`, `{ Suggestions: ... }` or `{ Tickets: ... }`), or changes the menu of roles with `card_id`.
**invoke name:** `"post_card"` → `postCard()`. Used by `CardForm.tsx`.

### `make_plan(state, server_id, channel_id, what, every, times)` / `list_plans(state, server_id)` / `stop_plan(state, server_id, id)` `-> Result<Vec<PlanInfo>, String>`

What the server does again and again: a private reminder, a message in a channel, an event. All three answer with what repeats now.
**invoke names:** `"make_plan"`, `"list_plans"`, `"stop_plan"` → `makePlan()`, `listPlans()`, `stopPlan()`. Used by `RepeatingPosts.tsx`, `PlanList.tsx`,
`EventBuilderModal.tsx`, `ReminderBuilderModal.tsx`, `EventWidget.tsx`, `MyReminders.tsx`.

### `get_setup(state, server_id) -> Result<String, String>` / `save_setup(state, server_id) -> Result<bool, String>` / `add_setup(state, server_id, setup, everybody, look) -> Result<AddedSetup, String>`

A server's roles, channels and rights as text, for its owner (`server-setup.md`): read, written into a file the person picks (`false`: they did not), and added to
another server. `look`: only say what would be added.
**invoke names:** `"get_setup"`, `"save_setup"`, `"add_setup"` → `getSetup()`, `saveSetup()`, `addSetup()`. Used by `ServerSetup.tsx`.

### `list_forums(state, server_id) -> Result<Vec<u64>, String>` / `create_forum(state, server_id, name, category_id)` / `set_forum(state, server_id, channel_id, on)`

Which channels are forums (`forums.md`; none on a server older than protocol 15), a new one, and switching a text channel to and fro. The last two need MANAGE_CHANNEL.
**invoke names:** `"list_forums"`, `"create_forum"`, `"set_forum"` → `listForums()`, `createForum()`, `setForum()`. Used by `useForums.ts`, `ServerSettingsDialog.tsx`, `ChannelSettingsDialog.tsx`.

### `list_posts(state, server_id, channel_id, newest, skip, limit, label) -> Result<Vec<PostInfo>, String>` / `set_post_closed(state, server_id, thread_id, closed)`

The posts of a forum, at most 50 at a time, and ending one or opening it again.
**invoke names:** `"list_posts"`, `"set_post_closed"` → `listPosts()`, `setPostClosed()`. Used by `ForumView.tsx`, `ThreadPanel.tsx`.

### `get_forum(state, server_id, channel_id)` / `change_forum(state, server_id, channel_id, forum)` `-> Result<ForumInfo, String>`

The labels of a forum and whether only moderators start posts. Empty on a server older than protocol 20. Changing needs EDIT_CHANNELS.
**invoke names:** `"get_forum"`, `"change_forum"` → `getForum()`, `changeForum()`. Used by `ForumView.tsx`, `PostLabels.tsx`.

### `get_post(state, server_id, thread_id) -> Result<Option<PostInfo>, String>` / `label_post(state, server_id, message_id, labels)` / `follow_post(state, server_id, thread_id, on)`

One post as the list shows it, its labels, and hearing of new answers.
**invoke names:** `"get_post"`, `"label_post"`, `"follow_post"` → `getPost()`, `labelPost()`, `followPost()`. Used by `PostLabels.tsx`, `ForumView.tsx`.

### `list_rules(state, server_id)` / `save_rule(state, server_id, id, rule)` / `switch_rule(state, server_id, id, on)` / `remove_rule(state, server_id, id)` `-> Result<Vec<RuleInfo>, String>`
The rules of a server, when this happens, do that (`rules.md`). `id: None` makes a new one. All answer with how they are now; an error is the server's reason in words. Refused for a server older than protocol 17.

**invoke names:** `"list_rules"`, `"save_rule"`, `"switch_rule"`, `"remove_rule"` → `listRules()`, `saveRule()`, `switchRule()`, `removeRule()`. Used by `Rules.tsx`.

### `list_follows(state, server_id)` / `add_follow(state, server_id, follow)` / `remove_follow(state, server_id, id)` / `set_twitch_key(state, server_id, client_id, secret)` `-> Result<Follows, String>`

Alerts for new videos on YouTube and people who go live on Twitch. Each answers with how it is now; the key itself never comes back.
**invoke names:** `"list_follows"`, `"add_follow"`, `"remove_follow"`, `"set_twitch_key"` → `listFollows()`, `addFollow()`, `removeFollow()`, `setTwitchKey()`. Used by `Follows.tsx`.

### `get_message_log(state, server_id, before) -> Result<MessageLogPage, String>` / `get_kept_days(state, server_id) -> Result<u32, String>`

Edited and deleted messages as they were, for moderators; and for how many days this server keeps them, for everybody (0: it does not, or it is too old to).
**invoke names:** `"get_message_log"` → `getMessageLog()`, `"get_kept_days"` → `getKeptDays()`. Used by `MessageLog.tsx`, `PrivacyDataSettings.tsx`, `lib/deleteMessage.ts`.

### `list_tickets(state, server_id) -> Result<Vec<TicketInfo>, String>` / `set_ticket(state, server_id, channel_id, open)`

The tickets we are in, and closing one or opening it again.
**invoke names:** `"list_tickets"` → `listTickets()`, `"set_ticket"` → `setTicket()`. Used by `TicketBar.tsx`.

### `leave_server(state, server_id, log_server_id) -> Result<(), String>`

Stops being a member: signs `MemberRemoved` of ourselves into the server's history, then `LeaveServer`. The owner is refused. Taking the server off the list is
`disconnect_server`, afterwards. A server older than protocol 12 only gets the first part, and goes on listing us.
**invoke name:** `"leave_server"` → `leaveServer()`. Used by `LeaveServer.tsx` (right-click on the server, also for several at once, and Server Settings, General).

### `get_channel_overrides(state, server_id, channel_id) -> Result<Vec<OverrideInfo>, String>`

What each role may or may not do in one channel (`{ role_id, allow, deny }`), as stored. Needs MANAGE_CHANNEL there; an older server
answers with an error. `set_channel_override` replaces a role's whole row, so read this first.
**invoke name:** `"get_channel_overrides"` → `getChannelOverrides()`. Used by `settings/ChannelPermissions.tsx`.

### `set_channel_override(state, server_id, channel_id, role_id, allow, deny) -> Result<(), String>`

**What it does:** sets a per-role permission override on a channel. `allow` and
`deny` are bitmasks.
**ServerRequest:** `SetChannelOverride { channel_id, role_id, allow, deny }`.
**invoke name:** `"set_channel_override"` → `setChannelOverride()`.

---

## Group 5 — Messages

---

### `send_message(state, server_id, channel_id, content, reply_to, attachment_ids) -> Result<SendMessageResult, String>`

**What it does:** posts a chat message to a channel, optionally replying to
`reply_to` (message id) and attaching previously-uploaded file ids.
**Returns:** `{ id: u64, timestamp: u64 }`.
**ServerRequest:** `SendMessage { channel_id, content, reply_to, attachment_ids }`.
**invoke name:** `"send_message"` → `sendMessage()`.

---

### `fetch_history(state, server_id, channel_id, before_id, limit) -> Result<Vec<MessageInfo>, String>`

**What it does:** returns up to `limit` (default 50) messages from `channel_id`
older than `before_id` (cursor-based pagination).
**ServerRequest:** `FetchHistory { channel_id, before_id, limit }`.
**invoke name:** `"fetch_history"` → `fetchHistory()`.

---

### `subscribe_channels(state, server_id, channel_ids) -> Result<(), String>`

**What it does:** tells the server to begin pushing events for the listed
channels to this connection. Must be called before events like `NewMessage`
are received for those channels.
**ServerRequest:** `Subscribe { channel_ids }`.
**invoke name:** `"subscribe_channels"` → `subscribeChannels()`.

---

### `edit_message(state, server_id, message_id, new_content) -> Result<(), String>`

**ServerRequest:** `EditMessage { message_id, new_content }`.
**invoke name:** `"edit_message"` → `editMessage()`.

---

### `delete_message(state, server_id, message_id) -> Result<(), String>`

**ServerRequest:** `DeleteMessage { message_id }`.
**invoke name:** `"delete_message"` → `deleteMessage()`.

---

### `search_messages(state, server_id, query, channel_id, limit, filter) -> Result<Vec<MessageInfo>, String>`

**What it does:** full-text search across message history. Optionally scoped to
a single channel; default limit 20.
`filter` (`{ author, since, until, files }`, seconds) also asks who wrote it, when, and whether there is a file; the words
may then be empty. Fails on a server older than protocol 11.
**ServerRequest:** `Search { query, channel_id, limit }`, or `SearchFor` with a filter.
**invoke name:** `"search_messages"` → `searchMessages()`.

---

### `send_typing(state, server_id, channel_id) -> Result<(), String>`

**What it does:** fires a `Typing` notification to all channel subscribers.
Fire-and-forget — errors are discarded so a missed typing indicator never
blocks the caller.
**ServerRequest:** `Typing { channel_id }`.
**invoke name:** `"send_typing"` → `sendTyping()`.

---

## Group 6 — Members and moderation

Public-key parameters accept either `"vk_<hex>"` or bare hex; the internal
`parse_public_key` helper strips the `"vk_"` prefix.

---

### `get_members(state, server_id) -> Result<Vec<MemberInfo>, String>`

**ServerRequest:** `GetMembers`.
**invoke name:** `"get_members"` → `getMembers()`.

---

### `kick_member(state, server_id, member_key, log_server_id) -> Result<(), String>`

**ServerRequest:** `KickMember { member_key }`. On success, if `log_server_id` is `Some`, also emits a signed `MemberRemoved { member }` event to the mesh event log via `moderate_member` (requires the caller hold the `"kick"` capability on the log server).
**invoke name:** `"kick_member"` → `kickMember()`.

---

### `ban_member(state, server_id, member_key, log_server_id, reason) -> Result<(), String>`

**ServerRequest:** `BanMember { member_key, reason }`. On success, if `log_server_id` is `Some`, also emits a signed `MemberBanned { member }` event to the mesh event log via `moderate_member` (requires `"ban"` capability). The log ban gate then blocks the banned identity from future events (prevents rejoin via invite).
**invoke name:** `"ban_member"` → `banMember()`.

---

### `unban_member(state, server_id, member_key, log_server_id) -> Result<(), String>`

**ServerRequest:** `UnbanMember { member_key }`. On success, if `log_server_id` is `Some`, also emits a signed `MemberUnbanned { member }` event to the mesh event log via `moderate_member` (requires `"ban"` capability).
**invoke name:** `"unban_member"` → `unbanMember()`.

---

### `list_banned(state, server_id) -> Result<Vec<BannedMember>, String>`

**ServerRequest:** `ListBanned`.
**invoke name:** `"list_banned"` → `listBanned()`.

---

### `timeout_member(state, server_id, member_key, until_ms, reason) -> Result<(), String>`

**What it does:** temporarily restricts a member until `until_ms` (Unix ms).
**ServerRequest:** `TimeoutMember { member_key, until_ms, reason }`.
**invoke name:** `"timeout_member"` → `timeoutMember()`.

---

### `remove_timeout(state, server_id, member_key) -> Result<(), String>`

**ServerRequest:** `RemoveTimeout { member_key }`.
**invoke name:** `"remove_timeout"` → `removeTimeout()`.

---

### `list_audit_events(state, server_id, before_id, limit) -> Result<Vec<AuditEvent>, String>`

**What it does:** fetches the MODERATION half of the audit log, cursor-paged by
`before_id`. Activity rows (joins, leaves, voice) are excluded — see
`list_activity_events`.
**ServerRequest:** `ListAuditEvents { before_id, limit }`.
**invoke name:** `"list_audit_events"` → `listAuditEvents()`.

---

### `list_activity_events(state, server_id, before_id, limit) -> Result<Vec<AuditEvent>, String>`

**What it does:** fetches the ACTIVITY half of the audit log — `member_joined`,
`session_started`, `session_ended`, `voice_joined`, `voice_left` — newest first,
same cursor contract as `list_audit_events`. MANAGE_SERVER.

A separate list rather than a filter on one list, because the two differ by
orders of magnitude in volume: merged at 50 rows a page, the joins bury every
moderation row within the hour. Activity rows are also the only ones the
retention sweep can delete (`audit::prune_activity`).

**Never includes DM calls.** A server voice channel's name is already
server-visible, but a record of who called whom is a call-detail record; the
server refuses to write one (`voice_activity_is_loggable`).

**ServerRequest:** `ListActivityEvents { before_id, limit }`.
**invoke name:** `"list_activity_events"` → `listActivityEvents()`.

---

### `get_activity_logging(state, server_id) -> Result<ActivityLogSettings, String>`

**What it does:** reads whether activity rows are being written and for how long
they are kept. Returns `{ enabled, retention_days }`. MANAGE_SERVER.
Defaults are ON and 30 days; the window is clamped to 1–730.
**ServerRequest:** `GetActivityLogging`.
**invoke name:** `"get_activity_logging"` → `getActivityLogging()`.

---

### `set_activity_logging(state, server_id, enabled, retention_days) -> Result<(), String>`

**What it does:** turns activity recording on/off and sets the retention window
(server-clamped). MANAGE_SERVER. Turning it off stops new rows but does not
delete existing ones — the sweep does that as they age out.

**Side effect:** writes an `activity_logging_changed` row to the MODERATION log
and broadcasts `AuditEventCreated` to MANAGE_SERVER holders. Deliberate: without
it, "recording was off that week" is a claim with nothing behind it, and a gap
in the activity log is indistinguishable from nobody using the server.

**ServerRequest:** `SetActivityLogging { enabled, retention_days }`.
**invoke name:** `"set_activity_logging"` → `setActivityLogging()`.

---

### `copy_role(state, server_id, role_id) -> Result<(), String>`

**What it does:** makes a second role like this one, called "... (copy)": colour, permissions, and what is set for it in single
channels and categories. Nobody has it yet. Fails on a server older than protocol 11.
**ServerRequest:** `CopyRole { role_id }`.
**invoke name:** `"copy_role"` → `copyRole()`.

---

### `create_role(state, server_id, name, permissions, color) -> Result<(), String>`

**Parameters:** `permissions` — bitmask of allowed permissions; `color` — optional hex string.
**ServerRequest:** `CreateRole { name, permissions, color, position: None }`.
**invoke name:** `"create_role"` → `createRole()`.

---

### `delete_role(state, server_id, role_id) -> Result<(), String>`

**ServerRequest:** `DeleteRole { role_id }`.
**invoke name:** `"delete_role"` → `deleteRole()`.

---

### `update_role(state, server_id, role_id, name, permissions, color, position, hoist) -> Result<(), String>`

**Parameters:** all fields except `role_id` are optional (`Option<T>`); only supplied fields are applied server-side.  `permissions` — bitmask; `color` — optional hex string; `hoist` — whether to display role members separately in the member list.
**ServerRequest:** `UpdateRole { role_id, name, permissions, color, position, hoist }`.
**invoke name:** `"update_role"` → `updateRole()`.

---

### `assign_role(state, server_id, member_key, role_id) -> Result<(), String>`

**ServerRequest:** `AssignRole { member_key, role_id }`.
**invoke name:** `"assign_role"` → `assignRole()`.

---

### `remove_role(state, server_id, member_key, role_id) -> Result<(), String>`

**ServerRequest:** `RemoveRole { member_key, role_id }`.
**invoke name:** `"remove_role"` → `removeRole()`.

---

## Group 7 — Reactions and threads

---

### `add_reaction(state, server_id, message_id, emoji, file_id) -> Result<(), String>`

**What it does:** adds a reaction to a message. `emoji` is a Unicode string for
standard emoji; `file_id` is set for custom (book) emoji.
**ServerRequest:** `AddReaction { message_id, emoji, file_id }`.
**invoke name:** `"add_reaction"` → `addReaction()`.

---

### `remove_reaction(state, server_id, message_id, emoji, file_id) -> Result<(), String>`

**ServerRequest:** `RemoveReaction { message_id, emoji, file_id }`.
**invoke name:** `"remove_reaction"` → `removeReaction()`.

---

### `create_thread(state, server_id, message_id, name) -> Result<(), String>`

**What it does:** creates a thread from an existing message, optionally with
a custom name.
**ServerRequest:** `CreateThread { message_id, name }`.
**invoke name:** `"create_thread"` → `createThread()`.

---

## Group 8 — File transfer

---

### `pick_file() -> Result<Option<String>, String>`

**What it does:** opens a native OS file picker dialog (blocking; runs in
`spawn_blocking`) and returns the selected file path as a string, or `null` if
the user cancels.
**Side effects:** spawns a blocking thread; opens a native OS dialog.
**invoke name:** `"pick_file"` → `pickFile()`.

---

### `upload_file(state, server_id, channel_id, file_path) -> Result<UploadOutcome, String>`

**What it does:** reads the file, computes SHA-256, opens a new QUIC bi-stream
on the existing connection (separate from the main request stream), sends an
`UploadRequest` frame, streams the raw bytes, waits for `UploadResponse::Complete`.
If the server already has this hash it responds with `Complete` immediately
(deduplication).
**Returns:** `UploadOutcome { fileId: u64, contentHash: String, declaredType: String, size: u64 }` (serialized as camelCase JSON). `fileId` is used for legacy `sendMessage` attachment IDs; `contentHash`/`declaredType`/`size` are the cap fields passed in `attachments` when calling `submit_event` for a mesh-mode message.
**Side effects:** opens a new QUIC bi-stream on the live server connection; network I/O.
**Connects to:** `upload_file_internal_with_channel` (shared with `book.rs`'s
internal uploads). Uses its own stream — does NOT use `bridge::send_request`.
**invoke name:** `"upload_file"` → `uploadFile()`.

---

### `keep_picked_file(name, part, more) -> Result<String, String>`

**What it does:** phones only. Writes one piece (base64) of a file somebody chose into the app's own folder; `more`: it belongs behind the piece
before. A first piece deletes the file chosen before (`phone.md`).
**Returns:** the path, for `upload_file` and others that take one.
**invoke name:** `"keep_picked_file"` → `pickOnPhone()` in `client/src/lib/phoneFiles.ts`, behind `pickFile()`.

---

### `download_file(state, server_id, file_id) -> Result<DownloadResult, String>`

**What it does:** sends a `DownloadRequest` on a new QUIC bi-stream and reads
the file data. For images (`mime_type` starts with `"image/"`) returns a base64
data URL in `data_url`. For other types saves to the OS downloads directory and
returns the path in `saved_path`. The name is only ever used as a plain file name
inside that folder, and a file that is there already is kept (`downloads.rs`: the
new one becomes "name (2)"). On a phone: into its Downloads (`phone.md`).
**Returns:** `DownloadResult { data_url, file_name, mime_type, saved_path }`.
**Side effects:** opens a new QUIC bi-stream; may write a file to the OS downloads
directory.
**invoke name:** `"download_file"` → `downloadFile()`.

---

### `get_local_servers(procs) -> Vec<ManagedServer>` / `stop_local_server(procs, port)`

**What they do:** list the `farder-server` processes this client supervises, and
stop one by its port handle. Both were registered with no caller: nothing showed
a hosted server and nothing could stop one short of quitting the app (they ARE
ended on exit: `lib.rs`'s `Exit` handler calls `stop_all`).
**How a server ends:** Farder closes its stdin; the server (`farder-server`'s `shutdown.rs`, switched on by
`FARDER_STOP_WITH_STDIN`) closes every connection, so everybody knows at once, and stops. One that has not stopped after
1.5 s is killed. Because Farder holds the other end of that pipe, the same happens when Farder itself is killed. A server
without Farder does it on Ctrl+C and SIGTERM (`docker stop`).
**Numbers:** each server has its own `port` in this list, also when several start at once (`new_number`): a direct server's real
port, a counter for a relayed one.
**Called by:** the "Hosted Servers" settings section, which confirms before
stopping (members lose their connection) and re-reads the list afterwards.
**Note:** `ManagedServer.relayed` had drifted out of the TypeScript shape; a
relayed server binds no local port, so `port` there is a process handle rather
than an address.
**invoke names:** `"get_local_servers"` → `getLocalServers()`,
`"stop_local_server"` → `stopLocalServer(port)`.

---

### `set_profile_effect(effect)` / `get_profile_effect()`

**What they do:** store and read the bundled profile-effect this identity has
chosen, in `profile.json` beside the display name and banner colour. Setting it sends the profile to every server I am in.
**It is an ID, never an asset** — `"bats"`, not a URL or a blob. The client draws
every effect itself from shapes and keyframes (`ProfileEffect.tsx`), which is
what makes opening someone's profile fetch NOTHING: a profile cannot make your
client download a stranger's file, cannot learn who looked at it by watching for
the request, costs the server no storage, and carries no moderation surface.
**It rides on the SIGNED profile** (`ProfileData.effect`), so it is the member's
own choice — a server can drop it but cannot attach one to somebody.
**Compatibility, measured rather than assumed:** `ProfileData` serializes
compactly, so a profile signed before this field existed is a shorter array. It
decodes here with `effect: None`, and `SignedProfile::verify` retries against the
legacy four-field form so those signatures still check out — without that,
adding this field would have invalidated every profile anyone had ever pushed.
That retry is attempted only when there is no effect, so it cannot smuggle an
unsigned one past the check.
**invoke names:** `"set_profile_effect"` → `setProfileEffect()`,
`"get_profile_effect"` → `getProfileEffect()`.

---

### `report_message(state, server_id, channel_id, message_id, event_hash, reason, evidence)`

**What it does:** files a report with the server's moderators. Any member who can
see the channel may report; the queue behind it is MANAGE_MESSAGES.
**The `evidence` parameter is the point of the feature.** It is the reporter's
OWN decrypted copy of the message. In an encrypted channel the server cannot read
what is being reported, so without it a moderator has only the reporter's
description — and with it, that plaintext now sits in the server's database where
whoever runs it can read it. It is therefore never gathered silently:
`ReportMessageDialog` asks per report, unticked by default, and `null` ("act on
my word") files a perfectly valid report. A moderator can delete a message
content-blind, which is how moderation in an encrypted channel works at all.
**`event_hash`** rides along so the message can be deleted through the log even
after a restart re-derives the row.
**Side effects:** inserts into `message_reports`; broadcasts `ReportCreated` to
MANAGE_MESSAGES holders only — a report is not an announcement.
**invoke name:** `"report_message"` → `reportMessage()`.

---

### `list_reports(state, server_id, before_id, limit)` / `resolve_report(state, server_id, id, outcome)`

**What they do:** read the moderator queue (newest first) and record how a report
was handled. Both MANAGE_MESSAGES, enforced server-side.
**Resolving does not delete.** The row keeps its outcome and who recorded it,
because "we looked and did nothing" is an answer a moderation record has to be
able to show — a queue that empties on dismissal cannot tell that apart from a
report nobody ever read.
**Names are resolved at READ time**, not stored on the report: a moderator should
see who these people are now, not who they were when the button was clicked. A
member who has since left comes back as `null`.
**Called by:** `ReportsTab` in Server Settings, which shows an attached copy only
behind a click — it is a member's decrypted message, not queue furniture.
**invoke names:** `"list_reports"` → `listReports()`, `"resolve_report"` →
`resolveReport()`.

---

### `pin_message(state, server_id, message_id)` / `unpin_message(...)`

**What they do:** pin or unpin a message. MANAGE_MESSAGES, enforced server-side;
the UI hides the action without the permission, but the refusal is the server's.
**Why they are new:** pinning was fully implemented server-side when it shipped —
the permission check, the `messages.pinned` column, the `MessagePinned` /
`MessageUnpinned` broadcasts — and completely unreachable. No command, no bridge
wrapper, no UI, and `bridge.rs` dropped both events on the floor.
**Called by:** the message context menu in `Message.tsx`. The new state arrives
as a broadcast rather than being applied optimistically, so this client and
everyone else learn it the same way.
**invoke names:** `"pin_message"` → `pinMessage()`, `"unpin_message"` → `unpinMessage()`.

---

### `list_blocked(state, server_id) -> Result<Vec<BlockedUserInfo>, String>`

**What it does:** returns who THIS identity has blocked on that server, newest
first. `ServerRequest::ListBlocked` takes no target: the server answers for the
authenticated connection's key, so there is no request shape that asks about
somebody else. A member never learns who blocked them — a block they could
enumerate would be a notification.
**Why it exists:** two places in the UI could block a member (the profile popup
and the member context menu) and nothing could list or undo it. `unblock_user`
had shipped with no caller at all.
**Returns:** `BlockedUserInfo { public_key, display_name, blocked_at }` per entry.
`display_name` is `null` once that member has left — the block outlives the
membership, or it would become invisible and unrevocable the moment they walked
out.
**Called by:** `PrivacyDataSettings.tsx` ("Blocked Members"), which pairs each
row with `unblock_user` and re-reads the list afterwards rather than splicing
locally.
**invoke name:** `"list_blocked"` → `listBlocked(serverId)`.

---

### `upload_sealed_file(state, server_id, channel_id, file_path) -> Result<SealedUploadOutcome, String>`

**What it does:** the E2EE channel's upload (sub-6 W1). Reads the file, runs the
client-side policy over it (`file_policy::safe_filename` on the name, then
`check_contents` of the bytes against the type the extension claims), seals it
under a fresh random key, and uploads the **ciphertext** through the same stream
path as `upload_file`. A file that fails the policy is refused HERE, before any
upload, so the user can still choose a different one.
**What the server receives is deliberately uniform:** a blob named
`attachment.bin` of type `application/octet-stream`, whose content hash is the
hash of the ciphertext. The real name, the real MIME and the key go back to the
caller to be sealed INSIDE the message by `send_sealed_message`.
**Returns:** `SealedUploadOutcome { file_id, content_hash, size, key_hex, file_name, mime_type }` — `file_name` is the SANITIZED name.
**Side effects:** opens a new QUIC bi-stream; network I/O. No plaintext leaves the
machine.
**invoke name:** `"upload_sealed_file"` → `uploadSealedFile()`.

---

### `download_sealed_file(state, server_id, file_id, key_hex, claimed_name, claimed_mime) -> Result<SealedDownloadResult, String>`

**What it does:** fetches, opens and policy-checks one sealed attachment (sub-6
W3). **The ordering is the whole point:** fetch ciphertext → open with the
per-file key → sanitize the name → sniff the bytes against the claimed type →
*only then* render or write. The server applied no file hardening to these bytes
and could not have — it never saw them — so everything protecting the recipient
happens here, in this order.
**`claimed_name` and `claimed_mime` come from inside the message ciphertext and
are attacker-controlled.** No server sanitizer has ever seen them. The name that
comes back is the sanitized one; the MIME that comes back is the SNIFFED one, so
a sender does not get to choose how their bytes are interpreted.
**Returns:** `SealedDownloadResult` — tag-discriminated, so a refusal cannot be
mistaken for a file: `{ kind: "opened", data_url, file_name, mime_type, saved_path }`
or `{ kind: "refused", reason }`. A wrong key, a tampered blob, an unsafe name or
bytes that contradict the claim all return `refused`.
**Side effects:** opens a new QUIC bi-stream; for a non-inline type, writes the
file to the OS downloads directory under the sanitized name (which by
construction cannot escape that directory), next to a file of that name and not over it).
**invoke name:** `"download_sealed_file"` → `downloadSealedFile()`.

---

### `fetch_url(state, server_id, url, channel_id) -> Result<u64, String>`

**What it does:** asks the server to fetch an external URL and store it as an
attachment, returning the resulting `file_id`. Used for GIF embeds (the server
fetches from Tenor so the client's IP is never exposed).
**ServerRequest:** `FetchUrl { url, channel_id }`.
**invoke name:** `"fetch_url"` → `fetchUrl()`.

---

## Group 9 — Favorites

Favorites are locally stored copies of server images (not dependent on the
server remaining connected). Backed by `~/.farder/favorites.json` (index) and
`~/.farder/favorites/<sha256>` (raw bytes per file).

---

### `add_favorite(state, server_id, file_id, original_url) -> Result<FavoriteEntry, String>`

**What it does:** downloads the file from the server via a raw QUIC bi-stream,
stores the raw bytes under its SHA-256 hash in `~/.farder/favorites/`, appends
an entry to `favorites.json`, and returns the `FavoriteEntry`. Idempotent — a
second call for the same hash is a no-op.
**Returns:** `FavoriteEntry { id, file_name, mime_type, data_url, source_server, original_url, favorited_at }`.
**Side effects:** disk write; network I/O.
**invoke name:** `"add_favorite"` → `addFavorite()`.

---

### `list_favorites() -> Result<Vec<FavoriteEntry>, String>`

**What it does:** reads `favorites.json` and returns all entries. No network.
**invoke name:** `"list_favorites"` → `listFavorites()`.

---

### `remove_favorite(id) -> Result<(), String>`

**What it does:** removes the entry from `favorites.json` and deletes the
corresponding raw file from `~/.farder/favorites/<id>`.
**Side effects:** disk delete.
**invoke name:** `"remove_favorite"` → `removeFavorite()`.

---

## Group 10 — Direct messages

---

### `open_dm(state, server_id, target_key) -> Result<Value, String>`

**What it does:** creates or retrieves a DM channel with `target_key`.
**Returns:** `{ channel: ChannelInfo, participant: MemberInfo }`.
**ServerRequest:** `OpenDm { target_key }`.
**invoke name:** `"open_dm"` → `openDm()`.

---

### `list_dms(state, server_id) -> Result<Vec<Value>, String>`

**ServerRequest:** `ListDms`.
**invoke name:** `"list_dms"` → `listDms()`, which also asks `list_groups` and returns both in one list.

---

### `list_groups(state, server_id)`, `create_group(state, server_id, name, members)`, `change_group(state, server_id, channel_id, change)`

**What they do:** group chats (`group-chats.md`). `change` is one of `{ name }`, `{ add: key }`, `{ remove: key }`; removing your own key
is leaving. A server older than protocol version 4 has no groups: the list is empty, the other two say so.
**Returns:** the groups as `DmEntry` with `participant: null` and `group: { name, owner, me, members }`; the new one; nothing.
**ServerRequest:** `ListGroups`, `CreateGroup`, `ChangeGroup`. **Event:** `server:groups_changed` (ask again).
**invoke names:** `listDms()`, `createGroup()`, `changeGroup()`.

---

### `group_encrypt(state, channel_id, members, plaintext)`, `group_decrypt(state, channel_id, author, sealed) -> Result<String, String>`

**What they do:** lock a line for each member of a group, and open one. Opening fails when it was not written for you, was not
written by `author`, or was moved from another group. **Connects to:** `farder_crypto::group_message`.
**invoke names:** `groupEncrypt()`, `groupDecrypt()`, used through `lib/privateChat.ts` only.

---

### `block_user(state, server_id, target_key) -> Result<(), String>`

**ServerRequest:** `BlockUser { target_key }`.
**invoke name:** `"block_user"` → `blockUser()`.

---

### `unblock_user(state, server_id, target_key) -> Result<(), String>`

**ServerRequest:** `UnblockUser { target_key }`.
**invoke name:** `"unblock_user"` → `unblockUser()`.

---

## Group 11 — DM end-to-end encryption

These are synchronous (no async, no server round-trip). The shared secret is
derived via X25519 ECDH over the two parties' Ed25519 keys (convert-then-DH
inside `farder-crypto`), then used as an AES-256-GCM key.

---

### `dm_encrypt(state, their_public_key, plaintext) -> Result<String, String>`

**What it does:** derives the DM shared secret from our signing key and
`their_public_key`, encrypts `plaintext` with AES-256-GCM (nonce prepended),
and returns the ciphertext as a lowercase hex string.
**Returns:** hex-encoded ciphertext.
**Side effects:** none (in-memory only).
**Connects to:** `farder_crypto::key_exchange::derive_dm_shared_secret` +
`farder_crypto::encryption::encrypt`.
**invoke name:** `"dm_encrypt"` → `dmEncrypt()`.

---

### `dm_decrypt(state, their_public_key, ciphertext_hex) -> Result<String, String>`

**What it does:** inverse of `dm_encrypt` — decodes hex, derives the same shared
secret, decrypts, and returns plaintext UTF-8.
**Returns:** plaintext string.
**Side effects:** none.
**invoke name:** `"dm_decrypt"` → `dmDecrypt()`.

---

## Group 12 — Voice presence (server roster)

These commands update the server-side voice roster (who the server lists as
present in a voice channel) and broadcast `MediaJoined`/`MediaLeft` events to
all members. They are **distinct from the audio pipeline** commands in Group 13.
The frontend calls both `join_voice` (roster) AND `voice_join` (audio) when
entering a voice channel.

---

### `join_voice(state, server_id, channel_id) -> Result<(), String>`

**What it does:** registers the local user's presence in `channel_id`'s
server-side voice roster.
**ServerRequest:** `JoinChannelMedia { channel_id }`.
**Side effects:** server broadcasts `MediaJoined` event to all members
(re-emitted by `bridge.rs` as `server:voice_joined`).
**invoke name:** `"join_voice"` → `joinVoice()`.

---

### `leave_voice(state, server_id, channel_id) -> Result<(), String>`

**ServerRequest:** `LeaveChannelMedia { channel_id }`.
**Side effects:** server broadcasts `MediaLeft` → `server:voice_left`.
**invoke name:** `"leave_voice"` → `leaveVoice()`.

---

### `get_voice_state(state, server_id, channel_id) -> Result<Vec<VoiceMember>, String>`

**What it does:** returns the current voice roster snapshot for `channel_id`.
**ServerRequest:** `GetMediaState { channel_id }`.
**invoke name:** `"get_voice_state"` → `getVoiceState()`.

---

### `join_channel_media` / `leave_channel_media` / `get_media_state`

These are **duplicate commands** that send the same `ServerRequest` variants as
`join_voice`, `leave_voice`, and `get_voice_state` respectively, but return
slightly different types (`get_media_state` returns `serde_json::Value` instead
of typed `Vec<VoiceMember>`). Both sets are registered in `generate_handler!`.
Prefer the `join_voice`/`leave_voice`/`get_voice_state` variants for new code;
the `*_channel_media`/`get_media_state` variants are legacy scaffolding.
**invoke names:** `"join_channel_media"`, `"leave_channel_media"`, `"get_media_state"`.

---

## Group 13 — Voice stream protocol (media signaling)

These commands are the server-protocol layer of the voice audio pipeline —
they manage stream sessions, track enable/disable, deafen state, and E2EE key
distribution. The local audio pipeline itself is managed by Group 14
(`voice_*` commands).

---

### `join_stream(state, server_id, channel_id) -> Result<Vec<u8>, String>`

**What it does:** joins the voice stream session for `channel_id`.
**Returns:** `session_id` as a raw byte vector (16 bytes).
**ServerRequest:** `JoinStream { channel_id }`.
**invoke name:** `"join_stream"`. (No TS wrapper in `tauri-bridge.ts` — called
directly if needed.)

---

### `leave_stream(state, server_id) -> Result<(), String>`

**ServerRequest:** `LeaveStream`.
**invoke name:** `"leave_stream"`.

---

### `enable_track(state, server_id, kind) -> Result<(), String>`

**What it does:** tells the server the local client is now transmitting a track
of the given kind (`"audio"` or `"video"`).
**ServerRequest:** `EnableTrack { kind }`.
**invoke name:** `"enable_track"`.

---

### `disable_track(state, server_id, kind) -> Result<(), String>`

**ServerRequest:** `DisableTrack { kind }`.
**invoke name:** `"disable_track"`.

---

### `set_deafen(state, server_id, deafened) -> Result<(), String>`

**What it does:** updates the deafen state on the server for the current stream
session (distinct from the local `voice_set_deafen` which mutes playback).
**ServerRequest:** `SetDeafen { deafened }`.
**invoke name:** `"set_deafen"`.

---

### `offer_stream_key(state, server_id, kind, wrapped_keys) -> Result<(), String>`

**What it does:** distributes the per-call stream encryption key, wrapped
separately for each peer's public key (forward-secure E2EE for voice).
`wrapped_keys` is a list of `(pubkey_bytes: [u8;32], wrapped_key: Vec<u8>)`
pairs.
**ServerRequest:** `OfferStreamKey { kind, wrapped_keys }`.
**invoke name:** `"offer_stream_key"`.

---

## Group 14 — Voice engine (local audio pipeline)

These commands wrap `VoiceController`, the single global audio pipeline
instance managed by Tauri state (`Arc<VoiceController>`). They do NOT
communicate with the server directly; the controller emits `voice://*` events
back to the UI.

---

### `voice_join(voice, state, server_id, channel_id) -> Result<(), String>`

**What it does:** the main entry point for starting a voice call. Looks up the
`ServerConnection` from `AppState::servers`, builds a `QuinnServerSession`
adapter (which holds the QUIC connection for sending stream datagrams), reads
the saved voice mode and per-peer volumes, then calls
`VoiceController::join_with_config`. This opens the encoder/decoder pipeline,
starts the send and recv tasks, and begins transmitting if in `OpenMic` mode.
**Side effects:** spawns audio I/O threads; mutates `VoiceController` state;
emits `voice://*` events.
**Connects to:** `voice_bridge::QuinnServerSession`; `VoiceController::join_with_config`.
**invoke name:** `"voice_join"` → `voiceJoin()`.

---

### `voice_leave(voice) -> Result<(), String>`

**What it does:** tears down the audio pipeline, stops send/recv tasks, and
releases audio devices.
**Side effects:** mutates `VoiceController` state; emits `voice://left` event.
**invoke name:** `"voice_leave"` → `voiceLeave()`.

---

### `list_display_sources() -> Result<Vec<DisplaySource>, String>`

**What it does:** enumerates the displays (monitors) available to capture, for the
video-source picker in the voice control bar (Phase E). Takes no args. Delegates to
`display::make_display_backend().enumerate_sources()`. Single-window capture is
deferred — sources are currently all `kind: "Screen"`. (Windows and X11 do list windows; under Wayland there is one
source, `wayland:ask`, because the desktop itself asks: [linux.md](linux.md).)
**Returns:** a list of `{ id, kind, label, width, height }` (`DisplaySource`;
`kind` is `"Screen"` or `"Window"`); `id` is the opaque source id passed back as
`source_id` to `voice_start_screen_share`. On error — a `String`.
**Side effects:** none (read-only enumeration).
**Connects to:** `display::DisplayBackend::enumerate_sources`; the returned `id`
feeds `voice_start_screen_share`'s `source_id`.
**invoke name:** `"list_display_sources"` → `listDisplaySources()`.

---

### `voice_start_screen_share(voice, fps, max_width, max_height, source_id, sound, picture) -> Result<Option<String>, String>`

**What it does:** starts capturing the screen and transmitting it as a video
track in the active call. Delegates to `VoiceController::start_screen_share_with`,
which opens the capture source, spawns the H.264 encode loop at the given `fps`
(downscaled to fit `max_width`/`max_height`), and offers the video stream key to
peers. The chosen `sound` goes along as a separate `ScreenAudio` track (own key,
own loop). Errors if not in a call, or when the window is not open any more.
**Returns:** `null`, or why it is shared **without** its sound (the picture goes
on; another sound never takes its place). The voice bar shows that line.
**Parameters:**
- `source_id` — `Option<String>` (Phase E); the `id` of a display from
  `list_display_sources`, or `null`/omitted to capture the first source.
- `sound` — `Option<String>`: `null`/omitted is the usual (a window: only the
  sound of its program; a screen: everything except Farder, so nobody in the call
  hears themselves), `"others"` everything except Farder, `"none"`, the `id` of a
  window (only the sound of its program), or the `id` of
  an output device from `list_audio_output_devices` (all that plays there, with
  the call). See [voice-video-transport.md](voice-video-transport.md).
- `picture` — `Option<bool>`, `true` when omitted. `false` shares **only the sound**:
  nothing is filmed, no video track is made, and without a sound it is an error.

**Side effects:** spawns capture + encode tasks (and, when audio capture
succeeds, a WASAPI-loopback capture thread + screen-audio send loop); mutates
`VoiceController` state; causes peers to receive `voice://peer-video-frame`
events (tagged with the sharer's `pubkey`) and, with screen audio, an extra
mixed-in `ScreenAudio` stream.
**Connects to:** `VoiceController::start_screen_share_with`.
**invoke name:** `"voice_start_screen_share"` →
`voiceStartScreenShare(fps, maxWidth, maxHeight, sourceId, sound, picture = true)` (args
`{ fps, maxWidth, maxHeight, sourceId, sound, picture }`; Tauri maps snake_case
Rust params to camelCase JS keys).

---

### `voice_share_sound_only(voice) -> Result<(), String>`

**What it does:** takes the picture away from what is being shared and goes on with its sound. The video track closes, so
friends' pictures go; the sound does not stop in between. An error when it is shared without sound; nothing happens when
nothing is shared.
**Connects to:** `VoiceController::share_sound_only_now`; the button is in `ScreenShareStage`.
**invoke name:** `"voice_share_sound_only"` → `voiceShareSoundOnly()`.

---

### `voice_stop_screen_share(voice) -> Result<(), String>`

**What it does:** stops the local screen-share: aborts the capture/encode tasks
and disables the video track so peers tear down their video tiles.
**Side effects:** mutates `VoiceController` state; peers receive a
track-disabled signal.
**Connects to:** `VoiceController::stop_screen_share`.
**invoke name:** `"voice_stop_screen_share"` → `voiceStopScreenShare()`.

---

### `list_sounds()`, `add_sound(name, pcm)`, `change_sound(id, name)`, `set_sound_volume(volume)`, `get_sound(id)`, `play_sound(voice, id)`, `stop_sound(voice)`

**What they do:** the soundboard (`soundboard.md`, `client/src-tauri/src/soundboard.rs`). `pcm` is base64 of 16-bit 48 kHz mono, at most
ten seconds. `change_sound` without a name throws the sound away. `get_sound` gives the WAV as base64, to listen to it alone.
`play_sound` plays it for everybody in the call.
**Returns:** the first three the whole board, `{ volume, sounds: [{ id, name, ms }] }`.
**Errors:** `play_sound`: not in a call, may only listen here, own sound switched off.
**invoke names:** `listSounds()`, `addSound()`, `changeSound()`, `setSoundVolume()`, `getSound()`, `playSound()`, `stopSound()`.

---

### `allow_own_camera(window)`, `voice_start_camera(voice)`, `voice_send_camera(voice, data, key)`, `voice_stop_camera(voice)`

**What they do:** the camera in a call. `allow_own_camera` lets the app's own page use the camera without a second question by the
web view (Windows; the person has clicked the button). `voice_start_camera` announces it to the others, `voice_send_camera` locks and
sends one compressed picture (base64 H.264, `key`: a whole one), `voice_stop_camera` ends it.
**Errors:** `voice_start_camera`: not in a call, the server is too old, `MAY_NOT_SHOW_CAMERA`.
**Connects to:** `VoiceController::{start_camera, send_camera, stop_camera}`; see `camera.md`.
**invoke names:** `allowOwnCamera()`, `voiceStartCamera()`, `voiceSendCamera(data, key)`, `voiceStopCamera()`.

---

### `voice_request_keyframe(voice) -> Result<(), String>`

**What it does:** forces the LOCAL screen-share encoder to emit a fresh IDR
keyframe on its next frame (sets the share's `force_keyframe` flag). Used so a
just-opened pop-out / un-minimized self-preview paints immediately instead of
waiting for the periodic keyframe. No-op if not currently sharing.
**Side effects:** sets `VideoShareState.force_keyframe` for the local share only.
NOTE: this affects only the local encoder, so it does NOT speed up a viewer
popping out a REMOTE peer's stream (there is no peer-keyframe-request datagram
yet).
**Connects to:** `VoiceController::request_keyframe`.
**invoke name:** `"voice_request_keyframe"` → `voiceRequestKeyframe()`.

---

### `list_audio_output_devices() -> Result<Vec<OutputDevice>, String>`

**What it does:** enumerates the system output (render) devices available for
screen/game-audio loopback capture, for the last group of the Sound list in
`ShareSetupPopover.tsx`. Delegates to `screen_audio::list_output_devices` (WASAPI
`DeviceEnumerator` on Windows; a single mock entry off Windows). Takes no args.
**Returns:** a list of `{ id, name, is_default }` (`OutputDevice`); `id` is the
opaque device id that can be passed as `sound` to `voice_start_screen_share`.
On error — a `String` (COM/enumeration failure).
**Side effects:** none (read-only device enumeration).
**Connects to:** `screen_audio::list_output_devices`; the returned `id` feeds
`voice_start_screen_share`'s `sound`.
**invoke name:** `"list_audio_output_devices"` → `listAudioOutputDevices()`.

---

### `voice_set_mute(voice, muted) -> Result<(), String>`

**What it does:** mutes or unmutes the local microphone (stops sending encoded
audio when muted). Does not affect deafen.
**Side effects:** mutates `VoiceController` mute state; emits `voice://mute_changed`.
**invoke name:** `"voice_set_mute"` → `voiceSetMute()`.

---

### `voice_set_deafen(voice, deafened) -> Result<(), String>`

**What it does:** deafens or undeafens local playback (silences all received
audio). Also mutes send when deafened.
**Side effects:** mutates `VoiceController` deafen state; emits `voice://deafen_changed`.
**invoke name:** `"voice_set_deafen"` → `voiceSetDeafen()`.

---

### `voice_get_state(voice) -> Result<VoiceState, String>`

**What it does:** returns a snapshot of the current audio pipeline state:
active channel id, muted/deafened flags, transmit-active flag, and the list of
known peers with their speaking/muted/deafened indicators.
**Returns:** `VoiceState { channel_id, muted, deafened, transmitting, push_to_talk, keys_blocked, sound_problem, peers }`. `sound_problem`: a sentence when no microphone or loudspeaker works.
**invoke name:** `"voice_get_state"` → `voiceGetState()`.

---

### `voice_hold_talk(window, on)` / `voice_typing(window, on)`

**What they do:** the talk button on screen is held down or let go; the calling window's cursor is in a text box or no longer (letters are then
letters, not voice keys). See `voice-keys.md`.
**invoke names:** `"voice_hold_talk"` → `voiceHoldTalk()`; `"voice_typing"` → `lib/typing.ts`.

---

### `voice_set_peer_volume(voice, pubkey_hex, volume) -> Result<(), String>`

**What it does:** sets the playback volume multiplier for a specific peer
(clamped to `[0.0, 2.0]`) and persists the value to `settings.json` so it
survives reconnects.
**Side effects:** calls `VoiceController::set_peer_volume`; writes `peer_volumes`
to `settings.json`.
**invoke name:** `"voice_set_peer_volume"` → `voiceSetPeerVolume()`.

---

### `voice_set_screen_audio_gain(voice, pubkey_hex, gain) -> Result<(), String>`

**What it does:** sets the per-peer game/screen-audio playback gain for the peer
identified by `pubkey_hex` (Phase E). Modeled on `voice_set_peer_volume` but
applies to that peer's `ScreenAudio` ring (independent of their microphone
volume) and is **ephemeral** — it is NOT persisted to `settings.json`, so it
resets on reconnect. No-op if the peer has no active screen-audio ring.
**Parameters:** `gain` — `f32` playback multiplier for the peer's screen-audio
ring. Backs the per-tile game-audio slider in the click-to-watch viewer.
**Side effects:** calls `VoiceController::set_screen_audio_gain` (mutates the
`screen_audio_rings` gain); no disk write.
**invoke name:** `"voice_set_screen_audio_gain"` →
`voiceSetScreenAudioGain(pubkeyHex, gain)`.

---

## Group 15 — Voice settings (mic mode, PTT key, per-peer volumes)

Purely local settings stored under `~/.farder/settings.json`. Read back at
`voice_join` time to configure the `VoiceController`.

---

### `get_voice_mode() -> String` / `set_voice_mode(mode) -> Result<(), String>`

**What it does:** reads/writes the `"voice_mode"` key. Accepted values:
`"OpenMic"` (default) and `"PushToTalk"`. Any unknown value passed to
`set_voice_mode` is normalized to `"OpenMic"`. Works at once, also during a call.
**invoke names:** `"get_voice_mode"` / `"set_voice_mode"` → `getVoiceMode()` / `setVoiceMode()`.

---

### `auto_away_works() -> bool`

**What it does:** whether this computer tells how long nobody touched it. `false` on most Wayland desktops: the switch "away by itself" is off then and says why.
**invoke name:** `"auto_away_works"` → `autoAwayWorks()`.

---

### `get_voice_keys() -> VoiceKeys` / `set_voice_key(app, which, key) -> Result<(), String>`

**What they do:** the keys for talking, muting and deafening (`voice-keys.md`): `{ talk, mute, deafen, everywhere }`, stored as `"ptt_key"` (default
`"Backquote"`), `"mute_key"`, `"deafen_key"`. `which` is `"talk"`, `"mute"` or `"deafen"`; `key: null` takes it away. A key Farder cannot read, or one that is
already used for another of the three, is refused with a sentence for the person. Works at once, also during a call; emits `voice-keys-changed`.
**invoke names:** `"get_voice_keys"` / `"set_voice_key"` → `getVoiceKeys()` / `setVoiceKey()`.

---

### `get_peer_volumes() -> HashMap<String, f32>`

**What it does:** returns the full `peer_volumes` map (pubkey-hex → volume
multiplier). The map is loaded at call time from `settings.json`.
**invoke name:** `"get_peer_volumes"` → `getPeerVolumes()`.

### `get_voice_sensitivity() -> u32` / `set_voice_sensitivity(voice, value) -> Result<(), String>`

**What it does:** mic sensitivity (0-100, higher = more sensitive; default 85),
persisted as `voice_sensitivity`. `set_voice_sensitivity` persists it AND applies
it live to the active call's send task via `VoiceController::set_speak_threshold`
(mapping sensitivity to the speaking RMS threshold). `voice_join` applies the
saved value at join. Drives the live mic meter in Voice settings.
**invoke names:** `"get_voice_sensitivity"` / `"set_voice_sensitivity"` →
`getVoiceSensitivity()` / `setVoiceSensitivity()`. The slider decides what is sent only
when `send_when` below is `level`.

### `get_sound_cleaning() -> Cleaning` / `set_sound_cleaning(cleaning) -> Result<(), String>`

**What they do:** noise, echo and volume clean-up, the noise gate and the clean-up of others
(`voice-cleaning.md`): `{ noise, echo, auto_volume, send_when: "auto" | "level" | "always", incoming }`,
persisted as `sound_cleaning`; applies at once, also in a call.
**invoke names:** `"get_sound_cleaning"` / `"set_sound_cleaning"` →
`getSoundCleaning()` / `setSoundCleaning()`.

---

## Group 16 — Audio device selection

---

### `list_input_devices() -> Result<Vec<AudioDeviceInfo>, String>`

**What it does:** enumerates all cpal audio input devices on the host. Returns
a list of `{ name: String, is_default: bool }`. The name can be passed to
`set_input_device` to persist the selection.
**invoke name:** `"list_input_devices"` -> `listInputDevices()`.

---

### `list_output_devices() -> Result<Vec<AudioDeviceInfo>, String>`

Same as `list_input_devices` but for output (playback) devices.
**invoke name:** `"list_output_devices"` -> `listOutputDevices()`.

---

### `get_input_device() -> Option<String>` / `set_input_device(name: Option<String>) -> Result<(), String>`

**What it does:** reads/writes the `"input_device"` key in `settings.json`.
`None` / absent = system default. The saved name is consumed by
`start_recording` (voice-message capture), `voice_join` (live call capture),
and the `Test Mic` flow.
**Side effects (set):** overwrites `settings.json`; removes the key when `name` is
`null` / `None` to restore system-default behaviour.
**invoke names:** `"get_input_device"` / `"set_input_device"` ->
`getInputDevice()` / `setInputDevice()`.

---

### `get_output_device() -> Option<String>` / `set_output_device(name: Option<String>) -> Result<(), String>`

Same pattern as `get/set_input_device` but for the `"output_device"` key.
Consumed by `play_audio_file` (Test Mic playback) and `voice_join`
(live call mixer playback).
**invoke names:** `"get_output_device"` / `"set_output_device"` ->
`getOutputDevice()` / `setOutputDevice()`.

---

## Group 17 — Recording

---

### `start_recording() -> Result<u64, String>`

**What it does:** opens the saved input device (falling back to system default)
via `cpal`, creates a WAV file in the OS temp directory (filename
`farder_voice_<ms>.wav`), and streams 16-bit samples into it. The blocking
cpal stream runs in `spawn_blocking`. The command awaits a oneshot channel
that reports success or failure of the stream setup before returning, so a
missing audio device surfaces immediately rather than silently.
**Returns:** the new recording's **session id** once recording has started (not
when it ends). Pass it to `stop_recording` so only the owner can stop this
recording (protects against stale stops from React StrictMode's dev
double-mount or late async cleanups).
**Side effects:** writes to a temp WAV file; acquires the audio input device.
Returns `Err("already recording")` if a recording is already live (the start
guard is a `compare_exchange`, so two concurrent starts cannot both win).
**invoke name:** `"start_recording"` -> `startRecording(): Promise<number>`.

---

### `stop_recording(session: Option<u64>, as_heard: Option<bool>) -> Result<String, String>`

**What it does:** stops a recording. With `Some(id)`, only stops the matching
session — a stale id returns `Err("stale recording session")` WITHOUT touching
a newer live recording (this is what makes stray/late stops harmless). With
`None`, stops whatever is recording (wedge recovery). The session check and the
path claim happen ATOMICALLY under one lock (check-then-sleep-then-take let a
stale stop steal a newer session's path). Only after claiming does it set the
`RECORDING` atomic to false (signals the cpal thread to stop), wait 500 ms for
WAV finalization, and return the path to the WAV file. With `as_heard` the file is
first cleaned the way a call does it (the microphone test).
**Returns:** absolute path to the WAV file.
**Side effects:** finalizes the WAV; releases the audio device.
**invoke name:** `"stop_recording"` → `stopRecording(session?: number, asHeard?: boolean)`.

---

### `save_temp_audio(data) -> Result<String, String>`

**What it does:** decodes a base64 audio blob (e.g., from the browser's
`MediaRecorder`) and writes it to a temp file at `farder_voice_<ms>.webm`.
Returns the file path. Used as an alternative to `start_recording` when the
frontend captures audio itself.
**invoke name:** `"save_temp_audio"` → `saveTempAudio()`.

### `play_audio_file(path) -> Result<(), String>`

**What it does:** decodes a WAV file and plays it on the saved output device
(falling back to system default) via a cpal output stream. Runs in
`spawn_blocking`; the command returns once playback completes.
**Side effects:** acquires the audio output device for the duration.
Used by the `Test Mic` flow to play back the just-recorded WAV.
**invoke name:** `"play_audio_file"` -> `playAudioFile()`.

---

## Group 17b — Invite preview

---

### `get_invite_preview(link) -> Result<InvitePreviewResult, String>`

**What it does:** fetches an invite preview through the relay that owns the
link (for relay links) or through the build-configured default relay (for direct
links), without touching any session connection. The command is anonymous —
no identity is required and the caller's IP never reaches the target server.

**Parameters:**
- `link` — any Farder invite link form: a relay URL
  (`farder://relay/<server_id_hex>/<code>`), a direct deep link
  (`farder://<host:port>/<code>`), or a bare `<host:port>/<code>` string.
  Setup-token links and bare address links (no invite code segment) return
  `status: "none"` immediately.

**Returns:** `InvitePreviewResult { status, server_name, member_count, online_count }`.
`status` is one of:
- `"ok"` — valid code; `server_name` (truncated to 80 chars), `member_count`,
  `online_count` are populated.
- `"invalid"` — the relay confirmed the code is invalid, expired, or exhausted.
- `"unavailable"` — the relay timed out, the server was unreachable, or the
  relay refused the request (rate-limited, SSRF-blocked, etc.).
- `"none"` — the link carries no invite code (setup token, bare address, or
  unrecognised format).

**Relay-selection rule:**
- Relay links (`farder://relay/...`) use the relay embedded in the link.
- Direct links use the build-configured default relay
  (`crate::default_relay::default_relay()`). If no default relay is configured
  in this build, the result is `"none"`.

**Cache:** results are cached for 60 s in a session-scoped static
`PREVIEW_CACHE` (keyed by the raw link string). This mirrors the relay's own
60 s TTL, so a cached relay answer is double-cached and the relay is never hit
more than once per minute per distinct link.

**No identity needed:** the command opens a throwaway QUIC connection to the
relay, sends `ProxyInvitePreview`, reads `ProxyInvitePreviewResult`, and closes
the connection. It never touches `AppState::servers` or any authenticated
session.

**Timeout:** 8 s client-side budget (the relay's own budget is 5 s, so the
relay's result always arrives before this fires under normal conditions).

**Side effects:** none beyond the throwaway network connection and the session
cache write.

**invoke name:** `"get_invite_preview"` → `getInvitePreview(link)`.

**Seam note:** `parse_direct_invite(link)` in `client/src-tauri/src/connection.rs`
parses `<host:port>/<code>` and `farder://<host:port>/<code>` forms; it rejects
setup-token segments and multi-segment relay-style paths. `parse_relay_target`
handles relay links.

---

## Group 17c — Rich link embeds

These commands implement the relay-side embed fetch proxy (phase two). They open
throwaway QUIC connections to the default relay — no server session or identity
is needed. All four live in `client/src-tauri/src/commands.rs`.

---

### `get_link_embed(url) -> Result<EmbedOutcome, String>`

**What it does:** sends `Message::ProxyLinkEmbed { url }` to the default relay on
a throwaway QUIC connection and returns the relay's `ProxyLinkEmbedResult` as an
`EmbedOutcome`. The viewer's IP never touches the third-party URL's host.

**Parameters:** `url` — the external URL string to resolve (must be allowlisted by
the relay; any non-allowlisted URL returns `EmbedOutcome::Unavailable`).

**Returns:** `EmbedOutcome`:
- `{ Embed: LinkEmbed }` — successfully resolved metadata.
- `"Unsupported"` — the host is allowlisted but the specific URL shape isn't handled by any adapter.
- `"Unavailable"` — non-allowlisted host, timeout, SSRF refusal, rate-limit, parse failure,
  or no default relay configured in this build.

**Cache:** results are cached for 5 minutes in `LINK_EMBED_CACHE` (session-scoped
static, keyed by URL). The relay caches for 1 h; the client's 5-minute cache means
the relay is hit at most once per 5 minutes per URL per client session.

**Side effects:** throwaway QUIC connection to the default relay; writes to
`LINK_EMBED_CACHE`.

**No identity required:** the connection is anonymous (no keypair, no
`AppState::servers` lookup).

**invoke name:** `"get_link_embed"` → `getLinkEmbed(url)`.

---

### `get_proxied_media(url) -> Result<ProxiedMedia, String>`

**What it does:** sends `Message::ProxyMedia { url }` to the default relay, reads
a `ProxyMediaHeader` frame to learn the content type and total byte count, then
reads the raw length-framed bytes (4-byte BE u32 + raw bytes), and returns the
media base64-encoded. The webview caller wraps the result in a `Blob` URL so no
CDN is ever contacted from the user's machine.

**Parameters:** `url` — the media URL to proxy; must be allowlisted by the relay
(same allowlist as `get_link_embed`).

**Returns:** `{ content_type: String, data_base64: String }` — the validated
content type (e.g. `"image/jpeg"`, `"video/mp4"`) and the raw bytes base64-encoded.
Errors with `"media unavailable"` if the relay sends `ProxyMediaUnavailable`, or a
descriptive string on connection or framing failure.

**Wire details:** after the framed `ProxyMediaHeader`, the bytes arrive as a bare
4-byte-BE-length + raw bytes (NOT a protocol-framed `Message`). The command reads
them with `recv.read_exact` and verifies the u32 matches `total_len`.

**Side effects:** throwaway QUIC connection to the default relay. No client-side
cache (media bytes are large; the caller decides whether to cache the Blob URL).

**No identity required.**

**invoke name:** `"get_proxied_media"` → `getProxiedMedia(url)`.

---

### `get_data_saver_embeds() -> bool`

**What it does:** reads the `"data_saver_embeds"` key from `~/.farder/settings.json`
and returns it as a boolean. Default: `false` (embeds load automatically). When
`true`, the `LinkEmbed` component suppresses auto-loading and instead shows a
"Load preview" chip the user must click.

**Returns:** `true` if data-saver mode is enabled; `false` otherwise (including if
the key is absent).

**Side effects:** none (read-only disk access).

**invoke name:** `"get_data_saver_embeds"` → `getDataSaverEmbeds()`.

---

### `set_data_saver_embeds(enabled) -> Result<(), String>`

**What it does:** writes `enabled` to the `"data_saver_embeds"` key in
`~/.farder/settings.json`.

**Parameters:** `enabled` — boolean.

**Returns:** `Ok(())` on success; errors on file I/O failure.

**Side effects:** disk write to `~/.farder/settings.json`.

**invoke name:** `"set_data_saver_embeds"` → `setDataSaverEmbeds(enabled)`.

---

## Group 17d — Rich presence settings (`commands.rs`)

These four commands read and write the two presence opt-in flags in
`~/.farder/settings.json`. They are purely local (no network I/O). All four live
in `client/src-tauri/src/commands.rs` and are registered in `generate_handler!`
in `main.rs`. See `docs/modules/presence.md` for the full presence architecture.

---

### `get_presence_enabled() -> bool`

**What it does:** reads `"presence_enabled"` from `~/.farder/settings.json` and
returns it. This is the master "Share my activity" toggle.

**Returns:** `true` if presence sharing is enabled; `false` otherwise (including
if the key is absent — default is `false`).

**Side effects:** none (read-only).

**invoke name:** `"get_presence_enabled"` → `getPresenceEnabled()`.

---

### `set_presence_enabled(enabled) -> Result<(), String>`

**What it does:** writes `enabled` to `"presence_enabled"` in
`~/.farder/settings.json`. Toggling this on/off is reflected on the next
5-second poller tick: `PresenceManager::compute()` checks this flag and returns
`None` (triggering a clear) when false.

**Parameters:** `enabled` — boolean.

**Returns:** `Ok(())` on success; errors on file I/O failure.

**Side effects:** disk write to `~/.farder/settings.json`.

**invoke name:** `"set_presence_enabled"` → `setPresenceEnabled(enabled)`.

---

### `get_my_status() -> &'static str`, `set_my_status(status) -> Result<(), String>`

**What they do:** read or choose how others see this person: `"online"`, `"away"` or `"busy"` (anything else is refused). Kept in memory
only. Reading gives what is shown now, so `"away"` also when `auto_away` made it so. A change is emitted as `my-status` to every window
and then told to every connected server. See `presence.md`.

**invoke names:** `"get_my_status"`, `"set_my_status"` → `getMyStatus()`, `setMyStatus(status)`.

---

### `get_auto_away() -> bool`, `set_auto_away(enabled) -> Result<(), String>`

**What they do:** the setting `auto_away` in `settings.json`: away by itself after ten minutes without mouse or keyboard (Windows). Off by default.

**invoke names:** `"get_auto_away"`, `"set_auto_away"` → `getAutoAway()`, `setAutoAway(enabled)`.

---

### `get_presence_music() -> bool`

**What it does:** reads `"presence_music"` from `~/.farder/settings.json` and
returns it. This is the per-source "Share music" toggle.

**Returns:** `true` if music presence is enabled; `false` otherwise (default
is `false`).

**Side effects:** none (read-only).

**invoke name:** `"get_presence_music"` → `getPresenceMusic()`.

---

### `set_presence_music(enabled) -> Result<(), String>`

**What it does:** writes `enabled` to `"presence_music"` in
`~/.farder/settings.json`. When set to `false`, `PresenceManager::compute()`
skips the music source on the next tick.

**Parameters:** `enabled` — boolean.

**Returns:** `Ok(())` on success; errors on file I/O failure.

**Side effects:** disk write to `~/.farder/settings.json`.

**invoke name:** `"set_presence_music"` → `setPresenceMusic(enabled)`.

---

### `get_games() -> Games`, `set_game(path, name, forget)`, `set_presence_game(enabled)`

**What they do** (`presence/games.rs`, `docs/modules/presence.md`): `get_games` gives `{ on, now, says, open }`: whether sharing games is on,
the game friends see now, the person's own choices, and other programs with a window to choose from (each `{ path, name }`). It looks anew
each time; with the switch off it does not look for a game. `set_game` says that a program is a game called `name`, or never shown
(`name` null), or, with `forget`, that Farder decides again. `set_presence_game` writes `"presence_game"` (default `false`).

**invoke names:** `"get_games"`, `"set_game"`, `"set_presence_game"` → `getGames()`, `setGame(path, name, forget)`, `setPresenceGame(enabled)`.

---

## Group 18 — Invites and account deletion

---

### Temporary sessions (`docs/modules/sessions.md`, design `docs/specs/2026-11-28-temporary-sessions-design.md`)

#### `get_auto_web_name(server_id) -> Option<String>`

The name the server already has on the Farder web gateway: its relay id (64 hex characters) when it is on the default relay,
else `None` (its host puts it on a gateway under a name). No request is made. **invoke name:** `"get_auto_web_name"` -> `getAutoWebName(serverId)`, used through `useAutoWebName`.

#### `create_session(state, server_id, log_server_id, name, end_mode, duration_secs, allow_sharing, max_uses) -> Result<SessionCreatedResult, String>`
Sends `CreateSession` (`end_mode`: `"empty"` / `"manual"` / `"timed"`; `duration_secs` for timed; `max_uses` when
`allow_sharing` is false, default 5). The server makes the voice channel and the invite. Returns `{ session: SessionInfo,
code, link, deep_link }`, built like `create_invite`'s links (`invite_links_for`). On a log server the invite is also
recorded as a signed `InviteCreated` (unlimited uses when sharing; 7 days), so joiners can cite it.
**invoke name:** `"create_session"` → `createSession()` in `tauri-bridge.ts` (caller: `SessionStartSection`).

#### `list_sessions(state, server_id) -> Result<Vec<SessionView>, String>`
`ListSessions`: the open sessions the caller can see (a temporary member: their own). Each is the server's
`SessionInfo` plus `link`, built from `invite_code` when the server handed it over (creator and owner; everyone when
friends may bring friends). **invoke name:** `"list_sessions"`
→ `listSessions()` (caller: `useSessions`, and `useServerEvents` on `server:session_ended` to learn whether the
session it was in is over).

#### `extend_session(state, server_id, session_id) -> Result<(), String>`
`ExtendSession`: a timed session ends 10 minutes later (anyone in it, its creator, or the owner; capped at 24 h from
now). **invoke name:** `"extend_session"` → `extendSession()` (caller: `SessionBanner`, the **+10 min** button).

#### `end_session(state, server_id, session_id) -> Result<(), String>`
`EndSession` (its creator or the owner). **invoke name:** `"end_session"` → `endSession()` (caller: `SessionBanner`).

#### `keep_session_member(state, server_id, member_key) -> Result<(), String>`
`KeepSessionMember`: the person becomes an ordinary member. **invoke name:** `"keep_session_member"` →
`keepSessionMember()` (caller: the member menu's **Keep as a member**, shown for a temporary member to its session's
creator and the owner).

### `create_invite(state, server_id, log_server_id, max_uses, requires_approval) -> Result<InviteResult, String>`

**Parameters:**
- `server_id: String` — the server to create the invite for.
- `log_server_id: Option<String>` — genesis hash of the server when operating in
  log/mesh mode; `None` for legacy servers.
- `max_uses: Option<u32>` — usage cap; `None` = unlimited.
- `requires_approval: Option<bool>` — when `true`, joiners must be approved before
  becoming members; defaults to `false` (instant join).

**What it does:** creates a server invite. Builds
two shareable URLs from the returned invite code:
- `link`: `https://farder.xyz/join/<base64url(address/code)>` (the host is
  `connection::WEB_INVITE_HOST`)
- `deep_link`: `farder://<address>/<code>`

When `log_server_id` is `Some`, also emits a signed `InviteCreated` log event to
the server (auto-authorizing the device on first use) so a joiner can later cite
it in a `MemberJoined`. For legacy servers (`log_server_id: None`) behavior is
unchanged.

**ServerRequest:** `CreateInvite { max_uses, expires_in_secs: None, target_channel: None }`.
**invoke name:** `"create_invite"` → `createInvite()`.

---

### `request_deletion(state, server_id) -> Result<(), String>`

**What it does:** starts a 30-day account deletion grace period on the server.
**ServerRequest:** `RequestDeletion`.
**invoke name:** `"request_deletion"` → `requestDeletion()`.

---

### `cancel_deletion(state, server_id) -> Result<(), String>`

**ServerRequest:** `CancelDeletion`.
**invoke name:** `"cancel_deletion"` → `cancelDeletion()`.

---

### `get_deletion_status(state, server_id) -> Result<DeletionStatusResult, String>`

**Returns:** `{ pending: bool, requested_at?: u64, expires_at?: u64 }`.
**ServerRequest:** `GetDeletionStatus`.
**invoke name:** `"get_deletion_status"` → `getDeletionStatus()`.

---

## Group 19 — Notifications

---

### `show_notification(title, body, media_url, reply) -> Result<(), String>`

**What it does:** raises a notification. With `popupStyle: "off"` it does nothing
at all. By default (`popupStyle` absent or `"skinned"` in `notifications.json`) it hands the text to Farder's own
notification window (`notify_popup.rs`, see below) and emits `notify:push` to it.
With `popupStyle: "system"`, or if the window cannot be reached, it spawns a
native OS notification instead: `notify-send` on Linux, a PowerShell toast on
Windows, `osascript` on macOS (fire-and-forget; spawn errors discarded). The OS
route gets title and body as data (arguments or environment), never as part of a script. It copies the text into the OS notification history, which is why the skinned
window is the default.
`reply` (optional `{server_id, channel_id}`) gives the card a Reply button: the
client sets it only with the themed pop-up, when the pop-up shows who it is from
and replying is not turned off. `media_url` (optional) is a direct video/image
link the pop-up may preview; the
client only passes one for a sender the person trusts (see Autoplay) and the OS
toast route ignores it.
**Side effects:** emits an event to the `notify` window, or spawns a child process.
**invoke name:** `"show_notification"` -> `showNotification()`.

---

### `notify_layout(count, height) -> Result<(), String>`

**What it does:** called by the notification window (`NotifyPopup.tsx`) whenever
what it shows changes. `0` hides the window; otherwise it is sized to `height`
logical pixels (the page MEASURES it, since a card with a media preview is taller;
clamped to 76+16 .. 900), placed where the person wants pop-ups (`popup_place.rs`; top middle of the PRIMARY monitor otherwise), and shown
without taking focus. The geometry is the pure, unit-tested `notify_popup::layout_for`.
**Errors:** the window is not running, or there is no primary monitor.
**invoke name:** `"notify_layout"` -> `notifyLayout()`.

---

### `get_popup_place() -> String`, `set_popup_place(spot)`, `notify_place_start()`, `notify_place(begin, save)`

**What they do:** where pop-ups appear (`notify-popup.md`). A spot is `"top-left"`, `"top-middle"`, `"top-right"` or the same with
`bottom`; the reading also says `"dragged"`. `notify_place_start` shows the sample card to drag. `notify_place` is only called by the
pop-up window: `begin` when the sample is up, then once more when done, with `save` to keep where the window is now; it emits `popup-place-changed`.
**invoke names:** `getPopupPlace()`, `setPopupPlace(spot)`, `startPopupPlace()`, `notifyPlace(begin, save)`.

---

### `get_talk_overlay() -> View`, `set_talk_overlay(when?, spot?)`, `talk_layout(count, height)`, `talk_place_start()`, `talk_place(begin, keep)`

**What they do:** the window that says who is talking on top of a game (`talk-overlay.md`). `View` is `{ when: "off" | "game" | "always", spot,
side: "left" | "middle" | "right", choosing }`; what `set_talk_overlay` leaves out stays as it is, and `talk:changed` tells every window.
`talk_place_start` shows the sample to drag. Only the window itself calls `talk_layout` (how much it has to show; 0 hides it) and `talk_place`
(`begin` when the sample is up, then once more when done, with `keep` to stay where it is now).
**invoke names:** `getTalkOverlay()`, `setTalkOverlay(change)`, `talkLayout(count, height)`, `startTalkPlace()`, `talkPlace(begin, keep)`.

---

### `notify_focus(focusable) -> Result<(), String>`

**What it does:** makes the pop-up window focusable (and focuses it) or not. It is
unfocusable by design so it can never steal your typing; the page asks for focus
only while a reply box is open and gives it up when it closes. `notify_layout(0,..)`
also resets it to unfocusable when the window hides.
**invoke name:** `"notify_focus"` -> `notifyFocus()`.

---

### `notify_activate(server_id?, channel_id?, title?) -> Result<(), String>`

**What it does:** a notification card was clicked: un-minimises, shows and
focuses the `main` window. In messenger mode it opens the chat window of that
conversation instead, or the buddy list when the card names none.
**invoke name:** `"notify_activate"` -> `notifyActivate()`.

---

### `set_window_layout(kind) -> Result<(), String>`

**What it does:** switches the `main` window between the full layout and the
small single-window layout (a conversation list and one chat). It changes the
window's MINIMUM size (full 900 x 560, small 380 x 280) and, only if needed, its
size (going small shrinks a window bigger than 700 x 520 to 560 x 380; going full
grows one below the full minimum to 1200 x 800; a window the person already made
small is left alone). A maximised window is restored first. The page decides what
to draw (`lib/layout.ts`, `CompactList.tsx`). The planning is the pure,
unit-tested `window_behavior::plan_layout`.
`kind` is `full`, `small` or `panel` (messenger mode's settings and "Add someone": always 860 x 620, minimum 560 x 420).
**invoke name:** `"set_window_layout"` -> `setWindowLayout()`. See `small-window.md`.

---

### `get_edge_strip() -> StripSettings` / `set_edge_strip(settings) -> Result<StripSettings, String>`

**What it does:** the edge strip's saved settings (`enabled`, `dock` top/bottom,
`align` left/center/right, `width` 280-900 logical px, `always_visible`), stored
under `edge_strip` in `settings.json`, OFF by default. `set_edge_strip` clamps the
values, saves them, builds or destroys the strip window to match (it is an extra
browser process, so it exists only while enabled) and emits `strip:settings-changed`.
See `edge-strip.md`.
**invoke name:** `"get_edge_strip"` -> `getEdgeStrip()`, `"set_edge_strip"` -> `setEdgeStrip()`.

---

### `strip_layout(has_content) -> Result<(), String>`

**What it does:** called by the strip window whenever it has, or no longer has,
anything to show. With content (or `always_visible`) the window is placed on the
PRIMARY monitor's WORK AREA (so a bottom strip clears the taskbar) and shown
without taking focus; otherwise it is hidden and made unfocusable again. Geometry
is the pure, unit-tested `edge_strip::layout_for`.
**Errors:** the strip window is not running, or there is no primary monitor.
**invoke name:** `"strip_layout"` -> `stripLayout()`.

---

### `strip_focus(focusable) -> Result<(), String>`

**What it does:** like `notify_focus`, for the strip: focusable (and focused) only
while its reply box is open.
**invoke name:** `"strip_focus"` -> `stripFocus()`.

---

### `strip_open(server_id, channel_id) -> Result<(), String>`

**What it does:** a chip or the preview was clicked: un-minimises, shows and focuses
the `main` window and emits `strip:open` `{server_id, channel_id}` to it, which
`useServerEvents.ts` validates against what exists before switching to that server
and channel or DM. Both ids may be absent (just open the app).
**invoke name:** `"strip_open"` -> `stripOpen()`.

---

### `get_buddy_settings() -> BuddySettings` / `set_buddy_settings(settings) -> Result<BuddySettings, String>`

**What it does:** reads/writes the buddy list's saved settings (`open_at_start` and
`messenger`, both default off) under the `buddy_list` settings key. Opening at start is done in
`main.rs` setup.
**invoke names:** `"get_buddy_settings"` -> `getBuddySettings()`, `"set_buddy_settings"` -> `setBuddySettings()`.

---

### `set_messenger(on)`, `messenger_ready() -> bool`, `show_main_window(show)`

**What they do:** messenger mode (`buddy-list.md`). `set_messenger` saves the choice and changes the windows: on, the buddy list
opens and `main` hides; off, `main` returns and the list closes unless it opens at start. `messenger_ready` is called by the main
page when the PIN was right: from then on the tray icon, the shortcut and notifications mean the buddy list; it returns whether the
mode is on. `show_main_window(false)` hides `main` only in messenger mode and only while the buddy list exists, so there is never
nothing left on screen.
**invoke names:** `"set_messenger"` -> `setMessenger()`, `"messenger_ready"` -> `messengerReady()`, `"show_main_window"` -> `showMainWindow()`. UI: Settings > Window layout, the welcome window, the buddy list's buttons.

---

### `open_buddy_list() -> Result<(), String>`

**What it does:** builds the `buddy` window (250x480, normal title bar, resizable,
page `index.html?buddy=1`) or, if it exists, un-minimises and focuses it.
**invoke name:** `"open_buddy_list"` -> `openBuddyList()`.

---

### `chat_open(server_id, channel_id, title) -> Result<(), String>`

**What it does:** builds (or brings forward) the small chat window for one
conversation. The label is `chat-<fnv1a(server_id) as 8 hex>-<channel_id>`, so the
same conversation always maps to the same window. `title` only names the window
(control characters stripped, 60 chars max); the transcript comes from the main
window, which checks the conversation exists. A server id longer than 128 bytes is
refused.
**invoke name:** `"chat_open"` -> `chatOpen()`.

---

### `get_web_chats() -> Vec<WebChats>` / `set_web_chats_enabled(service, enabled)` / `set_web_chats_read(service, on)` / `set_web_chats_show_all(service, on)` / `set_web_chats_recent(service, count)` / `set_web_chats_small(service, on)` / `set_web_person_always(service, id, on)` / `rename_web_person(service, id, name)` / `remove_web_person(service, id) -> Result<WebChats, String>`

**What they do:** Discord in the buddy list (`web-chats.md`): one entry per chat service (`service` is its key, e.g. `discord`): the saved state `{service, service_name, can_read, can_small, enabled, read, show_all, recent, small, people: [{id, name, discord_name, always}], removed, removed_names, unread, news, waiting}` under the
`web_chats` settings key (`unread` and `news`, the ids of people who wrote, are live, not saved), its switches (`read`: also look at the page for who wrote; `show_all`: everybody, not only the `recent` newest and people with news; `always`: this one stays; `small`: people open as a small chat window), and changing or removing a person. Every change emits
`web-chats:changed` to the main window.
**invoke names:** `getWebChats()`, `setWebChatsEnabled()`, `setWebChatsRead()`, `setWebChatsShowAll()`, `setWebChatsRecent()`, `setWebChatsSmall()`, `setWebPersonAlways()`, `renameWebPerson()`, `removeWebPerson()`.

---

### `web_picture(service, id) -> Result<Option<String>, String>`

**What it does:** the picture of a person from a chat service, as a `data:` address, or null when none was seen this session (`web-chats.md`, "Their pictures"). Fetched without cookies
or redirects, from the service's own picture hosts only, at most 600 KB; kept in memory, never on disk.
**invoke name:** `"web_picture"` -> `webPicture()`. UI: the rows of the buddy list (`Face.tsx`).

---

### `open_web_chat(service, id) -> Result<(), String>`

**What it does:** opens (or brings forward) Discord's website in the window `web-discord` (there but hidden while Discord is on), with an id from `waiting` at that
message, or with `id` that saved person's
conversation in `web-discord-<id>`. Refused while Discord is off and for an id that is not in the list.
**invoke name:** `"open_web_chat"` -> `openWebChat()`.

### `signal_state() -> SignalState` / `signal_set_enabled(enabled)` / `signal_link()` / `signal_unlink()`

**What they do:** Signal as a linked device (`signal.md`). The state says how far it is: `off`, `getting` (download, `percent`), `starting`, `unlinked`, `linking` (`qr`), `ready` (`number`), `trouble` (`error`).
The first time it is enabled a helper program is downloaded. `signal_link` shows a new code and waits for the phone in the background. `signal_unlink` switches it off and deletes the keys from this computer.
Every change is told with the event `signal:changed` (main window).

**invoke names:** `signalState()`, `signalSetEnabled()`, `signalLink()`, `signalUnlink()`. UI: Settings -> Buddy list.

### `signal_chats() -> Vec<Chat>` / `signal_send(chat, message)` / `signal_read(chat, line)`

**What they do:** the chats as Farder's chat windows draw them; send a line; a chat is on screen up to this line (kept in memory, nobody is told).

**invoke names:** `signalChats()`, `signalSend()`, `signalRead()`. Used by `lib/connectors/signal.ts`.

---

### `get_notification_prefs() -> Result<Value, String>` / `save_notification_prefs(prefs) -> Result<(), String>`

**What it does:** reads/writes `~/.farder/notifications.json`. Default prefs
are inline (DM notifications: `"all"`, mentions: `true`, etc.). Saving also
manages the pop-up window's lifetime: `popupStyle: "skinned"` builds it, any other
style destroys it (it is a whole extra browser process). `popupContent`
(`full` / `sender` / `hidden`) is read by the client, not here.
**invoke names:** `"get_notification_prefs"` / `"save_notification_prefs"` →
`getNotificationPrefs()` / `saveNotificationPrefs()`.

---

## Group 19 — Themes (`themes.rs`)

All commands read from built-in themes (CSS embedded at compile time via
`include_str!`) or from user themes in `~/.farder/themes/`. Active theme
preference is stored in `settings.json` under `"active_theme"`.

---

### `list_themes() -> Vec<ThemeMeta>`

**What it does:** returns metadata for all built-in and user themes.
**invoke name:** `"list_themes"` → `listThemes()`.

---

### `load_theme_css(id) -> Result<String, String>`

**What it does:** returns the full CSS text for the given theme id.
**invoke name:** `"load_theme_css"` → `loadThemeCss()`.

---

### `get_active_theme() -> ActiveTheme` / `set_active_theme(id) -> Result<(), String>`

**What it does:** reads/writes the `"active_theme"` key in `settings.json`.
`get_active_theme` also returns the CSS for immediate application. `set_active_theme` and `save_user_theme` send
`theme:changed` to every window; the small ones follow it (`client/src/lib/followTheme.ts`).
**invoke names:** `"get_active_theme"` / `"set_active_theme"` → `getActiveTheme()` / `setActiveTheme()`.

---

### `fork_theme(base_id, new_id, name) -> Result<String, String>`

**What it does:** copies the CSS of `base_id` to a new user theme at
`~/.farder/themes/<new_id>/`, writes `theme.json`, and returns the CSS.
**invoke name:** `"fork_theme"` → `forkTheme()`.

---

### `save_user_theme(id, css) -> Result<(), String>`

**What it does:** overwrites the CSS file of user theme `id`. Fails if `id`
belongs to a built-in theme.
**invoke name:** `"save_user_theme"` → `saveUserTheme()`.

---

### `add_theme_asset(theme_id, source_path, target_filename) -> Result<String, String>`

**What it does:** copies a file into a user theme's asset directory and returns
a relative `url(...)` string suitable for use in CSS.
**invoke name:** `"add_theme_asset"` → `addThemeAsset()`.

---

### `read_icon_picture(path) -> Result<String, String>`

**What it does:** reads a picture the person chose or dropped on an icon (`skins.md`, "Icons") and returns it as a `data:` address. Refuses files above 10 MB and
anything that is not a PNG, JPEG, WEBP or GIF by its first bytes.
**invoke name:** `"read_icon_picture"` → `readIconPicture()`. UI: "Change icons" in the menu on your own name, and in Settings, Appearance.

---

### `delete_user_theme(id) -> Result<(), String>` / `rename_user_theme(id, new_name) -> Result<(), String>`

**invoke names:** `"delete_user_theme"` / `"rename_user_theme"` →
`deleteUserTheme()` / `renameUserTheme()`.

---

### `get_theme_order() -> Vec<String>` / `set_theme_order(ids) -> Result<(), String>`

**What it does:** reads/writes the `"theme_order"` key (a JSON array of theme
ids) in `settings.json`, used to let users drag-reorder the theme list.
**invoke names:** `"get_theme_order"` / `"set_theme_order"` → `getThemeOrder()` / `setThemeOrder()`.

---

### `open_themes_folder() -> Result<(), String>`

**What it does:** opens `~/.farder/themes/` in the OS file manager.
**invoke name:** `"open_themes_folder"` → `openThemesFolder()`.

---

## Group 20 — GIF search / Tenor (`tenor.rs`)

---

### `tenor_search(query, limit, pos) -> Result<TenorSearchResult, String>`

**What it does:** queries the Tenor v2 API with the stored or default API key.
`pos` is the pagination cursor from a previous result's `next` field.
**Side effects:** outbound HTTPS request from the Tauri process (NOT proxied
through the server, unlike `fetch_url`).
**invoke name:** `"tenor_search"`. (No TS wrapper in `tauri-bridge.ts` — called
directly by the GIF picker component.)

---

### `tenor_trending(limit) -> Result<TenorSearchResult, String>`

**What it does:** fetches Tenor trending GIFs.
**invoke name:** `"tenor_trending"`.

---

### `get_gif_search_settings() -> GifSearchSettings` / `set_gif_search_settings(settings) -> Result<(), String>`

**What it does:** reads/writes GIF search settings from `settings.json` keys
`gif_search_enabled`, `gif_search_content_filter`, and `gif_search_user_key`.
**invoke names:** `"get_gif_search_settings"` / `"set_gif_search_settings"` →
`getGifSearchSettings()` / `setGifSearchSettings()`.

---

## Group 21 — Translation (`translation.rs`)

Translation is powered by locally-downloaded Bergamot/OPUS models.

---

### `get_translation_settings() -> TranslationSettings` / `set_translation_settings(settings) -> Result<(), String>`

**What it does:** reads/writes translation settings from `settings.json` (keys:
`translation_enabled`, `translation_default_target`, `translation_seen_first_run`,
`translation_user_overrides`, `translation_names`, `translation_server_languages`: server id to language or `"none"`,
see `translation-names.md`).
**invoke names:** `"get_translation_settings"` / `"set_translation_settings"` →
`getTranslationSettings()` / `setTranslationSettings()`.

---

### `list_available_pairs() -> Vec<LangPair>`

**What it does:** returns the hard-coded list of downloadable language-pair models.
**invoke name:** `"list_available_pairs"`.

---

### `download_model(pair) -> Result<(), String>`

**What it does:** downloads model, vocab, and lexical shortlist files from the
Bergamot CDN for the given `{ src, trg }` language pair into
`~/.farder/translation-models/<src>-<trg>/`. Language code is validated (2–8
lowercase ASCII chars only).
**Side effects:** network I/O; writes model files to disk.
**invoke name:** `"download_model"`.

---

### `list_local_models() -> Vec<LocalModel>`

**What it does:** scans `~/.farder/translation-models/` and returns metadata
for any fully-downloaded model pairs.
**invoke name:** `"list_local_models"`.

---

### `delete_model(pair) -> Result<(), String>`

**What it does:** removes the model directory for `pair`.
**Side effects:** disk delete.
**invoke name:** `"delete_model"`.

---

### `get_model_paths(pair) -> Result<ModelPaths, String>`

**What it does:** returns the absolute file paths for model, vocab (or
split src/trg vocabs), and lex files for `pair`. Needed by the JS-side
translation worker to load the model from disk.
**Returns:** `ModelPaths { model, vocab?, src_vocab?, trg_vocab?, lex }`.
**invoke name:** `"get_model_paths"`.

---

## Group 22 — Book (sticker/emoji library) (`book.rs`)

The Book is a local image library (PNG/JPG/GIF/WebP, max 2 MB total) that
lives in `~/.farder/book/`. Items have a `server_files` map so that when an
item is used as a reaction on a specific server it can be re-used by `file_id`
without re-uploading.

---

### `book_list_items() -> Result<Vec<BookItem>, String>`

**What it does:** reads `~/.farder/book/items.json` and returns all items.
**invoke name:** `"book_list_items"`.

---

### `book_upload_item(file_path, name) -> Result<BookItem, String>`

**What it does:** copies the file into `~/.farder/book/files/` (enforces
allowed extensions and 2 MB cap), detects animation, records dimensions, and
appends the item to `items.json`.
**Side effects:** disk write; enforces size quota (rejects if over `MAX_BOOK_BYTES`).
**invoke name:** `"book_upload_item"`.

---

### `book_delete_item(id) -> Result<(), String>`

**What it does:** removes the item from `items.json` and deletes its file from
`~/.farder/book/files/`.
**Side effects:** disk delete.
**invoke name:** `"book_delete_item"`.

---

### `book_rename_item(id, name) -> Result<BookItem, String>`

**What it does:** updates the `name` field of the item in `items.json`.
**invoke name:** `"book_rename_item"`.

---

### `book_get_file_for_server(state, id, server_id) -> Result<u64, String>`

**What it does:** returns the cached `file_id` for this item on `server_id`, or
uploads the file to the server (via `upload_file_internal`) and caches the
returned `file_id` in `server_files` for future calls.
**Side effects:** may upload a file; writes updated `items.json` to disk.
**Connects to:** `upload_file_internal` in `commands.rs`.
**invoke name:** `"book_get_file_for_server"`.

---

### `book_migrate_legacy_favorites() -> Result<Vec<BookItem>, String>`

**What it does:** one-time migration — reads the old `favorites.json` index,
copies each image into the book, and returns the migrated items. Safe to call
repeatedly (already-migrated items are skipped by hash).
**invoke name:** `"book_migrate_legacy_favorites"`.

---

### `book_upload_sealed(state, server_id, channel_id, item_id) -> Result<SealedUploadOutcome, String>`

**What it does:** Uploads a sticker or emoji locked, for one message in a private conversation. Unlike `book_get_file_for_server` nothing is
remembered: each message has its own key.
**invoke name:** `"book_upload_sealed"` → `bookUploadSealed()`.

---

### `book_save_from_url(state, server_id, file_id, name, key) -> Result<BookItem, String>`

**What it does:** saves a picture from a message into the book (`key`: of a private conversation, it is unlocked and checked first);
checks its kind and size, and returns the `BookItem`.
**Side effects:** downloads the file from the server; disk write.
**invoke name:** `"book_save_from_url"`.

---

### `book_item_absolute_path(id) -> Result<String, String>`

**What it does:** returns the absolute filesystem path for a book item's image
file, for use in contexts where a file path is needed rather than a data URL.
**invoke name:** `"book_item_absolute_path"`.

---

## Group 23 — Local server management

These commands spawn and manage `farder-server` child processes on the local
machine. A "local server" is a full server process managed by the Tauri app.

---

### `create_local_server(app, state, procs, name, template, privacy, icon_path, relay_mode, relay_addr, relay_fp) -> Result<Value, String>`

**What it does:** spawns a `farder-server` child process using `server_manager`,
connects as owner (no invite needed -- first connection auto-claims ownership on
a fresh server), optionally saves a server avatar, fetches initial server info,
and returns the full connect result plus the assigned address.  Supports two
connectivity modes selected by `relay_mode`:
- `"direct"` -- direct local bind (legacy behaviour); polls for readiness up to 5 s.
- `"farder"` -- uses the built-in Farder default relay; retries the relay
  connection for up to 30 s while the server registers.
- `"selfhost"` -- connects through a caller-supplied relay at `relay_addr` with
  certificate fingerprint `relay_fp` (64 hex chars / 32 bytes).

**Parameters:**
- `template` -- one of `"blank"`, `"friend-group"`, `"gaming-community"`, `"organization"`, `"public-community"`.
- `privacy` -- passed through to `spawn_server`.
- `icon_path` -- optional local image path for the server avatar.
- `relay_mode` -- `"direct"` | `"farder"` | `"selfhost"`.
- `relay_addr` -- host:port of the relay (self-host mode only; ignored otherwise).
- `relay_fp` -- 64-char hex certificate fingerprint (self-host mode only).

**Returns:** `{ address, server_name, member_count, channels, categories, roles, owner_public_key, relayed }`.
`address` is `"127.0.0.1:<port>"` for direct or a `farder://` relay link for relayed servers.
**Side effects:** spawns a child OS process; establishes a connection; writes
`servers.json`; may write a server avatar file.
**Gotcha:** duplicate name check (same name as existing local server) returns an
error to prevent two processes from sharing one SQLite database. A server never gets a folder that has a server
in it (one removed from the list, or another account's): the folder becomes `<name>-2`, `-3`, ... Folders are in
`<app data>/farder/servers/`, or `<FARDER_DATA>/hosted/` for a copy started with `FARDER_DATA`.
**invoke name:** `"create_local_server"` → `createLocalServer()`.

---

### `stop_local_server(procs, port) -> Result<(), String>`

**What it does:** signals and waits for the server process on `port` to stop.
**invoke name:** `"stop_local_server"` → `stopLocalServer()`.

---

### `get_local_servers(procs) -> Vec<ManagedServer>`

**What it does:** returns all currently running locally-managed server processes.
**invoke name:** `"get_local_servers"` → `getLocalServers()`.

---

### `list_templates() -> Vec<Value>`

**What it does:** returns the hard-coded list of available server templates.
No disk or network I/O.
**invoke name:** `"list_templates"` → `listTemplates()`.

---

### `restart_local_servers(procs) -> Vec<ServerEntry>`

**What it does:** called at app startup. Reads `servers.json`, kills any orphan
`farder-server` processes whose `--db` flag matches each local server's data
directory (`pgrep -af` on Unix; a PowerShell `Get-CimInstance` + `Stop-Process`
on Windows, `server_manager::reap_orphans_windows`), respawns each local server,
and updates `servers.json`. A direct server tries its previous port first
(`server_manager::pick_port`), so its address stays the same across restarts;
it only changes if that port is taken. A server this app still runs (only its page was loaded again) is
ended first and says goodbye. Remote servers are passed through unchanged,
and so is a local server that could not be started this time.
**Side effects:** may kill orphan OS processes; spawns child processes;
rewrites `servers.json`.
**invoke name:** `"restart_local_servers"` → `restartLocalServers()`.

---

## Group 24 — Screen sharing: who compresses, and the preview (`screenshare.rs`)

No server connection is needed. See `docs/modules/screenshare-capture-codec.md` for how it works.

---

### `get_video_encoder() -> (Choice, Option<Running>)`

**What it does:** the choice (`"gpu"`, the default, or `"cpu"`), and what the sharing that goes on now really uses:
`{ by, name, instead }`, null when nothing is shared. `name` is the graphics card's encoder; `instead` is the reason when the
processor does it although the graphics card was chosen. The same object is the payload of `voice://share-encoder`.
**invoke name:** `"get_video_encoder"` → `getVideoEncoder()`; Settings > Voice > "Screen sharing uses".

### `set_video_encoder(by) -> Result<(), String>`

**What it does:** saves the choice for this computer. Counts from the next sharing.
**invoke name:** `"set_video_encoder"` → `setVideoEncoder(by)`.

---

### `start_screenshare_preview(app, fps, max_width, max_height) -> Result<(), String>`

**What it does:** starts a local screen-capture and H.264 encode loop. Picks the
first available display source from the platform backend (Windows Graphics
Capture on Windows; mock gradient frames on other platforms). Spawns a dedicated
thread that constructs a `VideoEncoder` (which is `!Send` and must stay on its
own thread), then continuously captures frames, encodes them to Annex-B H.264,
and emits each as a `screenshare:frame` Tauri event with a base64 payload.
Forces a keyframe at loop start so a fresh WebCodecs decoder can begin decoding
immediately.

**Parameters:**
- `fps` — frame rate.
- `max_width`, `max_height` — the picture is shrunk to fit.

**Returns:** `Ok(())` once the capture and encode thread are running.
**Errors:**
- `"a screenshare preview is already running"` — only one preview at a time.
- Backend `start_capture` failure (no capture sources, bad format, WGC API error).

**Side effects:** calls `make_display_backend()` and `backend.start_capture()`;
stores the `ActivePreview` in a process-global static slot; spawns one
`std::thread` (the encode loop); emits `screenshare:frame` events until stopped.

**Connects to:** `ScreensharePreview.tsx` via the `screenshare:frame` event.
**invoke name:** `"start_screenshare_preview"` → `startScreensharePreview(fps, maxWidth, maxHeight)`.

---

### `stop_screenshare_preview() -> Result<(), String>`

**What it does:** stops the active preview. Sets the encode loop's stop flag
(causing `run_encode_loop` to exit on its next iteration) and calls
`backend.stop_capture()` (which tears down the WGC session or joins the mock
generator thread). Idempotent — calling when no preview is running is a no-op.

**Returns:** `Ok(())` always (unless the internal mutex is poisoned).
**Side effects:** takes `ActivePreview` from the static slot; sets the `AtomicBool`
stop flag; calls `backend.stop_capture()`. After this returns, the encode thread
will exit and no further `screenshare:frame` events will be emitted.

**invoke name:** `"stop_screenshare_preview"` → `stopScreensharePreview()`.

---

## State it owns

| Field / variable | Type | What it tracks, when it's mutated |
|---|---|---|
| `AppState::signing_key_bytes` | `Mutex<Option<[u8;32]>>` | Loaded signing key; mutated by `create_identity` / `unlock_identity` / `migrate_plaintext_identity` / `restore_identity` |
| `AppState::servers` | `Mutex<HashMap<String, Arc<ServerConnection>>>` | Live server connections; mutated by `connect_server` / `disconnect_server` / `create_local_server` |
| `RECORDING` | `AtomicBool` (static) | Whether a recording is in progress |
| `RECORDING_PATH` | `Mutex<Option<String>>` (static) | Path to the in-progress WAV file |
| `~/.farder/identity.key` | disk | 32-byte Ed25519 signing key |
| `~/.farder/profile.json` | disk | Display name, bio, banner color |
| `~/.farder/avatar.png` | disk | Local user avatar |
| `~/.farder/settings.json` | disk | All app settings (voice mode, last server, PTT key, theme, etc.) |
| `~/.farder/servers.json` | disk | Persisted server list + local server configs |
| `~/.farder/favorites.json` | disk | Favorites index |
| `~/.farder/notifications.json` | disk | Notification preferences |
| `~/.farder/book/items.json` | disk | Book item index |
| `~/.farder/profile_overrides/<safe_server_id>.img` | disk | Per-server avatar override (raw image bytes); written by `set_server_avatar_override`, cleared by `clear_server_avatar_override` |
| `~/.farder/profile_cache/<hash>` | disk | Verified signed-profile blobs keyed by SHA-256 hash; written by `get_member_profile` on a network fetch; corrupt entries auto-deleted |
| `~/.farder/pushed_profiles.json` | disk | Map of `server_id → last successfully pushed profile hash`; owned by `profile_sync.rs` |
| `LINK_EMBED_CACHE` | `OnceLock<Mutex<HashMap<String, (Instant, EmbedOutcome)>>>` (static) | Per-session embed cache, 5-minute TTL; written by `get_link_embed` |
| `ACTIVE` (screenshare) | `OnceLock<Mutex<Option<ActivePreview>>>` (static in `screenshare.rs`) | The single active preview (stop flag + backend); set by `start_screenshare_preview`, cleared by `stop_screenshare_preview` |

## Integration map

- **`bridge.rs`** — `send_request` is called by every server-facing command;
  `spawn_event_reader` is called by `connect_server` and `create_local_server`.
- **`voice/mod.rs`** (`VoiceController`) — called directly by `voice_join`,
  `voice_leave`, `voice_set_mute`, `voice_set_deafen`, `voice_get_state`,
  `voice_set_peer_volume`; `voice/keys.rs` for `voice_hold_talk` and `voice_typing`.
- **`voice_bridge.rs`** (`QuinnServerSession`) — constructed inside `voice_join`
  to give the controller a handle to send stream datagrams.
- **`server_manager.rs`** — called by `create_local_server`, `stop_local_server`,
  `get_local_servers`, `restart_local_servers`.
- **`farder_crypto`** — used by `dm_encrypt`/`dm_decrypt`, by the
  `identity.rs` `IdentityStore` commands (Argon2id + AES-256-GCM, BIP39
  recovery), and by `connect_and_authenticate` inside `connect_server`.
- **`profile_sync.rs`** — called by `set_avatar`, `set_profile_status`,
  `set_server_avatar_override`, `clear_server_avatar_override`, and
  `get_member_profile`. Owns the effective-profile logic (override priority,
  `pushed_profiles.json`, avatar validation, signed-profile build and push).
- **`tauri-bridge.ts`** — every command's typed TypeScript wrapper; the
  `invoke("X")` strings here must match the Rust function names and the
  `generate_handler!` entries in `main.rs`.
- **`screenshare.rs`** (`DisplayBackend`, `VideoEncoder`, `run_encode_loop`) — called by
  `start_screenshare_preview` / `stop_screenshare_preview`; see
  `docs/modules/screenshare-capture-codec.md`.

## Known gotchas

- **Duplicate voice-join commands:** both `join_voice`/`leave_voice`/`get_voice_state`
  and `join_channel_media`/`leave_channel_media`/`get_media_state` send the same
  `ServerRequest` variants. They are both registered in `generate_handler!`. If
  you add roster-join logic, update both or clearly deprecate one set.
- **`set_category` encoding:** `update_channel` uses a two-value flag pair to
  distinguish "don't touch category" from "remove from category". This is
  invisible to the TS caller because `updateChannel()` in `tauri-bridge.ts`
  computes `setCategory` automatically. Do not pass `setCategory` manually from
  new call sites.
- **Tenor API key:** `tenor.rs` has `const TENOR_DEFAULT_KEY: &str = "REPLACE_WITH_REAL_KEY"`. This is intentionally left as a placeholder for local development; ship with a real key or users cannot search GIFs.
- **File upload uses its own QUIC stream:** `upload_file` and `add_favorite` open
  a fresh bi-directional QUIC stream instead of using the `bridge::send_request`
  path. Do not confuse the two code paths when debugging transfer failures.
- **`RECORDING` is process-global:** `start_recording` / `stop_recording` use a
  pair of `static` variables (`AtomicBool` + `Mutex<Option<String>>`). Only one
  recording can be active at a time across the whole app; calling `start_recording`
  twice returns an error.
- **`restart_local_servers` may rewrite ports:** a direct server gets another port when its old
  one is taken. Any in-flight `server_id` strings (which are `"ip:port"`) from a
  previous session become stale after this call.
- **Public-key format in member/moderation commands:** `parse_public_key` strips
  a `"vk_"` prefix if present. Always pass keys in `"vk_<hex>"` format from the
  frontend (matching the form stored in `VoiceState::peers` and `MemberInfo`).
  Passing a raw JSON `{bytes}` object will silently fail the hex decode.

---

### `submit_event(state, server_id, log_server_id, channel_id, content, reply_to, attachments) -> Result<EventAcceptedResult, String>`

**What it does:** builds and signs a `MessagePosted` event (carrying optional
`AttachmentCap`s) using the local device subkey, then submits it to the server
via `ServerRequest::SubmitEvent`. On first use for a given `(log_server_id,
device)` pair, automatically submits a `DeviceAuthorized` event first
(authorizing the device subkey under the identity key). Chain state —
`next_seq`, `last_event_hash`, `lamport`, `authorized` — is persisted in
`~/.farder/servers/<log_server_id>/device_state.json` and is advanced ONLY after
`EventAccepted` is returned by the server, so a failed submit does not desync the
chain.

**Params:**
- `server_id: String` — connection key (address) — routes the request to the right server.
- `log_server_id: String` — genesis hash — stamps `EventCore.server_id` and keys the device chain.
- `channel_id: u64` — target channel.
- `content: String` — message text.
- `reply_to: Option<String>` — event-hash of the event being replied to, or `null`. `MessageInput` takes it from the target message's `event_hash` (`MessageInfo.event_hash`) via `chooseReplyTarget` (`client/src/lib/replyTarget.ts`); a target with no hash (pre-log row) is posted top-level with a "too old to reply to" toast. Sealed (E2EE) replies are still dropped — TODO(#19).
- `attachments: Vec<AttachmentCapInput>` — cap descriptors for staged-file attachments; each is `{ contentHash: String, declaredType: String, size: u64 }`. The command stamps `uploader` from the caller's unlocked identity before embedding the caps in the event. Pass `[]` for messages with no file attachments.

**`AttachmentCapInput` struct** (defined in `commands.rs`, deserializable from camelCase JSON):
```
AttachmentCapInput { content_hash: String, declared_type: String, size: u64 }
```

**Returns:** `{ event_hash: String, timestamp: u64 }` (`EventAcceptedResult`).

**ServerRequest:** `SubmitEvent { event }` → `ServerResponse::EventAccepted { event_hash, timestamp }`.

**Lost-answer recovery:** if the message submit is refused with `"non-contiguous seq"` / `"prev does not link to the chain head"` (the server accepted an earlier event but the answer never arrived), the command sends `GetOwnChainHead`, adopts the head only if `farder_e2ee_client::adopt_own_chain_head` verifies it (signed by this device, our identity + device, ahead of our head), persists the new chain state, re-signs the message on it and submits it ONCE more (`chain_recover_once`). Otherwise the original error is returned. No new command.

**invoke name:** `"submit_event"` → `submitEvent()` in `client/src/lib/tauri-bridge.ts`.

---

### `redact_attachment(state, server_id, log_server_id, content_hash) -> Result<EventAcceptedResult, String>`

**What it does:** builds and signs an `AttachmentRedacted` event using the local device subkey, then submits it to the server via `ServerRequest::SubmitEvent`. On first use for a given `(log_server_id, device)` pair, automatically submits a `DeviceAuthorized` event first (same as `submit_event`). Chain state — `next_seq`, `last_event_hash`, `lamport`, `authorized` — is persisted in `~/.farder/servers/<log_server_id>/device_state.json` and is advanced ONLY after `EventAccepted` is returned by the server.

**Params:**
- `server_id: String` — connection key (address) — routes the request to the right server.
- `log_server_id: String` — genesis hash — stamps `EventCore.server_id` and keys the device chain.
- `content_hash: String` — hex SHA-256 of the attachment bytes to redact.

**Returns:** `{ event_hash: String, timestamp: u64 }` (`EventAcceptedResult`).

**ServerRequest:** `SubmitEvent { event }` → `ServerResponse::EventAccepted { event_hash, timestamp }`.

**invoke name:** `"redact_attachment"` → `redactAttachment()` in `client/src/lib/tauri-bridge.ts`.

---

### `join_log_server(state, server_id, log_server_id, invite_code) -> Result<(), String>`

**What it does:** emits a self-signed `MemberJoined` event so the joining client
becomes a recognized log member who can post messages on a mesh server. On first
call for a given `(log_server_id, device)` pair, automatically emits a
`DeviceAuthorized` event first (same as `submit_event`). Resolves the invite code
to its `InviteCreated` event hash via `ServerRequest::ResolveInvite`, then builds
and submits a `MemberJoined { member, invite }` event. Chain state — `next_seq`,
`last_event_hash`, `lamport`, `authorized`, `joined` — is persisted in
`~/.farder/servers/<log_server_id>/device_state.json` and is advanced ONLY after
`EventAccepted` is returned. An "already a member" rejection is treated as success
(idempotent). If `ds.joined` is already true it asks the server (`GetMembershipStatus`): a member or pending
joiner returns at once without sending events; "none" (the member was KICKED since, which ends membership
in the log but does not revoke the device) clears the note and posts a new `MemberJoined`. Before 2026-11-28
the note was trusted, so a kicked friend who rejoined was outside the signed history and kept a `vk_...` name.

**Params:**
- `server_id: String` — connection key (address) — routes requests to the right server.
- `log_server_id: String` — genesis hash — stamps events and keys the device chain.
- `invite_code: String` — the invite code used when connecting (from the invite link).

**Returns:** `()` on success.

**Side effects:** may emit up to two events — `DeviceAuthorized` (first use only)
and `MemberJoined` — via `ServerRequest::SubmitEvent`. Also sends
`ServerRequest::ResolveInvite` to look up the invite event hash.

**invoke name:** `"join_log_server"` → `joinLogServer()` in `client/src/lib/tauri-bridge.ts`.

---

### `approve_member(state, server_id, log_server_id, member) -> Result<(), String>`

Emit a signed `MemberApproved { member }` event on behalf of the approver.

**Parameters:**
- `server_id: String` — connection address, routes the request.
- `log_server_id: String` — genesis hash, stamps events and keys the device chain.
- `member: String` — hex public key of the target member to approve.

**Returns:** `()` on success.

**Side effects:** may emit `DeviceAuthorized` (first use) and `MemberApproved` via `ServerRequest::SubmitEvent`. Identity must be unlocked.

**invoke name:** `"approve_member"` → `approveMember()` in `client/src/lib/tauri-bridge.ts`.

---

### `deny_member(state, server_id, log_server_id, member) -> Result<(), String>`

Emit a signed `MemberRemoved { member }` event to deny or remove a member.

**Parameters:**
- `server_id: String` — connection address.
- `log_server_id: String` — genesis hash.
- `member: String` — hex public key of the target member.

**Returns:** `()` on success.

**Side effects:** may emit `DeviceAuthorized` (first use) and `MemberRemoved` via `ServerRequest::SubmitEvent`. Identity must be unlocked.

**invoke name:** `"deny_member"` → `denyMember()` in `client/src/lib/tauri-bridge.ts`.

---

### `get_membership_status(state, server_id) -> Result<String, String>`

Query the caller's membership status on the given server.

**Parameters:**
- `server_id: String` — connection address.

**Returns:** `"member"` | `"pending"` | `"none"`.

**Side effects:** sends `ServerRequest::GetMembershipStatus`. Allowed for non-members (so a pending joiner can poll their own status).

**invoke name:** `"get_membership_status"` → `getMembershipStatus()` in `client/src/lib/tauri-bridge.ts`.

---

### `get_pending_members(state, server_id) -> Result<Vec<MemberInfo>, String>`

Return the list of members currently awaiting approval.

**Parameters:**
- `server_id: String` — connection address.

**Returns:** `Vec<MemberInfo>` — zero or more pending members.

**Side effects:** sends `ServerRequest::GetPendingMembers`. Gated server-side to holders of `KICK_MEMBERS` permission and the owner.

**invoke name:** `"get_pending_members"` → `getPendingMembers()` in `client/src/lib/tauri-bridge.ts`.

---

### `add_bot(state, server_id, coin_id, label) -> Result<(), String>`

Register a new ticker bot on the server. Owner-gated server-side.

**Parameters:**
- `server_id: String` — connection address.
- `coin_id: String` — CoinGecko coin id (e.g. `"bitcoin"`, `"ethereum"`). The server trims whitespace and lowercases the value before storage; it must match `[a-z0-9-]` and be ≤64 characters after normalization.
- `label: String` — display label for the bot (e.g. `"BTC"`). Trimmed server-side; must be 1–64 characters after trimming.

**Returns:** `()` on success; `Error` if either field fails the validation above.

**Side effects:** sends `ServerRequest::AddBot`. The bot appears in the member roster with `is_bot=true` and `presence.kind="Ticker"`. The price poller starts broadcasting its presence within one tick (≤ the configured poll interval, default 60 s).

**invoke name:** `"add_bot"` → `addBot()` in `client/src/lib/tauri-bridge.ts`.

---

### `add_custom_bot(state, server_id, name, source_url, value_path, unit) -> Result<(), String>`

Register a new custom-monitor bot on the server. MANAGE_SERVER-gated server-side.

**Parameters:**
- `server_id: String` — connection address.
- `name: String` — display name for the bot (1–64 characters after trimming).
- `source_url: String` — JSON API endpoint; must start with `http://` or `https://` and be ≤2048 characters.
- `value_path: String` — dot-separated key chain into the JSON response (e.g. `data.players`); 1–256 characters.
- `unit: Option<String>` — optional unit label appended to the value in presence (e.g. `"players"`); trimmed and capped at 24 characters. Pass `null` to omit.

**Returns:** `()` on success; `Error` if validation fails or permission denied.

**Side effects:** sends `ServerRequest::AddCustomBot`. The bot appears in the member roster with `is_bot=true` and broadcasts the polled value as its presence within one tick (≤ the configured poll interval).

**invoke name:** `"add_custom_bot"` → `addCustomBot()` in `client/src/lib/tauri-bridge.ts`.

---

### `remove_bot(state, server_id, bot_public_key) -> Result<(), String>`

Remove a ticker bot from the server. Owner-gated server-side.

**Parameters:**
- `server_id: String` — connection address.
- `bot_public_key: String` — `vk_<hex>` string identifying the bot (use `publicKeyToString(member.public_key)` on the TS side).

**Returns:** `()` on success.

**Side effects:** sends `ServerRequest::RemoveBot`. The bot is removed from the member roster.

**invoke name:** `"remove_bot"` → `removeBot()` in `client/src/lib/tauri-bridge.ts`.

---

### `get_bot_poll_interval(state, server_id) -> Result<u64, String>`

Return the current bot price-poll interval for the server in seconds.

**Parameters:**
- `server_id: String` — connection address.

**Returns:** the current interval in seconds. Defaults to 60 if unset; never below 30 (the server floors any stored value at 30 when reading).

**Side effects:** sends `ServerRequest::GetBotPollInterval` → reads `ServerResponse::BotPollInterval { secs }`. No authentication gate — any connected member may call this.

**invoke name:** `"get_bot_poll_interval"` → `getBotPollInterval(serverId)` in `client/src/lib/tauri-bridge.ts`.

---

### `set_bot_poll_interval(state, server_id, secs) -> Result<(), String>`

Set the bot price-poll interval for the server. MANAGE_SERVER-gated (owner or members with that permission).

**Parameters:**
- `server_id: String` — connection address.
- `secs: u64` — desired interval in seconds. Values below 30 are silently clamped to 30 server-side (stored as 30, not as the raw value).

**Returns:** `()` on success; `Error` on permission denial.

**Side effects:** sends `ServerRequest::SetBotPollInterval { secs }` → persists the (clamped) value in the `server_settings` KV table under key `"bot_poll_interval"`. The poll loop reads this value live each cycle, so the change takes effect on the next sleep (no restart required). Returns `ServerResponse::Ok`.

**invoke name:** `"set_bot_poll_interval"` → `setBotPollInterval(serverId, secs)` in `client/src/lib/tauri-bridge.ts`.

---

### `add_bot_alert(state, server_id, bot_public_key, metric, comparator, threshold) -> Result<(), String>`

Add a price alert for a bot. MANAGE_SERVER-gated server-side.

**Parameters:**
- `server_id: String` — connection address.
- `bot_public_key: String` — `"vk_<hex>"` string identifying the bot.
- `metric: String` — `"price_usd"` or `"change_24h"`.
- `comparator: String` — `"above"` or `"below"`.
- `threshold: f64` — the threshold value.

**Returns:** `()` on success; `Error` on permission denial or invalid metric/comparator.

**Side effects:** sends `ServerRequest::AddBotAlert { bot_public_key, metric, comparator, threshold }`. The server inserts a `bot_alerts` row with `armed=1`.

**invoke name:** `"add_bot_alert"` → `addBotAlert(serverId, botPublicKey, metric, comparator, threshold)` in `client/src/lib/tauri-bridge.ts`.

---

### `remove_bot_alert(state, server_id, alert_id) -> Result<(), String>`

Remove a price alert by id. MANAGE_SERVER-gated server-side.

**Parameters:**
- `server_id: String` — connection address.
- `alert_id: i64` — the alert id as returned by `list_bot_alerts`.

**Returns:** `()` on success; `Error` on permission denial.

**Side effects:** sends `ServerRequest::RemoveBotAlert { alert_id }`. No-op server-side if the id does not exist.

**invoke name:** `"remove_bot_alert"` → `removeBotAlert(serverId, alertId)` in `client/src/lib/tauri-bridge.ts`.

---

### `list_bot_alerts(state, server_id, bot_public_key) -> Result<Vec<BotAlertInfo>, String>`

List all price alerts for a bot. MANAGE_SERVER-gated server-side.

**Parameters:**
- `server_id: String` — connection address.
- `bot_public_key: String` — `"vk_<hex>"` string identifying the bot.

**Returns:** `Vec<BotAlertInfo>` — zero or more alerts. Each entry: `{ id: i64, metric: String, comparator: String, threshold: f64 }`. The internal `armed` flag is not exposed.

**Side effects:** sends `ServerRequest::ListBotAlerts { bot_public_key }` → reads `ServerResponse::BotAlerts { alerts }`.

**invoke name:** `"list_bot_alerts"` → `listBotAlerts(serverId, botPublicKey)` in `client/src/lib/tauri-bridge.ts`.

---

### `subscribe_bot(state, server_id, bot_public_key) -> Result<(), String>`

Subscribe the authenticated user to alert DMs for a bot. No permission gate — any connected member may subscribe.

**Parameters:**
- `server_id: String` — connection address.
- `bot_public_key: String` — `"vk_<hex>"` string identifying the bot.

**Returns:** `()` on success. Idempotent — subscribing twice is a no-op.

**Side effects:** sends `ServerRequest::SubscribeBot { bot_public_key }`. The server uses the authenticated caller's key as the subscriber (the client cannot specify a different subscriber).

**invoke name:** `"subscribe_bot"` → `subscribeBot(serverId, botPublicKey)` in `client/src/lib/tauri-bridge.ts`.

---

### `unsubscribe_bot(state, server_id, bot_public_key) -> Result<(), String>`

Unsubscribe the authenticated user from alert DMs for a bot. No permission gate.

**Parameters:**
- `server_id: String` — connection address.
- `bot_public_key: String` — `"vk_<hex>"` string identifying the bot.

**Returns:** `()` on success. No-op if not subscribed.

**Side effects:** sends `ServerRequest::UnsubscribeBot { bot_public_key }`.

**invoke name:** `"unsubscribe_bot"` → `unsubscribeBot(serverId, botPublicKey)` in `client/src/lib/tauri-bridge.ts`.

---

### `list_my_subscriptions(state, server_id) -> Result<Vec<String>, String>`

List the public keys of all bots the authenticated user is subscribed to. No permission gate.

**Parameters:**
- `server_id: String` — connection address.

**Returns:** `Vec<String>` — public key strings (`"vk_<hex>"`) of subscribed bots, converted from `PublicKey` by the command.

**Side effects:** sends `ServerRequest::ListMySubscriptions` → reads `ServerResponse::MySubscriptions { bot_public_keys }`.

**invoke name:** `"list_my_subscriptions"` → `listMySubscriptions(serverId)` in `client/src/lib/tauri-bridge.ts`.

---

## Group 16 — Incoming webhooks

Five commands for incoming webhooks on a channel. The four management commands are **MANAGE_SERVER-gated** on the server. A webhook is an HTTP endpoint that any external caller can POST to in order to post a message into a specific channel. The token is a secret; it is shown only at creation/rotation time and never retrievable after that.

---

### `relay_webhook_base() -> Option<String>`

The ingest base URL for incoming webhooks: this build's default relay IP on the relay's webhook port (`DEFAULT_RELAY_WEBHOOK_PORT` = 8080, matching `farder-relay --webhook-bind`'s default). E.g. `"http://203.0.113.42:8080"`.

**Params:** none. Synchronous, no state — it reads the compile-time `DEFAULT_RELAY` constant.

**Returns:** `Some(base)`, or `None` when the build carries no default relay (webhooks need the relay's inbound HTTP, so there is no address to hand out). Callers build the full URL as `<base>/webhook/<server_id_hex>/<token>` using the `server_id_hex` from `create_webhook` / `regenerate_webhook_token`.

**Side effects:** none.

**invoke name:** `"relay_webhook_base"` → `relayWebhookBase()` in `client/src/lib/tauri-bridge.ts`. `ChannelSettingsDialog` fetches it when the Webhooks tab opens; this is the only place the ingest URL is built, so moving the relay means editing `default_relay.rs` alone.

---

### `create_webhook(state, server_id, channel_id, name) -> Result<WebhookTokenResult, String>`

Create an incoming webhook for a channel.

**Parameters:**
- `server_id: String` — connection address string.
- `channel_id: u64` — the target channel. Must exist.
- `name: String` — display name for the webhook (1–64 chars after trimming).

**Returns:** `WebhookTokenResult { id: i64, token: String, server_id_hex: Option<String> }`. The `token` is a 64-hex (256-bit) secret shown **once**; it is write-only in the database after this call. `server_id_hex` is the relay's routing id (used to build the ingest URL `POST /webhook/<server_id_hex>/<token>`) — `null` for direct (non-relay) servers.

**Side effects:** inserts a row into `webhooks`; generates a fresh Ed25519 keypair per webhook (the public key is the webhook's author identity, never a roster member). Sends `ServerRequest::CreateWebhook { channel_id, name }` → reads `ServerResponse::WebhookToken { id, token, server_id_hex }`.

**invoke name:** `"create_webhook"` → `createWebhook(serverId, channelId, name)` in `client/src/lib/tauri-bridge.ts`.

---

### `list_webhooks(state, server_id, channel_id) -> Result<Vec<WebhookInfo>, String>`

List all webhooks for a channel. Tokens are NOT returned — they are write-only after creation.

**Parameters:**
- `server_id: String` — connection address string.
- `channel_id: u64` — the channel to list webhooks for.

**Returns:** `Vec<WebhookInfo>` where each entry is `{ id: i64, channel_id: u64, name: String }`.

**Side effects:** sends `ServerRequest::ListWebhooks { channel_id }` → reads `ServerResponse::Webhooks { webhooks }`.

**invoke name:** `"list_webhooks"` → `listWebhooks(serverId, channelId)` in `client/src/lib/tauri-bridge.ts`.

---

### `delete_webhook(state, server_id, id) -> Result<(), String>`

Delete a webhook by id. After deletion the webhook URL immediately returns 401 on any POST.

**Parameters:**
- `server_id: String` — connection address string.
- `id: i64` — the webhook's row id (from `WebhookInfo.id` or `WebhookTokenResult.id`).

**Returns:** `()` on success; no-op if the id does not exist.

**Side effects:** sends `ServerRequest::DeleteWebhook { id }` → reads `ServerResponse::Ok`.

**invoke name:** `"delete_webhook"` → `deleteWebhook(serverId, id)` in `client/src/lib/tauri-bridge.ts`.

---

### `regenerate_webhook_token(state, server_id, id) -> Result<WebhookTokenResult, String>`

Rotate the secret token for an existing webhook. The old token is immediately invalidated; the new token is shown once and never retrievable.

**Parameters:**
- `server_id: String` — connection address string.
- `id: i64` — the webhook's row id.

**Returns:** `WebhookTokenResult { id: i64, token: String, server_id_hex: Option<String> }` with the new token. `server_id_hex` is the relay routing id (same as create).

**Side effects:** sends `ServerRequest::RegenerateWebhookToken { id }` → reads `ServerResponse::WebhookToken { id, token, server_id_hex }`.

**invoke name:** `"regenerate_webhook_token"` → `regenerateWebhookToken(serverId, id)` in `client/src/lib/tauri-bridge.ts`.

---

## Group 25 — Slash commands

Four commands for managing and invoking server-configured slash commands. `list_commands` and `run_command` are available to any connected member; `add_command` and `delete_command` are **MANAGE_SERVER-gated** on the server. Commands are **not** roster members — they have a synthetic per-command Ed25519 key (never listed in `GetMembers`) used only to author their response messages.

---

### `list_commands(state, server_id) -> Result<Vec<CommandInfo>, String>`

Fetch the list of slash commands registered on a server.

**Parameters:**
- `server_id: String` — connection address string.

**Returns:** `Vec<CommandInfo>` where each entry is `{ id: i64, trigger: String, description: String, takes_arg: bool, kind: String }`. Safe-field-only view: `url_template` and `body_text` are deliberately excluded by the server so API keys are never exposed to members. `kind` (`"text" | "api" | "poll" | "giveaway"`; empty from a pre-field server) is not sensitive — the frontend uses it to open the poll/giveaway builder modals.

**Side effects:** sends `ServerRequest::ListCommands {}` → reads `ServerResponse::Commands { commands }`. No permission gate.

**invoke name:** `"list_commands"` → `listCommands(serverId)` in `client/src/lib/tauri-bridge.ts`.

---

### `add_command(state, server_id, name, trigger, description, kind, body_text, url_template, value_path, response_template, unit) -> Result<(), String>`

Register a new slash command on the server. **MANAGE_SERVER-gated.**

**Parameters:**
- `server_id: String` — connection address string.
- `name: String` — display name shown in the autocomplete menu (1–48 chars after trimming).
- `trigger: String` — the trigger word (1–32 chars, `a-z 0-9 _ -` only; stored lowercase). Invoked as `/trigger` in channels.
- `description: String` — short description (≤160 chars).
- `kind: String` — `"text"` for a fixed-body reply, `"api"` for a JSON API fetch-and-format reply, `"poll"` for a live poll card, `"giveaway"` for a live giveaway card (see Group 26). `"poll"` and `"giveaway"` take **no** kind-specific fields — pass `null` for all of them.
- `body_text: Option<String>` — required when `kind = "text"`, ignored for `"api"`.
- `url_template: Option<String>` — required when `kind = "api"`. Must be `http(s)://` and ≤2048 chars. Use `{arg}` as placeholder for the user argument.
- `value_path: Option<String>` — required when `kind = "api"`. Dot-separated path into the JSON response to extract a numeric leaf (e.g. `stargazers_count`).
- `response_template: Option<String>` — optional format string with `{arg}` and `{value}` (thousands-formatted). Falls back to `"<value> <unit>"` if absent.
- `unit: Option<String>` — optional unit label appended to `<value>` when no template is set.

**Returns:** `()` on success; `Err(String)` if the trigger already exists, fields are invalid, or caller lacks MANAGE_SERVER. Each command gets a fresh Ed25519 keypair server-side; that key is the bot author for messages posted by this command.

**Side effects:** sends `ServerRequest::AddCommand { ... }` → reads `ServerResponse::Ok`.

**invoke name:** `"add_command"` → `addCommand(serverId, name, trigger, description, kind, bodyText?, urlTemplate?, valuePath?, responseTemplate?, unit?)` in `client/src/lib/tauri-bridge.ts`.

---

### `delete_command(state, server_id, id) -> Result<(), String>`

Delete a slash command by id. **MANAGE_SERVER-gated.**

**Parameters:**
- `server_id: String` — connection address string.
- `id: i64` — the command's row id (from `CommandInfo.id`).

**Returns:** `()` on success; no-op if the id does not exist.

**Side effects:** sends `ServerRequest::DeleteCommand { id }` → reads `ServerResponse::Ok`.

**invoke name:** `"delete_command"` → `deleteCommand(serverId, id)` in `client/src/lib/tauri-bridge.ts`.

---

### `run_command(state, server_id, trigger, channel_id, args) -> Result<Option<String>, String>`

Invoke a slash command in a channel. Available to all members; per-user rate-limited (5 runs / 10 s) server-side.

**Parameters:**
- `server_id: String` — connection address string.
- `trigger: String` — the command's trigger word (without the leading `/`).
- `channel_id: u64` — the channel in which to post the bot response message.
- `args: String` — argument string (everything after the trigger, possibly empty). For `"api"` commands, percent-encoded by the server before URL substitution.

**Returns:** `Ok(None)` for the posting kinds — the server posted the bot message and broadcast `ServerEvent::NewMessage`. `Ok(Some(text))` when the server answered `ServerResponse::Notice { text }`: an **invoker-only confirmation that posted nothing** (the `"reminder"` kind — e.g. `"I'll remind you in 90 minutes."`); the caller shows it as a local toast. `Err(String)` if the trigger is unknown, the rate limit fires, the API fetch fails, the args fail validation, or the member is content-blocked; the caller shows the reason locally and does **not** post to the channel.

**Side effects:** sends `ServerRequest::RunCommand { trigger, channel_id, args }`. On success the server inserts a message authored by the command's synthetic Ed25519 key with `author_badge = "BOT"` and broadcasts `ServerEvent::NewMessage { message }` to channel subscribers; then responds `ServerResponse::Ok`. Widget kinds (`"poll"` / `"giveaway"` / `"event"`) additionally persist the widget row and stamp the card's `MessageInfo.widget` JSON. The `"reminder"` kind persists a row and responds `ServerResponse::Notice` **without** posting anything. On any failure the server responds `ServerResponse::Error { reason }` and does NOT post a message.

**invoke name:** `"run_command"` → `runCommand(serverId, trigger, channelId, args)` in `client/src/lib/tauri-bridge.ts`.

---

## Group 26 — Poll & giveaway widget interactions

Twelve commands backing the live message widgets (`PollWidget.tsx` / `GiveawayWidget.tsx`) and the active-widgets bar (`ActiveWidgetsBar.tsx`). A poll or giveaway is created by **running** a slash command of kind `"poll"` / `"giveaway"` (Group 25 `run_command` — the server posts a card message whose `MessageInfo.widget` JSON carries `{ "type": "poll" | "giveaway", "id": <i64> }`); these commands only *interact* with an existing widget by its id. All are membership-gated server-side; `vote_poll`, `retract_vote`, `enter_giveaway`, and `leave_giveaway` share the server's widget rate limit (10 interactions / 10 s per member). Authorization is always the authenticated connection key — no command carries a member identity. Visibility failures return opaque `"poll not found"` / `"giveaway not found"`.

### `get_poll(state, server_id, poll_id) -> Result<PollState, String>`

Fetch a poll's current state plus my own vote. The widget's state-recovery path on mount/reconnect/server switch.

**Parameters:**
- `server_id: String` — connection address string.
- `poll_id: i64` — the poll id from the card's `widget` JSON.

**Returns:** `PollState { poll: PollInfo, my_vote: Option<u32>, more: Option<PollMore>, mine: Vec<u32> }` — `my_vote` and `mine` (everything the requester picked) are self-only. `more` (several answers, names) is null from a server before protocol 19.

**Side effects:** sends `ServerRequest::GetPoll { poll_id }` → reads `ServerResponse::Poll { poll, my_vote }`; then `GetPollMore` if the server knows it.

**invoke name:** `"get_poll"` → `getPoll(serverId, pollId)` in `client/src/lib/tauri-bridge.ts`.

---

### `vote_poll(state, server_id, poll_id, option_index) -> Result<(), String>`

Cast (or change) my vote on an open poll. One vote per member; voting again moves it.

**Parameters:** `poll_id: i64`; `option_index: u32` — 0-based index into `poll.options`.

**Returns:** `()`; `Err` if closed, invalid index, or rate-limited (`"slow down — too many interactions"`).

**Side effects:** sends `ServerRequest::VotePoll { poll_id, option_index }`; on success the server broadcasts `ServerEvent::PollUpdated` (→ `server:poll_updated`) with fresh counts to everyone who can see the channel.

**invoke name:** `"vote_poll"` → `votePoll(serverId, pollId, optionIndex)`.

---

### `vote_poll_for(state, server_id, poll_id, options) -> Result<(), String>`

All answers I pick, in place of the ones before; an empty list takes my vote back. Needs protocol 19. For a plain poll too (one answer).

**Side effects:** sends `ServerRequest::VotePollFor`; the server broadcasts `PollUpdated`, and `PollMoreUpdated` for a poll with several answers or names.

**invoke name:** `"vote_poll_for"` → `votePollFor(serverId, pollId, options)`.

---

### `server_version(state, server_id) -> Result<u32, String>`

The protocol version the server speaks, for leaving out what it cannot do. No request: it is known since connecting.

**invoke name:** `"server_version"` → `serverVersion(serverId)`.

---

### `save_calendar_file(name, text) -> Result<String, String>`

Puts an event into the downloads folder as an `.ics` file (made by `calendarFile` in `client/src/lib/calendar.ts`) and returns the path. The name goes through `downloads::save` like any other; the ending is always `.ics`. Nothing is sent.

**invoke name:** `"save_calendar_file"` → `saveCalendarFile(name, text)`.

---

### `retract_vote(state, server_id, poll_id) -> Result<(), String>`

Retract my vote on an open poll. Idempotent-ish: retracting with no vote is Ok.

**Side effects:** sends `ServerRequest::RetractVote { poll_id }`; broadcasts `PollUpdated` on success.

**invoke name:** `"retract_vote"` → `retractVote(serverId, pollId)`.

---

### `close_poll(state, server_id, poll_id) -> Result<(), String>`

Close a poll early. **Creator-or-MANAGE_SERVER, enforced server-side.** Idempotent on already-closed.

**Side effects:** sends `ServerRequest::ClosePoll { poll_id }`; broadcasts `PollUpdated` (with `closed_at` set) on success.

**invoke name:** `"close_poll"` → `closePoll(serverId, pollId)`.

---

### `get_giveaway(state, server_id, giveaway_id) -> Result<GiveawayState, String>`

Fetch a giveaway's current state plus whether I have entered. The widget's state-recovery path.

**Parameters:** `giveaway_id: i64` — the giveaway id from the card's `widget` JSON.

**Returns:** `GiveawayState { giveaway, my_entered: bool }` — `giveaway` is the frontend JSON shape produced by `commands::giveaway_json` (`winner` mapped to a `"vk_<hex>"` string or `null`; `creator` stays the `{ bytes }` object like `MessageInfo.author`; also `entry_count`, `status: "open" | "ended" | "cancelled"`, `winner_name`). `my_entered` is self-only. Entrant identities never leave the server.

**Side effects:** sends `ServerRequest::GetGiveaway { giveaway_id }` → reads `ServerResponse::Giveaway { giveaway, my_entered }`.

**invoke name:** `"get_giveaway"` → `getGiveaway(serverId, giveawayId)`.

---

### `enter_giveaway(state, server_id, giveaway_id) -> Result<(), String>`

Enter an open giveaway (idempotent — already-entered is Ok).

**Side effects:** sends `ServerRequest::EnterGiveaway { giveaway_id }`; on success the server broadcasts `ServerEvent::GiveawayUpdated` (→ `server:giveaway_updated`) with the new `entry_count`.

**invoke name:** `"enter_giveaway"` → `enterGiveaway(serverId, giveawayId)`.

---

### `leave_giveaway(state, server_id, giveaway_id) -> Result<(), String>`

Leave an open giveaway (idempotent).

**Side effects:** sends `ServerRequest::LeaveGiveaway { giveaway_id }`; broadcasts `GiveawayUpdated` on success.

**invoke name:** `"leave_giveaway"` → `leaveGiveaway(serverId, giveawayId)`.

---

### `cancel_giveaway(state, server_id, giveaway_id) -> Result<(), String>`

Cancel an open giveaway — no draw, no winner announcement. **Creator-or-MANAGE_SERVER, enforced server-side.**

**Side effects:** sends `ServerRequest::CancelGiveaway { giveaway_id }`; broadcasts `GiveawayUpdated` (`status = "cancelled"`) on success.

**invoke name:** `"cancel_giveaway"` → `cancelGiveaway(serverId, giveawayId)`.

---

### `reroll_giveaway(state, server_id, giveaway_id) -> Result<(), String>`

Redraw a finished giveaway's winner from the still-eligible entrants. **Creator-or-MANAGE_SERVER, enforced server-side.** Only valid on an `"ended"` giveaway that has a winner.

**Side effects:** sends `ServerRequest::RerollGiveaway { giveaway_id }`; on success the server persists the new winner, broadcasts `GiveawayUpdated`, and posts a fresh winner-announcement message (`NewMessage`, BOT-badged throwaway author, reply to the card).

**invoke name:** `"reroll_giveaway"` → `rerollGiveaway(serverId, giveawayId)`.

### `reroll_giveaway_for(state, server_id, giveaway_id, winner: String) -> Result<(), String>`

Somebody else in place of one winner (`"vk_..."`). `rerollGiveawayFor`. Refused before protocol 22.

### `get_giveaway_more(state, server_id, giveaway_id) -> Result<Option<GiveawayMore>, String>`

How many win, who may enter and everybody who won; `None` from a server before protocol 22. `getGiveawayMore`.

---

### `list_active_widgets(state, server_id, channel_id) -> Result<ActiveWidgets, String>`

Fetch a channel's OPEN widgets for the active-widgets bar: `ActiveWidgets { polls: Vec<PollInfo>, giveaways: Vec<serde_json::Value>, events: Vec<EventInfo> }` — each list oldest-first (creation order), 20 combined server-side. Shared state only: no per-viewer `my_vote`/`my_entered`/`my_rsvp` (those stay exclusive to `get_poll`/`get_giveaway`/`get_event`; the chip dropdown's widget pulls them via its own mount fetch). Giveaways are mapped through `giveaway_json` so the frontend shape (`winner` as a `"vk_<hex>"` string) matches the `get_giveaway` / `server:giveaway_updated` paths; **events pass through raw** (`EventInfo` has no optional `PublicKey`, so plain serde already gives the frontend shape). `events` carries only `status = "upcoming"` events.

**Parameters:** `channel_id: u64` — the viewed channel (server channel or DM).

**Side effects:** sends `ServerRequest::ListActiveWidgets { channel_id }`; pure read — no broadcasts, no rate limit. Visibility failures (nonexistent channel and channel the caller can't see alike) reject with the server's opaque `"channel not found"`; the client hides the bar rather than surfacing it.

**invoke name:** `"list_active_widgets"` → `listActiveWidgets(serverId, channelId)` in `client/src/lib/tauri-bridge.ts`.

---

## Group 27 — Event widgets & personal reminders

Seven commands backing the event card (`EventWidget.tsx`) and the reminders settings panel. An event is created by **running** a slash command of kind `"event"` (Group 25 `run_command` — the server posts a card whose `MessageInfo.widget` JSON carries `{ "type": "event", "id": <i64> }`); a reminder is created by running a kind-`"reminder"` command, which posts **nothing** and answers `Notice`. These commands only *interact* with existing rows by id.

All seven are membership-gated server-side by the default-deny `request_requires_membership` rule (none of them is on its 4-entry allow-list). Authorization is **always the authenticated connection key** — no command carries an RSVP-er, creator, or reminder-owner field. `rsvp_event`, `clear_rsvp`, `cancel_event` and `edit_event` are timeout-gated; those four **plus `cancel_reminder`** share the server's widget rate limit (10 interactions / 10 s per member). `cancel_reminder` is deliberately **not** timeout-gated — managing your own private nudges is not channel content, so a timed-out member is not silenced from doing it (handlers.rs takes `widget_limiter` and skips `require_not_timed_out`). `get_event` and `list_my_reminders` are reads and exempt from both (matching `get_poll`). Visibility failures return the opaque `"event not found"` / `"reminder not found"` — identical for missing, invisible, and forbidden, so neither is an existence oracle.

### `get_event(state, server_id, event_id) -> Result<EventState, String>`

Fetch an event's current state plus my own RSVP. The widget's state-recovery path on mount/reconnect/server switch.

**Parameters:** `server_id: String`; `event_id: i64` — from the card's `widget` JSON.

**Returns:** `EventState { event: EventInfo, my_rsvp: Option<String> }` — `my_rsvp` is self-only (`"going"` | `"maybe"` | `"no"` | `None`) and never rides in the broadcast. `EventInfo`'s roster is **display names only** (never public keys), capped at 10 per option with counts for the rest.

**Side effects:** sends `ServerRequest::GetEvent { event_id }` → reads `ServerResponse::Event { event, my_rsvp }`. Pure read.

**invoke name:** `"get_event"` → `getEvent(serverId, eventId)` in `client/src/lib/tauri-bridge.ts`.

---

### `rsvp_event(state, server_id, event_id, response) -> Result<(), String>`

Set (or change) my RSVP on an **upcoming** event. One response per member; responding again moves it.

**Parameters:** `event_id: i64`; `response: String` — `"going"` | `"maybe"` | `"no"` (validated server-side).

**Side effects:** sends `ServerRequest::RsvpEvent { event_id, response }`; on success the server broadcasts `EventUpdated` with the new roster to channel subscribers. Rejected once the event has started or was cancelled.

**invoke name:** `"rsvp_event"` → `rsvpEvent(serverId, eventId, response)`.

---

### `clear_rsvp(state, server_id, event_id) -> Result<(), String>`

Withdraw my RSVP entirely (pressing my own option again — the poll-retract idiom). Idempotent.

**Side effects:** sends `ServerRequest::ClearRsvp { event_id }`; broadcasts `EventUpdated` on success.

**invoke name:** `"clear_rsvp"` → `clearRsvp(serverId, eventId)`.

---

### `cancel_event(state, server_id, event_id) -> Result<(), String>`

Cancel an upcoming event. **MANAGE_SERVER-gated, enforced server-side** (`"missing MANAGE_SERVER permission"`).

**Side effects:** sends `ServerRequest::CancelEvent { event_id }`; on success the server flips `status = "cancelled"`, broadcasts `EventUpdated`, and the sweeper DMs every responder exactly once from the system identity (single-shot `cancel_notified_at` guard).

**invoke name:** `"cancel_event"` → `cancelEvent(serverId, eventId)`.

---

### `edit_event(state, server_id, event_id, title, description, location, starts_at, remind_lead) -> Result<(), String>`

Edit an upcoming event. **FULL REPLACE** of the editable fields — every field is sent every time and validated exactly as on creation; there is no partial-patch semantics, so "did they mean to clear the location?" cannot arise. **MANAGE_SERVER-gated, enforced server-side.**

**Parameters:** `event_id: i64`; `title: String` (1–120); `description: Option<String>` (≤500); `location: Option<String>` (≤120); `starts_at: u64` — absolute unix secs in `[now + 60, now + 365 d]`; `remind_lead: Option<u64>` — `900` | `3600` | `86400`, `None` = no lead DM.

**Side effects:** sends `ServerRequest::EditEvent { .. }`; on success the server rewrites the row (re-arming the reminder when the timing changed) and broadcasts `EventUpdated`.

**invoke name:** `"edit_event"` → `editEvent(serverId, eventId, title, description, location, startsAt, remindLead)`.

---

### `list_my_reminders(state, server_id) -> Result<Vec<ReminderInfo>, String>`

**My own** pending reminders, soonest first. Scoped server-side by `owner = caller` in SQL — the request carries no owner field, so there is no way to ask for anyone else's.

**Returns:** `Vec<ReminderInfo { id, text, due_at, created_at, channel_id }>`. `text` is never broadcast and produces no channel artifact.

**Side effects:** sends `ServerRequest::ListMyReminders` → reads `ServerResponse::MyReminders { reminders }`. Pure read.

**invoke name:** `"list_my_reminders"` → `listMyReminders(serverId)` in `client/src/lib/tauri-bridge.ts`.

---

### `cancel_reminder(state, server_id, reminder_id) -> Result<(), String>`

Cancel one of **my** pending reminders.

**Side effects:** sends `ServerRequest::CancelReminder { reminder_id }`; the server's `UPDATE` is scoped `owner = caller AND status = 'pending'`. Someone else's id (or a nonexistent one) rejects with the byte-identical opaque `"reminder not found"`. No broadcast — reminders are private. Rate-limited by `widget_limiter`, but **not** timeout-gated (see the group preamble).

**invoke name:** `"cancel_reminder"` → `cancelReminder(serverId, reminderId)`.

---

## Local history store (sub-7a)

Thin wrappers over the `farder-history` crate — see `docs/modules/farder-history.md`
for what is sealed, what deliberately is not, and why. All six derive the archive
key per call from the identity key already held in `AppState.signing_key_bytes`
(an HKDF expand, cheap); **no key material becomes state**, so the archive is
readable exactly while the identity is unlocked. A locked identity is an ordinary
`Err("identity is locked")`, never a panic. The store lives at
`<FARDER_DATA>/history.db`.

### `history_put(state, row) -> Result<(), String>`

**What it does:** persists ONE decrypted message, sealed at rest. Idempotent on
`(channel_id, message_id, event_hash)`.
**Parameters:** `row` — `HistoryRow { channel_id, message_id, event_hash,
timestamp, author, content, reply_to, attachments }`; `author` is raw public-key
bytes (a message row's `author.bytes`).
**Called by:** `useSealedDecrypt.ts`, exactly once per **successful** decrypt. A
failed decrypt writes nothing — a failure must never be cached as history.
**invoke name:** `"history_put"` → `historyPut(row)`.

### `history_page(state, channel_id, before_id, limit) -> Result<Vec<HistoryRow>, String>`

**What it does:** a page of stored history for one channel, newest-first,
mirroring `fetch_history_v2`'s shape. **This is what makes an E2EE channel have
history across restarts**: the ciphertext cannot be re-opened (the ratchet key was
consumed on first read), so rows are rendered from here instead.
**Called by:** `useLocalHistory.ts` on channel open, before any decrypt runs.
**invoke name:** `"history_page"` → `historyPage(channelId, beforeId, limit)`.

### `history_search(state, channel_id, query, limit) -> Result<Vec<HistoryRow>, String>`

**What it does:** case-insensitive substring search over one channel's stored
history. Sealed rows never enter the server's FTS index, so this is the ONLY way
to search an E2EE channel.
**Called by:** `MessageSearchOverlay.tsx` (sub-7b), once per encrypted channel of
the active server, merged with the server's FTS results. A per-channel failure is
swallowed — a locked identity is a state, not an error, and the plaintext
channels' results are still worth showing. Local hits are marked in the list, so
"found on this device" never reads as "found on the server".
**invoke name:** `"history_search"` → `historySearch(channelId, query, limit)`.

### `history_purge_message(state, channel_id, message_id) -> Result<usize, String>`

**What it does:** drops every local row for one message — the compliant-client
purge rule. Server-side a delete only removes ciphertext, so end to end it means
nothing unless this device drops its decrypted copy too.
**Called by:** `useServerEvents.ts` on BOTH `server:message_deleted` and
`server:message_tombstoned` (the E2EE path).
**invoke name:** `"history_purge_message"` → `historyPurgeMessage(channelId, messageId)`.

### `history_purge_before(state, channel_id, before_ts) -> Result<usize, String>`

**What it does:** retention expiry for one channel.
**Called by:** `useHistoryRetention.ts`, at most once per channel per 5 minutes,
for every channel with a `retention_secs` window. It has to be client-driven: the
server's retention task is a silent background sweep that broadcasts nothing, and
for an E2EE channel the server is purging ciphertext while the readable copy sits
here — so a retention window means nothing end to end unless this device sweeps
its own store too.
**invoke name:** `"history_purge_before"` → `historyPurgeBefore(channelId, beforeTs)`.

### `history_purge_author(state, author) -> Result<usize, String>`

**Called by:** `useServerEvents.ts` on `server:member_data_deleted` — the event
the server's deletion sweep now broadcasts when it executes a request. It carries
the raw key bytes alongside the string form precisely because this command
matches on the blind index over those bytes.

**What it does:** anonymize-on-leave — drops everything one author wrote, found
through the HMAC blind index so the author is never stored or compared in the
clear.
**invoke name:** `"history_purge_author"` → `historyPurgeAuthor(author)`.

---

## E2EE lifecycle actions (sub-5b K4)

5a built the whole lifecycle — rekey, device revocation, group reset — and
shipped it with **no caller**. These are the wrappers that make it reachable.
Every rule lives in `farder-e2ee-client`; each command resolves state, calls one
crate function, and persists. All four are irreversible in some way, so the
frontend gates each behind a confirmation that states what is lost.

### `rekey_e2ee_channel(state, server_id, log_server_id, channel_id) -> Result<RekeyChannelResult, String>`

**What it does:** refreshes the channel's keys by hand — the escape hatch for a
channel already sealed by the freshness ceiling. The automatic paths normally
cover this: a send that hits the ceiling rekeys and retries (K1), and the
proactive cadence rekeys before the wall (K2).
**Returns:** `{ event_hash, epoch }`. Persists the new epoch and the cadence.
**Note:** a REJECTED rekey changes nothing locally: it is staged, and the
refusal discards it (`E2eeError::RekeyRefused`). The error surfaces rather
than being retried.
**invoke name:** `"rekey_e2ee_channel"` → `rekeyE2eeChannel(...)`.

### `revoke_own_device(state, server_id, log_server_id) -> Result<String, String>`

**What it does:** retires THIS device by emitting a self-`DeviceRevoked` (the
victim IS the signer, which is the fold arm authorizing an identity's own
device). **Irreversible and server-wide, not per channel:** the fold's
`revoked_devices` set is permanent, so this device can never hold a leaf again
anywhere on that server. Locally decrypted history stays on the machine (the
history store is untouched), but no new sealed content will arrive.
**invoke name:** `"revoke_own_device"` → `revokeOwnDevice(...)`.

### `revoke_member_device(state, server_id, log_server_id, device) -> Result<String, String>`

**What it does:** revokes another member's device (owner action). The fold
authorizes by "the owning identity OR the server owner", so a non-owner is
refused server-side with the fold's own reason — **the UI gate is a courtesy,
not the boundary.**
**invoke name:** `"revoke_member_device"` → `revokeMemberDevice(...)`.

### `reset_e2ee_channel(state, server_id, log_server_id, channel_id) -> Result<ResetChannelResult, String>`

**What it does:** rebuilds the channel's group at the next generation — the
owner's recovery hammer for a channel that cannot be repaired otherwise. The
fold requires **exact cover**: the staged Welcomes must match the current member
× live-device set minus the resetter's own device, no more and no fewer, or the
reset is refused and the channel stays dead. The member set therefore comes from
the same live view drift detection uses, so the two can never disagree about who
is entitled to a leaf.
**Returns:** `{ event_hash, new_generation, welcomed }`.
**Side effects:** moves the local state to the new generation and **clears the
cursor and rekey cadence**, which described a group that no longer exists.
**invoke name:** `"reset_e2ee_channel"` → `resetE2eeChannel(...)`.

---

## Group 28 — the six that had escaped this document

Added 2026-09-19 after `scripts/doc_audit.py` compared the handler list against
this file. Six registered commands had no entry; they are as real as the rest.

### `get_update_status() -> UpdateStatus`, `set_update_mode(mode) -> UpdateStatus`, `check_for_updates() -> UpdateStatus`, `install_update(version)`

**What they do:** finding and installing a newer Farder; all rules in `updates.md`. `UpdateStatus` =
`{ current, mode: "auto"|"ask"|"off", unavailable: string|null, offers: [{ version, notes, optional, ready }] }`.
`check_for_updates` looks at pushed and optional releases whatever the setting; in automatic mode it also downloads a
pushed one. `install_update` downloads if needed, checks the signature, ends the app and starts the new version, so it
returns only on failure. The last two are refused in a copy that was not installed with the installer.
**invoke names:** `"get_update_status"`, `"set_update_mode"`, `"check_for_updates"`, `"install_update"` ->
`getUpdateStatus()`, `setUpdateMode()`, `checkForUpdates()`, `installUpdate()`. Event: `update:status`.

---

### `get_window_behavior() -> WindowBehavior` / `set_window_behavior(close_to_tray, start_minimized) -> Result<(), String>`

**What they do:** read / set how the main window behaves. `close_to_tray` (default
ON): closing the window hides it and Farder keeps running from the tray; off, closing
quits (stopping hosted servers). `start_minimized` (default off): start in the tray
instead of opening the window. `get_window_behavior` also reports `autostart` (asked
of Windows, never cached), `autostart_unavailable` (the reason, or null) and
`tray_available`. Neither setting does anything without a tray: closing then quits and
the window always shows. Stored as `close_to_tray` / `start_minimized` in the
settings file. See `window-behavior.md`.
**invoke names:** `"get_window_behavior"` / `"set_window_behavior"` ->
`getWindowBehavior()` / `setWindowBehavior()`.

---

### `set_autostart(enabled) -> Result<bool, String>`

**What it does:** adds or removes ONE value (`Farder`) in the current user's own
`HKCU\...\Run` key, whose data is `"<exe>" --minimized`. No admin rights, nothing
system-wide. Refused (with the reason) in a development build or off Windows. Returns
the state Windows now reports.
**invoke name:** `"set_autostart"` -> `setAutostart()`.

---

### `get_audio_limits() -> AudioLimits` / `set_audio_limits(master, max_db) -> Result<AudioLimits, String>`

**What they do:** read / set the universal volume control: `master` (0.0 to 1.5,
1.0 = unchanged) and `max_db`, a loudness CEILING in dB (-40 to -3; 0 = off).
`set_audio_limits` clamps both (NaN or garbage means unchanged / off), applies
them to the running voice mixer at once, saves them (`audio_master_volume`,
`audio_max_db` in the settings file) and returns what it applied. They are also
re-applied at startup (`apply_saved_audio_limits`). See `audio-limit.md`.
`problem` is set while a limit is on but the window of a chat app plays without it: why, in plain words (`site_sound.rs`, `audio-limit.md`).

**invoke names:** `"get_audio_limits"` / `"set_audio_limits"` ->
`getAudioLimits()` / `setAudioLimits()`.

---

### `grant_capability(state, server_id, log_server_id, member, capability) -> Result<EventAcceptedResult, String>`

**What it does:** submits `PermissionGranted`: give `member` a power. `capability`
must be one of `invite`, `kick`, `ban`, `garble` (`GRANTABLE_CAPABILITIES`; anything
else is refused here because an unknown power would look real and do nothing). The
fold refuses unless this identity is the owner or holds the power itself. Recorded
in the audit log as `capability_granted`.
**invoke name:** `"grant_capability"` -> `grantCapability()`.

---

### `revoke_capability(state, server_id, log_server_id, member, capability) -> Result<EventAcceptedResult, String>`

**What it does:** submits `PermissionRevoked`. Only the owner may revoke from
someone else; a member may give up their own. The member must currently hold it
(a no-op revoke is refused). Does NOT cascade to what that member granted onward.
Audited as `capability_revoked`.
**invoke name:** `"revoke_capability"` -> `revokeCapability()`.

---

### `get_capabilities(state, server_id) -> Result<Vec<CapabilityHolderView>, String>`

**What it does:** `ServerRequest::GetCapabilities`. The owner is told everyone's
explicit grants; anyone else only their own. The owner's implicit powers are not
listed. Keys are `vk_<hex>`.
**invoke name:** `"get_capabilities"` -> `getCapabilities()`.

---

### `recovery_status(state, server_id) -> Result<RecoveryStatusView, String>`

**What it does:** `ServerRequest::GetRecoveryStatus`. Whether the server has a recovery key,
its public half, how long a takeover must wait on this server (`wait_secs`), and the takeover in
progress if any (`claim`, `new_owner`, `accepted_at`, `ready_at`, the server's own clock). Any
member may ask: a takeover is meant to be seen by everyone.
**invoke name:** `"recovery_status"` -> `recoveryStatus()`. Used by `RecoveryTab.tsx`.

---

### `recovery_create(state, server_id, log_server_id) -> Result<RecoveryCreatedView, String>`

**What it does:** owner only. Makes a random recovery key, signs and submits
`EventPayload::RecoveryKeySet` naming its public half, and returns the 24-word phrase ONCE
(`phrase`, `recovery_key`). The words are kept nowhere on this computer.
**invoke name:** `"recovery_create"` -> `recoveryCreate()`.
**Side effects:** one event in the server's history; audit-logged; every client is told.

---

### `recovery_claim(state, server_id, log_server_id, phrase, new_owner) -> Result<EventAcceptedResult, String>`

**What it does:** starts a takeover. Derives the recovery key from the 24 words, checks it is THIS
server's recovery key, registers a throwaway device for it (cert valid one hour), and submits
`RecoveryClaim { new_owner }`. `new_owner` must already be a member. The words are used once and
never stored.
**invoke name:** `"recovery_claim"` -> `recoveryClaim()`.

---

### `set_replica(state, server_id, member, enabled) -> Result<Vec<String>, String>`

**What it does:** owner only: allow (or stop allowing) a member to keep a full copy of the server (`SetReplica`). A replica
sees EVERYTHING the host sees. Returns the replicas afterwards as `vk_...` keys.
**invoke name:** `"set_replica"` -> `setReplica()`.

---

### `list_replicas(state, server_id) -> Result<Replicas, String>`

**What it does:** owner only: `members` may keep a full copy, `asking` wait for an answer (`ListReplicas`); all as `vk_...`
keys. The answer to somebody who asks is `set_replica`.
**invoke name:** `"list_replicas"` -> `listReplicas()`.

---

### `get_server_copy(state, server_id) -> Result<CopyView, String>`

**What it does:** the copy of a server on this computer (`copies.md`): the switch, whether the owner allows it, the last
copy, and progress or the last error. Works without a connection; then `supported`, `allowed` and `asked` are `false`.
**invoke name:** `"get_server_copy"` -> `getServerCopy()`.

---

### `get_refused_messages(log_server_id) -> Result<Vec<Refused>, String>`

Messages this person wrote while the host was off and that the host did not take: `{ channel_id, content, reason }` (`stand-in.md`).

**invoke name:** `"get_refused_messages"` -> `getRefusedMessages()`. **Side effects:** none.

### `forget_refused_messages(log_server_id) -> Result<(), String>`

The person has seen them. **invoke name:** `"forget_refused_messages"` -> `forgetRefusedMessages()`. **Side effects:** deletes `refused.json`.

### `set_copy_open(app, state, server_id, on) -> Result<(), String>`

"Let the others use it while the host is off" (`copies.md`, `stand-in.md`). On: needs the host, a server of protocol version 7 and a copy; the host is
told the relay id of this copy (`OfferCopy`) and tells everybody. Off: counts at once, also with the host off; whoever is reading is out.

**invoke name:** `"set_copy_open"` -> `setCopyOpen()`. **Side effects:** `servers.json` (`copy_open`), `copy:changed`.

### `set_keep_copy(app, state, server_id, on) -> Result<(), String>`

**What it does:** the switch. On: `AskForCopy`, and copying starts once the owner allows it. Off: nothing more is copied and
the permission is given back (at the next connection, when the host is off); the copy stays. On is refused for a server hosted here and for one older than protocol version 5.
**invoke name:** `"set_keep_copy"` -> `setKeepCopy()`. **Side effects:** `servers.json` (`keep_copy`), `copy:changed`.

---

### `save_server_copy_now(server_id)`

**What it does:** fetches a fresh copy now instead of waiting for the next one.
**invoke name:** `"save_server_copy_now"` -> `saveServerCopyNow()`.

---

### `delete_server_copy(app, server_id) -> Result<(), String>`

**What it does:** deletes the copy from this computer. Refused while the switch is on or a copy is being fetched.
**invoke name:** `"delete_server_copy"` -> `deleteServerCopy()`.

---

### `list_saved_copies() -> Vec<SavedCopy>`

**What it does:** every copy of a server on this computer (`id`, `in_list`, `copy`), also of servers that left the list.
**invoke name:** `"list_saved_copies"` -> `listSavedCopies()`. Shown in Settings > Privacy & Data.

---

### `delete_saved_copy(id) -> Result<(), String>`

**What it does:** deletes such a copy; refused while its server is in the list (then the switch in its settings decides).
**invoke name:** `"delete_saved_copy"` -> `deleteSavedCopy()`.

---

### `get_fallback_addresses(address) -> Vec<String>`

**What it does:** this device's backup addresses for a saved server (where to read a saved copy when the host
does not answer), in the order they are tried. Stored in `servers.json` (`ServerEntry.fallbacks`).
**invoke name:** `"get_fallback_addresses"` -> `getFallbackAddresses()`.

---

### `set_fallback_addresses(address, addresses) -> Result<(), String>`

**What it does:** sets that list (host:port entries or relay links, at most 4, the host's own address and duplicates dropped);
anything that is not an address is refused. `connect_server` then tries the host first (giving it 5 seconds when
backups exist) and these after it, keeping the connection under the host's address so everything else is unchanged.
While on a backup, a probe asks the host every 20 seconds and, when it answers, closes the backup connection so the
app's normal reconnect returns to the host.
**invoke name:** `"set_fallback_addresses"` -> `setFallbackAddresses()`.

---

### `get_moved_host(state, server_id) -> Option<String>`

**What it does:** `Some(the new host's addresses)` when this app is connected to a host the owner has REPLACED
(promotion: the machine holds a lower hosting term than one this device has verified). `None` otherwise.
**Fencing:** while set, `bridge::send_request` refuses every request that is not `ServerRequest::is_read_only()`,
so an old host that comes back can never collect writes (the history would fork).
The app also sends the replaced host the newer term (`NotifyHostTerm`, #29/#30): it verifies it and goes read-only
for everyone, including apps that never saw the move.
**Where terms come from:** `connect_to_server` asks every machine it reaches for `GetHostTerm`, verifies the term
against the server's owner and log id (`verified_term`), and keeps the highest per saved server
(`ServerEntry.host_term`, servers.json). That term's addresses are tried FIRST on every connect. The host probe
(every 20 s, while on a backup or a replaced host) aims at those addresses, never at the replaced host. It also
re-checks the connected machine's own term, so an app on a copy that is promoted meanwhile reconnects and writes.
**invoke name:** `"get_moved_host"` → `getMovedHost(...)`. Used by `SavedCopyBanner`.

### `promote_copy(state, server_id, copy_address) -> Result<String, String>`

**What it does:** owner only. Makes the read-only copy at `copy_address` the host of this server:
1. checks that this identity is the owner;
2. connects to the copy (a one-off connection) and asks `GetPromotionInfo` (host key, log head, term, read-only; it
   refuses anything that is not a read-only copy, and for a server on a relay a copy that is not on one or cannot take the links over);
3. signs a `HostTerm` one higher than any this device or the copy knows, with the copy's address;
4. sends `PromoteToHost`, remembers the term, and closes the current connection so the app reconnects with the new
   host first.

**Returns:** a short confirmation, or the copy's plain refusal.
**invoke name:** `"promote_copy"` → `promoteCopy(...)`. Used by `BackupCopyTab` ("Make a copy the host", owner only).
Design: `docs/specs/2026-11-27-promotion-design.md`.

### `get_direct_calls() -> bool` / `set_direct_calls(on) -> Result<(), String>`

May a call between two go straight to the other computer (`direct-calls.md`)? Off by default. Switching it off also ends the direct
line of a call that is on; the call goes on through the server.

**invoke names:** `"get_direct_calls"` / `"set_direct_calls"` -> `getDirectCalls()` / `setDirectCalls()`. Used by `PrivacyDataSettings`.

### `start_direct_call(server_id, channel_id, peer) -> Result<(), String>`

After `voice_join` in a call between two: tries to reach `peer` (`vk_...`) directly, in the background. Does nothing when it is
switched off here or the server is too old. Emits `voice://direct`.

**invoke name:** `"start_direct_call"` -> `startDirectCall()`. Used by `useCalls`.

### `send_phone_note(app_name, title, text, answer) -> Result<u32, String>`

On a phone: seals a notification of another app and hands it to this account's other devices (`phone-notes.md`). Returns how many got it. `answer`: what an answer to it has to name, or null.

**invoke name:** `"send_phone_note"`. Used by `lib/phoneApps.ts`.

### `answer_phone_note(to, text) -> Result<(), String>`

On a computer: sends an answer to a notification of one's phone, and waits up to 8 seconds for what became of it. An error says why, in words to show.

**invoke name:** `"answer_phone_note"`. Used by `lib/phoneApps.ts`.

### `phone_note_answered(id, why) -> Result<(), String>`

On a phone: tells the computer what became of its answer (`why` null: the app took it). The answer itself came as the event `own:answer` (`{ id, to, text }`).

**invoke name:** `"phone_note_answered"`. Used by `lib/phoneApps.ts`.

### `run_server_here(state, procs, server_id) -> Result<(), String>`

**What it does:** owner only, for a server on a relay, while the host is off and this computer's own copy is open: copies it into a new
hosted server folder, signs a hosting term for that folder's key, starts it on the relay and closes the connection so the app comes back
to it. Invite links stay the same. If anything fails before the term is accepted, nothing changed. See `copies.md`.
**invoke name:** `"run_server_here"` -> `runServerHere()`. Used by `SavedCopyBanner`.

---

### `get_connection_route(state, server_id) -> Option<String>`

**What it does:** the backup address this server is currently reached through (a read-only saved copy), or `None`
when connected to the host or not connected. Drives the "reading a saved copy" banner.
**invoke name:** `"get_connection_route"` -> `getConnectionRoute()`.

---

### `get_guest_links(state, server_id) -> Result<bool, String>`

**What it does:** whether guest links (browser joins) are turned on for this server (`GetGuestLinks`).
**invoke name:** `"get_guest_links"` -> `getGuestLinks()`.

---

### `set_guest_links(state, server_id, enabled) -> Result<bool, String>`

**What it does:** owner only: turn guest links on or off (`SetGuestLinks`); off by default. Returns the new state.
**invoke name:** `"set_guest_links"` -> `setGuestLinks()`.

---

### `create_guest_invite(state, server_id, log_server_id, route_name, expires_in_secs, max_uses) -> Result<GuestInviteResult, String>`

**What it does:** makes a temporary guest link (`CreateGuestInvite`; default a day, at most a week, server-clamped).
On a server with a signed history it also records the invite there as a signed `InviteCreated` event
(shared helper `record_invite_in_log`, also used by `create_invite`), because a guest must cite it when
joining. `route_name` is the name the host gave the gateway; it may use only letters, numbers, `-`, `_`.
Returns `{ code, link }` where `link` is `https://<site>/<route_name>/t#<code>`.
**invoke name:** `"create_guest_invite"` -> `createGuestInvite()`.

---

### `recovery_rotate(state, server_id, log_server_id, phrase) -> Result<RecoveryCreatedView, String>`

**What it does:** replaces the recovery key. Needs the CURRENT 24 words (the everyday owner key
cannot do this, or a thief could swap in their own key). Makes a new key, submits
`RecoveryKeySet { recovery: new }` as the old recovery key (throwaway device, as for a claim) and
returns the NEW words once. The old words stop working. The server refuses it while a takeover waits.
**invoke name:** `"recovery_rotate"` -> `recoveryRotate()`.

---

### `recovery_cancel(state, server_id, log_server_id, phrase) -> Result<EventAcceptedResult, String>`

**What it does:** the recovery key withdraws the takeover that is waiting
(`RecoveryCancel`). The everyday owner key cannot do this.
**invoke name:** `"recovery_cancel"` -> `recoveryCancel()`.

---

### `recovery_finalize(state, server_id, log_server_id, phrase) -> Result<EventAcceptedResult, String>`

**What it does:** the recovery key finishes the waiting takeover (`RecoveryFinalize`). The SERVER
refuses it until the waiting period has passed (its own clock); on success the new owner is the
owner from the very next request and the recovery key is spent.
**invoke name:** `"recovery_finalize"` -> `recoveryFinalize()`.

---

### `garble_set(state, server_id, log_server_id, target, mode, phrase, messages, consensual) -> Result<EventAcceptedResult, String>`

**What it does:** signs and submits an `EventPayload::GarbleSet` as this device:
garble `target`'s next `messages` messages as every viewer draws them.
`consensual: false` is a MODERATION action (the fold requires the `garble`
capability; the owner holds it implicitly; never the owner as a target; at most
50 messages). `consensual: true` requires the target's earlier `garble_consent`
naming this identity and stays inside it. The words are never rewritten in the
log. The limit is a message COUNT because event timestamps are author-chosen.
**Errors:** the fold's refusal text (e.g. "missing 'garble' capability", "the
target has not consented to be garbled by you").
**invoke name:** `"garble_set"` -> `garbleSet()`.

---

### `garble_clear(state, server_id, log_server_id, target) -> Result<EventAcceptedResult, String>`

**What it does:** submits `GarbleCleared`. Allowed for whoever set the rule, any
holder of `garble`, and the target themselves ONLY for a consensual rule (their
kill switch; they cannot end a moderation rule on themselves).
**invoke name:** `"garble_clear"` -> `garbleClear()`.

---

### `garble_consent(state, server_id, log_server_id, controller, max_messages) -> Result<EventAcceptedResult, String>`

**What it does:** submits `GarbleConsent`: let `controller` garble ME up to
`max_messages` at a time (max 500). `0` revokes, and also ends any consensual
rule that controller has running on me. Does not affect a moderation rule.
**invoke name:** `"garble_consent"` -> `garbleConsent()`.

---

### `get_garble_state(state, server_id) -> Result<GarbleStateView, String>`

**What it does:** `ServerRequest::GetGarbleState`. Returns `{ rules, consents,
can_moderate }`, filtered by the server to what concerns the caller: rules on
them or set by them (every running rule if they hold `garble`) and the consents
they gave or hold. Nobody else learns that a rule exists. Keys are `vk_<hex>`.
**invoke name:** `"get_garble_state"` -> `getGarbleState()`.

---

### `submit_message_deleted(state, server_id, log_server_id, channel_id, target, own_message) -> Result<EventAcceptedResult, String>`

**What it does:** deletes a log-sourced message by writing a `MessageDeleted`
**event**, rather than only asking the server to drop the derived row. On a mesh
server the visible row is DERIVED from the log; the legacy `delete_message`
removes only that row, so `reconcile_messages` re-derives it at the next start
and **the message comes back**. Everything server-side was already correct —
`apply_tombstone` hard-deletes the row and reconcile consults the tombstone set
at every boot — nothing was writing the event.
**Parameters:** `target` is the target message's event hash; `own_message`
selects the reason the fold checks (`Author` for your own, `Moderation`
otherwise — sending the wrong one is refused, not downgraded).
**Side effects:** advances and persists the device chain.
**invoke name:** `"submit_message_deleted"` → `submitMessageDeleted(...)`, via
`deleteMessageAnywhere()`, which picks this path when the row has an event hash
and the legacy one when it does not.

### `e2ee_channel_leaves(state, log_server_id, channel_id) -> Result<Vec<ChannelLeafInfo>, String>`

**What it does:** the MLS group's current leaves for one channel — who can read
it, right now, as the local group state sees it. `is_own` marks this device.
Read-only; opens no ciphertext and advances nothing.
**invoke name:** `"e2ee_channel_leaves"` → `e2eeChannelLeaves(...)`.

### `get_server_info_v2(state, server_id) -> Result<ServerInfoV2Result, String>`

**What it does:** the v2 connect surface: the same server info as
`get_server_info` plus each channel's **class**, which is what tells the client
a channel is encrypted. Supersedes `get_server_info` (kept registered, now
unused — see `scripts/dormant_allowlist.txt`).
**invoke name:** `"get_server_info_v2"` → `getServerInfoV2()`, used by
`refreshServerClasses`.

### `history_put_notice(state, notice)` / `history_notices(state, channel_id, limit)`

**What they do:** store and read the in-channel transparency notices — a device
gained or lost the ability to read this channel. They live in the local history
store, sealed like everything else in it, because a notice you can miss by being
offline is not transparency. `history_notices` returns them oldest-first, the
order they render in the timeline.
**Called by:** `useMlsSteward.ts`, which records a notice for each leaf change it
observes.
**invoke names:** `"history_put_notice"` → `historyPutNotice(notice)`,
`"history_notices"` → `historyNotices(channelId, limit)`.

### `save_recovery_image(png_base64) -> Result<bool, String>`

**What it does:** offers a Save-as dialog for the recovery-phrase image the
frontend rendered, defaulting to `farder-recovery-phrase.png`. Returns whether a
file was written (`false` = the user cancelled, which is not an error).
**Side effects:** writes the PNG the caller passed, wherever the user chose.
**invoke name:** `"save_recovery_image"` → `saveRecoveryImage(pngBase64)`.

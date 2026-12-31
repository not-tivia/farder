# Rich Presence / Activity Status

> **File(s):**
> - `client/src-tauri/src/presence/mod.rs` — `PresenceSource` trait, `PresenceManager`, `push_presence_everywhere`, `run`
> - `client/src-tauri/src/presence/availability.rs` — online, away, busy
> - `client/src/lib/myStatus.ts`, `components/StatusItems.tsx`, `components/StatusDot.tsx` — choosing and showing it
> - `client/src-tauri/src/presence/games.rs` — which game is open; `components/settings/GameSettings.tsx` its settings
> - `client/src-tauri/src/presence/music_windows.rs` — Windows GSMTC music source (`#[cfg(windows)]`)
> - `client/src-tauri/src/commands.rs` — presence settings commands
> - `client/src-tauri/src/lib.rs` — starts `presence::run`, `generate_handler!` registration
> - `crates/farder-protocol/src/server.rs` — `Presence`, `PresenceKind`, `UpdatePresence`, `MemberPresenceUpdated`, `MemberInfo.presence`
> - `crates/farder-server/src/state.rs` — `ServerState.presences` in-memory map
> - `crates/farder-server/src/handlers.rs` — `UpdatePresence` handler, rate limiter, disconnect cleanup
> - `client/src/lib/types.ts` — `Presence`, `PresenceKind`, `MemberInfo.presence`
> - `client/src/lib/presence.ts` — `formatPresence`
> - `client/src/lib/tauri-bridge.ts` — presence settings wrappers
> - `client/src/hooks/useServerEvents.ts` — `MemberPresenceUpdated` listener
> - `client/src/context/ServerContext.tsx` — `UPDATE_MEMBER_PRESENCE` reducer
> - `client/src/components/MemberSidebar.tsx`, `UserProfilePopup.tsx` — rendering
> - `client/src/components/VoiceSettings.tsx` — opt-in toggles
>
> **Layer:** Protocol + Server + Client (Rust) + Client (TypeScript/React)
> **Last reviewed:** 2026-06-23
> **Verification status:** games: self-test on Windows with a stand-in game; music: see the feature matrix

## Purpose

Shows what a member is currently doing — automatically — in the member list: "Playing Hades" or "Listening to Song – Artist". Privacy-first: opt-in, off by default, no persistence.

The `PresenceSource` trait is the only contract a new source must satisfy.

---

## Online, away, busy

Chosen in the menu on your own name (`AccountMenu`; in messenger mode on your picture on top of the list). `availability` is `"away"`,
`"busy"` or nothing (online) in `UpdatePresence`, `MemberPresenceUpdated` and `MemberInfo`; the server refuses any other word, and the
app shows a word it does not know as online. In memory only, on both sides: it ends with the connection, and Farder always starts as online.

- **Away** is only shown to others. **Busy** also keeps your own computer quiet: `deliver_notification` raises nothing (for every chat
  service too), the edge strip counts but does not slide out, and a call does not ring. Unread marks and the call bar still show.
- **Away by itself** after ten minutes without mouse or keyboard: setting `auto_away`, off by default because it tells others when
  you are not there. Only the time since the last input is read (`GetLastInputInfo`), so Windows only; checked every 5 seconds.
- Shown as a dot on the picture (`StatusDot`): green, a ring for away, a bar for busy, so not by colour alone. In the buddy list and
  the chat windows also in words. The event `my-status` tells every window of this app about a change.
- The small layout has no row for your own name: there it can neither be seen nor chosen.
- An older server or app leaves the field out: then somebody is simply online.

---

## The `Presence` model

Defined in `crates/farder-protocol/src/server.rs`:

```rust
pub enum PresenceKind { Music, Game }

pub struct Presence {
    pub kind: PresenceKind,
    pub details: String,      // music: track title; game: game name
    pub state: Option<String>, // music: artist name; game: None for now
}
```

Validation: `details` and `state` are each capped at 128 characters (the server rejects longer values with an error response). `Presence` derives `PartialEq` and `Clone` — both are required by the per-server dedup logic in `PresenceManager`.

The TypeScript mirror (`client/src/lib/types.ts`):

```typescript
export type PresenceKind = "Music" | "Game";
export interface Presence { kind: PresenceKind; details: string; state?: string | null }
```

---

## Transport — ephemeral, unsigned channel

Presence uses its own lightweight channel, separate from the signed profile pipeline, because presence values change frequently and re-signing the full profile (avatar included) on every track change would be wrong.

### Protocol messages

- `ServerRequest::UpdatePresence { presence: Option<Presence>, availability: Option<String> }` — the client sends this to set or clear its presence. `None` clears it.
- `ServerEvent::MemberPresenceUpdated { public_key: PublicKey, presence: Option<Presence>, availability: Option<String> }` — the server broadcasts this to all members when any member's presence changes (including clears). `public_key` is always the authenticated sender's key, never a value supplied by the client.
- `MemberInfo.presence: Option<Presence>` — added to the roster struct (`#[serde(default)]`, backward-compatible). `GetMembers` includes each member's current presence so late joiners see the full picture immediately.

### Server storage

`ServerState.presences: StdRwLock<HashMap<[u8; 32], Presence>>` — an **in-memory map**, keyed by the sender's 32-byte public key. **No database writes; no migrations; cleared on process restart.**

On `UpdatePresence` from an authenticated session:

1. The server stamps the sender's own authenticated public key (a client cannot forge another member's presence).
2. Field lengths are validated (max 128 chars each); excess is rejected with `ServerResponse::Error`.
3. The rate limiter is checked: `presence_limiter` is `RateLimiter::new(2, 1)` — at most **2 updates per second per member**. Excess is **silently dropped** (returns `ServerResponse::Ok`, no broadcast) so a chatty client never sees errors.
4. What this device says is kept with its connection, and what the person is doing is made of all their devices (`server-connection.md`, several devices). The map entry holds the result.
5. `MemberPresenceUpdated` is broadcast to all members.

When their last connection ends, the member's map entry is removed and `MemberPresenceUpdated { presence: None }` is broadcast. When one of several opens or ends, the result is worked out again and broadcast if it changed.

### Why unsigned?

Unlike identity/display-name/avatar/status (signed to prevent a malicious server from forging your identity), presence is ephemeral and low-stakes. Only the server itself could forge it — the same trust boundary as community content the server already sees. The trade keeps the channel lightweight.

---

## Client: PresenceSource trait and PresenceManager

### `PresenceSource` trait

`client/src-tauri/src/presence/mod.rs`:

```rust
pub trait PresenceSource: Send + Sync {
    fn wanted(&self) -> bool;             // its own switch
    fn current(&self) -> Option<Presence>;
}
```

Implemented by `GameSource` and `MusicSource`.

### `PresenceManager`

```rust
pub struct PresenceManager {
    pub sources: Vec<Box<dyn PresenceSource>>,
}
```

`compute() -> Option<Presence>`: iterates the sources in order and returns the first `Some`. Checks the main switch first, and skips sources that are switched off. The first one with something wins: **game before music**.

### `default_sources()`

Platform factory: on Windows, returns `[GameSource, MusicSource]`; on non-Windows, returns an empty `Vec`. This is the only `cfg(windows)` branch in the manager — the trait, `PresenceManager`, and `push_presence_everywhere` are all cross-platform.

### `run`

Spawned in `client/src-tauri/src/lib.rs` setup. Works out activity and availability, pushes them, then sleeps until `PRESENCE_WAKE`: a
setting changed, a status was chosen, or a server was connected. Only with music or game sharing or `auto_away` on does it also look every 5 seconds.

### Settings gates

Three settings in `~/.farder/settings.json`:

- `presence_enabled` (bool, default `false`) — master "Share my activity" toggle.
- `presence_music` (bool, default `false`) — "Share music" per-source toggle.
- `presence_game` (bool, default `false`) — "Share the game I'm playing".

`PresenceManager::compute()` returns `None` (and `push_presence_everywhere` sends a clear) when the first is false, or both others are. Switching one off wakes `run`, which sends the clear and goes back to sleep.

### `push_presence_everywhere`

Each server gets the pair (activity, availability) once per connection: the memory (`PUSHED`) is keyed by server and holds the session
token, so a new connection is told again. Every push is a task of its own and is never cancelled (half a frame would garble the
connection). A server whose connection ends during a push twice in a row gets no more of them until Farder restarts: one from before
presence existed closes the connection each time.

---

## Linux

`presence/music_linux.rs` asks each player that speaks MPRIS on the session bus; `games.rs` reads `/proc` and the Steam folders; idle time comes from
the X server's screen saver or, under Wayland, from GNOME. See [linux.md](linux.md).

---

## Windows GSMTC music source

`client/src-tauri/src/presence/music_windows.rs` (`#[cfg(windows)]` — never compiled on Linux/macOS):

```rust
pub struct MusicSource;
impl PresenceSource for MusicSource { ... }
```

Uses the `windows` crate `0.58` (`Cargo.toml`: `[target.'cfg(windows)'.dependencies]`), features: `Media_Control`, `Foundation`.

API path:
`GlobalSystemMediaTransportControlsSessionManager::RequestAsync()` → `GetCurrentSession()` → `GetPlaybackInfo()?.PlaybackStatus()` → if `Playing`, read `TryGetMediaPropertiesAsync()?.Title()` and `Artist()`.

Returns `Presence { kind: Music, details: title, state: Some(artist) }` when a session is actively playing; `None` when paused, stopped, or no session exists. COM/API errors are logged at debug level and return `None` — the manager never crashes.

Works for Spotify, Chrome, Firefox, and any media app that registers a GSMTC session.

---

## Bridge event

The bridge (`client/src-tauri/src/bridge.rs`) maps the `ServerEvent::MemberPresenceUpdated` to the Tauri event `server:member_presence_updated`. See `docs/modules/tauri-bridge.md` for the complete payload specification.

`useServerEvents.ts` listens for this event and dispatches:

```typescript
{ type: "UPDATE_MEMBER_PRESENCE", serverId, payload: { publicKey, presence } }
```

`ServerContext.tsx` reducer (`UPDATE_MEMBER_PRESENCE`): finds the matching member in `state.servers[serverId].members` by `publicKey` (`"vk_<hex>"` string) and replaces their `presence` field. `null` presence clears the activity display.

---

## Frontend rendering

### `formatPresence` (`client/src/lib/presence.ts`)

```typescript
export function formatPresence(p: Presence): string
```

- `{ kind: "Music", details: "Song", state: "Artist" }` → `"Listening to Song – Artist"`
- `{ kind: "Music", details: "Song", state: null }` → `"Listening to Song"`
- `{ kind: "Game", details: "Valorant", state: null }` → `"Playing Valorant"`

### Member list (`MemberSidebar.tsx`)

Activity takes priority over the manual status: if `member.presence` is set, `formatPresence(member.presence)` is shown instead of `member.status`. One line only.

### Profile popup (`UserProfilePopup.tsx`)

Both are shown: the activity line (if set) and the manual status line. Allows the user to see both at once.

---

## Games (`presence/games.rs`)

Switch "Share the game I'm playing" (`presence_game`, off by default, under "Share my activity"). While it is on, every 5 seconds:
programs that have a window (`EnumWindows`, `QueryFullProcessImageNameW`), each looked up once by where it is installed.

A program is a game when, in this order:
1. the person said so, or said never (`presence_games`: path to `{ path, name }`, kept per computer; no name: never shown);
2. its file is one of a few well-known games that sit in no games folder (`KNOWN`), and not one of the programs in `NEVER`;
3. it is in `steamapps\common\<folder>`: the name is in Steam's `appmanifest_*.acf` beside it;
4. it is in the folder of an Epic game (`ProgramData\Epic\...\Manifests\*.item`), or in `XboxGames\<name>`;
5. Windows has recognised it (`HKCU\System\GameConfigStore`): named by its own file details, otherwise by its folder.

With several open, the one in front counts, otherwise the one from before until it is closed. A game goes before a song.

**Privacy.** Only the name is sent. Other programs are never shown unless the person adds them, which is why there is no guessing from
"fills the screen". (The first design asked for a list the person fills in by hand; this recognises games instead, with "Never show this one".)
Nothing inside a game is read: the same questions Task Manager asks, so nothing for an anti-cheat to mind.

Settings screen: `settings/GameSettings.tsx`. Commands: `get_games`, `set_game`, `set_presence_game`.

---

## Data flow summary

```
User enables "Share my activity" + "Share music"
  -> PRESENCE_WAKE: `run` starts looking every 5 s
  -> MusicSource::current() reads GSMTC every 5s
  -> PresenceManager::compute() returns Some(Presence{Music, title, artist})
  -> push_presence_everywhere sends UpdatePresence to each server
  -> Server: stamp pk, validate, store in presences map, broadcast MemberPresenceUpdated
  -> Other clients: bridge emits server:member_presence_updated
  -> useServerEvents dispatches UPDATE_MEMBER_PRESENCE
  -> ServerContext updates member.presence
  -> MemberSidebar shows activity over manual status; popup shows both

Pause / toggle off / disconnect
  -> compute() returns None -> UpdatePresence{None} sent
  -> Server removes map entry, broadcasts MemberPresenceUpdated{presence: None}
  -> Other clients clear the activity display
```

---

## Testing

- **Protocol serde:** `presence_roundtrips()` in `crates/farder-protocol/src/server.rs`.
- **Server unit tests** (`crates/farder-server/src/handlers.rs`): `test_update_presence_some_stores_and_broadcasts`, `test_update_presence_none_removes_and_broadcasts`, `test_update_presence_details_too_long_returns_error`, `test_update_presence_state_too_long_returns_error`, `test_get_members_includes_stored_presence`, `test_update_presence_keyed_to_authenticated_sender`.
- **Client dedup tests** (`client/src-tauri/src/presence/mod.rs`): `compute_returns_first_some`, `presence_equality_for_dedup`, `dedup_record_and_read`.
- **Games** (`presence/games.rs` tests): what counts as a game and its name. Self-test `dropped` (Windows): B opens a stand-in game (`stand-in-game.ps1`), A sees its name; renamed, hidden, switched off, closed.

## Online or not

`MemberInfo.online: Option<bool>`: connected right now (`ServerState::online`, the keys of `clients`); bots always; `None` from a server
made before the field, and then no dot is drawn. There is no event of its own: `MemberJoined` and `MemberLeft` go out at every connect
and disconnect, and the app asks for the member list again. Shown as the green dot and a dimmed row in the member list, and in the buddy
list and the chat windows. The music or game line gets its icon from `PresenceLine.tsx`.

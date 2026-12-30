# Frontend hooks

> **File(s):** `client/src/hooks/*.ts`
> **Layer:** Frontend hook
> **Last reviewed:** 2026-09-19

## Purpose

The hooks are where the frontend's *behaviour over time* lives: listening to
server events, deciding when a sealed message may be opened, keeping the local
archive honest. Components render; hooks decide when something happens.

Five of them are mounted once, in `App.tsx`, and never rendered by a component.
**Their mount order is load-bearing** and is commented there:

```tsx
useServerEvents();   // 1. live events -> reducer
useMlsSteward();     // 2. MLS control plane on channel open
useLocalHistory();   // 3. hydrate stored history  ─┐ order matters:
useHistoryRetention();// 4. sweep expired history   │ hydration sets the gate
useSealedDecrypt();  // 5. open what is still sealed ┘ #5 waits on
```

`useSealedDecrypt` must not open a ciphertext in a channel whose stored history
has not been loaded yet: the ratchet key is consumed on open, so re-opening a
message this device already holds fails and caches "couldn't decrypt" over good
history. `useLocalHistory` sets `historyHydrated[channelId]`, which is that gate.

CLAUDE.md's documentation checklist points here for new hooks.

---

## The app-level hooks

### `useServerEvents()`

Subscribes to every `server:*` Tauri event and translates it into reducer
actions. The single biggest surface in the frontend, and the one with the most
per-event judgement: which events notify, which refresh what, which also purge
local state. Two of those side effects are compliance rather than display:

- `server:message_deleted` / `server:message_tombstoned` → `historyPurgeMessage`.
  Server-side a delete removes only the ciphertext, so end to end it means
  nothing unless this device drops its decrypted copy too.
- `server:member_data_deleted` → `MEMBER_LEFT` **and** `historyPurgeAuthor`. This
  is the executed data deletion, distinct from `MemberLeft` (which is reversible
  and leaves the member's messages standing).

Two module-level caches live here. `notifPrefs` is fetched at module load — safe,
because notification prefs are a plain JSON file that does not need the identity.
The own public key is fetched **lazily and never cached as null**: while the
identity is PIN-locked the command answers `null` *successfully*, and caching
that pinned "we don't know who we are" for the whole session is what made every
own-reaction look like someone else's (the stacking-reactions bug).

### `useMlsSteward()`

On opening an E2EE channel, runs the receive-side MLS vertical once so control
events that arrived while the channel was closed — a Welcome addressed to us,
someone else's commit — are applied before the user reads anything. The other
half of the trigger (each incoming `server:mls_control_event`) lives in
`useServerEvents`.

### `useLocalHistory()`

Hydrates `sealedDecrypts` from the local history store when a channel is opened,
then sets `historyHydrated[channelId]`. This is what makes an E2EE channel have
history across restarts at all, and it never opens ciphertext itself.

Marks a channel hydrated **even when hydration fails**. A locked identity or a
missing store must not leave the decrypt gate closed forever — that is the
deadlock shape this codebase keeps rediscovering.

### `useHistoryRetention()`

Sweeps this device's stored history for channels with a `retention_secs` window,
at most once per channel per five minutes. Client-driven by necessity: the
server's retention task is a silent background sweep that broadcasts nothing, and
for an E2EE channel the server is purging ciphertext while the readable copy sits
here. The timestamp is recorded on the attempt, not on success, so a failure
(usually a locked identity) waits out the interval rather than retrying every
render.

### `useSealedDecrypt()`

Opens each sealed row exactly once and writes the result to `sealedDecrypts` and
to the local store. Three rules, each of which has been a bug:

1. **A row we authored is never handed to the decryptor.** A sender has no
   decryption side for its own message; the attempt is guaranteed to fail and
   caches a failure that renders the author's own words as "couldn't decrypt".
   Own messages render from `ownSealedSends` — the text AND attachments recorded
   at send time.
2. **The own-send check runs BEFORE the settled-cache guard.** The server echoes
   the sealed row back before `send_sealed_message` returns, so the decrypt pass
   races ahead of the event hash being recorded; with the guard first, that
   cached failure would be permanent.
3. **One in-flight open per `(server, message, eventHash)`.** A re-render or
   StrictMode double-mount joins the existing promise instead of burning a second
   ratchet key.

It also maps the envelope's three parallel attachment arrays into refs, and
refuses to guess if their lengths disagree: no attachments beats a wrong pairing
of key to filename.

---

## Data-fetching hooks (used by components)

| Hook | Signature | What it does |
|---|---|---|
| `useMemberProfile` | `(serverId, pk, profileHash)` | Avatar + status for one member, cached by `pk:hash`. Keyed by BOTH because a hash alone would let a lying server repoint one member's entry at another's cached profile. |
| `useMessageContext` | `(serverId, channelId, messageId)` | The window of messages around one message, for the search preview pane. Module-level cache keyed `${channelId}:${messageId}`, since a search overlay opens and closes many times over the same rows. |
| `useInvitePreview` | `(link)` | Server name and member counts for an invite link, via the relay fetch proxy. ~60s session cache, matching the relay's own TTL. |
| `useLinkEmbed` | `(url, enabled)` | Rich embed metadata for a URL through the relay. Returns a tagged state (`loading` / `ok` / `unsupported` / `unavailable`) rather than a nullable object, so "we do not proxy this host" and "the fetch failed" stay distinguishable. |
| `useProxiedMedia` | `(url, enabled)` | Media bytes through the relay as a blob URL, revoked on cleanup. The viewer's IP never reaches the origin. |
| `useVoice` | `()` | The whole voice UI surface: join/leave, mute/deafen, per-peer speaking and volume, screenshare. Wraps the `voice_*` command family and the `voice://` event stream. |
| `useCalls` | `()` | Private calls between two people: rings, answers, hangs up, ends on a lost connection. Mounted once, in `AppShell`; `endCallFirst()` ends a call before a voice channel is joined. See `calls.md`. |
| `useLayout` | `()` | The window layout (`full` / `small`), re-read when `farder:layout-changed` fires. Stored in `localStorage` only; see `small-window.md`. |
| `useDensity` | `()` | The message density (`roomy`/`normal`/`compact`/`irc`/`tiny`), re-read when `farder:density-changed` fires. Stored in `localStorage` only; see `density.md`. |
| `useSmallWindows` | `()` | Main window only (mounted in `App.tsx`). Feeds the buddy list and chat windows: pushes `buddy:state` and a per-window `chat:state` (via `emitTo`) whenever app state changes, but only to windows that are open. Handles `buddy:ready`, `chat:ready` and `chat:read`, checking each against real servers/channels first. See `buddy-list.md`. |
| `useReplySender` | `(onSent)` | Sends a one-line reply from a small window (pop-up or edge strip) by ASKING the main window (`notify:reply`), then waits for `notify:reply-result`. Returns `{ state, error, send(target, text), reset }` (`reset` returns it to idle, for the chat window which stays open). |
| `useGarbleState` | `(serverId)` | Garble rules, consents and `can_moderate` for one server; re-asks on `farder:garble-changed` / `farder:capabilities-changed`. Returns `{ state, ownPk, refresh }`. |
| `useSessions` | `(serverId)` | The open temporary sessions (`list_sessions`), re-read on `farder:sessions-changed`. Keeps the last list per server so `useServerEvents` can tell whether an ended session was this person's own (`knownSession`). Used by `ChannelSidebar` (a session's voice channel also opens its chat; a temporary member's only channel opens by itself) and `ChatPanel` (`SessionBanner`). |

---

## Connects to

- `client/src/context/ServerContext.tsx` — every app-level hook dispatches into
  the reducer documented in `frontend-state.md`.
- `client/src/lib/tauri-bridge.ts` — the command wrappers (`frontend-bridge.md`).
- `docs/modules/tauri-bridge.md` — the event names the hooks listen for.

## `useForums` (mounted in `App.tsx`)

Asks every connected server which of its channels are forums (`forums.md`): after connecting, and when the text channels it has are others than
before. Puts them in `forums` with `SET_FORUMS`; changes in between come with `server:forum_changed`.

## `useKnownNames` (mounted in `App.tsx`)

Writes down what the people of each server are called (`lib/knownNames.ts`, in the browser storage of this computer, at most 2000 a server), so
that messages, replies, posts and search results of somebody who left still show their name. A server that goes off the list takes its names
along. Somebody who joined later never knew the name and sees the start of the key.

## `useSubscriptions` (mounted in `App.tsx` after `useSmallWindows`)

Sends each connected server the list of channels we want live messages for: every
channel the person can see (not voice), every DM, what is on screen, and what the
small chat windows show (`lib/watchedChannels.ts`). The server only pushes a
channel's events to subscribers and each subscribe call REPLACES the previous list
(`crates/farder-server/src/subscriptions.rs`), so this is the ONLY place that calls
`subscribe_channels`; adding another caller would silently drop channels. It sends
again after a reconnect (it forgets what it sent while `connectionLost`). Without
it, a message in any channel you are not viewing never arrived and unread badges and
the buddy list never moved.

Once the server confirms a list, the conversations on screen that are new in it are fetched once more
(`lib/history.ts` `catchUp`): a message sent after the history was read but before the subscription was in force is
pushed to nobody. After a reconnect this also brings in what was sent meanwhile. All history loading goes through
`loadHistory` there, which keeps messages that arrive during the load. Pinned by the selftest `livegap`.
An open thread is caught up the same way (`threadChannel` in `lib/history.ts` stands in for threads the server does not list; selftest `threads`).

After a lost connection the channels that are not on screen are checked as well (`missedElsewhere`): one request per channel for its newest
message, one channel at a time. A message newer than everything known when the connection went, and written since the server last had our
list, was missed: it is loaded (`CATCH_UP_MESSAGES`), which makes the channel unread, and a server that is not on screen gets its dot
(`INCREMENT_UNREAD`). No pop-ups for these. Skipped after somebody's saved copy, where messages have other numbers. Pinned by the selftest `dropped`.

## `useReconnect` (mounted in `AppShell.tsx`)

Reconnects every server whose connection dropped (`connectionLost`), not only the one on screen, then reloads its info,
members and DMs. The one on screen is retried every 3 s (after a minute every 10 s), the others with growing pauses up to 30 s; opening a server
tries it at once, and so does looking at Farder again after it was in the background (a phone lets nothing run there). Ends a voice call on a lost server, and enters that voice channel again (`lib/enterVoice.ts`, as a click does) when the
server is back within two minutes, muted or deafened as before. Not after the computer slept, so that no microphone comes on when nobody expects it
(`lib/rejoin.ts`); not when one has joined another call meanwhile, pressed "Don't" on the notice, or the channel is gone. Calls in private and group chats are not
taken up again: `useCalls` ends those. A temporary member whose session is over is told and the server
leaves the list. The same for a ban.

At the start `App.tsx` puts every saved server in the list first (`SERVER_OFFLINE`), tries them all at once and waits at most 6 s; this
hook goes on with whichever did not answer. Until such a server is reached, `AppShell` shows `UnreachableServer` in place of the chat
(with "Remove it from my list", not for servers on this computer). `lib/connectOnce.ts` keeps it to one attempt at a time per server.
Pinned by the selftests `offline-start`, `voice` and `dropped` (B's app is frozen until the servers drop it).

## Gotchas

- **Mount order in `App.tsx` is part of the contract** (see above). Moving
  `useSealedDecrypt` above `useLocalHistory` silently burns ratchet keys.
- **Never cache a "not yet unlocked" answer.** Identity-dependent commands answer
  successfully with `null` while locked; a cache that accepts that value pins it
  for the session.
- A hook that gates other work must mark its gate open **even when it fails**, or
  it deadlocks the thing it gates.

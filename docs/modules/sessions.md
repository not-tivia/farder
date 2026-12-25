# Temporary sessions (server side, steps 1-2)

> **File(s):** `crates/farder-server/src/sessions.rs`, plus hooks in `handlers.rs`, `auth.rs`, `connection.rs`, `invites.rs`, `state.rs`, `db.rs`
> **Layer:** Server crate (and protocol: `crates/farder-protocol/src/server.rs`)
> **Last reviewed:** 2026-11-28

## Purpose

A member with `CREATE_INVITES` starts a **session**: the server makes a voice channel and an invite. People who join
with that invite are **temporary members**: they see only that channel, and when the session ends they are signed
out and refused from then on. The whole design is `docs/specs/2026-11-28-temporary-sessions-design.md`.

Step 1 is the model, the gate, the scoping, create / end / keep. **Step 2** (this doc also covers it) adds the automatic
endings (the sweeper), `ExtendSession`, and joining a server that has a signed history. There is **no app support** yet
(no Tauri command, no UI); a client can only drive this over the wire.

---

## Data

| Where | What |
|---|---|
| table `sessions` | `id, name, creator_pk, channel_id, end_mode ('empty'/'manual'/'timed'), ends_at NULL, allow_sharing, max_uses NULL, created_at, ended_at NULL, empty_since NULL`. Migrated in `db.rs` like `guest_expires_at`. |
| `members.session_id` | NULL = ordinary member. Set = temporary member of that session (open or ended). |
| `invites.session_id` | NULL = ordinary invite. Set = joins that session. Deleted when the session ends. |

## Public interface (`sessions.rs`)

- `create(conn, creator, name, mode, duration_secs, allow_sharing, max_uses) -> Result<Result<(Session, code), reason>>` — makes the voice channel (`channels::create_channel`, not through the brake) and the invite (multi-use if `allow_sharing`, else `max_uses`, default 5; it expires in 7 days). Refuses an empty/long name, a `Timed` session without a length, and a 4th open session for the same creator.
- `extend(conn, session_id, now)` — `timed` only: end = max(now, end) + 10 min, capped at 24 h from `now`.
- `sweep(conn, now, empty_after_secs) -> Vec<Ended>` — one look at every open session; ends the due ones through `end`.
- `restart_grace(conn, now)`, `end_events(state, &Ended)` (what to tell people: shared by `EndSession` and the sweeper), `spawn_sweeper(state, SweepClock)`, `SweepClock { every, empty_after }` (defaults 15 s and 2 min; tests pass short ones).
- `end(conn, session_id) -> Result<Option<Ended>>` — marks it ended, takes the marked members and the channel's occupants out of voice (`leave_all_voice`), soft-deletes the channel, deletes the invite. `None` if already over.
- `gate_request(conn, member, &ServerRequest) -> Result<Option<channel_id>, reason>` — **the gate and the scoping** (below).
- `member_session`, `has_mark`, `set_member_session`, `marked_members`, `visible_people`, `can_manage` (creator or owner), `list_open`, `get`.
- `may_see_broadcast(event, session_channel)` — which "to everyone" events a temporary member may be handed.

### Requests and events (see `protocol.md`)

`CreateSession` → `SessionCreated { session, code }`; `EndSession { session_id }` (creator or owner); `ExtendSession { session_id }` (anyone in the session, or the owner; `timed` only; `SessionUpdated` to the members and the creator); `ListSessions`; `KeepSessionMember { member }` (creator or owner; clears the mark, also after the end). Events `SessionUpdated` (to the creator on create) and `SessionEnded` (to the temporary members and the creator); both v2-only, so a member must `NegotiateProtocol` to be told.

## The sweeper (automatic endings)

About every 15 s `sessions::spawn_sweeper` calls `sweep`, which ends through `end` (the `EndSession` path, with the same `end_events`, so members are told, dropped from voice and their connections closed):
- `timed`: once `ends_at` has passed (`ExtendSession` moves it);
- `empty`: when the voice channel has had nobody for 2 minutes. `sessions.empty_since`: NULL = nobody has ever been in the channel (never ends by itself), 0 = someone is in it, a time = empty since then;
- any session older than 7 days. `manual` is never ended by the sweeper otherwise.

**Restart grace:** starting the sweeper (a restart or a promotion) sets `empty_since` to now for every open `empty` session that had been occupied, because voice presence can be stale across a restart. **Only a writable host runs it:** `main.rs` starts it in the writable branch, `promotion::promoted_hook` on promotion, and the loop stands still if the server turns read-only.

## The gate (rule 1)

A member whose session is over is refused with **"this session has ended"**:
- at sign-in: `auth::authenticate_existing_member`;
- on every request: `sessions::gate_request`, called from `handlers::handle_request_dispatch` AND from `connection::request_loop` (the requests that never reach `handle_request`: `Subscribe`, `FetchUrl`, `RunCommand`);
- on uploads/downloads: `connection::handle_auxiliary_stream` refuses any marked member.

When `EndSession` runs, a member who is still connected gets `SessionEnded`, drops out of voice (`MediaLeft` to everyone, `StreamLeft` for their media streams), and **the server closes their connection**: the handler (synchronous) pushes their key into `ServerState::pending_closes`; `connection::request_loop` signals those connections (through `ServerState::closers`, registered by `main_loop`) after it has broadcast the events, so `SessionEnded` is sent first; the connection task then flushes its queue, finishes the stream and returns, and `handle_connection` closes the QUIC connection.

## The scoping (rules 2 and 3)

`sessions::classify` is an **exhaustive `match` over `ServerRequest`**: adding a variant does not compile until it is classified. The allowlist for a temporary member:

- server info (only the session channel; no categories or roles), `NegotiateProtocol`, `GetMembershipStatus`, `ListSessions` (their own);
- `FetchHistory`/`V2`, `SendMessage`, `Typing`, `JoinChannelMedia`, `LeaveChannelMedia`, `GetMediaState`, `JoinStream` — only with the session's channel id;
- `EditMessage`, `DeleteMessage`, `AddReaction`, `RemoveReaction` — only for a message in the session channel (edit/delete: own messages only, as for anyone);
- `LeaveStream`, `EnableTrack`, `DisableTrack`, `SetDeafen`, `SetMute`, `OfferStreamKey` (keys only to people in the session's voice channel);
- `UpdateProfile` and `GetMemberProfile` (themselves, or someone in the session); `GetMembers` (only the people in the session plus its creator);
- `ExtendSession` (only the caller's own session id); `ResolveInvite` (only the invite code of the caller's own session, to join the signed history);
- `Subscribe` (cut down to the session channel); `SubmitEvent` (the signed-history guard allows only `DeviceAuthorized`, `MemberJoined` and a `MessagePosted` in the session channel).

Everything else is refused with "not available in a temporary session". In the session channel they hold view, read, send, connect and speak (`SESSION_ALLOWED`, granted by `cap_session` in `handlers.rs` whatever roles say), nowhere else anything. Uploads and downloads are refused (no attachments in step 1).

Broadcasts: an event addressed to **everyone** (`EventTarget::All`, `PermissionHolders`) is not handed to a connected temporary member unless it is that session's own voice/media traffic (`ServerState::session_scope`, filled at sign-in). Events sent to a subscribed channel or to named people are not filtered; the subscription list and the addressee are already scoped.

## Joining

`auth::authenticate_new_member` marks the new member with the invite's `session_id`. An EXISTING marked member who presents an invite (`auth::apply_invite_to_temporary_member`, called in `connection::authenticate`) is moved to that invite's session, or, for a NORMAL invite, becomes an ordinary member (mark cleared). An ordinary member who re-sends a code does not use it up.

## Tests

`crates/farder-server/tests/sessions.rs`: create / limits / brake, scoping request by request, end (events, gate, teardown), keep, later normal invite, sharing; and one real-QUIC test that observes `SessionEnded` and the server closing the connection. Each gate test was checked to fail with its guard removed (gate, sign-in refusal, server-side close). Step 2 adds sweeper tests with short clocks (timed, empty, never-joined, manual, restart grace, read-only vs promoted), extend (member, creator, other session refused, cap) and the log-mode join; each was checked to fail with its piece removed.

## Joining a server with a signed history

The app joins with `ResolveInvite` and a signed `DeviceAuthorized` + `MemberJoined` (`join_log_server`). A session member (marked at sign-in) may `ResolveInvite` only their own session's code; the `SubmitEvent` guard accepts their `DeviceAuthorized`, `MemberJoined` and a `MessagePosted` in the session channel, and refuses a post elsewhere. Tested end to end in-process (`on_a_server_with_a_signed_history_...`).

**A `MemberJoined` must cite an `InviteCreated` event** (the fold refuses an unknown invite), so the session's invite must also exist in the signed history. As for ordinary invites the creator's app signs `InviteCreated` (`code_hash`, `max_uses`, `expires_at`); the server only checks it. The server does not record it. The app (step 3) must sign it.

## Known gaps

- A member who joins on a log-mode server can only be read from the signed history's member list afterwards (rule 1: the server cannot sign a `MemberRemoved` for the owner), so the gate is the only thing that holds them out.
- Temporary members get no live `MemberJoined`/presence events; they re-ask `GetMembers`.
- An `empty` session counts someone as "has been in" only if the sweeper saw them in voice (a join and leave between two looks, 15 s, is missed). The sweeper writes no audit entry for an automatic ending.
- The sweeper and restart grace are tested with short clocks, not a real 15 s / 2 min run.

## App side (step 3)

- Invite dialog > **Start a session** (`SessionStartSection.tsx`): name; it ends when everyone has left voice / only when I
  end it / after 30 min to 6 h; "friends can bring friends" or a number of people. Shows the link to copy. On a log
  server `create_session` also signs the invite's `InviteCreated`, so joiners can cite it.
- The session's voice channel is marked "session" in the channel list; clicking it joins the call AND opens its chat
  (the server accepts text in a voice channel). A temporary member's only channel opens by itself.
- `SessionBanner.tsx` in that chat: name, how it ends (a live countdown when timed), "Not encrypted: the server can read
  this channel", **+10 min** (timed; people in it, its creator, the owner), **Copy browser link** (once a web name was used on this computer), **Copy link** (when the server handed over
  the code: `SessionInfo.invite_code`, to the creator/owner, and to everyone when friends may bring friends), **End
  session** (creator or owner). Styled by `.session-banner` in every theme.
- Member list: a temporary member shows "⏱ session" (`MemberInfo.session_id`, set only while their session is open);
  the member menu offers **Keep as a member** to its session's creator and the owner.
- When a session ends, a temporary member sees "The session in <server> has ended" (`SESSION_ENDED_FOR_ME`) and the
  server leaves their list; an app that was away and reconnects gets the same notice instead of retrying for ever.
- Joining: after the signed-history join the app asks for its membership status and reloads the server. A temporary
  member gets no server-wide broadcasts, so it never hears the `MembershipChanged` a normal joiner relies on, and it
  stayed on "Not a member".

**Verified** (`bash scripts/selftest/ubuntu-suite.sh session`, two Windows apps and a Linux server, 2026-11-28, 11/11):
- a stranger joins only with the link and sees just the session channel and its banner;
- they chat both ways with the owner;
- the owner ends it; the stranger is told, the server leaves their list, and the link is refused ("this session has
  ended");
- a timed session counts down; +10 min from the guest moves the owner's countdown (29 -> 39 min); the guest sees the
  link because friends may bring friends;
- the owner sees the badge and keeps the guest, who stays (with #general) when that session ends.

Server-tested only (short clocks): the automatic endings (`empty` after 2 min, timed, 7 days).

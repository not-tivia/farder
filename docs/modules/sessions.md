# Temporary sessions (server side, step 1)

> **File(s):** `crates/farder-server/src/sessions.rs`, plus hooks in `handlers.rs`, `auth.rs`, `connection.rs`, `invites.rs`, `state.rs`, `db.rs`
> **Layer:** Server crate (and protocol: `crates/farder-protocol/src/server.rs`)
> **Last reviewed:** 2026-11-28

## Purpose

A member with `CREATE_INVITES` starts a **session**: the server makes a voice channel and an invite. People who join
with that invite are **temporary members**: they see only that channel, and when the session ends they are signed
out and refused from then on. The whole design is `docs/specs/2026-11-28-temporary-sessions-design.md`.

This is **step 1**: the model, the gate, the scoping, create / end / keep. NOT built yet (a later issue): the
sweeper, the automatic `empty` and `timed` endings, and `ExtendSession`. The fields (`end_mode`, `ends_at`,
`empty_since`) are stored now, but nothing ends a session except `EndSession`. There is **no app support** yet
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
- `end(conn, session_id) -> Result<Option<Ended>>` — marks it ended, takes the marked members and the channel's occupants out of voice (`leave_all_voice`), soft-deletes the channel, deletes the invite. `None` if already over.
- `gate_request(conn, member, &ServerRequest) -> Result<Option<channel_id>, reason>` — **the gate and the scoping** (below).
- `member_session`, `has_mark`, `set_member_session`, `marked_members`, `visible_people`, `can_manage` (creator or owner), `list_open`, `get`.
- `may_see_broadcast(event, session_channel)` — which "to everyone" events a temporary member may be handed.

### Requests and events (see `protocol.md`)

`CreateSession` → `SessionCreated { session, code }`; `EndSession { session_id }` (creator or owner); `ListSessions`; `KeepSessionMember { member }` (creator or owner; clears the mark, also after the end). Events `SessionUpdated` (to the creator on create) and `SessionEnded` (to the temporary members and the creator); both v2-only, so a member must `NegotiateProtocol` to be told.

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
- `Subscribe` (cut down to the session channel); `SubmitEvent` (the signed-history guard allows only `DeviceAuthorized`, `MemberJoined` and a `MessagePosted` in the session channel).

Everything else is refused with "not available in a temporary session". In the session channel they hold view, read, send, connect and speak (`SESSION_ALLOWED`, granted by `cap_session` in `handlers.rs` whatever roles say), nowhere else anything. Uploads and downloads are refused (no attachments in step 1).

Broadcasts: an event addressed to **everyone** (`EventTarget::All`, `PermissionHolders`) is not handed to a connected temporary member unless it is that session's own voice/media traffic (`ServerState::session_scope`, filled at sign-in). Events sent to a subscribed channel or to named people are not filtered; the subscription list and the addressee are already scoped.

## Joining

`auth::authenticate_new_member` marks the new member with the invite's `session_id`. An EXISTING marked member who presents an invite (`auth::apply_invite_to_temporary_member`, called in `connection::authenticate`) is moved to that invite's session, or, for a NORMAL invite, becomes an ordinary member (mark cleared). An ordinary member who re-sends a code does not use it up.

## Tests

`crates/farder-server/tests/sessions.rs`: create / limits / brake, scoping request by request, end (events, gate, teardown), keep, later normal invite, sharing; and one real-QUIC test that observes `SessionEnded` and the server closing the connection. Each gate test was checked to fail with its guard removed (gate, sign-in refusal, server-side close).

## Known gaps (step 1)

- No sweeper, no `empty`/`timed` ending, no `ExtendSession`; the sweeper must run only on the writable host.
- Not exercised: joining through the signed history (`SubmitEvent` `MemberJoined` with an invite proof) on a server in log mode. The real-connection test uses a server without a signed history. A session invite is not recorded in the signed history by the server; whoever builds the app step must sign it as the owner does for ordinary invites.
- A member who joins on a log-mode server can only be read from the signed history's member list afterwards (rule 1: the server cannot sign a `MemberRemoved` for the owner), so the gate is the only thing that holds them out.
- Temporary members get no live `MemberJoined`/presence events; they re-ask `GetMembers`.

## App side (step 3, IN PROGRESS, not yet verified end to end)

- Invite dialog > **Start a session** (`SessionStartSection.tsx`): name; it ends when everyone has left voice / only when I
  end it / after 30 min to 6 h; "friends can bring friends" or a number of people. Shows the link to copy.
- The session's voice channel is marked "session" in the channel list; clicking it joins the call AND opens its chat
  (the server accepts text in a voice channel). A temporary member's only channel opens by itself.
- `SessionBanner.tsx` in that chat: name, how it ends (a live countdown when timed), "Not encrypted: the server can read
  this channel", **End session** for its creator or the owner. Styled by `.session-banner` in every theme.
- When a session ends, a temporary member sees "The session in <server> has ended" (the kicked-notice dialog,
  `SESSION_ENDED_FOR_ME`) and the server leaves their list.
- Not yet: **+10 min** (needs `ExtendSession`, step 2), the clock badge and **Keep** in the member list (needs a
  `session_id` on `MemberInfo`), the link for temporary members when sharing is on (needs the code in `SessionInfo`),
  and a Windows selftest that runs a whole session.

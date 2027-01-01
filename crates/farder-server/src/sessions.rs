//! Temporary sessions (docs/modules/sessions.md, docs/specs/2026-11-28-temporary-sessions-design.md):
//! the model, the gate, the scoping, create / end / keep (step 1), and the automatic endings, `extend`
//! and the sweeper (step 2).

use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{ServerRequest, SessionEndMode, SessionInfo};
use rusqlite::{params, Connection, OptionalExtension};

use crate::db::now;
use crate::events::{BroadcastEvent, EventTarget};
use crate::state::ServerState;
use farder_protocol::server::ServerEvent;

/// What a refused session member (or a member of an ended session) is told.
pub const ENDED: &str = "this session has ended";
/// What a temporary member is told when they ask for anything outside their session.
pub const NOT_IN_SESSION: &str = "not available in a temporary session";

/// At most this many open sessions per creator.
pub const MAX_OPEN_PER_CREATOR: u32 = 3;
/// A session lives at most this long, whatever its mode.
pub const MAX_LIFETIME_SECS: u64 = 7 * 24 * 3600;
/// How many people a link admits when sharing is off and the creator gave no number.
pub const DEFAULT_MAX_USES: u32 = 5;
const MAX_TIMED_SECS: u64 = 24 * 3600;
/// What `+10 min` adds.
pub const EXTEND_SECS: u64 = 600;

const MIN_TIMED_SECS: u64 = 60;

/// What a temporary member holds in the session channel, whatever roles say: view, read, send,
/// connect, speak, share. (Unlike a guest, voice is included.) Nothing anywhere else.
pub const SESSION_ALLOWED: u64 = crate::permissions::VIEW_CHANNEL
    | crate::permissions::READ_MESSAGES
    | crate::permissions::SEND_MESSAGES
    | crate::permissions::CONNECT
    | crate::permissions::SPEAK
    | crate::permissions::STREAM;

#[derive(Clone, Debug)]
pub struct Session {
    pub id: u64,
    pub name: String,
    pub creator: PublicKey,
    pub channel_id: u64,
    pub end_mode: SessionEndMode,
    pub ends_at: Option<u64>,
    pub allow_sharing: bool,
    pub max_uses: Option<u32>,
    pub created_at: u64,
    pub ended_at: Option<u64>,
}

impl Session {
    pub fn is_open(&self) -> bool { self.ended_at.is_none() }
    pub fn info(&self) -> SessionInfo {
        SessionInfo {
            id: self.id,
            name: self.name.clone(),
            creator: self.creator.clone(),
            channel_id: self.channel_id,
            end_mode: self.end_mode,
            ends_at: self.ends_at,
            allow_sharing: self.allow_sharing,
            max_uses: self.max_uses,
            created_at: self.created_at,
            invite_code: None, // filled per caller by ListSessions (`invite_code`)
        }
    }
}

fn mode_to_str(m: SessionEndMode) -> &'static str {
    match m { SessionEndMode::Empty => "empty", SessionEndMode::Manual => "manual", SessionEndMode::Timed => "timed" }
}
fn mode_from_str(s: &str) -> SessionEndMode {
    match s { "empty" => SessionEndMode::Empty, "timed" => SessionEndMode::Timed, _ => SessionEndMode::Manual }
}

const SELECT: &str = "SELECT id, name, creator_pk, channel_id, end_mode, ends_at, allow_sharing, max_uses, created_at, ended_at FROM sessions";

fn row_to_session(r: &rusqlite::Row) -> rusqlite::Result<Session> {
    let creator: Vec<u8> = r.get(2)?;
    let arr: [u8; 32] = creator.try_into().map_err(|_| rusqlite::Error::InvalidQuery)?;
    Ok(Session {
        id: r.get::<_, i64>(0)? as u64,
        name: r.get(1)?,
        creator: PublicKey::from_bytes(arr),
        channel_id: r.get::<_, i64>(3)? as u64,
        end_mode: mode_from_str(&r.get::<_, String>(4)?),
        ends_at: r.get::<_, Option<i64>>(5)?.map(|v| v as u64),
        allow_sharing: r.get::<_, i64>(6)? != 0,
        max_uses: r.get::<_, Option<i64>>(7)?.map(|v| v as u32),
        created_at: r.get::<_, i64>(8)? as u64,
        ended_at: r.get::<_, Option<i64>>(9)?.map(|v| v as u64),
    })
}

pub fn get(conn: &Connection, id: u64) -> Result<Option<Session>> {
    Ok(conn.query_row(&format!("{SELECT} WHERE id = ?1"), params![id as i64], row_to_session).optional()?)
}

pub fn list_open(conn: &Connection) -> Result<Vec<Session>> {
    let mut stmt = conn.prepare(&format!("{SELECT} WHERE ended_at IS NULL ORDER BY id"))?;
    let rows = stmt.query_map([], row_to_session)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn open_count(conn: &Connection, creator: &PublicKey) -> Result<u32> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM sessions WHERE creator_pk = ?1 AND ended_at IS NULL",
        params![creator.as_bytes().as_slice()],
        |r| r.get::<_, i64>(0),
    )? as u32)
}

/// The session this member is marked with (open or ended), if any.
/// The code of a session's invite, while it exists (it is deleted when the session ends).
pub fn invite_code(conn: &Connection, session_id: u64) -> Option<String> {
    conn.query_row("SELECT code FROM invites WHERE session_id = ?1 LIMIT 1", rusqlite::params![session_id as i64], |r| r.get(0)).ok()
}

/// The OPEN session a temporary member is in, for the member list's marker; `None` for everyone else.
pub fn open_session_id(conn: &Connection, pk: &PublicKey) -> Option<u64> {
    member_session(conn, pk).filter(|s| s.is_open()).map(|s| s.id)
}

pub fn member_session(conn: &Connection, pk: &PublicKey) -> Option<Session> {
    let id: Option<i64> = conn
        .query_row("SELECT session_id FROM members WHERE public_key = ?1", params![pk.as_bytes().as_slice()], |r| r.get(0))
        .ok()
        .flatten();
    id.and_then(|id| get(conn, id as u64).ok().flatten())
}

/// Whether the member carries a session mark at all (even for a session row that is gone).
pub fn has_mark(conn: &Connection, pk: &PublicKey) -> bool {
    conn.query_row("SELECT session_id FROM members WHERE public_key = ?1", params![pk.as_bytes().as_slice()], |r| r.get::<_, Option<i64>>(0))
        .ok().flatten().is_some()
}

/// Mark a member as belonging to a session, or (`None`) make them an ordinary member.
pub fn set_member_session(conn: &Connection, pk: &PublicKey, session_id: Option<u64>) -> Result<()> {
    conn.execute(
        "UPDATE members SET session_id = ?2 WHERE public_key = ?1",
        params![pk.as_bytes().as_slice(), session_id.map(|v| v as i64)],
    )?;
    Ok(())
}

/// The people marked with this session.
pub fn marked_members(conn: &Connection, session_id: u64) -> Result<Vec<PublicKey>> {
    let mut stmt = conn.prepare("SELECT public_key FROM members WHERE session_id = ?1")?;
    let rows = stmt.query_map(params![session_id as i64], |r| r.get::<_, Vec<u8>>(0))?;
    let mut out = Vec::new();
    for r in rows {
        if let Ok(arr) = <[u8; 32]>::try_from(r?.as_slice()) { out.push(PublicKey::from_bytes(arr)); }
    }
    Ok(out)
}

/// Make a session: its voice channel (named after it, made like `CreateChannel`) and its invite.
/// Returns the session and the invite code. The caller checks `CREATE_INVITES`.
pub fn create(
    conn: &Connection,
    creator: &PublicKey,
    name: &str,
    end_mode: SessionEndMode,
    duration_secs: Option<u64>,
    allow_sharing: bool,
    max_uses: Option<u32>,
) -> Result<std::result::Result<(Session, String), String>> {
    let name = name.trim();
    if name.is_empty() { return Ok(Err("a session needs a name".into())); }
    if name.chars().count() > 64 { return Ok(Err("session name too long (max 64 characters)".into())); }
    if open_count(conn, creator)? >= MAX_OPEN_PER_CREATOR {
        return Ok(Err(format!("you already have {MAX_OPEN_PER_CREATOR} open sessions: end one first")));
    }
    let created_at = now();
    let ends_at = match end_mode {
        SessionEndMode::Timed => match duration_secs {
            Some(d) => Some(created_at + d.clamp(MIN_TIMED_SECS, MAX_TIMED_SECS)),
            None => return Ok(Err("a timed session needs a length".into())),
        },
        _ => None,
    };
    let max_uses = if allow_sharing { None } else { Some(max_uses.unwrap_or(DEFAULT_MAX_USES).clamp(1, 1000)) };
    let channel_id = crate::channels::create_channel(conn, name, farder_protocol::server::ChannelType::Voice, None, 0)?;
    conn.execute(
        "INSERT INTO sessions (name, creator_pk, channel_id, end_mode, ends_at, allow_sharing, max_uses, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            name, creator.as_bytes().as_slice(), channel_id as i64, mode_to_str(end_mode),
            ends_at.map(|v| v as i64), allow_sharing as i64, max_uses.map(|v| v as i64), created_at as i64,
        ],
    )?;
    let id = conn.last_insert_rowid() as u64;
    let code = crate::invites::create_invite_with_expires(conn, creator, max_uses, Some(created_at + MAX_LIFETIME_SECS), Some(channel_id))?;
    conn.execute("UPDATE invites SET session_id = ?2 WHERE code = ?1", params![&code, id as i64])?;
    let session = get(conn, id)?.ok_or_else(|| anyhow::anyhow!("session vanished after insert"))?;
    Ok(Ok((session, code)))
}

/// What ending a session changed, for the caller to announce and to close connections.
pub struct Ended {
    pub session: Session,
    /// The marked members (they are refused from now on).
    pub members: Vec<PublicKey>,
    /// Everyone who was in the session's voice channel, with the channel ids they were removed from.
    pub left_voice: Vec<(PublicKey, Vec<u64>)>,
}

/// End a session: mark it, take its members and the channel's occupants out of voice, delete the
/// channel, revoke the invite. `Ok(None)` if it was already over.
pub fn end(conn: &Connection, session_id: u64) -> Result<Option<Ended>> {
    let Some(session) = get(conn, session_id)? else { return Ok(None) };
    if !session.is_open() { return Ok(None); }
    conn.execute("UPDATE sessions SET ended_at = ?2 WHERE id = ?1", params![session_id as i64, now() as i64])?;
    let members = marked_members(conn, session_id)?;
    let mut leaving: Vec<PublicKey> = members.clone();
    for (pk, _) in crate::channels::get_voice_participants(conn, session.channel_id)? {
        if !leaving.contains(&pk) { leaving.push(pk); }
    }
    let mut left_voice = Vec::new();
    for pk in leaving {
        let chans = crate::channels::leave_all_voice(conn, &pk)?;
        if !chans.is_empty() { left_voice.push((pk, chans)); }
    }
    crate::channels::soft_delete_channel(conn, session.channel_id)?;
    conn.execute("DELETE FROM invites WHERE session_id = ?1", params![session_id as i64])?;
    Ok(Some(Ended { session, members, left_voice }))
}

/// Give a `Timed` session more time: end = max(now, end) + 10 min, never more than 24 h from `now`.
/// `Ok(Err(reason))` for a session that is over or not timed.
pub fn extend(conn: &Connection, session_id: u64, now: u64) -> Result<std::result::Result<Session, String>> {
    let Some(session) = get(conn, session_id)? else { return Ok(Err("that session does not exist".into())) };
    if !session.is_open() { return Ok(Err("that session has already ended".into())); }
    let (SessionEndMode::Timed, Some(end)) = (session.end_mode, session.ends_at) else {
        return Ok(Err("only a timed session can be extended".into()));
    };
    let new_end = (end.max(now) + EXTEND_SECS).min(now + MAX_TIMED_SECS);
    conn.execute("UPDATE sessions SET ends_at = ?2 WHERE id = ?1", params![session_id as i64, new_end as i64])?;
    Ok(Ok(get(conn, session_id)?.ok_or_else(|| anyhow::anyhow!("session vanished"))?))
}

// ---------------------------------------------------------------------------
// The sweeper (automatic endings)
// ---------------------------------------------------------------------------

/// How the sweeper keeps time. The defaults are the real ones; tests pass short ones.
#[derive(Clone, Copy, Debug)]
pub struct SweepClock {
    /// How often the sweeper looks.
    pub every: std::time::Duration,
    /// How long an `empty` session's voice channel may stay empty (after someone has been in it).
    pub empty_after: std::time::Duration,
}

impl Default for SweepClock {
    fn default() -> Self {
        Self { every: std::time::Duration::from_secs(15), empty_after: std::time::Duration::from_secs(120) }
    }
}

fn set_empty_since(conn: &Connection, id: u64, v: Option<u64>) -> Result<()> {
    conn.execute("UPDATE sessions SET empty_since = ?2 WHERE id = ?1", params![id as i64, v.map(|v| v as i64)])?;
    Ok(())
}

/// Restart grace: voice presence can be stale across a restart, so every `empty` session that had been
/// occupied starts its empty-clock again from `now`.
pub fn restart_grace(conn: &Connection, now: u64) -> Result<()> {
    conn.execute(
        "UPDATE sessions SET empty_since = ?1 WHERE ended_at IS NULL AND end_mode = 'empty' AND empty_since IS NOT NULL",
        params![now as i64],
    )?;
    Ok(())
}

/// One look at every open session: end those that are due, through [`end`] (the path `EndSession` uses).
///
/// `empty_since` is: NULL = nobody has been in the voice channel yet (never ends by itself); 0 = someone is
/// in it; a time = empty since then. Any session also ends at 7 days.
pub fn sweep(conn: &Connection, now: u64, empty_after: u64) -> Result<Vec<Ended>> {
    let mut out = Vec::new();
    for s in list_open(conn)? {
        let due = if now >= s.created_at + MAX_LIFETIME_SECS {
            true
        } else {
            match s.end_mode {
                SessionEndMode::Manual => false,
                SessionEndMode::Timed => s.ends_at.is_some_and(|t| now >= t),
                SessionEndMode::Empty => {
                    let since: Option<i64> = conn.query_row("SELECT empty_since FROM sessions WHERE id = ?1", params![s.id as i64], |r| r.get(0))?;
                    if !crate::channels::get_voice_participants(conn, s.channel_id)?.is_empty() {
                        if since != Some(0) { set_empty_since(conn, s.id, Some(0))?; }
                        false
                    } else {
                        match since {
                            None => false,
                            Some(0) => { set_empty_since(conn, s.id, Some(now))?; false }
                            Some(t) => now.saturating_sub(t as u64) >= empty_after,
                        }
                    }
                }
            }
        };
        if due {
            if let Some(e) = end(conn, s.id)? { out.push(e); }
        }
    }
    Ok(out)
}

/// What to tell people when a session ends, and the teardown that is not in the database: its members
/// and creator hear `SessionEnded`, the voice roster and media streams drop, the channel goes, and the
/// members' connections are queued to be closed (`connection::close_queued_connections`, after the events).
pub fn end_events(state: &ServerState, ended: &Ended) -> Vec<BroadcastEvent> {
    let session_id = ended.session.id;
    let mut events = vec![BroadcastEvent {
        target: EventTarget::Members(ended.members.iter().cloned().chain(std::iter::once(ended.session.creator.clone())).collect()),
        event: ServerEvent::SessionEnded { session_id },
    }];
    for (pk, chans) in &ended.left_voice {
        for ch in chans {
            events.push(BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::MediaLeft { channel_id: *ch, public_key: pk.clone() },
            });
        }
    }
    {
        let mut media = state.media.channels.write().unwrap();
        if let Some(stream_state) = media.remove(&ended.session.channel_id) {
            for sid in stream_state.sessions.keys() {
                events.push(BroadcastEvent {
                    target: EventTarget::All,
                    event: ServerEvent::StreamLeft { channel_id: ended.session.channel_id, session_id: *sid },
                });
            }
        }
    }
    events.push(BroadcastEvent { target: EventTarget::All, event: ServerEvent::ChannelDeleted { channel_id: ended.session.channel_id } });
    // Rule 1: the server closes their connections itself (after the events above are sent).
    let mut scope = state.session_scope.write().unwrap();
    let mut closes = state.pending_closes.lock().unwrap();
    for pk in &ended.members {
        scope.remove(pk.as_bytes());
        closes.push(*pk.as_bytes());
    }
    events
}

/// Run the sweeper in the background. Only a WRITABLE host runs it: `main.rs` starts it in its writable
/// branch and `promotion::promoted_hook` on promotion; the loop also stands still if the server turns
/// read-only. Starting it is a restart, so `empty` sessions get their grace period.
pub fn spawn_sweeper(state: std::sync::Arc<ServerState>, clock: SweepClock) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        tracing::info!("session sweeper started");
        if let Err(e) = restart_grace(&state.db.lock().unwrap(), now()) {
            tracing::warn!("session sweeper: restart grace failed: {e}");
        }
        loop {
            tokio::time::sleep(clock.every).await;
            if state.is_read_only() { continue; }
            let events = {
                let conn = state.db.lock().unwrap();
                match sweep(&conn, now(), clock.empty_after.as_secs()) {
                    Ok(ended) => ended.iter().flat_map(|e| end_events(&state, e)).collect::<Vec<_>>(),
                    Err(e) => { tracing::warn!("session sweeper: {e}"); Vec::new() }
                }
            }; // the database guard is gone before any .await
            for ev in events {
                crate::connection::broadcast_event(&state, ev.target, ev.event).await;
            }
            crate::connection::close_queued_connections(&state);
        }
    })
}

/// May this person end or keep members of this session? Its creator, or the owner.
pub fn can_manage(session: &Session, who: &PublicKey, is_owner: bool) -> bool {
    is_owner || &session.creator == who
}

/// The people a temporary member may see: those marked with the same session, and its creator.
pub fn visible_people(conn: &Connection, session: &Session) -> Result<Vec<PublicKey>> {
    let mut v = marked_members(conn, session.id)?;
    if !v.contains(&session.creator) { v.push(session.creator.clone()); }
    Ok(v)
}

// ---------------------------------------------------------------------------
// The gate and the scoping
// ---------------------------------------------------------------------------

/// How a request is treated for a temporary member. Every `ServerRequest` is classified by an
/// exhaustive `match` (no `_` arm), so a new variant does not compile until someone decides.
enum Scope {
    /// Refused.
    Deny,
    /// Allowed as is (the handler narrows the answer where it needs to).
    Open,
    /// Allowed only for the session's channel.
    Channel(u64),
    /// Allowed only for a message that lives in the session's channel.
    Message(u64),
    /// Allowed only about this person, who must be in the session (or be the caller).
    Person(PublicKey),
    /// Allowed, but the list is cut down to the session's channel.
    Subscribe,
    /// Allowed only for this session (by id).
    Session(u64),
    /// Allowed only for the invite code of the caller's own session (to join the signed history with it).
    Invite(String),
}

fn classify(req: &ServerRequest) -> Scope {
    use ServerRequest as R;
    match req {
        // --- the allowlist ---
        R::GetServerInfo | R::GetServerInfoV2 | R::GetMembers | R::ListSessions | R::UpdateProfile { .. } | R::SetAbout { .. }
        | R::NegotiateProtocol { .. } | R::GetMembershipStatus
        // The signed history: the handler allows only joining and posting in the session channel.
        | R::SubmitEvent { .. }
        // Voice plumbing that only ever touches the caller's own media session.
        | R::LeaveStream | R::EnableTrack { .. } | R::DisableTrack { .. } | R::SetDeafen { .. } | R::SetMute { .. }
        | R::OfferStreamKey { .. } => Scope::Open,
        R::Subscribe { .. } => Scope::Subscribe,
        R::ExtendSession { session_id } => Scope::Session(*session_id),
        R::ResolveInvite { code } => Scope::Invite(code.clone()),
        R::GetMemberProfile { member_key } | R::GetAbout { member_key } => Scope::Person(member_key.clone()),
        R::SendMessage { channel_id, .. } | R::FetchHistory { channel_id, .. } | R::FetchHistoryV2 { channel_id, .. }
        | R::Typing { channel_id } | R::JoinChannelMedia { channel_id } | R::LeaveChannelMedia { channel_id }
        | R::GetMediaState { channel_id } | R::JoinStream { channel_id } => Scope::Channel(*channel_id),
        R::EditMessage { message_id, .. } | R::DeleteMessage { message_id }
        | R::AddReaction { message_id, .. } | R::RemoveReaction { message_id, .. } => Scope::Message(*message_id),

        // --- everything else is refused ---
        R::PinMessage { .. } | R::UnpinMessage { .. } | R::Search { .. } | R::CreateChannel { .. }
        | R::UpdateChannel { .. } | R::DeleteChannel { .. } | R::GetDeletedChannels | R::RestoreChannel { .. } | R::EraseChannel { .. } | R::CreateCategory { .. } | R::UpdateCategory { .. }
        | R::DeleteCategory { .. } | R::CreateRole { .. } | R::UpdateRole { .. } | R::DeleteRole { .. }
        | R::AssignRole { .. } | R::RemoveRole { .. } | R::KickMember { .. } | R::BanMember { .. }
        | R::UnbanMember { .. } | R::TimeoutMember { .. } | R::RemoveTimeout { .. } | R::ListAuditEvents { .. }
        | R::ListBanned | R::CreateInvite { .. } | R::UpdatePresence { .. }
        | R::SetChannelOverride { .. } | R::GetChannelOverrides { .. } | R::SetCategoryOverride { .. } | R::CreateThread { .. }
        | R::RequestDeletion | R::CancelDeletion | R::GetDeletionStatus | R::FetchUrl { .. } | R::OpenDm { .. }
        | R::CreateGroup { .. } | R::ChangeGroup { .. } | R::ListGroups
        | R::ListDms | R::BlockUser { .. } | R::UnblockUser { .. } | R::GetPendingMembers | R::AddBot { .. }
        | R::RemoveBot { .. } | R::SetBotPollInterval { .. } | R::GetBotPollInterval | R::AddBotAlert { .. }
        | R::RemoveBotAlert { .. } | R::ListBotAlerts { .. } | R::SubscribeBot { .. } | R::UnsubscribeBot { .. }
        | R::ListMySubscriptions | R::CreateWebhook { .. } | R::ListWebhooks { .. } | R::DeleteWebhook { .. }
        | R::RegenerateWebhookToken { .. } | R::AddCustomBot { .. } | R::ListCommands {} | R::AddCommand { .. }
        | R::DeleteCommand { .. } | R::RunCommand { .. } | R::GetPoll { .. } | R::VotePoll { .. } | R::GetPollMore { .. } | R::VotePollFor { .. }
        | R::RetractVote { .. } | R::ClosePoll { .. } | R::EnterGiveaway { .. } | R::LeaveGiveaway { .. }
        | R::CancelGiveaway { .. } | R::RerollGiveaway { .. } | R::GetGiveawayMore { .. } | R::RerollGiveawayFor { .. } | R::GetGiveaway { .. } | R::ListActiveWidgets { .. }
        | R::ListMyReminders | R::CancelReminder { .. } | R::GetEvent { .. } | R::RsvpEvent { .. }
        | R::ClearRsvp { .. } | R::CancelEvent { .. } | R::EditEvent { .. } | R::FetchWelcomes { .. }
        | R::FetchKeyPackages { .. } | R::FetchMlsControl { .. } | R::FetchDeviceCerts { .. } | R::ListBlocked
        | R::ReportMessage { .. } | R::ListReports { .. } | R::ResolveReport { .. } | R::ListActivityEvents { .. }
        | R::GetActivityLogging | R::SetActivityLogging { .. } | R::GetGarbleState | R::GetCapabilities
        | R::SetAccountBackup { .. } | R::GetAccountBackup | R::RemoveAccountBackup { .. }
        | R::GetRecoveryStatus | R::CreateGuestInvite { .. } | R::SetGuestLinks { .. } | R::GetGuestLinks
        | R::FetchLog { .. } | R::SetReplica { .. } | R::ListReplicas | R::SnapshotBegin | R::SnapshotChunk { .. }
        | R::GetOwnChainHead { .. } | R::GetHostTerm | R::PromoteToHost { .. } | R::GetPromotionInfo
        | R::NotifyHostTerm { .. } | R::AnnounceCopy { .. } | R::AskForCopy { .. } | R::GetCopyStatus | R::OfferCopy { .. } | R::FetchHeld { .. } | R::CallLetter { .. } | R::OwnLetter { .. } | R::GetWordFilter | R::SetWordFilter { .. }
        | R::SetMessageHidden { .. } | R::ListHiddenMessages | R::SayProgram | R::SearchFor { .. } | R::CopyRole { .. }
        | R::LeaveServer | R::GetJoinQuestions | R::GetCheck | R::PassCheck { .. } | R::AnswerJoinQuestions { .. } | R::GetJoinAnswers | R::GetHelpers | R::GetLevels { .. } | R::HideMyLevel { .. } | R::GetStatistics { .. } | R::SetHelper { .. } | R::GetCard { .. } | R::PressCard { .. } | R::PostCard { .. } | R::PostButtons { .. } | R::ListTickets | R::SetTicket { .. } | R::MakePlan { .. } | R::ListPlans | R::StopPlan { .. } | R::GetMessageLog { .. } | R::GetKept | R::ListFollows | R::AddFollow { .. } | R::RemoveFollow { .. } | R::SetTwitchKey { .. }
        | R::ListForums | R::CreateForum { .. } | R::SetForum { .. } | R::ListPosts { .. } | R::SetPostClosed { .. } | R::GetForum { .. } | R::GetPost { .. } | R::ChangeForum { .. } | R::LabelPost { .. } | R::FollowPost { .. } | R::GetSetup | R::AddSetup { .. } | R::ListRules | R::SaveRule { .. } | R::SwitchRule { .. } | R::RemoveRule { .. }
        // Sessions: a temporary member never makes, ends or keeps sessions.
        | R::CreateSession { .. } | R::EndSession { .. } | R::KeepSessionMember { .. } => Scope::Deny,
    }
}

/// The gate. For a member with a session mark: `Err(reason)` if the request must be refused,
/// `Ok(Some(channel_id))` if it is allowed (the session's channel, for the caller to narrow answers),
/// and for everyone else `Ok(None)` (this module has no opinion).
///
/// Rule 1: an ended session refuses everything ("this session has ended"). Rules 2 and 3: an open one
/// allows only the allowlist in [`classify`], and only for its own channel.
pub fn gate_request(conn: &Connection, member: &PublicKey, req: &ServerRequest) -> std::result::Result<Option<u64>, String> {
    if !has_mark(conn, member) { return Ok(None); }
    let session = match member_session(conn, member) {
        Some(s) if s.is_open() => s,
        _ => return Err(ENDED.to_string()),
    };
    let ch = session.channel_id;
    let refuse = || Err(NOT_IN_SESSION.to_string());
    match classify(req) {
        Scope::Deny => refuse(),
        Scope::Open | Scope::Subscribe => Ok(Some(ch)),
        Scope::Channel(c) if c == ch => Ok(Some(ch)),
        Scope::Channel(_) => refuse(),
        Scope::Session(id) if id == session.id => Ok(Some(ch)),
        Scope::Session(_) => refuse(),
        Scope::Invite(code) => {
            let mine = conn
                .query_row("SELECT 1 FROM invites WHERE code = ?1 AND session_id = ?2", params![code, session.id as i64], |_| Ok(()))
                .optional();
            if matches!(mine, Ok(Some(()))) { Ok(Some(ch)) } else { refuse() }
        }
        Scope::Message(id) => match crate::messages::get_message(conn, id, member) {
            Ok(Some(m)) if m.channel_id == ch => Ok(Some(ch)),
            _ => refuse(),
        },
        Scope::Person(pk) => match visible_people(conn, &session) {
            Ok(v) if &pk == member || v.contains(&pk) => Ok(Some(ch)),
            _ => refuse(),
        },
    }
}

/// Whether an event addressed to EVERYONE may reach a temporary member: only the session's own voice
/// and media traffic. Events addressed to named people or to a subscribed channel are not filtered.
pub fn may_see_broadcast(event: &farder_protocol::server::ServerEvent, session_channel: u64) -> bool {
    use farder_protocol::server::ServerEvent as E;
    match event {
        E::MediaJoined { channel_id, .. } | E::MediaLeft { channel_id, .. } | E::StreamJoined { channel_id, .. }
        | E::StreamLeft { channel_id, .. } | E::TrackEnabled { channel_id, .. } | E::TrackDisabled { channel_id, .. }
        | E::TrackActivityChanged { channel_id, .. } | E::StreamStateChanged { channel_id, .. } => *channel_id == session_channel,
        E::ChannelDeleted { channel_id } => *channel_id == session_channel,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farder_crypto::identity::Keypair;

    fn setup() -> (Connection, PublicKey) {
        let conn = crate::db::open_in_memory().unwrap();
        let owner = Keypair::generate().public_key();
        crate::members::register_member(&conn, &owner, "Owner").unwrap();
        (conn, owner)
    }

    #[test]
    fn the_fourth_open_session_by_one_creator_is_refused_and_ending_frees_a_slot() {
        let (conn, owner) = setup();
        let mut first = None;
        for i in 0..3 {
            let (s, _) = create(&conn, &owner, &format!("s{i}"), SessionEndMode::Manual, None, false, None).unwrap().unwrap();
            first.get_or_insert(s.id);
        }
        assert!(create(&conn, &owner, "s4", SessionEndMode::Manual, None, false, None).unwrap().is_err());
        end(&conn, first.unwrap()).unwrap().unwrap();
        assert!(create(&conn, &owner, "s4", SessionEndMode::Manual, None, false, None).unwrap().is_ok());
    }

    #[test]
    fn timed_needs_a_length_and_the_link_is_limited_unless_sharing() {
        let (conn, owner) = setup();
        assert!(create(&conn, &owner, "t", SessionEndMode::Timed, None, true, None).unwrap().is_err());
        let (s, _) = create(&conn, &owner, "t", SessionEndMode::Timed, Some(600), false, None).unwrap().unwrap();
        assert_eq!(s.max_uses, Some(DEFAULT_MAX_USES));
        assert!(s.ends_at.unwrap() >= now() + 599);
        let (s, _) = create(&conn, &owner, "shared", SessionEndMode::Manual, None, true, Some(2)).unwrap().unwrap();
        assert_eq!(s.max_uses, None, "a shared link has no use limit");
    }
}

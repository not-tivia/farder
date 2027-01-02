use crate::{
    audit, channels,
    events::{BroadcastEvent, EventTarget},
    invites, members, messages, permissions, reports,
    state::ServerState,
};
use crate::lines::LineId;
use anyhow::Result;
use farder_crypto::event_log::EventPayload;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::*;
use rusqlite::{Connection, OptionalExtension};
use serde_json::json;
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Output type
// ---------------------------------------------------------------------------

pub struct HandleResult {
    pub response: ServerResponse,
    pub events: Vec<BroadcastEvent>,
    pub orphaned_file_ids: Vec<u64>,
}

// ---------------------------------------------------------------------------
// Helper constructors
// ---------------------------------------------------------------------------

fn ok(response: ServerResponse) -> Result<HandleResult> {
    Ok(HandleResult {
        response,
        events: vec![],
        orphaned_file_ids: vec![],
    })
}

fn ok_with(response: ServerResponse, events: Vec<BroadcastEvent>) -> Result<HandleResult> {
    Ok(HandleResult { response, events, orphaned_file_ids: vec![] })
}

fn err(reason: &str) -> Result<HandleResult> {
    Ok(HandleResult {
        response: ServerResponse::Error {
            reason: reason.to_string(),
        },
        events: vec![],
        orphaned_file_ids: vec![],
    })
}

fn replicas(conn: &Connection) -> Result<ServerResponse> {
    Ok(ServerResponse::Replicas { members: members::list_replicas(conn)?, asking: members::list_copy_requests(conn)? })
}

fn copy_status(conn: &Connection, state: &ServerState, member: &PublicKey, is_owner: bool) -> Result<ServerResponse> {
    Ok(ServerResponse::CopyStatus {
        allowed: is_owner || members::is_replica(conn, member),
        asked: members::asked_for_copy(conn, member)?,
        holders: members::list_replicas(conn)?,
        doors: members::list_doors(conn, state.owner_now().as_ref())?,
    })
}

/// Everybody has to know it before the host is off.
fn doors_changed(conn: &Connection, state: &ServerState) -> Result<BroadcastEvent> {
    Ok(BroadcastEvent { target: EventTarget::All, event: ServerEvent::CopyDoors { doors: members::list_doors(conn, state.owner_now().as_ref())? } })
}

pub(crate) fn current_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// The `(channel_id, generation, epoch)` an event cites, if it cites one.
///
/// The three payloads that cite a `(generation, epoch)` — and therefore the
/// three that can lose an epoch race — are the `MlsCommit` a member authored and
/// the two sealed sends (`MessagePostedE2ee` / `MessageEditedE2ee`). The
/// stale-epoch pre-check bounces all three with the same bare `"stale-epoch"`
/// reason so the client's resync loop has one machine-readable signal regardless
/// of which payload lost the race.
fn epoch_claim(payload: &EventPayload) -> Option<(u64, u64, u64)> {
    match payload {
        EventPayload::MlsCommit { channel_id, generation, epoch, .. }
        | EventPayload::MessagePostedE2ee { channel_id, generation, epoch, .. }
        | EventPayload::MessageEditedE2ee { channel_id, generation, epoch, .. } => {
            Some((*channel_id, *generation, *epoch))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Shared MemberInfo builder
// ---------------------------------------------------------------------------

/// Build a `MemberInfo` for the given public key, suitable for inclusion in
/// `DmCreated`, `DmOpened`, etc.  Reads the member record, role ids, timeout
/// state, and live presence from `state`.  Returns an error if the member does
/// not exist.
pub fn build_member_info(
    conn: &Connection,
    state: &crate::state::ServerState,
    pk: &PublicKey,
) -> Result<MemberInfo> {
    let record = members::get_member(conn, pk)?
        .ok_or_else(|| anyhow::anyhow!("member not found: {:?}", pk))?;
    let role_ids = members::get_member_role_ids(conn, pk)?;
    let (timeout_until, timeout_reason) = match members::is_timed_out(conn, pk, current_unix_ms())? {
        Some((until, reason)) => (Some(until), reason),
        None => (None, None),
    };
    Ok(MemberInfo {
        public_key: pk.clone(),
        display_name: record.display_name,
        joined_at: record.joined_at,
        role_ids,
        timeout_until,
        timeout_reason,
        profile_hash: record.profile_hash,
        presence: state.presences.read().unwrap().get(pk.as_bytes()).cloned(),
        is_bot: record.is_bot,
        session_id: crate::sessions::open_session_id(conn, pk),
        online: Some(record.is_bot || state.lines.read().unwrap().is_online(pk.as_bytes())),
        availability: state.availabilities.read().unwrap().get(pk.as_bytes()).cloned(),
        program: members::is_program(conn, pk),
    })
}

// ---------------------------------------------------------------------------
// Permission resolution helper
// ---------------------------------------------------------------------------

pub fn resolve_member_perms_pub(
    conn: &Connection,
    member: &PublicKey,
    channel_id: u64,
    is_owner: bool,
) -> Result<u64> {
    resolve_member_perms(conn, member, channel_id, is_owner)
}

/// Dice and games (`games.rs`), after the checks that every command goes through.
pub fn play(conn: &Connection, state: &Arc<ServerState>, member: &PublicKey, is_owner: bool, channel_id: u64, trigger: &str, words: &str) -> Result<HandleResult> {
    // In a voice channel it is between those who are in it: its messages go only to who follows it, which the app does while in the call.
    let in_call = channels::get_channel(conn, channel_id)?.is_some_and(|c| c.channel_type == ChannelType::Voice);
    if outside_the_call(conn, member, channel_id)? { return err(NOT_IN_CALL); }
    if in_call && trigger == "players" { return err("look for people in an ordinary channel: here everybody is there already"); }
    if !in_call && !crate::cards::open_to_the_server(conn, channel_id)? { return err("games work in ordinary channels only, not in threads, private messages and encrypted channels"); }
    if crate::forums::is_forum(conn, channel_id)? { return err("games do not work in a forum"); }
    if !matches!(crate::counting::look(conn, channel_id, member, words, true)?, crate::counting::Said::NotHere) { return err("people count together in this channel: play in another one"); }
    // On one line, so nothing in it can look like the result.
    let words = &words.replace(char::is_control, " ");
    if let Some(reason) = crate::word_filter::not_allowed(conn, member, is_owner, channel_id, words)? { return refused(conn, state, member, is_owner, reason); }
    if let Some(stopped) = stopped_by_rule(conn, state, member, channel_id, words) { return Ok(stopped); }
    let leave = match crate::pace::may(conn, state, member, is_owner, channel_id, None)? { Ok(l) => l, Err(reason) => return refused(conn, state, member, is_owner, reason) };
    let body = match crate::games::begin(conn, member, trigger, words)? { Ok(b) => b, Err(reason) => return err(&reason) };
    let (_, events) = crate::cards::post(conn, channel_id, "Farder", &body)?;
    state.pace.wrote(leave);
    let mut events = events;
    if in_call {
        for message_id in crate::games::keep_newest(conn, channel_id)? {
            events.push(BroadcastEvent { target: EventTarget::Subscribers(channel_id), event: ServerEvent::MessageDeleted { message_id, channel_id } });
        }
    }
    ok_with(ServerResponse::Ok, events)
}

const NOT_IN_CALL: &str = "join the voice channel to play there";

/// A voice channel this person is not in right now.
fn outside_the_call(conn: &Connection, member: &PublicKey, channel_id: u64) -> Result<bool> {
    Ok(channels::get_channel(conn, channel_id)?.is_some_and(|c| c.channel_type == ChannelType::Voice) && !channels::everybody_in_voice(conn)?.contains(&(channel_id, *member.as_bytes())))
}

/// Channel-level authorization check for RunCommand dispatch.
///
/// Returns `Ok(None)` if the caller is allowed to post to `channel_id`, or
/// `Ok(Some(reason))` if they are not.  Mirrors the `SendMessage` handler:
/// - Rejects timed-out members.
/// - For DM channels: the caller must be a participant.
/// - For all other channels: the caller must have `SEND_MESSAGES`.
pub fn check_run_command_channel_auth(
    conn: &Connection,
    member: &PublicKey,
    is_owner: bool,
    channel_id: u64,
) -> Result<Option<String>> {
    // 1. Timeout check (same helper that SendMessage uses internally).
    if let Some((until_ms, reason)) = members::is_timed_out(conn, member, current_unix_ms())? {
        let reason_part = reason.map(|r| format!(": {r}")).unwrap_or_default();
        return Ok(Some(format!("timed out until {until_ms}{reason_part}")));
    }

    // 2. Class gate — ONE check covering ALL SIX command kinds (`text`, `api`,
    //    `poll`, `giveaway`, `event`, `reminder`) before any parse, outbound
    //    fetch or DB write. `text`/`api` post a reply, `poll`/`giveaway`/`event`
    //    post a card, and `reminder` posts nothing but stores `reminders.text`
    //    server-side in PLAINTEXT — which is exactly the content a sealed
    //    channel promises to hide (spec Coexistence rows 4, 5, 19, 20).
    //    FAIL CLOSED: an unresolvable class refuses.
    if crate::channel_class::resolve(conn, channel_id).refuses_server_authored_content() {
        return Ok(Some(crate::channel_class::E2EE_REFUSED.to_string()));
    }

    // 3. Channel-level check (mirrors SendMessage).
    may_write(conn, member, is_owner, channel_id)
}

/// Why `member` may not write in this channel, or None. Every way in asks this, a signed event for its author.
/// Timeouts are the caller's to check.
pub(crate) fn may_write(conn: &Connection, member: &PublicKey, is_owner: bool, channel_id: u64) -> Result<Option<String>> {
    let Some(channel) = channels::get_channel(conn, channel_id)? else { return Ok(Some("channel not found".to_string())) };
    if crate::newcomers::needed(conn, member, is_owner)? { return Ok(Some(crate::newcomers::FIRST.to_string())); }

    if channel.channel_type == ChannelType::Dm {
        // DM: caller must be a participant and not blocked by the other party (mirrors SendMessage).
        if !channels::is_dm_participant(conn, channel_id, member)? {
            return Ok(Some("not a participant in this DM".to_string()));
        }
        let others = channels::list_dm_channels(conn, member)?;
        if let Some((_, other_key)) = others.iter().find(|(ch, _)| ch.id == channel_id) {
            if members::is_blocked(conn, member, other_key)? {
                return Ok(Some("this user is blocked".to_string()));
            }
        }
    } else {
        // Normal channel: caller must have SEND_MESSAGES.
        let perms = resolve_member_perms_pub(conn, member, channel_id, is_owner)?;
        if !permissions::has(perms, permissions::SEND_MESSAGES) {
            return Ok(Some("missing SEND_MESSAGES permission".to_string()));
        }
        if !permissions::has(perms, permissions::MANAGE_MESSAGES) && crate::forums::closed_by(conn, channel_id)?.is_some() {
            return Ok(Some(crate::forums::CLOSED.to_string()));
        }
        if !permissions::has(perms, permissions::MANAGE_MESSAGES) && crate::forums::staff_posts(conn, channel_id)? {
            return Ok(Some(crate::forums::STAFF_POSTS.to_string()));
        }
    }

    Ok(None)
}

/// A temporary member is told about their own channel only: no other channels, categories or roles,
/// and a member count of the people they can see. Everyone else gets what they asked for.
fn narrow_info_for_session(
    conn: &Connection,
    member: &PublicKey,
    channels_list: Vec<ChannelInfo>,
    categories: Vec<farder_protocol::server::CategoryInfo>,
    roles: Vec<RoleInfo>,
    member_count: u32,
) -> Result<(Vec<ChannelInfo>, Vec<farder_protocol::server::CategoryInfo>, Vec<RoleInfo>, u32)> {
    match crate::sessions::member_session(conn, member) {
        Some(s) => {
            let people = crate::sessions::visible_people(conn, &s)?.len() as u32;
            Ok((channels_list.into_iter().filter(|c| c.id == s.channel_id).collect(), Vec::new(), Vec::new(), people))
        }
        None => Ok((channels_list, categories, roles, member_count)),
    }
}

/// Server-level permissions only (no channel/category overrides).
pub fn resolve_member_server_perms(
    conn: &Connection,
    member: &PublicKey,
    is_owner: bool,
) -> Result<u64> {
    if is_owner {
        return Ok(permissions::ALL_PERMISSIONS);
    }
    let everyone_perms: u64 = conn
        .query_row(
            "SELECT permissions FROM roles WHERE name = '@everyone' AND builtin = 1",
            [],
            |row| Ok(row.get::<_, i64>(0)? as u64),
        )
        .unwrap_or(0);
    let role_perms = members::get_member_role_permissions(conn, member)?;
    let ctx = permissions::ResolutionContext {
        everyone_permissions: everyone_perms,
        role_permissions: role_perms,
        category_overrides: vec![],
        channel_overrides: vec![],
        is_owner,
    };
    Ok(cap_session(conn, member, None, cap_guest(conn, member, permissions::resolve(ctx))))
}

/// A temporary session member holds `SESSION_ALLOWED` in their session's channel and NOTHING anywhere
/// else (not even what @everyone gives), whatever roles or overrides say. A member of a session that
/// is over holds nothing. Everyone else passes through untouched.
fn cap_session(conn: &Connection, member: &PublicKey, channel_id: Option<u64>, perms: u64) -> u64 {
    if !crate::sessions::has_mark(conn, member) {
        return perms;
    }
    match crate::sessions::member_session(conn, member).filter(|s| s.is_open()) {
        Some(s) if channel_id == Some(s.channel_id) => crate::sessions::SESSION_ALLOWED,
        _ => 0,
    }
}

/// A guest (browser-link joiner) never holds more than `GUEST_ALLOWED`, whatever roles or
/// overrides say. Normal members pass through untouched.
fn cap_guest(conn: &Connection, member: &PublicKey, perms: u64) -> u64 {
    if members::guest_expiry(conn, member).is_some() { perms & permissions::GUEST_ALLOWED } else { perms }
}

fn resolve_member_perms(
    conn: &Connection,
    member: &PublicKey,
    channel_id: u64,
    is_owner: bool,
) -> Result<u64> {
    // A private conversation is only for its people. No role and no owner of the server gets into it.
    // What was deleted is gone for everybody, the owner too (`trash.rs` is the way back).
    let Some(channel) = channels::get_channel(conn, channel_id)? else { return Ok(0) };
    if channel.channel_type == ChannelType::Dm && !channels::is_dm_participant(conn, channel_id, member)? {
        return Ok(0);
    }

    // A thread has no rules of its own: whoever may read or write the channel it hangs under may do so in it.
    // No parent (its message is gone) means nobody can tell whose rules apply, so nobody gets in.
    if channel.channel_type != ChannelType::Thread { return perms_in(conn, member, &channel, is_owner); }
    let parent = match channel.thread_parent_message_id {
        Some(mid) => messages::channel_of(conn, mid)?,
        None => None,
    };
    match match parent { Some(id) => channels::get_channel(conn, id)?, None => None } {
        Some(p) if p.channel_type != ChannelType::Dm && p.channel_type != ChannelType::Thread => perms_in(conn, member, &p, is_owner),
        _ => Ok(0),
    }
}

/// What the roles of a member allow in this channel, whether it is deleted or not.
fn perms_in(conn: &Connection, member: &PublicKey, channel: &ChannelInfo, is_owner: bool) -> Result<u64> {
    if is_owner { return Ok(permissions::ALL_PERMISSIONS); }
    let channel_id = channel.id;

    // 1. Get member's role IDs.
    let role_ids = members::get_member_role_ids(conn, member)?;

    // 2. Get @everyone permissions from the builtin role.
    let everyone_perms: u64 = conn
        .query_row(
            "SELECT permissions FROM roles WHERE name = '@everyone' AND builtin = 1",
            [],
            |row| Ok(row.get::<_, i64>(0)? as u64),
        )
        .unwrap_or(0);

    // 3. Get all role permissions for this member.
    let role_perms = members::get_member_role_permissions(conn, member)?;

    // 4. The channel's category.
    let category_id = channel.category_id;

    // 5. Get category overrides for member's roles (if channel has a category).
    let category_overrides = if let Some(cat_id) = category_id {
        let ovs = channels::get_category_overrides_for_roles(conn, cat_id, &role_ids)?;
        ovs.into_iter()
            .map(|o| permissions::Override {
                allow: o.allow,
                deny: o.deny,
            })
            .collect()
    } else {
        vec![]
    };

    // 6. Get channel overrides for member's roles.
    let channel_ovs = channels::get_channel_overrides_for_roles(conn, channel_id, &role_ids)?;
    let channel_overrides: Vec<permissions::Override> = channel_ovs
        .into_iter()
        .map(|o| permissions::Override {
            allow: o.allow,
            deny: o.deny,
        })
        .collect();

    // 7. Build context and resolve.
    let ctx = permissions::ResolutionContext {
        everyone_permissions: everyone_perms,
        role_permissions: role_perms,
        category_overrides,
        channel_overrides,
        is_owner,
    };

    Ok(cap_session(conn, member, Some(channel_id), cap_guest(conn, member, permissions::resolve(ctx))))
}

pub(crate) fn resolve_base_perms(conn: &Connection, member: &PublicKey, is_owner: bool) -> Result<u64> {
    if is_owner {
        return Ok(permissions::ALL_PERMISSIONS);
    }
    let everyone_perms: u64 = conn
        .query_row(
            "SELECT permissions FROM roles WHERE name = '@everyone' AND builtin = 1",
            [],
            |row| Ok(row.get::<_, i64>(0)? as u64),
        )
        .unwrap_or(0);
    let role_perms = members::get_member_role_permissions(conn, member)?;
    let mut base = everyone_perms;
    for rp in &role_perms {
        base |= rp;
    }
    Ok(cap_session(conn, member, None, cap_guest(conn, member, permissions::with_parts(base))))
}

fn require_base_perm(
    conn: &Connection,
    member: &PublicKey,
    is_owner: bool,
    perm: u64,
    perm_name: &str,
) -> Result<Option<HandleResult>> {
    let base = resolve_base_perms(conn, member, is_owner)?;
    if !permissions::has(base, perm) {
        return Ok(Some(HandleResult {
            response: ServerResponse::Error {
                reason: format!("missing {} permission", perm_name),
            },
            events: Vec::new(),
            orphaned_file_ids: vec![],
        }));
    }
    Ok(None)
}

/// Nobody gives a role a power they do not have themselves. (What a role has already may stay, or be taken away.)
fn require_own_powers(conn: &Connection, member: &PublicKey, is_owner: bool, given: u64) -> Result<Option<HandleResult>> {
    if permissions::has(resolve_base_perms(conn, member, is_owner)?, given & permissions::ALL_PERMISSIONS) { return Ok(None); }
    Ok(Some(HandleResult { response: ServerResponse::Error { reason: "you can only give powers that you have yourself".into() }, events: Vec::new(), orphaned_file_ids: vec![] }))
}

/// Check that the actor's highest role position is above the target position.
/// Owners bypass this check. Returns an error response if the check fails.
fn require_role_hierarchy(
    conn: &Connection,
    actor: &PublicKey,
    is_owner: bool,
    target_position: u32,
) -> Result<Option<HandleResult>> {
    if is_owner {
        return Ok(None);
    }
    let actor_pos = members::get_highest_role_position(conn, actor)?;
    if actor_pos <= target_position {
        return Ok(Some(HandleResult {
            response: ServerResponse::Error {
                reason: "cannot manage roles at or above your own position".to_string(),
            },
            events: Vec::new(),
            orphaned_file_ids: vec![],
        }));
    }
    Ok(None)
}

/// Insert an audit row and return a `BroadcastEvent` envelope (PermissionHolders(MANAGE_SERVER))
/// for the matching `AuditEventCreated` event. Returns `None` (and logs) on insert failure so the
/// caller's primary mutation still completes.
pub(crate) fn audit_emit(
    conn: &Connection,
    actor: &PublicKey,
    target: Option<&PublicKey>,
    action: &str,
    metadata: serde_json::Value,
) -> Option<BroadcastEvent> {
    match audit::insert(conn, actor, target, action, metadata) {
        Ok(event) => Some(BroadcastEvent {
            target: EventTarget::PermissionHolders(permissions::MANAGE_SERVER),
            event: ServerEvent::AuditEventCreated { event },
        }),
        Err(e) => {
            eprintln!("[audit] insert failed: {e}");
            None
        }
    }
}

/// The word filter or the limit on floods refused what this person wrote. Too often, and they get a timeout (`misuse.rs`). Slow mode does not count.
pub(crate) fn refused(conn: &Connection, state: &Arc<ServerState>, who: &PublicKey, is_owner: bool, reason: String) -> Result<HandleResult> {
    refused_by(conn, state, who, is_owner, reason, state.owner_now())
}

/// For who holds `log_state` already: `owner_now` would wait for it for ever.
fn refused_by(conn: &Connection, state: &Arc<ServerState>, who: &PublicKey, is_owner: bool, reason: String, owner: Option<PublicKey>) -> Result<HandleResult> {
    let events = if reason.starts_with(farder_protocol::server::SLOW_MODE) { vec![] } else {
        crate::misuse::stopped(conn, state, who, is_owner, reason.starts_with(farder_protocol::server::TOO_MANY), current_unix_ms(), owner)?
    };
    Ok(HandleResult { response: ServerResponse::Error { reason }, events, orphaned_file_ids: vec![] })
}

/// Words that get into a channel in another way than as a message (a poll, an event, a suggestion, the name of a thread): a rule that
/// stops messages stops them too, and then does all it does. Rules that only answer do not listen here.
pub(crate) fn stopped_by_rule(conn: &Connection, state: &Arc<ServerState>, who: &PublicKey, channel_id: u64, text: &str) -> Option<HandleResult> {
    let (server, owner) = (state.server_name(), state.owner_now());
    let here = crate::rules::Here { server: &server, owner: owner.as_ref() };
    let heard = crate::rules::heard(conn, here, who, channel_id, text, None);
    let reason = heard.stops()?;
    Some(HandleResult { response: ServerResponse::Error { reason }, events: heard.run(conn, here, who, channel_id, None), orphaned_file_ids: vec![] })
}

/// What rules (`rules.rs`) do about roles that somebody lost or got. Not when a program changed them.
fn role_rules(conn: &Connection, state: &Arc<ServerState>, by: &PublicKey, who: &PublicKey, before: &[u64], after: &[u64]) -> Vec<BroadcastEvent> {
    use crate::rules::{happened, Happened, Here};
    if members::is_program(conn, by) { return vec![]; }
    let (server, owner) = (state.server_name(), state.owner_now());
    let here = Here { server: &server, owner: owner.as_ref() };
    let lost = before.iter().filter(|r| !after.contains(r)).map(|r| Happened::LostRole(*r));
    let got = after.iter().filter(|r| !before.contains(r)).map(|r| Happened::GotRole(*r));
    lost.chain(got).flat_map(|what| happened(conn, here, who, what)).collect()
}

/// Record a join or a leave, if this server records them at all.
///
/// Deliberately returns nothing and swallows its own errors. Two reasons:
///
///  - **It is not broadcast.** `AuditEventCreated` goes to every MANAGE_SERVER
///    holder, and these are the noisiest events in the system — a second copy of
///    every voice join on the wire buys an admin nothing, because `MediaJoined`
///    already told their client. The activity tab reads the log instead.
///  - **It must never fail the thing it describes.** A full disk should not stop
///    someone joining a voice channel because the server could not write down
///    that they did.
fn log_activity(conn: &Connection, actor: &PublicKey, action: &str, metadata: serde_json::Value) {
    if !audit::logging_enabled(conn) {
        return;
    }
    if let Err(e) = audit::insert_activity(conn, actor, action, metadata) {
        eprintln!("[activity] insert failed: {e}");
    }
}

/// Who is told about voice in a channel: everybody, but for a direct message only its two people.
fn voice_audience(conn: &Connection, channel_id: u64) -> Result<EventTarget> {
    let people = channels::dm_people(conn, channel_id)?;
    Ok(if people.is_empty() { EventTarget::All } else { EventTarget::Members(people) })
}

/// Whom a call of `member` rings in a direct message or a group, when they may call there. In a group nobody rings for somebody
/// they blocked, or who blocked them; both can still be in its call, as both can write in it.
fn call_partners(conn: &Connection, member: &PublicKey, channel_id: u64) -> Result<std::result::Result<Vec<PublicKey>, &'static str>> {
    let mut others = channels::dm_people(conn, channel_id)?;
    if !others.contains(member) {
        return Ok(Err("not a participant in this DM"));
    }
    others.retain(|p| p != member);
    if others.is_empty() {
        return Ok(Err("nobody to call here"));
    }
    let mut ring = Vec::new();
    for other in others {
        if !members::is_blocked(conn, member, &other)? { ring.push(other); }
    }
    if ring.is_empty() && !crate::groups::is_group(conn, channel_id)? {
        return Ok(Err("this user is blocked"));
    }
    Ok(Ok(ring))
}

/// `member` left the call of a direct message or a group, or (`was_in` false) declined it: tells the others when it is over with
/// that. Between two it always is; in a group when nobody or only one is left in it. Nothing for any other channel.
pub(crate) fn call_over(conn: &Connection, member: &PublicKey, channel_id: u64, was_in: bool) -> Result<Vec<BroadcastEvent>> {
    let people = channels::dm_people(conn, channel_id)?;
    let goes_on = crate::groups::is_group(conn, channel_id)? && (!was_in || channels::get_voice_participants(conn, channel_id)?.len() > 1);
    if goes_on { return Ok(Vec::new()); }
    Ok(people.into_iter().filter(|p| p != member).map(|other| BroadcastEvent {
        target: EventTarget::Members(vec![other]),
        event: ServerEvent::StreamCallEnded { channel_id },
    }).collect())
}

/// `member` was put out of these conversations (a group they left; all of them after a kick or ban), and was in the call of `was_in`:
/// closes their sound and pictures there and tells those who are left.
fn out_of_calls(conn: &Connection, state: &ServerState, member: &PublicKey, only: Option<u64>, was_in: &[u64]) -> Result<Vec<BroadcastEvent>> {
    let mut left: std::collections::BTreeMap<u64, Vec<_>> = was_in.iter().map(|id| (*id, Vec::new())).collect();
    for (id, stream) in state.media.channels.write().unwrap().iter_mut().filter(|(id, _)| only.is_none_or(|o| o == **id)) {
        let theirs: Vec<_> = stream.sessions.iter().filter(|(_, s)| &s.public_key == member).map(|(sid, _)| *sid).collect();
        for sid in theirs {
            stream.sessions.remove(&sid);
            stream.deafened.remove(&sid);
            stream.muted.remove(&sid);
            left.entry(*id).or_default().push(sid);
        }
    }
    let mut events = Vec::new();
    for (channel_id, sessions) in left {
        // A group nobody is left in is gone: nobody to tell.
        if channels::get_channel(conn, channel_id)?.is_none() { continue; }
        let mut tell = |event| -> Result<()> { events.push(BroadcastEvent { target: voice_audience(conn, channel_id)?, event }); Ok(()) };
        for session_id in sessions { tell(ServerEvent::StreamLeft { channel_id, session_id })?; }
        if was_in.contains(&channel_id) {
            tell(ServerEvent::MediaLeft { channel_id, public_key: member.clone() })?;
            events.extend(call_over(conn, member, channel_id, true)?);
        }
    }
    Ok(events)
}

/// The device somebody was in a call or voice channel with is gone.
pub(crate) fn out_of_every_call(conn: &Connection, state: &ServerState, member: &PublicKey) -> Result<Vec<BroadcastEvent>> {
    let was_in = channels::leave_all_voice(conn, member)?;
    out_of_calls(conn, state, member, None, &was_in)
}

/// Removes somebody from the server with `remove`: out of every voice channel, call and group at once, and everybody there hears of it.
pub(crate) fn out_of_the_server(conn: &Connection, state: &ServerState, member: &PublicKey, remove: impl FnOnce() -> Result<()>) -> Result<Vec<BroadcastEvent>> {
    let groups = crate::groups::of(conn, member)?;
    let was_in = channels::leave_all_voice(conn, member)?;
    remove()?;
    let mut events = out_of_calls(conn, state, member, None, &was_in)?;
    for id in groups {
        if !channels::dm_people(conn, id)?.is_empty() { events.extend(crate::groups::announce(conn, state, id)?); }
    }
    Ok(events)
}

/// Why somebody may not take part in (or look at) the voice of a channel, or None.
fn voice_refused(conn: &Connection, member: &PublicKey, channel_id: u64, is_owner: bool, needed: u64) -> Result<Option<&'static str>> {
    let Some(channel) = channels::get_channel(conn, channel_id)? else { return Ok(None) };
    if channel.channel_type == ChannelType::Dm {
        return Ok(call_partners(conn, member, channel_id)?.err());
    }
    let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
    Ok((!permissions::has(perms, needed)).then_some("you may not use the voice of this channel"))
}

/// Why somebody may not send this kind of sound or picture in a channel, or None. A private call has no roles.
fn track_refused(conn: &Connection, member: &PublicKey, channel_id: u64, is_owner: bool, kind: TrackKind) -> Result<Option<&'static str>> {
    let (needed, reason) = match kind {
        TrackKind::Audio => (permissions::SPEAK, farder_protocol::server::MAY_NOT_SPEAK),
        TrackKind::Video | TrackKind::ScreenAudio => (permissions::STREAM, farder_protocol::server::MAY_NOT_SHARE),
        TrackKind::Camera => (permissions::STREAM, farder_protocol::server::MAY_NOT_SHOW_CAMERA),
    };
    let refused = members::is_timed_out(conn, member, current_unix_ms())?.is_some()
        || voice_refused(conn, member, channel_id, is_owner, needed)?.is_some();
    Ok(refused.then_some(reason))
}

/// What somebody needs to be in a voice channel. Asked when they join, and again when permissions change.
const TO_BE_IN_VOICE: u64 = permissions::VIEW_CHANNEL | permissions::CONNECT;

/// Takes everybody out of the voice channels they may no longer be in. Private calls have no roles.
pub fn put_out_refused(conn: &Connection, state: &ServerState, owner: Option<&PublicKey>) -> Result<Vec<BroadcastEvent>> {
    // Collected first: `out_of_calls` takes the same lock.
    let mut there: std::collections::BTreeSet<(u64, [u8; 32])> = state.media.channels.read().unwrap().iter()
        .flat_map(|(id, stream)| stream.sessions.values().map(|s| (*id, *s.public_key.as_bytes()))).collect();
    there.extend(channels::everybody_in_voice(conn)?);
    let mut events = Vec::new();
    for (channel_id, key) in there {
        let who = PublicKey::from_bytes(key);
        if voice_refused(conn, &who, channel_id, owner == Some(&who), TO_BE_IN_VOICE)?.is_none() { continue; }
        if channels::get_channel(conn, channel_id)?.is_none_or(|c| c.channel_type != ChannelType::Voice) { continue; }
        let was_in = channels::leave_voice(conn, channel_id, &who)?;
        events.extend(out_of_calls(conn, state, &who, Some(channel_id), if was_in { std::slice::from_ref(&channel_id) } else { &[] })?);
    }
    Ok(events)
}

/// May this event have changed who may talk or share somewhere?
pub fn changes_voice_powers(event: &ServerEvent) -> bool {
    matches!(event,
        ServerEvent::RoleUpdated { .. } | ServerEvent::RoleDeleted { .. } | ServerEvent::PermissionsChanged
        | ServerEvent::ChannelUpdated { .. } | ServerEvent::MemberTimeoutChanged { until_ms: Some(_), .. })
}

/// Closes the sound and pictures of everybody who may no longer send them, so losing the permission counts
/// during a call too. Frames of a closed track are dropped (`media_stream::on_frame_ingress`).
pub fn close_refused_tracks(conn: &Connection, state: &ServerState, owner: Option<&PublicKey>) -> Result<Vec<BroadcastEvent>> {
    let mut events = Vec::new();
    for (ch_id, stream_state) in state.media.channels.write().unwrap().iter_mut() {
        for (sid, session) in stream_state.sessions.iter_mut() {
            for kind in session.active_tracks.clone() {
                if track_refused(conn, &session.public_key, *ch_id, owner == Some(&session.public_key), kind)?.is_none() {
                    continue;
                }
                session.active_tracks.remove(&kind);
                events.push(BroadcastEvent {
                    target: voice_audience(conn, *ch_id)?,
                    event: ServerEvent::TrackDisabled { channel_id: *ch_id, session_id: *sid, kind },
                });
            }
        }
    }
    Ok(events)
}

/// A voice join/leave in a DM is never the server's business.
///
/// A server channel is a public place and its name is already server-visible;
/// recording that someone spoke in one tells an admin nothing they could not
/// see by looking. A DM call is the opposite — logging it would hand whoever
/// runs the server a permanent record of who called whom and for how long,
/// which is a call-detail record, and building one of those into a privacy
/// product by accident is exactly how this feature goes wrong.
fn voice_activity_is_loggable(channel: Option<&farder_protocol::server::ChannelInfo>) -> bool {
    match channel {
        Some(ch) => ch.channel_type != ChannelType::Dm,
        // Unknown channel: say nothing rather than guess. Fail closed.
        None => false,
    }
}

fn require_not_timed_out(conn: &Connection, member: &PublicKey) -> Result<Option<HandleResult>> {
    if let Some((until_ms, reason)) = members::is_timed_out(conn, member, current_unix_ms())? {
        let reason_part = reason.map(|r| format!(": {r}")).unwrap_or_default();
        return Ok(Some(HandleResult {
            response: ServerResponse::Error {
                reason: format!("timed out until {until_ms}{reason_part}"),
            },
            events: Vec::new(),
            orphaned_file_ids: vec![],
        }));
    }
    Ok(None)
}

/// Check that the actor outranks the target member.
fn require_member_hierarchy(
    conn: &Connection,
    actor: &PublicKey,
    is_owner: bool,
    target: &PublicKey,
) -> Result<Option<HandleResult>> {
    if is_owner {
        return Ok(None);
    }
    let actor_pos = members::get_highest_role_position(conn, actor)?;
    let target_pos = members::get_highest_role_position(conn, target)?;
    if actor_pos <= target_pos {
        return Ok(Some(HandleResult {
            response: ServerResponse::Error {
                reason: "cannot manage members at or above your own role level".to_string(),
            },
            events: Vec::new(),
            orphaned_file_ids: vec![],
        }));
    }
    Ok(None)
}

/// Class gate for every request that would produce (or act on) server-readable
/// content in a channel. `Some(denied)` must be propagated by the caller;
/// `None` means proceed.
///
/// FAIL CLOSED (spec rev 2, C8/F1): an unresolvable class — no `channels` row,
/// an unrecognised `content_class`, or a failed read — refuses exactly like a
/// declared E2EE channel. The refusal string is the single byte-identical
/// [`crate::channel_class::E2EE_REFUSED`], so a channel id is never an existence
/// oracle: a sealed channel and a channel that does not exist answer the same.
///
/// The refusal string — and ONLY the string — depends on the caller's negotiated
/// version: a v1 connection is told to upgrade, a v2 one gets `E2EE_REFUSED`.
/// This does not reopen the oracle, because the *set* of refused requests is
/// identical either way: sealed and unresolvable channels take the same branch,
/// so a v1 client learns "not for you", never "this id exists and is sealed".
fn require_plaintext_channel(
    conn: &Connection,
    state: &crate::state::ServerState,
    member: &PublicKey,
    channel_id: u64,
) -> Option<Result<HandleResult>> {
    if crate::channel_class::resolve(conn, channel_id).refuses_server_authored_content() {
        return Some(err(if connection_speaks_v2(state, member) {
            crate::channel_class::E2EE_REFUSED
        } else {
            UPGRADE_REQUIRED
        }));
    }
    None
}

/// Channel visibility: can `member` see `channel_id`? DM channels ⇒ participant;
/// all others ⇒ VIEW_CHANNEL. A missing (or soft-deleted) channel ⇒ `false`.
///
/// Two kinds of caller, and both matter for privacy:
/// - **Widget/event request arms** MUST map `false` (and a missing channel) to
///   the same opaque "... not found" error as a missing row, so an id is never
///   an existence oracle for an invisible channel. Those callers go through
///   [`widget_channel_visible`], which adds the Rung-2 class gate.
/// - **`subscriptions`** uses it as the subscribe permission boundary (see
///   `crate::subscriptions` — the subscription set never contains a member who
///   cannot see the channel).
///
/// **Deliberately NO channel-class check here.** An E2EE channel must stay
/// subscribable: sealed messages are delivered to subscribers like any other
/// broadcast, so gating this function on class would leave every member of a
/// sealed channel silently receiving nothing. Class is a gate on server-readable
/// CONTENT, not on membership or visibility.
pub(crate) fn channel_visible(
    conn: &Connection,
    member: &PublicKey,
    channel_id: u64,
    is_owner: bool,
) -> Result<bool> {
    let channel = match channels::get_channel(conn, channel_id)? {
        Some(c) => c,
        None => return Ok(false),
    };
    if channel.channel_type == ChannelType::Dm {
        channels::is_dm_participant(conn, channel_id, member)
    } else {
        let perms = resolve_member_perms_pub(conn, member, channel_id, is_owner)?;
        Ok(permissions::has(perms, permissions::VIEW_CHANNEL))
    }
}

#[cfg(test)]
pub(crate) fn widget_channel_visible_for_test(
    conn: &Connection,
    member: &PublicKey,
    channel_id: u64,
    is_owner: bool,
) -> Result<bool> {
    widget_channel_visible(conn, member, channel_id, is_owner)
}

/// These answers of `member`, in place of the ones before; none takes the vote back. `plain`: asked the way every app can, which may be one
/// that does not say that names are shown.
fn vote_in_poll(conn: &Connection, state: &ServerState, member: &PublicKey, is_owner: bool, poll_id: i64, options: &[u32], plain: bool) -> Result<HandleResult> {
    if !state.widget_limiter.allow(member.as_bytes()) {
        return err("slow down — too many interactions");
    }
    if let Some(denied) = require_not_timed_out(conn, member)? {
        return Ok(denied);
    }
    let Some(row) = crate::polls::get(conn, poll_id)? else { return err("poll not found") };
    if !widget_channel_visible(conn, member, row.channel_id as u64, is_owner)? {
        return err("poll not found");
    }
    // Closed check is exact even before the sweeper ticks: past closes_at counts.
    if row.closed_at.is_some() || row.closes_at.is_some_and(|t| crate::db::now() as i64 >= t) {
        return err("poll is closed");
    }
    let (choices, named) = crate::polls::kind(conn, poll_id)?;
    let mut picked = options.to_vec();
    picked.sort_unstable();
    picked.dedup();
    if picked.iter().any(|o| *o as usize >= row.options.len()) {
        return err("invalid option");
    }
    if picked.len() > choices as usize {
        return err(&format!("you can pick {choices} at most"));
    }
    if plain && named && !picked.is_empty() {
        return err("in this poll everybody sees who votes for what. This version of Farder does not show that yet: update it to vote here");
    }
    if picked == crate::polls::picked(conn, poll_id, member)? {
        // Nothing changes: no broadcast noise.
        return ok(ServerResponse::Ok);
    }
    crate::polls::vote_for(conn, poll_id, member, &picked)?;
    let to = || EventTarget::Subscribers(row.channel_id as u64);
    let mut events = vec![BroadcastEvent { target: to(), event: ServerEvent::PollUpdated { poll: crate::polls::build_info(conn, &row)? } }];
    if choices > 1 || named {
        events.push(BroadcastEvent { target: to(), event: ServerEvent::PollMoreUpdated { more: crate::polls::more(conn, &row)? } });
    }
    ok_with(ServerResponse::Ok, events)
}

/// Widget visibility: [`channel_visible`] AND the Rung-2 class gate.
///
/// A channel that is not definitely plaintext is **invisible to every widget
/// request**. No poll, giveaway or event can exist in an E2EE channel (create is
/// refused at `RunCommand`), so this is defence in depth — and it is expressed
/// as invisibility rather than a distinct error, so a widget id cannot be used
/// to classify a channel.
///
/// Kept separate from `channel_visible` rather than folded into it: that
/// function is also the Subscribe permission boundary, and a class check there
/// would make sealed channels unsubscribable.
fn widget_channel_visible(
    conn: &Connection,
    member: &PublicKey,
    channel_id: u64,
    is_owner: bool,
) -> Result<bool> {
    if crate::channel_class::resolve(conn, channel_id).refuses_server_authored_content() {
        return Ok(false);
    }
    channel_visible(conn, member, channel_id, is_owner)
}

/// The ONE error string every event arm returns for "no such event", "channel
/// gone", "not a DM participant" and "no VIEW_CHANNEL" — byte-identical so an
/// event id is never an existence oracle for an invisible channel.
const EVENT_NOT_FOUND: &str = "event not found";

/// Shared preamble for every event request: load the row and enforce channel
/// visibility. `None` ⇒ the caller MUST return `err(EVENT_NOT_FOUND)`.
fn visible_event(
    conn: &Connection,
    member: &PublicKey,
    is_owner: bool,
    event_id: i64,
) -> Result<Option<crate::channel_events::EventRow>> {
    let row = match crate::channel_events::get(conn, event_id)? {
        Some(r) => r,
        None => return Ok(None),
    };
    if !widget_channel_visible(conn, member, row.channel_id as u64, is_owner)? {
        return Ok(None);
    }
    Ok(Some(row))
}

const CARD_NOT_FOUND: &str = "card not found";

/// One answer for "there is none" and "not for you", like [`visible_event`].
fn visible_card(conn: &Connection, member: &PublicKey, is_owner: bool, id: i64) -> Result<Option<crate::cards::Row>> {
    let Some(row) = crate::cards::get(conn, id)? else { return Ok(None) };
    Ok(if widget_channel_visible(conn, member, row.channel_id, is_owner)? { Some(row) } else { None })
}

fn card_answer(conn: &Connection, row: &crate::cards::Row, member: &PublicKey, said: Option<String>, go_to: Option<u64>) -> Result<ServerResponse> {
    Ok(ServerResponse::Card { card: crate::cards::info(conn, row)?, mine: crate::cards::mine(conn, row, member)?, said, go_to })
}

// ---------------------------------------------------------------------------
// Mesh content gate
// ---------------------------------------------------------------------------

/// Whether a request requires the caller to be a LOG member on a mesh server.
/// Default-deny: everything is gated EXCEPT a small bootstrap allow-list that a
/// not-yet-member must be able to call — submit their join/device events, resolve
/// an invite code, and read server info. Adding to this list is a deliberate act.
fn request_requires_membership(req: &ServerRequest) -> bool {
    !matches!(
        req,
        ServerRequest::SubmitEvent { .. }
            | ServerRequest::ResolveInvite { .. }
            | ServerRequest::GetServerInfo
            | ServerRequest::GetMembershipStatus
            // v2: a client must be able to declare its version BEFORE it is a
            // member, or a joiner could never be told the server speaks v2. It
            // reads nothing and writes only the caller's own version slot.
            | ServerRequest::NegotiateProtocol { .. }
            // Asked by somebody whose own signed leaving has just been taken in, or who still waits to be let in. It only takes
            // the caller's own row away, and never a ban with it.
            | ServerRequest::LeaveServer
    )
}

/// What somebody may do whose joining waits for a decision, besides what everybody may: say who they are, and answer the questions.
fn for_those_who_wait(req: &ServerRequest) -> bool {
    matches!(req, ServerRequest::UpdateProfile { .. } | ServerRequest::GetJoinQuestions | ServerRequest::AnswerJoinQuestions { .. })
}

fn is_waiting(state: &crate::state::ServerState, who: &PublicKey) -> bool {
    state.log_state.lock().unwrap().as_ref().is_some_and(|ls| ls.is_pending(who))
}

/// Whether this connection may be shown E2EE content or handed a v2-only frame. One that never said what it speaks is v1: the only
/// fail-closed reading.
pub fn line_speaks_v2(state: &crate::state::ServerState, line: &LineId) -> bool {
    state.client_protocol.read().unwrap().get(line).copied().unwrap_or(1) >= farder_protocol::server::MIN_CLIENT_VERSION_FOR_E2EE
}

/// Whether any device of theirs does. What is sent goes by the device itself (`connection::may_receive`).
pub fn connection_speaks_v2(state: &crate::state::ServerState, member: &PublicKey) -> bool {
    crate::lines::best_version(state, member.as_bytes()) >= farder_protocol::server::MIN_CLIENT_VERSION_FOR_E2EE
}

/// What someone is told when the host reset this server's owner and they are not in the new history.
pub const RESET_BY_HOST: &str = "this server was reset by its host: ask the owner for a fresh invite to rejoin (your old messages are kept)";

/// What a v1 connection is told when it asks for something only a v2 client can
/// be given. Actionable where `E2EE_REFUSED` would be baffling.
pub const UPGRADE_REQUIRED: &str = "this channel requires a newer client";

/// On a mesh server (event log present), returns `Some(reason)` if `member` is
/// NOT a log member — meaning content must be denied. Returns `None` when the
/// caller is a log member OR this is a legacy server (no log). The reason
/// distinguishes a pending-approval join from a plain non-member (for client UX).
pub fn content_block_reason(state: &crate::state::ServerState, member: &PublicKey) -> Option<String> {
    let guard = state.log_state.lock().unwrap();
    match guard.as_ref() {
        Some(ls) if !ls.is_member(member) => Some(if ls.is_pending(member) {
            "pending approval: waiting for a moderator to approve your join".to_string()
        } else {
            "not a member of this server".to_string()
        }),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Main dispatch
// ---------------------------------------------------------------------------

/// What someone is told when they try to change something on a read-only copy.
/// Begins every refusal of a copy that stands in for the host.
pub const HOST_OFF: &str = "the host is off";
pub const READ_ONLY_COPY: &str = "the host of this server is offline, so you are reading a saved copy: you can read the history, but sending and changes wait until the host is back";

/// The requests a read-only copy still answers: reading history, members and info.
fn is_read_only_request(req: &ServerRequest) -> bool {
    // One list for the server and the app: see `ServerRequest::is_read_only`.
    req.is_read_only()
}

/// Changes that destroy something. The bulk-damage brake (`brake.rs`) limits how many of these one
/// account can make in a short time.
fn is_destructive(req: &ServerRequest) -> bool {
    matches!(
        req,
        ServerRequest::DeleteChannel { .. }
            | ServerRequest::EraseChannel { .. }
            | ServerRequest::DeleteCategory { .. }
            | ServerRequest::DeleteRole { .. }
            | ServerRequest::KickMember { .. }
            | ServerRequest::BanMember { .. }
            | ServerRequest::RemoveBot { .. }
            | ServerRequest::DeleteWebhook { .. }
    )
}

/// A deleted channel is shown to who could see and manage it.
fn may_bring_back(conn: &Connection, member: &PublicKey, channel: &ChannelInfo, is_owner: bool) -> Result<bool> {
    Ok(permissions::has(perms_in(conn, member, channel, is_owner)?, permissions::DELETE_CHANNELS | permissions::VIEW_CHANNEL))
}

/// The channel an event addresses, when its payload names one (ids only; never content).
fn payload_channel(payload: &EventPayload) -> Option<u64> {
    match payload {
        EventPayload::MessagePosted { channel_id, .. }
        | EventPayload::ChannelCreated { channel_id, .. }
        | EventPayload::MlsCommit { channel_id, .. }
        | EventPayload::MlsWelcome { channel_id, .. }
        | EventPayload::MlsLeafConfirmed { channel_id, .. }
        | EventPayload::MlsGroupReset { channel_id, .. }
        | EventPayload::MessagePostedE2ee { channel_id, .. }
        | EventPayload::MessageEditedE2ee { channel_id, .. }
        | EventPayload::MessageDeleted { channel_id, .. } => Some(*channel_id),
        _ => None,
    }
}

/// A thread's name is in everybody's list, so what the message covers (`||like this||`, `lib/spoiler.ts`) stays out of it.
pub(crate) fn without_spoilers(text: &str) -> String {
    let parts: Vec<&str> = text.split("||").collect();
    // Without a partner the last bars are just bars.
    let pairs = (parts.len() - 1) / 2 * 2;
    parts.iter().enumerate().map(|(i, p)| match i {
        i if i < pairs && i % 2 == 1 => "(spoiler)".to_string(),
        i if i > pairs => format!("||{p}"),
        _ => p.to_string(),
    }).collect()
}

/// `Search` and `SearchFor`: only what the member may read, and never private conversations (the server cannot read those).
fn search(conn: &Connection, member: &PublicKey, is_owner: bool, query: &str, channel_id: Option<u64>, filter: &farder_protocol::server::SearchFilter, limit: u32) -> Result<HandleResult> {
    let may = |cid: u64| resolve_member_perms(conn, member, cid, is_owner)
        .is_ok_and(|p| permissions::has(p, permissions::READ_MESSAGES) && permissions::has(p, permissions::VIEW_CHANNEL));
    if channel_id.is_some_and(|c| !may(c)) { return err("missing READ_MESSAGES permission"); }
    ok(ServerResponse::SearchResults { messages: messages::search_for(conn, query, channel_id, filter, limit.min(500), member, may)? })
}

/// Entry point. Wraps the dispatcher so every refused `SubmitEvent` leaves exactly one
/// `info` line for the server operator: payload type, author key prefix (8 hex chars),
/// device id, channel id (if any) and the refusal reason. Never the event body,
/// message content, sealed/MLS bytes or a full key. Accepted events log nothing.
///
/// `line` is the connection that asks (`lines.rs`): somebody may have several devices.
pub fn handle_request_on(
    line: &LineId,
    conn: &Connection,
    member: &PublicKey,
    is_owner: bool,
    request: ServerRequest,
    storage_dir: &str,
    state: &Arc<ServerState>,
) -> Result<HandleResult> {
    let meta = match &request {
        ServerRequest::SubmitEvent { event } => Some((
            crate::event_ingest::payload_type(&event.core.payload),
            hex::encode(&event.core.author.as_bytes()[..4]),
            event.core.device.to_string(),
            payload_channel(&event.core.payload),
        )),
        _ => None,
    };
    let result = handle_request_dispatch(line, conn, member, is_owner, request, storage_dir, state)?;
    if let (Some((kind, author, device, channel)), ServerResponse::Error { reason }) = (meta, &result.response) {
        let channel = channel.map(|c| c.to_string()).unwrap_or_else(|| "-".into());
        tracing::info!("refused event: type={kind} author={author} device={device} channel={channel} reason={reason}");
    }
    Ok(result)
}

/// The same without a connection, for tests: the member's own key stands for it.
pub fn handle_request(conn: &Connection, member: &PublicKey, is_owner: bool, request: ServerRequest, storage_dir: &str, state: &Arc<ServerState>) -> Result<HandleResult> {
    handle_request_on(member.as_bytes(), conn, member, is_owner, request, storage_dir, state)
}

fn handle_request_dispatch(
    line: &LineId,
    conn: &Connection,
    member: &PublicKey,
    is_owner: bool,
    request: ServerRequest,
    storage_dir: &str,
    state: &Arc<ServerState>,
) -> Result<HandleResult> {
    // The session gate (docs/modules/sessions.md, rules 1-3): a member of an ended session is refused
    // ("this session has ended"), a temporary member keeps to the allowlist in `sessions::classify`.
    if let Err(reason) = crate::sessions::gate_request(conn, member, &request) {
        return err(&reason);
    }
    if crate::newcomers::has_words(&request) && crate::newcomers::needed(conn, member, is_owner)? { return err(crate::newcomers::FIRST); }
    // A read-only copy answers reads and refuses everything else, with a plain reason.
    if state.is_read_only() && !is_read_only_request(&request) {
        if let Some(moved) = state.moved_to.lock().unwrap().as_ref() {
            return err(&format!("this server moved to a new host ({moved})"));
        }
        return match (state.stand_in.get(), &request) {
            (Some(s), ServerRequest::SubmitEvent { event }) => match s.take(conn, state, member, is_owner || members::is_replica(conn, member), event) {
                Ok(new) => {
                    let events = new.map(|message| BroadcastEvent { target: EventTarget::Subscribers(message.channel_id), event: ServerEvent::NewMessage { message } });
                    ok_with(ServerResponse::EventAccepted { event_hash: event.hash(), timestamp: event.core.timestamp }, events.into_iter().collect())
                }
                Err(e) => err(&format!("{HOST_OFF}: {e:#}")),
            },
            (Some(_), _) => err(&format!("{HOST_OFF}: only messages in ordinary channels can be sent, the rest waits until the host is back")),
            _ => err(READ_ONLY_COPY),
        };
    }
    if !is_destructive(&request) {
        return handle_request_inner(line, conn, member, is_owner, request, storage_dir, state);
    }
    let now = crate::db::now();
    let who = *member.as_bytes();
    if let Err(wait) = state.brake.check(&who, now) {
        // Say so in the audit log, for everyone who manages the server.
        let events = audit_emit(conn, member, None, "destructive_brake", serde_json::json!({
            "limit": state.brake.budget, "window_secs": state.brake.window_secs, "retry_in_secs": wait,
        })).into_iter().collect();
        return Ok(HandleResult {
            response: ServerResponse::Error {
                reason: format!(
                    "slow down: this account already made {} destructive changes (deleting, banning, removing) in the last {} minutes. This limit protects the server if an account is stolen. Try again in about {} minute(s); the host can change it with --destructive-budget.",
                    state.brake.budget, state.brake.window_secs / 60, (wait + 59) / 60),
            },
            events,
            orphaned_file_ids: vec![],
        });
    }
    let result = handle_request_inner(line, conn, member, is_owner, request, storage_dir, state)?;
    // Only a change that actually happened uses up the budget (a refused request costs nothing).
    if !matches!(result.response, ServerResponse::Error { .. }) {
        state.brake.record(&who, now);
    }
    Ok(result)
}

fn handle_request_inner(
    line: &LineId,
    conn: &Connection,
    member: &PublicKey,
    is_owner: bool,
    request: ServerRequest,
    storage_dir: &str,
    state: &Arc<ServerState>,
) -> Result<HandleResult> {
    // Mesh content gate: when this server has an event log, the log is
    // authoritative for membership. A caller who is not a log member may only
    // make bootstrap requests (submit join events, resolve an invite, read
    // server info); everything else is rejected. Legacy servers (no log) skip
    // this entirely.
    if request_requires_membership(&request) && !(for_those_who_wait(&request) && is_waiting(state, member)) {
        if let Some(mut reason) = content_block_reason(state, member) {
            // After a host-side owner reset the old members are not in the new history. Say what
            // happened and what to do, instead of a bare "not a member".
            if reason == "not a member of this server"
                && members::get_member(conn, member).ok().flatten().is_some()
                && crate::db::get_setting(conn, "owner_reset_at").ok().flatten().is_some()
            {
                reason = RESET_BY_HOST.to_string();
            }
            return err(&reason);
        }
    }
    // A guest's session ends with their link, even on a connection that is already open.
    if let Some(end) = members::guest_expiry(conn, member) {
        if crate::db::now() >= end {
            return err("this guest link has expired");
        }
    }

    match request {
        // ----------------------------------------------------------------
        // Messaging
        // ----------------------------------------------------------------
        ServerRequest::SendMessage {
            channel_id,
            content,
            reply_to,
            attachment_ids,
        } => {
            if let Some(denied) = require_not_timed_out(conn, member)? {
                return Ok(denied);
            }
            // Class gate BEFORE any allocation-heavy work (attachment lookups,
            // FTS insert). The choke point in `messages.rs` would also refuse,
            // but a hard error is the wrong answer to a request — this is the
            // clean "not available in encrypted channels".
            if let Some(denied) = require_plaintext_channel(conn, state, member, channel_id) {
                return denied;
            }
            if content.len() > 8000 && content.len() > crate::groups::longest(conn, channel_id)? {
                return err("message content too long (max 8000 characters)");
            }
            if attachment_ids.len() > 10 {
                return err("too many attachments (max 10)");
            }

            if let Some(reason) = may_write(conn, member, is_owner, channel_id)? { return err(&reason); }
            if let Some(reason) = crate::groups::not_for_all(conn, channel_id, &content)? { return err(&reason); }
            if let Some(reason) = crate::word_filter::not_allowed(conn, member, is_owner, channel_id, &content)? { return refused(conn, state, member, is_owner, reason); }
            let leave = match crate::pace::may(conn, state, member, is_owner, channel_id, None)? { Ok(l) => l, Err(reason) => return refused(conn, state, member, is_owner, reason) };
            let (server, owner) = (state.server_name(), state.owner_now());
            let here = crate::rules::Here { server: &server, owner: owner.as_ref() };
            let rules = crate::rules::heard(conn, here, member, channel_id, &content, None);
            if let Some(reason) = rules.stops() { return Ok(HandleResult { response: ServerResponse::Error { reason }, events: rules.run(conn, here, member, channel_id, None), orphaned_file_ids: vec![] }); }

            let said = crate::counting::look(conn, channel_id, member, &content, false)?;
            if let crate::counting::Said::No(reason) = &said { return err(reason); }

            let id = messages::insert_message(conn, channel_id, member, &content, reply_to)?;
            state.pace.wrote(leave);

            // Create attachment records
            for (pos, file_id) in attachment_ids.iter().enumerate() {
                let file = crate::attachments::get_file(conn, *file_id)?
                    .ok_or_else(|| anyhow::anyhow!("attachment file_id {} not found", file_id))?;
                if !is_owner && !crate::attachments::is_uploader(conn, &file, member)? {
                    return err("cannot attach files uploaded by another member");
                }
                crate::attachments::create_message_attachment(
                    conn, id, *file_id, pos as u32, &file.original_name,
                    file.width, file.height, file.duration_secs,
                )?;
            }

            let msg = match messages::get_message(conn, id, member)? {
                Some(m) => m,
                None => return err("failed to retrieve sent message"),
            };
            let timestamp = msg.timestamp;
            let event = BroadcastEvent {
                target: EventTarget::Subscribers(channel_id),
                event: ServerEvent::NewMessage { message: msg },
            };
            ok_with(
                ServerResponse::MessageSent { id, timestamp },
                std::iter::once(event).chain(rules.run(conn, here, member, channel_id, Some(id))).chain(crate::counting::stored(conn, &said, member, id)?).chain(crate::levels::wrote(conn, here, member, channel_id)).collect(),
            )
        }

        ServerRequest::EditMessage {
            message_id,
            new_content,
        } => {
            let msg = match messages::get_message(conn, message_id, member)? {
                Some(m) => m,
                None => return err("message not found"),
            };
            if new_content.len() > 8000 && new_content.len() > crate::groups::longest(conn, msg.channel_id)? {
                return err("message content too long (max 8000 characters)");
            }
            if msg.author != *member {
                return err("can only edit own messages");
            }
            // `EditMessage { new_content: String }` ships the whole body in
            // plaintext (spec Coexistence row 10). Sealed edits ride
            // `MessageEditedE2ee` instead.
            if let Some(denied) = require_plaintext_channel(conn, state, member, msg.channel_id) {
                return denied;
            }
            if let Some(reason) = crate::groups::not_for_all(conn, msg.channel_id, &new_content)? { return err(&reason); }
            if let Some(reason) = crate::word_filter::not_allowed(conn, member, is_owner, msg.channel_id, &new_content)? { return refused(conn, state, member, is_owner, reason); }
            let (server, owner) = (state.server_name(), state.owner_now());
            let here = crate::rules::Here { server: &server, owner: owner.as_ref() };
            let rules = crate::rules::heard(conn, here, member, msg.channel_id, &new_content, Some(&msg.content));
            if let Some(reason) = rules.stops() { return Ok(HandleResult { response: ServerResponse::Error { reason }, events: rules.run(conn, here, member, msg.channel_id, None), orphaned_file_ids: vec![] }); }
            if new_content != msg.content && !crate::counting::may_change(conn, msg.channel_id, &msg.content)? { return err("a number people counted with cannot be changed"); }
            if new_content != msg.content { crate::message_log::note(conn, message_id, member, false)?; }
            messages::edit_message(conn, message_id, &new_content)?;
            let updated = messages::get_message(conn, message_id, member)?.unwrap();
            let edited_at = updated.edited_at.unwrap_or(0);
            let channel_id = msg.channel_id;
            let event = BroadcastEvent {
                target: EventTarget::Subscribers(channel_id),
                event: ServerEvent::MessageEdited {
                    message_id,
                    channel_id,
                    new_content,
                    edited_at,
                },
            };
            ok_with(ServerResponse::Ok, std::iter::once(event).chain(rules.run(conn, here, member, channel_id, Some(message_id))).collect())
        }

        ServerRequest::SetMessageHidden { message_id, hidden } => {
            // Whoever may not know of it hears the same as when there is none.
            let Some((msg, hider)) = messages::get_even_hidden(conn, message_id)? else { return err("message not found") };
            let hider = hider.map(|(by, _)| by);
            let channel_id = msg.channel_id;
            let moderates = permissions::has(resolve_member_perms(conn, member, channel_id, is_owner)?, permissions::MANAGE_MESSAGES)
                && channels::get_channel(conn, channel_id)?.is_some_and(|c| c.channel_type != ChannelType::Dm);
            // Its author's own business: a delete that can still be undone.
            let own = msg.author == *member && hider.as_ref().is_none_or(|h| h == member);
            let theirs = moderates && hider.as_ref() != Some(&msg.author);
            if !own && !theirs { return err("message not found"); }
            if hidden == hider.is_some() { return ok(ServerResponse::Ok); }
            if let Some(denied) = require_plaintext_channel(conn, state, member, channel_id) { return denied; }
            if msg.widget.is_some() { return err("a poll, giveaway or event cannot be hidden, only deleted"); }
            messages::set_hidden(conn, message_id, hidden.then_some(member))?;
            let mut events = vec![BroadcastEvent {
                target: EventTarget::Subscribers(channel_id),
                event: match messages::get_message(conn, message_id, member)? {
                    Some(message) => ServerEvent::MessageRestored { message },
                    None => ServerEvent::MessageDeleted { message_id, channel_id },
                },
            }];
            if msg.author != *member {
                let what = if hidden { "message_hidden" } else { "message_restored" };
                events.extend(audit_emit(conn, member, Some(&msg.author), what, json!({ "channel_id": channel_id, "message_id": message_id })));
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::ListHiddenMessages => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_MESSAGES, "MANAGE_MESSAGES")? { return Ok(denied); }
            let mut out = Vec::new();
            for (message, hidden_by, hidden_at) in messages::list_hidden(conn)? {
                // Not from a channel this moderator may not read.
                let perms = resolve_member_perms(conn, member, message.channel_id, is_owner)?;
                if permissions::has(perms, permissions::MANAGE_MESSAGES) && permissions::has(perms, permissions::VIEW_CHANNEL | permissions::READ_MESSAGES) {
                    out.push(farder_protocol::server::HiddenMessage { message, hidden_by, hidden_at });
                }
            }
            ok(ServerResponse::HiddenMessages { messages: out })
        }

        ServerRequest::DeleteMessage { message_id } => {
            let msg = match messages::get_even_hidden(conn, message_id)?.map(|(m, _)| m) {
                Some(m) => m,
                None => return err("message not found"),
            };
            let channel_id = msg.channel_id;

            if msg.author != *member {
                // Check MANAGE_MESSAGES
                let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
                if !permissions::has(perms, permissions::MANAGE_MESSAGES) {
                    return err("missing MANAGE_MESSAGES permission");
                }
            }

            crate::message_log::note(conn, message_id, member, true)?;
            let orphans = messages::delete_message(conn, message_id)?;
            // The signed message stays in the log: without this it would be back after the next start (`event_ingest::reconcile_messages`).
            if let Some(hash) = &msg.event_hash { conn.execute("INSERT OR IGNORE INTO deleted_unsigned (event_hash) VALUES (?1)", [hash])?; }
            let mut events = vec![BroadcastEvent {
                target: EventTarget::Subscribers(channel_id),
                event: ServerEvent::MessageDeleted {
                    message_id,
                    channel_id,
                },
            }];
            events.extend(crate::counting::deleted(conn, message_id)?);
            // Widget hook: deleting a poll card closes its poll; deleting a
            // giveaway card CANCELS an open giveaway (no draw ever happens, no
            // announcement). Rows retained for audit in both cases; no zombie
            // open widgets. Persisted before the broadcast.
            if let Some(widget_json) = msg.widget.as_deref() {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(widget_json) {
                    match v.get("type").and_then(|t| t.as_str()) {
                        Some("poll") => {
                            if let Some(poll_id) = v.get("id").and_then(|i| i.as_i64()) {
                                if let Some(row) = crate::polls::get(conn, poll_id)? {
                                    if row.closed_at.is_none() {
                                        crate::polls::close(conn, poll_id, crate::db::now() as i64)?;
                                        let closed_row = crate::polls::get(conn, poll_id)?
                                            .ok_or_else(|| anyhow::anyhow!("poll row vanished during close"))?;
                                        let info = crate::polls::build_info(conn, &closed_row)?;
                                        events.push(BroadcastEvent {
                                            target: EventTarget::Subscribers(channel_id),
                                            event: ServerEvent::PollUpdated { poll: info },
                                        });
                                    }
                                }
                            }
                        }
                        Some("giveaway") => {
                            if let Some(giveaway_id) = v.get("id").and_then(|i| i.as_i64()) {
                                if let Some(row) = crate::giveaways::get(conn, giveaway_id)? {
                                    // Only an OPEN giveaway cancels; an ended/cancelled
                                    // card delete changes nothing (winner stands).
                                    if row.status == "open" {
                                        crate::giveaways::cancel(conn, giveaway_id)?;
                                        let updated = crate::giveaways::get(conn, giveaway_id)?
                                            .ok_or_else(|| anyhow::anyhow!("giveaway row vanished during cancel"))?;
                                        let info = crate::giveaways::build_info(conn, &updated)?;
                                        events.push(BroadcastEvent {
                                            target: EventTarget::Subscribers(channel_id),
                                            event: ServerEvent::GiveawayUpdated { giveaway: info },
                                        });
                                    }
                                }
                            }
                        }
                        Some("event") => {
                            if let Some(event_id) = v.get("id").and_then(|i| i.as_i64()) {
                                crate::plans::stop_event(conn, event_id)?;
                                if let Some(row) = crate::channel_events::get(conn, event_id)? {
                                    // Deleting the card CANCELS an upcoming event
                                    // (rows retained for audit). The sweeper's
                                    // cancel-notify pass then DMs the Going list,
                                    // and no announcement can ever post — the
                                    // status='upcoming' guard in start_and_announce
                                    // fails from here on.
                                    if row.status == "upcoming" {
                                        crate::channel_events::cancel(
                                            conn,
                                            event_id,
                                            crate::db::now() as i64,
                                        )?;
                                        let updated = crate::channel_events::get(conn, event_id)?
                                            .ok_or_else(|| anyhow::anyhow!("event row vanished during cancel"))?;
                                        let info =
                                            crate::channel_events::build_info(conn, &updated)?;
                                        events.push(BroadcastEvent {
                                            target: EventTarget::Subscribers(channel_id),
                                            event: ServerEvent::EventUpdated { event: info },
                                        });
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(HandleResult {
                response: ServerResponse::Ok,
                events,
                orphaned_file_ids: orphans,
            })
        }

        ServerRequest::FetchHistory {
            channel_id,
            before_id,
            limit,
        } => {
            let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
            if !permissions::has(perms, permissions::READ_MESSAGES) {
                return err("missing READ_MESSAGES permission");
            }
            let limit = limit.min(500);
            let msgs = messages::fetch_history(conn, channel_id, before_id, limit, member)?;
            ok(ServerResponse::History { messages: msgs })
        }

        ServerRequest::PinMessage { message_id } => {
            let msg = match messages::get_message(conn, message_id, member)? {
                Some(m) => m,
                None => return err("message not found"),
            };
            let channel_id = msg.channel_id;
            let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
            if !permissions::has(perms, permissions::PIN_MESSAGES) {
                return err("missing PIN_MESSAGES permission");
            }
            messages::pin_message(conn, message_id)?;
            let event = BroadcastEvent {
                target: EventTarget::Subscribers(channel_id),
                event: ServerEvent::MessagePinned {
                    message_id,
                    channel_id,
                },
            };
            ok_with(ServerResponse::Ok, vec![event])
        }

        ServerRequest::UnpinMessage { message_id } => {
            let msg = match messages::get_message(conn, message_id, member)? {
                Some(m) => m,
                None => return err("message not found"),
            };
            let channel_id = msg.channel_id;
            let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
            if !permissions::has(perms, permissions::PIN_MESSAGES) {
                return err("missing PIN_MESSAGES permission");
            }
            messages::unpin_message(conn, message_id)?;
            let event = BroadcastEvent {
                target: EventTarget::Subscribers(channel_id),
                event: ServerEvent::MessageUnpinned {
                    message_id,
                    channel_id,
                },
            };
            ok_with(ServerResponse::Ok, vec![event])
        }

        ServerRequest::Search {
            query,
            channel_id,
            limit,
        } => {
            search(conn, member, is_owner, &query, channel_id, &Default::default(), limit)
        }
        ServerRequest::SearchFor { query, channel_id, filter, limit } => search(conn, member, is_owner, &query, channel_id, &filter, limit),

        ServerRequest::Typing { channel_id } => {
            let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
            if !permissions::has(perms, permissions::SEND_MESSAGES) {
                return err("missing SEND_MESSAGES permission");
            }
            let event = BroadcastEvent {
                target: EventTarget::Subscribers(channel_id),
                event: ServerEvent::TypingStarted {
                    channel_id,
                    public_key: member.clone(),
                },
            };
            ok_with(ServerResponse::Ok, vec![event])
        }

        // ----------------------------------------------------------------
        // Channel management
        // ----------------------------------------------------------------
        ServerRequest::CreateChannel {
            name,
            channel_type,
            category_id,
            position,
        } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::CREATE_CHANNELS, "CREATE_CHANNELS")? {
                return Ok(denied);
            }
            let pos = position.unwrap_or(0);
            let channel_id =
                channels::create_channel(conn, &name, channel_type, category_id, pos)?;
            let channel = channels::get_channel(conn, channel_id)?.unwrap();
            let audit_meta = json!({
                "channel_id": channel.id,
                "channel_name": channel.name,
                "channel_type": format!("{:?}", channel.channel_type),
            });
            let mut events = vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::ChannelCreated {
                    channel: channel.clone(),
                },
            }];
            if let Some(audit_evt) = audit_emit(conn, member, None, "channel_created", audit_meta) {
                events.push(audit_evt);
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::UpdateChannel {
            channel_id,
            name,
            topic,
            nsfw,
            slow_mode_secs,
            retention_secs,
            category_id,
            position,
        } => {
            let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
            if !permissions::has(perms, permissions::EDIT_CHANNELS) {
                return err("missing EDIT_CHANNELS permission");
            }
            // Capture pre-update name so we can detect actual rename for audit.
            let (prev_name, prev_slow) = channels::get_channel(conn, channel_id)?
                .map(|ch| (ch.name, ch.slow_mode_secs))
                .unwrap_or_default();
            let slow_mode_secs = slow_mode_secs.map(|s| s.min(crate::pace::MAX_SLOW));
            channels::update_channel(
                conn,
                channel_id,
                name.as_deref(),
                topic.as_deref(),
                nsfw,
                slow_mode_secs,
                retention_secs,
                category_id,
                position,
            )?;
            let channel = channels::get_channel(conn, channel_id)?.unwrap();
            let mut events = vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::ChannelUpdated {
                    channel: channel.clone(),
                },
            }];
            if channel.slow_mode_secs != prev_slow {
                events.extend(audit_emit(conn, member, None, "slow_mode_changed", json!({
                    "channel_id": channel_id, "channel_name": channel.name, "secs": channel.slow_mode_secs,
                })));
            }
            // Only audit when the channel was actually renamed.
            if let Some(new_name) = name.as_deref() {
                if new_name != prev_name {
                    if let Some(audit_evt) = audit_emit(
                        conn,
                        member,
                        None,
                        "channel_renamed",
                        json!({
                            "channel_id": channel_id,
                            "old_name": prev_name,
                            "new_name": new_name,
                        }),
                    ) {
                        events.push(audit_evt);
                    }
                }
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::DeleteChannel { channel_id } => {
            // A channel that is already gone is refused (an Error costs no brake budget, so a stale retry is harmless).
            let Some(prev_channel) = channels::get_channel(conn, channel_id)? else { return err("that channel no longer exists") };
            let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
            if !permissions::has(perms, permissions::DELETE_CHANNELS) {
                return err("missing DELETE_CHANNELS permission");
            }
            let prev_channel_name = prev_channel.name;
            crate::trash::put(conn, channel_id, crate::db::now())?;
            let mut events = vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::ChannelDeleted { channel_id },
            }];
            if let Some(audit_evt) = audit_emit(
                conn,
                member,
                None,
                "channel_deleted",
                json!({ "channel_id": channel_id, "channel_name": prev_channel_name }),
            ) {
                events.push(audit_evt);
            }
            ok_with(ServerResponse::Ok, events)
        }

        // ----------------------------------------------------------------
        // Category management
        // ----------------------------------------------------------------
        ServerRequest::CreateCategory { name, position } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            let pos = position.unwrap_or(0);
            let category_id = channels::create_category(conn, &name, pos)?;
            let category = channels::get_category(conn, category_id)?.unwrap();
            let event = BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::CategoryCreated {
                    category: category.clone(),
                },
            };
            ok_with(ServerResponse::Ok, vec![event])
        }

        ServerRequest::UpdateCategory {
            category_id,
            name,
            position,
        } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            channels::update_category(conn, category_id, name.as_deref(), position)?;
            let category = channels::get_category(conn, category_id)?.unwrap();
            let event = BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::CategoryUpdated {
                    category: category.clone(),
                },
            };
            ok_with(ServerResponse::Ok, vec![event])
        }

        ServerRequest::DeleteCategory { category_id } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            channels::delete_category(conn, category_id)?;
            let event = BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::CategoryDeleted { category_id },
            };
            ok_with(ServerResponse::Ok, vec![event])
        }

        // ----------------------------------------------------------------
        // Role management
        // ----------------------------------------------------------------
        ServerRequest::CreateRole {
            name,
            permissions: perms_bits,
            color,
            position,
            hoist,
        } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_ROLES, "MANAGE_ROLES")? {
                return Ok(denied);
            }
            let pos = position.unwrap_or(0);
            if let Some(denied) = require_role_hierarchy(conn, member, is_owner, pos)? {
                return Ok(denied);
            }
            if let Some(denied) = require_own_powers(conn, member, is_owner, perms_bits)? { return Ok(denied); }
            let role_id = members::create_role(
                conn,
                &name,
                perms_bits,
                color.as_deref(),
                pos,
                false,
                hoist.unwrap_or(false),
            )?;
            let role = members::get_role(conn, role_id)?.unwrap();
            let audit_meta = json!({
                "role_id": role.id,
                "role_name": role.name,
                "permissions": role.permissions.to_string(),
            });
            let mut events = vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::RoleCreated { role: role.clone() },
            }];
            if let Some(audit_evt) = audit_emit(conn, member, None, "role_created", audit_meta) {
                events.push(audit_evt);
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::CopyRole { role_id } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_ROLES, "MANAGE_ROLES")? { return Ok(denied); }
            let Some(from) = members::get_role(conn, role_id)? else { return err("this role is not there any more") };
            if let Some(denied) = require_role_hierarchy(conn, member, is_owner, from.position)? { return Ok(denied); }
            if let Some(denied) = require_own_powers(conn, member, is_owner, from.permissions)? { return Ok(denied); }
            let name = format!("{} (copy)", from.name);
            let id = members::create_role(conn, &name, from.permissions, from.color.as_deref(), from.position, false, from.hoist)?;
            members::copy_overrides(conn, role_id, id)?;
            let role = members::get_role(conn, id)?.unwrap();
            let meta = json!({ "role_id": role.id, "role_name": role.name, "permissions": role.permissions.to_string(), "copy_of": role_id });
            let mut events = vec![BroadcastEvent { target: EventTarget::All, event: ServerEvent::RoleCreated { role } }];
            events.extend(audit_emit(conn, member, None, "role_created", meta));
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::UpdateRole {
            role_id,
            name,
            permissions: perms_bits,
            color,
            position,
            hoist,
        } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_ROLES, "MANAGE_ROLES")? {
                return Ok(denied);
            }
            let target_role = members::get_role(conn, role_id)?.ok_or_else(|| anyhow::anyhow!("role not found"))?;
            if let Some(denied) = require_role_hierarchy(conn, member, is_owner, target_role.position)? {
                return Ok(denied);
            }
            if let Some(new_pos) = position {
                if let Some(denied) = require_role_hierarchy(conn, member, is_owner, new_pos)? {
                    return Ok(denied);
                }
            }
            // Capture prior permissions BEFORE update so we can detect a real change.
            let prev_perms = target_role.permissions;
            if let Some(denied) = require_own_powers(conn, member, is_owner, perms_bits.unwrap_or(0) & !prev_perms)? { return Ok(denied); }
            // color field in UpdateRole is Option<String> (not Option<Option<String>>),
            // so we pass it as Some(color.as_deref()) when present, None when absent.
            let color_param: Option<Option<&str>> = color.as_ref().map(|c| Some(c.as_str()));
            members::update_role(
                conn,
                role_id,
                name.as_deref(),
                perms_bits,
                color_param,
                position,
                hoist,
            )?;
            let role = members::get_role(conn, role_id)?.unwrap();
            let mut events = vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::RoleUpdated { role: role.clone() },
            }];
            // Only audit when the permissions field was provided AND actually changed.
            if let Some(new_perms) = perms_bits {
                if new_perms != prev_perms {
                    if let Some(audit_evt) = audit_emit(
                        conn,
                        member,
                        None,
                        "role_perms_changed",
                        json!({
                            "role_id": role_id,
                            "old_permissions": prev_perms.to_string(),
                            "new_permissions": new_perms.to_string(),
                        }),
                    ) {
                        events.push(audit_evt);
                    }
                }
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::DeleteRole { role_id } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_ROLES, "MANAGE_ROLES")? {
                return Ok(denied);
            }
            let target_role = members::get_role(conn, role_id)?.ok_or_else(|| anyhow::anyhow!("role not found"))?;
            if let Some(denied) = require_role_hierarchy(conn, member, is_owner, target_role.position)? {
                return Ok(denied);
            }
            // Capture name BEFORE delete.
            let prev_name = target_role.name.clone();
            members::delete_role(conn, role_id)?;
            let mut events = vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::RoleDeleted { role_id },
            }];
            if let Some(audit_evt) = audit_emit(
                conn,
                member,
                None,
                "role_deleted",
                json!({ "role_id": role_id, "role_name": prev_name }),
            ) {
                events.push(audit_evt);
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::AssignRole { member_key, role_id } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_ROLES, "MANAGE_ROLES")? {
                return Ok(denied);
            }
            let target_role = members::get_role(conn, role_id)?.ok_or_else(|| anyhow::anyhow!("role not found"))?;
            if let Some(denied) = require_role_hierarchy(conn, member, is_owner, target_role.position)? {
                return Ok(denied);
            }
            if members::get_member(conn, &member_key)?.is_none() { return ok(ServerResponse::Error { reason: "That person is not on this server.".into() }); }
            let had = members::get_member_role_ids(conn, &member_key)?.contains(&role_id);
            members::assign_role(conn, &member_key, role_id)?;
            let role_name = target_role.name.clone();
            let mut events = vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::PermissionsChanged,
            }];
            if let Some(audit_evt) = audit_emit(
                conn,
                member,
                Some(&member_key),
                "role_assigned",
                json!({ "role_id": role_id, "role_name": role_name }),
            ) {
                events.push(audit_evt);
            }
            if !had { events.extend(role_rules(conn, state, member, &member_key, &[], &[role_id])); }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::RemoveRole { member_key, role_id } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_ROLES, "MANAGE_ROLES")? {
                return Ok(denied);
            }
            let target_role = members::get_role(conn, role_id)?.ok_or_else(|| anyhow::anyhow!("role not found"))?;
            if let Some(denied) = require_role_hierarchy(conn, member, is_owner, target_role.position)? {
                return Ok(denied);
            }
            let had = members::get_member_role_ids(conn, &member_key)?.contains(&role_id);
            members::unassign_role(conn, &member_key, role_id)?;
            let role_name = target_role.name.clone();
            let mut events = vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::PermissionsChanged,
            }];
            if let Some(audit_evt) = audit_emit(
                conn,
                member,
                Some(&member_key),
                "role_removed",
                json!({ "role_id": role_id, "role_name": role_name }),
            ) {
                events.push(audit_evt);
            }
            if had { events.extend(role_rules(conn, state, member, &member_key, &[role_id], &[])); }
            ok_with(ServerResponse::Ok, events)
        }

        // ----------------------------------------------------------------
        // Member management
        // ----------------------------------------------------------------
        ServerRequest::KickMember { member_key } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::KICK_MEMBERS, "KICK_MEMBERS")? {
                return Ok(denied);
            }
            if let Some(denied) = require_member_hierarchy(conn, member, is_owner, &member_key)? {
                return Ok(denied);
            }
            // The system identity holds no roles, so require_member_hierarchy
            // cannot stop this. Deleting its members row would break every
            // reminder/event DM (build_member_info fails), and the `bots` row
            // survives, so get_or_create_system_identity would return early.
            // (bots.rs self-heals too — this is the front door.)
            if crate::bots::is_system_identity(conn, &member_key)? {
                return err("that identity can't be removed");
            }
            let bye = crate::helpers::left(conn, crate::rules::Here { server: &state.server_name(), owner: state.owner_now().as_ref() }, &member_key)?;
            let gone = out_of_the_server(conn, state, &member_key, || members::remove_member(conn, &member_key))?;
            let mut events = vec![BroadcastEvent {
                target: EventTarget::Members(vec![member_key.clone()]),
                event: ServerEvent::YouWereKicked,
            }];
            events.push(BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::MemberLeft {
                    public_key: member_key.clone(),
                },
            });
            if let Some(audit_evt) = audit_emit(conn, member, Some(&member_key), "kick", json!({})) {
                events.push(audit_evt);
            }
            events.extend(gone);
            events.extend(bye);
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::LeaveServer => {
            if is_owner { return err("this server is yours, so you cannot leave it"); }
            // A ban or a timeout is kept in the row.
            let Some(row) = members::get_member(conn, member)? else { return ok(ServerResponse::Ok) };
            if row.banned || row.revoked { return err("you are not a member of this server"); }
            // The signed history says who is a member: it has to say so first.
            if state.log_state.lock().unwrap().as_ref().is_some_and(|ls| ls.is_member(member)) { return err("your leaving is not in this server's history yet"); }
            if let Some(denied) = require_not_timed_out(conn, member)? { return Ok(denied); }
            crate::helpers::forget_answers(conn, member)?;
            let bye = crate::helpers::left(conn, crate::rules::Here { server: &state.server_name(), owner: state.owner_now().as_ref() }, member).unwrap_or_else(|e| { tracing::warn!("goodbye failed: {e}"); vec![] });
            let gone = out_of_the_server(conn, state, member, || members::remove_member(conn, member))?;
            let mut events = vec![BroadcastEvent { target: EventTarget::All, event: ServerEvent::MemberLeft { public_key: member.clone() } }];
            events.extend(audit_emit(conn, member, None, "member_left", json!({})));
            events.extend(gone);
            events.extend(bye);
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::BanMember { member_key, reason } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::BAN_MEMBERS, "BAN_MEMBERS")? {
                return Ok(denied);
            }
            if let Some(denied) = require_member_hierarchy(conn, member, is_owner, &member_key)? {
                return Ok(denied);
            }
            // Same reasoning as KickMember: no roles => no hierarchy protection.
            if crate::bots::is_system_identity(conn, &member_key)? {
                return err("that identity can't be removed");
            }
            let bye = crate::helpers::left(conn, crate::rules::Here { server: &state.server_name(), owner: state.owner_now().as_ref() }, &member_key)?;
            let gone = out_of_the_server(conn, state, &member_key, || members::ban_member(conn, &member_key, reason.as_deref()))?;
            let reason_for_audit = reason.clone();
            let reason_for_target_event = reason.clone();
            let target_for_audit = member_key.clone();
            let target_for_kicked_event = member_key.clone();
            let mut events = vec![BroadcastEvent {
                target: EventTarget::Members(vec![target_for_kicked_event]),
                event: ServerEvent::YouWereBanned {
                    reason: reason_for_target_event,
                },
            }];
            events.push(BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::MemberBanned {
                    public_key: member_key,
                    reason,
                },
            });
            if let Some(audit_evt) = audit_emit(
                conn,
                member,
                Some(&target_for_audit),
                "ban",
                json!({ "reason": reason_for_audit }),
            ) {
                events.push(audit_evt);
            }
            events.extend(gone);
            events.extend(bye);
            ok_with(ServerResponse::Ok, events)
        }

        // ----------------------------------------------------------------
        // Unban / List banned
        // ----------------------------------------------------------------
        ServerRequest::UnbanMember { member_key } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::BAN_MEMBERS, "BAN_MEMBERS")? {
                return Ok(denied);
            }
            members::unban_member(conn, &member_key)?;
            let mut events = vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::MemberUnbanned { public_key: member_key.clone() },
            }];
            if let Some(audit_evt) = audit_emit(conn, member, Some(&member_key), "unban", json!({})) {
                events.push(audit_evt);
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::ListBanned => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::BAN_MEMBERS, "BAN_MEMBERS")? {
                return Ok(denied);
            }
            let entries = members::list_banned(conn)?;
            ok(ServerResponse::BannedMembers { entries })
        }

        // ----------------------------------------------------------------
        // Invites
        // ----------------------------------------------------------------
        ServerRequest::ResolveInvite { code } => {
            let invite_event = crate::event_ingest::find_invite_event_by_code(conn, &code)?;
            ok(ServerResponse::InviteResolved { invite_event })
        }

        ServerRequest::CreateInvite {
            max_uses,
            expires_in_secs,
            target_channel,
        } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::CREATE_INVITES, "CREATE_INVITES")? {
                return Ok(denied);
            }
            let code =
                invites::create_invite(conn, member, max_uses, expires_in_secs, target_channel)?;
            ok(ServerResponse::InviteCreated { code })
        }

        // ----------------------------------------------------------------
        // Info queries
        // ----------------------------------------------------------------
        ServerRequest::GetServerInfo => {
            let all_members = members::list_members(conn)?;
            let member_count = all_members.len() as u32;
            let is_member = {
                let guard = state.log_state.lock().unwrap();
                guard.as_ref().map(|ls| ls.is_member(member)).unwrap_or(true) // legacy: full info
            };
            let (channels_list, categories_list, roles_list) = if is_member {
                (channels::list_channels(conn)?, channels::list_categories(conn)?, members::list_roles(conn)?)
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };
            let (channels_list, categories_list, roles_list, member_count) =
                narrow_info_for_session(conn, member, channels_list, categories_list, roles_list, member_count)?;
            let mut channels_list = channels_list;
            // The V1 surface omits every channel that is not DEFINITELY plaintext,
            // for EVERY caller — not just un-negotiated ones (spec M2). `ChannelInfo`
            // has no class field, so a client that received a sealed channel here
            // could not tell it was sealed and would show a working composer over
            // it. A v2 client reads classes through `GetServerInfoV2`; filtering
            // unconditionally means a v2 client that forgets to is still safe.
            channels_list.retain(|c| {
                !crate::channel_class::resolve(conn, c.id).refuses_server_authored_content()
            });
            ok(ServerResponse::ServerInfo {
                name: String::new(), // patched by connection handler
                member_count,
                channels: channels_list,
                categories: categories_list,
                roles: roles_list,
                owner_public_key: None, // patched by connection handler
                server_id: state.genesis.lock().unwrap().as_ref().map(|g| g.server_id()),
            })
        }

        // ----------------------------------------------------------------
        // Rung-2 (v2) surfaces
        // ----------------------------------------------------------------

        // Record what this connection speaks and answer with what the server
        // speaks. Bootstrap-allow-listed: a joiner must be able to negotiate
        // before it is a member. It reads nothing and writes only the caller's
        // OWN version slot, keyed by the authenticated connection key.
        ServerRequest::NegotiateProtocol { client_version } => {
            state
                .client_protocol
                .write()
                .unwrap()
                .insert(*line, client_version);
            ok(ServerResponse::ProtocolVersion {
                server_version: farder_protocol::server::SERVER_PROTOCOL_VERSION,
                min_client_version_for_e2ee: farder_protocol::server::MIN_CLIENT_VERSION_FOR_E2EE,
            })
        }

        ServerRequest::GetServerInfoV2 => {
            if !line_speaks_v2(state, line) {
                return err(UPGRADE_REQUIRED);
            }
            let all_members = members::list_members(conn)?;
            let member_count = all_members.len() as u32;
            // Same membership reduction as `GetServerInfo`: a non-member is told
            // the server exists and nothing about its shape.
            let is_member = {
                let guard = state.log_state.lock().unwrap();
                guard.as_ref().map(|ls| ls.is_member(member)).unwrap_or(true)
            };
            let (channels_list, categories_list, roles_list) = if is_member {
                (channels::list_channels(conn)?, channels::list_categories(conn)?, members::list_roles(conn)?)
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };
            let (channels_list, categories_list, roles_list, member_count) =
                narrow_info_for_session(conn, member, channels_list, categories_list, roles_list, member_count)?;
            // The class comes from the same resolver every write gate consults,
            // so what a client is told matches what the server will enforce.
            // `Unresolvable` reports `E2ee`: the fail-closed direction, since a
            // client that treats an unknown channel as plaintext would offer a
            // composer the choke point then refuses.
            let channels_v2 = channels_list
                .into_iter()
                .map(|c| {
                    let class = match crate::channel_class::resolve(conn, c.id) {
                        crate::channel_class::ChannelWriteClass::Plaintext => farder_crypto::event_log::ChannelClass::Plaintext,
                        _ => farder_crypto::event_log::ChannelClass::E2ee,
                    };
                    ChannelInfoV2 { base: c, class }
                })
                .collect();
            ok(ServerResponse::ServerInfoV2 {
                name: String::new(),      // patched by connection handler
                member_count,
                channels: channels_v2,
                categories: categories_list,
                roles: roles_list,
                owner_public_key: None,   // patched by connection handler
                server_id: state.genesis.lock().unwrap().as_ref().map(|g| g.server_id()),
            })
        }

        ServerRequest::FetchHistoryV2 { channel_id, before_id, limit } => {
            if !line_speaks_v2(state, line) {
                return err(UPGRADE_REQUIRED);
            }
            // The SAME permission check as `FetchHistory` — the v2 surface is a
            // wider encoding, never a wider authorization.
            let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
            if !permissions::has(perms, permissions::READ_MESSAGES) {
                return err("missing READ_MESSAGES permission");
            }
            let limit = limit.min(500);
            let msgs = messages::fetch_history_v2(conn, channel_id, before_id, limit, member)?;
            ok(ServerResponse::HistoryV2 { messages: msgs })
        }

        ServerRequest::FetchWelcomes { channel_id, since_accept_seq } => {
            if !line_speaks_v2(state, line) {
                return err(UPGRADE_REQUIRED);
            }
            // `member` is the AUTHENTICATED connection key. The request's
            // `channel_id` can only narrow this; there is deliberately no
            // recipient field, so no caller can ask for anyone else's Welcomes.
            let (events, next_accept_seq, more) = crate::event_ingest::fetch_welcomes_for(
                conn,
                member,
                channel_id,
                since_accept_seq,
            )?;
            ok(ServerResponse::Welcomes { events, next_accept_seq, more })
        }

        ServerRequest::FetchKeyPackages { member: target, device } => {
            if !line_speaks_v2(state, line) {
                return err(UPGRADE_REQUIRED);
            }
            // Membership-gated by the request gate at the top of `handle_request`
            // (this variant is NOT in the bootstrap allow-list). KeyPackages are
            // public WITHIN the server by design — a committer must be able to
            // fetch the packages of the member it is adding.
            let events = crate::event_ingest::fetch_key_packages(conn, &target, &device)?;
            ok(ServerResponse::KeyPackages { events })
        }

        ServerRequest::FetchDeviceCerts { identity } => {
            if !line_speaks_v2(state, line) {
                return err(UPGRADE_REQUIRED);
            }
            // Membership-gated by the request gate at the top of `handle_request`
            // (this variant is NOT in the bootstrap allow-list). DeviceCerts are
            // identity-signed and public WITHIN the server by design — the
            // receive-side leaf-binding gate must be able to fetch the cert of a
            // member it validates. This is the production source of that gate's
            // trust anchor; a caller must NEVER substitute a cert taken from the
            // commit being validated.
            let events = crate::event_ingest::fetch_device_certs(conn, &identity)?;
            ok(ServerResponse::DeviceCerts { events })
        }

        ServerRequest::FetchMlsControl { channel_id, since_accept_seq } => {
            if !line_speaks_v2(state, line) {
                return err(UPGRADE_REQUIRED);
            }
            // Membership-gated by the request gate at the top of `handle_request`
            // (this variant is NOT in the bootstrap allow-list). Channel-scoped,
            // so it gets the SAME read gate as `FetchHistory`/`FetchHistoryV2`:
            // READ_MESSAGES. A channel the caller cannot read and a channel that
            // does not exist both answer `missing READ_MESSAGES permission` (the
            // permission resolves identically for a missing row), so the channel
            // id is never an existence oracle — exactly the discipline those
            // sibling read surfaces already keep.
            let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
            if !permissions::has(perms, permissions::READ_MESSAGES) {
                return err("missing READ_MESSAGES permission");
            }
            let (events, next_accept_seq, more) =
                crate::event_ingest::fetch_mls_control(conn, channel_id, since_accept_seq)?;
            ok(ServerResponse::MlsControl { events, next_accept_seq, more })
        }

        ServerRequest::GetMembershipStatus => {
            let status = {
                let guard = state.log_state.lock().unwrap();
                match guard.as_ref() {
                    Some(ls) if ls.is_member(member) => "member",
                    Some(ls) if ls.is_pending(member) => "pending",
                    _ => "none",
                }
            };
            ok(ServerResponse::MembershipStatus { status: status.to_string() })
        }

        ServerRequest::GetMembers => {
            // list_members_visible (not list_members): the server's own system
            // identity is filtered out in SQL, BEFORE the mesh `is_bot ||`
            // whitelist below can re-admit it.
            let mut all_members = members::list_members_visible(conn)?;
            // Mesh server: the log is authoritative — hide anyone not yet a log member
            // (e.g. a pending-approval join). Legacy servers keep the full list.
            {
                let guard = state.log_state.lock().unwrap();
                if let Some(ls) = guard.as_ref() {
                    all_members.retain(|m| m.is_bot || ls.is_member(&m.public_key));
                }
            }
            // A temporary member sees only the people in their session.
            if let Some(session) = crate::sessions::member_session(conn, member) {
                let visible = crate::sessions::visible_people(conn, &session)?;
                all_members.retain(|m| visible.contains(&m.public_key));
            }
            let now_ms = current_unix_ms();
            let presences = state.presences.read().unwrap();
            let mut member_infos: Vec<MemberInfo> = Vec::new();
            for m in all_members {
                let role_ids = members::get_member_role_ids(conn, &m.public_key)?;
                let (timeout_until, timeout_reason) = match members::is_timed_out(conn, &m.public_key, now_ms)? {
                    Some((until, reason)) => (Some(until), reason),
                    None => (None, None),
                };
                let profile_hash = m.profile_hash.clone();
                let presence = presences.get(m.public_key.as_bytes()).cloned();
                let is_bot = m.is_bot;
                let online = Some(is_bot || state.lines.read().unwrap().is_online(m.public_key.as_bytes()));
                let session_id = crate::sessions::open_session_id(conn, &m.public_key);
                let availability = state.availabilities.read().unwrap().get(m.public_key.as_bytes()).cloned();
                let program = members::is_program(conn, &m.public_key);
                member_infos.push(MemberInfo {
                    public_key: m.public_key,
                    display_name: m.display_name,
                    joined_at: m.joined_at,
                    role_ids,
                    timeout_until,
                    timeout_reason,
                    profile_hash,
                    presence,
                    is_bot,
                    session_id,
                    online,
                    availability,
                    program,
                });
            }
            ok(ServerResponse::Members {
                members: member_infos,
            })
        }

        ServerRequest::GetPendingMembers => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::KICK_MEMBERS, "KICK_MEMBERS")? {
                return Ok(denied);
            }
            let pending_pks = {
                let guard = state.log_state.lock().unwrap();
                guard.as_ref().map(|ls| ls.pending_members()).unwrap_or_default()
            };
            let mut members_out = Vec::new();
            for pk in pending_pks {
                if let Ok(Some(rec)) = members::get_member(conn, &pk) {
                    members_out.push(MemberInfo {
                        program: members::is_program(conn, &pk),
                        public_key: pk,
                        display_name: rec.display_name,
                        joined_at: rec.joined_at,
                        role_ids: vec![],
                        timeout_until: None,
                        timeout_reason: None,
                        profile_hash: rec.profile_hash,
                        presence: None,
                        is_bot: rec.is_bot,
                        session_id: None,
                        online: None,
                        availability: None,
                    });
                }
            }
            ok(ServerResponse::PendingMembers { members: members_out })
        }

        // ----------------------------------------------------------------
        // Override management
        // ----------------------------------------------------------------
        ServerRequest::SetChannelOverride {
            channel_id,
            role_id,
            allow,
            deny,
        } => {
            let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
            if !permissions::has(perms, permissions::MANAGE_CHANNEL) {
                return err("missing MANAGE_CHANNEL permission");
            }
            // Only what concerns one channel, and only what the caller may do there too.
            let before = channels::get_channel_overrides(conn, channel_id)?.into_iter().find(|o| o.role_id == role_id).map_or(0, |o| o.allow);
            if (allow | deny) & !permissions::OF_ONE_CHANNEL != 0 { return err("that cannot be set for one channel"); }
            if allow & !before & !perms != 0 { return err("you can only allow what you may do here yourself"); }
            channels::set_channel_override(conn, channel_id, role_id, allow, deny)?;
            let mut events = vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::PermissionsChanged,
            }];
            if let Some(audit_evt) = audit_emit(
                conn,
                member,
                None,
                "channel_overrides_changed",
                json!({
                    "channel_id": channel_id,
                    "role_id": role_id,
                    "allow": allow.to_string(),
                    "deny": deny.to_string(),
                }),
            ) {
                events.push(audit_evt);
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::GetWordFilter => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? { return Ok(denied); }
            ok(ServerResponse::WordFilter { filter: crate::word_filter::get(conn)? })
        }

        ServerRequest::SetWordFilter { filter } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? { return Ok(denied); }
            let filter = match crate::word_filter::set(conn, filter)? { Ok(f) => f, Err(reason) => return err(&reason) };
            let events = audit_emit(conn, member, None, "word_filter_changed", json!({ "words": filter.words.len(), "links": filter.links, "invites": filter.invites }));
            ok_with(ServerResponse::WordFilter { filter }, events.into_iter().collect())
        }

        ServerRequest::GetHelpers => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? { return Ok(denied); }
            ok(ServerResponse::Helpers { helpers: crate::helpers::get(conn)? })
        }

        ServerRequest::SetHelper { change } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? { return Ok(denied); }
            let levels = matches!(change, farder_protocol::server::HelperChange::Levels(_));
            let which = match &change { farder_protocol::server::HelperChange::Levels(_) => "levels", farder_protocol::server::HelperChange::LevelsStartOver => "levels_start_over", farder_protocol::server::HelperChange::Counting { .. } => "counting", farder_protocol::server::HelperChange::Games { .. } => "games", farder_protocol::server::HelperChange::Check(_) => "check", farder_protocol::server::HelperChange::Misuse { .. } => "misuse", farder_protocol::server::HelperChange::Welcome(_) => "welcome", farder_protocol::server::HelperChange::Questions(_) => "questions", farder_protocol::server::HelperChange::MessageLog { .. } => "message_log", farder_protocol::server::HelperChange::Crowd { .. } => "crowd", farder_protocol::server::HelperChange::Door { closed_minutes } => if *closed_minutes == 0 { "door_open" } else { "door_shut" } };
            let (helpers, mut more) = if let farder_protocol::server::HelperChange::Counting { channel, start_again } = change {
                match crate::counting::set(conn, channel, start_again)? { Ok(more) => (crate::helpers::get(conn)?, more), Err(reason) => return err(&reason) }
            } else {
                match crate::helpers::set(conn, member, is_owner, change)? { Ok(h) => (h, vec![]), Err(reason) => return err(&reason) }
            };
            // Some may have earned a role with it.
            if levels { more.push(BroadcastEvent { target: EventTarget::All, event: ServerEvent::PermissionsChanged }); }
            let events = audit_emit(conn, member, None, "helper_changed", json!({ "helper": which }));
            ok_with(ServerResponse::Helpers { helpers }, events.into_iter().chain(more).collect())
        }

        ServerRequest::GetLevels { about } => ok(ServerResponse::Levels { levels: crate::levels::get(conn, member, about.as_ref().unwrap_or(member))? }),

        ServerRequest::GetStatistics { days, ahead } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? { return Ok(denied); }
            ok(ServerResponse::Statistics { statistics: crate::statistics::get(conn, member, is_owner, days, ahead, crate::db::now())? })
        }

        ServerRequest::HideMyLevel { hidden } => { crate::levels::hide(conn, member, hidden)?; ok(ServerResponse::Ok) }

        ServerRequest::GetJoinQuestions => {
            let answered = crate::helpers::answers_of(conn, member)?.map(|a| a.answers.into_iter().map(|(_, a)| a).collect()).unwrap_or_default();
            ok(ServerResponse::JoinQuestions { ask: crate::helpers::get(conn)?.questions, answered })
        }

        ServerRequest::AnswerJoinQuestions { answers } => {
            if !state.widget_limiter.allow(member.as_bytes()) { return err("slow down — too many interactions"); }
            if !is_waiting(state, member) { return err("you are not waiting to be let in"); }
            if let Err(reason) = crate::helpers::answer(conn, member, answers)? { return err(&reason); }
            // Whoever decides looks at the list again.
            ok_with(ServerResponse::Ok, vec![BroadcastEvent { target: EventTarget::PermissionHolders(permissions::KICK_MEMBERS), event: ServerEvent::MembershipChanged { public_key: member.clone() } }])
        }

        ServerRequest::GetCheck => ok(ServerResponse::Check { check: crate::newcomers::info(conn, member, is_owner)? }),

        ServerRequest::PassCheck { answer } => {
            if !state.check_limiter.allow(member.as_bytes()) { return err("too many tries: wait ten minutes"); }
            if let Err(reason) = crate::newcomers::pass(conn, member, &answer)? { return err(&reason); }
            ok(ServerResponse::Check { check: crate::newcomers::info(conn, member, is_owner)? })
        }

        ServerRequest::GetJoinAnswers => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::KICK_MEMBERS, "KICK_MEMBERS")? { return Ok(denied); }
            let waiting = state.log_state.lock().unwrap().as_ref().map(|ls| ls.pending_members()).unwrap_or_default();
            let mut people = Vec::new();
            for pk in waiting { people.extend(crate::helpers::answers_of(conn, &pk)?); }
            ok(ServerResponse::JoinAnswers { people })
        }

        ServerRequest::GetCard { card_id } => match visible_card(conn, member, is_owner, card_id)? {
            Some(row) => ok(card_answer(conn, &row, member, None, None)?),
            None => err(CARD_NOT_FOUND),
        },

        ServerRequest::PressCard { card_id, button, answers } => {
            if !state.widget_limiter.allow(member.as_bytes()) { return err("slow down — too many interactions"); }
            if let Some(denied) = require_not_timed_out(conn, member)? { return Ok(denied); }
            let Some(row) = visible_card(conn, member, is_owner, card_id)? else { return err(CARD_NOT_FOUND) };
            if outside_the_call(conn, member, row.channel_id)? { return err(NOT_IN_CALL); }
            let staff = is_owner || permissions::has(resolve_base_perms(conn, member, is_owner)?, permissions::MANAGE_SERVER);
            if let (crate::cards::Body::Suggestions(b), Some(text)) = (&row.body, answers.first()) {
                if let Some(stopped) = stopped_by_rule(conn, state, member, b.to.unwrap_or(row.channel_id), text) { return Ok(stopped); }
            }
            if let crate::cards::Body::Program { by, .. } = &row.body {
                if !state.lines.read().unwrap().is_online(by.as_bytes()) { return err("the program that answers this is not running right now"); }
            }
            let before = members::get_member_role_ids(conn, member)?;
            let mut done = match crate::cards::press(conn, &row, member, staff, button, &answers)? { Ok(d) => d, Err(reason) => return err(&reason) };
            if let Some(chat) = done.go_to { done.events.extend(crate::groups::announce(conn, state, chat)?); }
            done.events.extend(role_rules(conn, state, member, member, &before, &members::get_member_role_ids(conn, member)?));
            // Read again: pressing may have changed it.
            let row = crate::cards::get(conn, card_id)?.unwrap_or(row);
            ok_with(card_answer(conn, &row, member, done.said, done.go_to)?, done.events)
        }

        ServerRequest::PostButtons { channel_id, text, buttons, card_id } => {
            use crate::cards::Body;
            if !members::is_program(conn, member) { return err("only an account that a program runs can write buttons"); }
            if let Err(reason) = crate::cards::check_buttons(&buttons) { return err(reason); }
            let text = text.trim().to_string();
            if text.is_empty() { return err("buttons need a text above them"); }
            if !crate::cards::open_to_the_server(conn, channel_id)? { return err("buttons work in ordinary channels only, not in threads and not in encrypted ones"); }
            let words = crate::cards::program_words(&text, &buttons);
            let body = Body::Program { by: member.clone(), text, buttons, edits: 0 };
            // Written and changed the way every message is, so whatever may stop a message stops this one.
            let Some(id) = card_id else {
                let mut r = handle_request_inner(line, conn, member, is_owner, ServerRequest::SendMessage { channel_id, content: words, reply_to: None, attachment_ids: vec![] }, storage_dir, state)?;
                let ServerResponse::MessageSent { id: message_id, .. } = r.response else { return Ok(r) };
                let card_id = crate::cards::put_on(conn, channel_id, message_id, &body)?;
                for e in &mut r.events {
                    if let ServerEvent::NewMessage { message } = &mut e.event { if message.id == message_id { message.widget = messages::get_message(conn, message_id, member)?.and_then(|m| m.widget); } }
                }
                r.response = ServerResponse::ButtonsPosted { card_id, message_id };
                return Ok(r);
            };
            let Some(mut row) = visible_card(conn, member, is_owner, id)?.filter(|r| r.channel_id == channel_id && matches!(&r.body, Body::Program { by, .. } if by == member)) else { return err(CARD_NOT_FOUND) };
            let mut r = handle_request_inner(line, conn, member, is_owner, ServerRequest::EditMessage { message_id: row.message_id, new_content: words }, storage_dir, state)?;
            if !matches!(r.response, ServerResponse::Ok) { return Ok(r); }
            let edits = if let Body::Program { edits, .. } = &row.body { edits + 1 } else { 0 };
            row.body = match body { Body::Program { by, text, buttons, .. } => Body::Program { by, text, buttons, edits }, other => other };
            r.events.push(crate::cards::change(conn, &row)?);
            r.response = ServerResponse::ButtonsPosted { card_id: id, message_id: row.message_id };
            Ok(r)
        }

        ServerRequest::PostCard { channel_id, card, card_id } => {
            use crate::cards::Body;
            use farder_protocol::server::NewCard;
            let (bit, name) = if matches!(card, NewCard::Roles(_)) { (permissions::MANAGE_ROLES, "MANAGE_ROLES") } else { (permissions::MANAGE_SERVER, "MANAGE_SERVER") };
            if let Some(denied) = require_base_perm(conn, member, is_owner, bit, name)? { return Ok(denied); }
            if let Some(reason) = may_write(conn, member, is_owner, channel_id)? { return err(&reason); }
            if !crate::cards::open_to_the_server(conn, channel_id)? { return err("the server can only write in an ordinary channel that is not encrypted"); }
            let words = |title: &str, text: &str| -> std::result::Result<(String, String), &'static str> {
                let (title, text) = (title.trim(), text.trim());
                if title.is_empty() || title.chars().count() > 120 || text.chars().count() > 1000 { return Err("it needs a title (at most 120 letters), and its text can have at most 1000"); }
                Ok((title.into(), text.into()))
            };
            let once = |roles: Vec<u64>| { let mut seen = std::collections::HashSet::new(); roles.into_iter().filter(|r| seen.insert(*r)).collect::<Vec<_>>() };
            let (what, body) = match card {
                NewCard::Roles(m) => {
                    let (title, text) = match words(&m.title, &m.text) { Ok(w) => w, Err(e) => return err(e) };
                    let roles = once(m.roles);
                    if roles.is_empty() || roles.len() > 25 { return err("choose between 1 and 25 roles"); }
                    if let Err(reason) = crate::cards::may_offer(conn, member, is_owner, &roles)? { return err(&reason); }
                    ("role_menu", Body::Roles(farder_protocol::server::RoleMenu { title, text, roles, one_only: m.one_only }))
                }
                NewCard::Suggestions(b) => {
                    let (title, text) = match words(&b.title, &b.text) { Ok(w) => w, Err(e) => return err(e) };
                    if let Some(to) = b.to {
                        if let Some(reason) = may_write(conn, member, is_owner, to)? { return err(&reason); }
                        if !crate::cards::open_to_the_server(conn, to)? { return err("the server can only write in an ordinary channel that is not encrypted"); }
                    }
                    ("suggestions", Body::Suggestions(farder_protocol::server::SuggestionBox { title, text, to: b.to }))
                }
                NewCard::Tickets(d) => {
                    let (title, text) = match words(&d.title, &d.text) { Ok(w) => w, Err(e) => return err(e) };
                    let roles = once(d.roles);
                    let known = members::list_roles(conn)?;
                    // With @everyone, everybody would read every ticket.
                    if roles.is_empty() || roles.iter().any(|r| !known.iter().any(|k| k.id == *r && k.name != "@everyone")) { return err("choose the roles of those who answer tickets"); }
                    ("tickets", Body::Tickets(farder_protocol::server::TicketDesk { title, text, roles }))
                }
            };
            let (row, mut events) = match card_id {
                None => {
                    let (id, events) = crate::cards::post(conn, channel_id, "Farder", &body)?;
                    (crate::cards::get(conn, id)?.ok_or_else(|| anyhow::anyhow!("the card is gone"))?, events)
                }
                Some(id) => {
                    let Some(mut row) = visible_card(conn, member, is_owner, id)?.filter(|r| r.channel_id == channel_id && matches!((&r.body, &body), (Body::Roles(_), Body::Roles(_)))) else { return err(CARD_NOT_FOUND) };
                    row.body = body;
                    let e = crate::cards::change(conn, &row)?;
                    (row, vec![e])
                }
            };
            events.extend(audit_emit(conn, member, None, "card_posted", json!({ "channel_id": channel_id, "card": what })));
            ok_with(card_answer(conn, &row, member, None, None)?, events)
        }

        ServerRequest::ListTickets => ok(ServerResponse::Tickets { tickets: crate::tickets::list(conn, member)? }),

        ServerRequest::SetTicket { channel_id, open } => {
            if let Some(denied) = require_not_timed_out(conn, member)? { return Ok(denied); }
            if let Err(reason) = crate::tickets::set(conn, member, channel_id, open)? { return err(&reason); }
            ok_with(ServerResponse::Ok, crate::groups::announce(conn, state, channel_id)?)
        }

        ServerRequest::MakePlan { channel_id, what, every, times } => {
            use farder_protocol::server::PlanWhat;
            if !state.widget_limiter.allow(member.as_bytes()) { return err("slow down — too many interactions"); }
            if let Some(denied) = require_not_timed_out(conn, member)? { return Ok(denied); }
            let manages = permissions::has(resolve_base_perms(conn, member, is_owner)?, permissions::MANAGE_SERVER);
            if !matches!(what, PlanWhat::Reminder { .. }) {
                if matches!(what, PlanWhat::Post { .. }) && !manages { return err("missing MANAGE_SERVER permission"); }
                let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
                if !permissions::has(perms, permissions::VIEW_CHANNEL | permissions::SEND_MESSAGES) { return err("you cannot write in this channel"); }
                if !crate::cards::open_to_the_server(conn, channel_id)? { return err("this works only in an ordinary channel that is not encrypted"); }
            }
            if let PlanWhat::Event { title, description, location, .. } = &what {
                if !manages && !crate::plans::events_allowed(conn)? { return err("this server has no command for events"); }
                let said = [title.as_str(), description.as_deref().unwrap_or_default(), location.as_deref().unwrap_or_default()].join("\n");
                if let Some(reason) = crate::word_filter::not_allowed(conn, member, is_owner, channel_id, &said)? { return refused(conn, state, member, is_owner, reason); }
                if let Some(stopped) = stopped_by_rule(conn, state, member, channel_id, &said) { return Ok(stopped); }
            }
            let post = matches!(what, PlanWhat::Post { .. });
            let mut events = match crate::plans::make(conn, member, channel_id, what, every, times, crate::db::now())? { Ok(e) => e, Err(reason) => return err(&reason) };
            if post { events.extend(audit_emit(conn, member, None, "repeating_message_made", json!({ "channel_id": channel_id }))); }
            ok_with(ServerResponse::Plans { plans: crate::plans::list(conn, member, manages)? }, events)
        }

        ServerRequest::ListPlans => {
            let manages = permissions::has(resolve_base_perms(conn, member, is_owner)?, permissions::MANAGE_SERVER);
            ok(ServerResponse::Plans { plans: crate::plans::list(conn, member, manages)? })
        }

        ServerRequest::StopPlan { id } => {
            let manages = permissions::has(resolve_base_perms(conn, member, is_owner)?, permissions::MANAGE_SERVER);
            if !crate::plans::stop(conn, id, member, manages)? { return err("this does not repeat any more"); }
            ok(ServerResponse::Plans { plans: crate::plans::list(conn, member, manages)? })
        }

        ServerRequest::GetMessageLog { before } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_MESSAGES, "MANAGE_MESSAGES")? { return Ok(denied); }
            let needs = permissions::MANAGE_MESSAGES | permissions::VIEW_CHANNEL | permissions::READ_MESSAGES;
            let entries = crate::message_log::list(conn, before, |c| Ok(permissions::has(resolve_member_perms(conn, member, c, is_owner)?, needs)))?;
            ok(ServerResponse::MessageLog { days: crate::helpers::get(conn)?.message_log.days, entries })
        }

        ServerRequest::ListFollows | ServerRequest::AddFollow { .. } | ServerRequest::RemoveFollow { .. } | ServerRequest::SetTwitchKey { .. } => {
            use crate::follows;
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? { return Ok(denied); }
            let what = match request {
                ServerRequest::AddFollow { follow } => { if let Err(reason) = follows::add(conn, follow, crate::db::now())? { return err(&reason); } Some("alert_added") }
                ServerRequest::RemoveFollow { id } => { if !follows::remove(conn, id)? { return err("this is gone already"); } Some("alert_removed") }
                ServerRequest::SetTwitchKey { client_id, secret } => { if let Err(reason) = follows::set_twitch_key(conn, &client_id, &secret.0)? { return err(&reason); } Some("twitch_key_changed") }
                _ => None,
            };
            if what.is_some() { state.follows_changed.notify_one(); }
            let events = what.and_then(|w| audit_emit(conn, member, None, w, json!({})));
            ok_with(ServerResponse::Follows { follows: follows::list(conn)?, twitch_ready: follows::twitch_key(conn)?.is_some() }, events.into_iter().collect())
        }

        ServerRequest::ListRules | ServerRequest::SaveRule { .. } | ServerRequest::SwitchRule { .. } | ServerRequest::RemoveRule { .. } => {
            use crate::rules;
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? { return Ok(denied); }
            let owner = state.owner_now();
            let events = if matches!(request, ServerRequest::ListRules) { None } else {
                if !state.widget_limiter.allow(member.as_bytes()) { return err("slow down — too many interactions"); }
                let answer = match request {
                    ServerRequest::SaveRule { id, rule } => rules::save(conn, owner.as_ref(), member, id, rule)?,
                    ServerRequest::SwitchRule { id, on } => rules::switch(conn, owner.as_ref(), member, id, on)?,
                    ServerRequest::RemoveRule { id } => { rules::remove(conn, id)?; Ok(()) }
                    _ => Ok(()),
                };
                if let Err(reason) = answer { return err(&reason); }
                audit_emit(conn, member, None, "rules_changed", json!({}))
            };
            ok_with(ServerResponse::Rules { rules: rules::list(conn, owner.as_ref())? }, events.into_iter().collect())
        }

        ServerRequest::ListForums => {
            let mut seen = Vec::new();
            for c in crate::forums::list(conn)? { if permissions::has(resolve_member_perms(conn, member, c, is_owner)?, permissions::VIEW_CHANNEL) { seen.push(c); } }
            ok(ServerResponse::Forums { channels: seen })
        }

        ServerRequest::GetDeletedChannels => {
            let mut seen = Vec::new();
            for (channel, shown) in crate::trash::list(conn, crate::db::now())? {
                if may_bring_back(conn, member, &channel, is_owner)? { seen.push(shown); }
            }
            ok(ServerResponse::DeletedChannels { channels: seen })
        }

        ServerRequest::RestoreChannel { channel_id } | ServerRequest::EraseChannel { channel_id } => {
            let bring_back = matches!(request, ServerRequest::RestoreChannel { .. });
            let found = match crate::trash::waiting(conn, channel_id, crate::db::now())? {
                Some((c, _)) if may_bring_back(conn, member, &c, is_owner)? => c,
                _ => return err("that channel cannot come back any more"),
            };
            let mut events = if bring_back { crate::trash::restore(conn, channel_id, state.owner_now().as_ref())? } else { crate::trash::erase(conn, channel_id, crate::db::now())?; vec![] };
            events.extend(audit_emit(conn, member, None, if bring_back { "channel_restored" } else { "channel_erased" }, json!({ "channel_id": channel_id, "channel_name": found.name })));
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::CreateForum { name, category_id } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::CREATE_CHANNELS, "CREATE_CHANNELS")? { return Ok(denied); }
            let id = channels::create_channel(conn, &name, ChannelType::Text, category_id, 0)?;
            crate::forums::set(conn, id, true)?;
            let channel = channels::get_channel(conn, id)?.unwrap();
            let mut events = vec![
                BroadcastEvent { target: EventTarget::All, event: ServerEvent::ChannelCreated { channel } },
                BroadcastEvent { target: EventTarget::All, event: ServerEvent::ForumChanged { channel_id: id, on: true } },
            ];
            events.extend(audit_emit(conn, member, None, "channel_created", json!({ "channel_id": id, "channel_name": name, "channel_type": "Forum" })));
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::SetForum { channel_id, on } => {
            if !permissions::has(resolve_member_perms(conn, member, channel_id, is_owner)?, permissions::EDIT_CHANNELS) { return err("missing EDIT_CHANNELS permission"); }
            let Some(channel) = channels::get_channel(conn, channel_id)? else { return err("channel not found") };
            if channel.channel_type != ChannelType::Text { return err("only a text channel can be a forum"); }
            // The threads of a forum are readable for the server; an encrypted channel has none.
            if let Some(denied) = require_plaintext_channel(conn, state, member, channel_id) { return denied; }
            crate::forums::set(conn, channel_id, on)?;
            let mut events = vec![BroadcastEvent { target: EventTarget::All, event: ServerEvent::ForumChanged { channel_id, on } }];
            events.extend(audit_emit(conn, member, None, "forum_changed", json!({ "channel_id": channel_id, "channel_name": channel.name, "on": on })));
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::ListPosts { channel_id, newest, skip, limit, label } => {
            let needs = permissions::VIEW_CHANNEL | permissions::READ_MESSAGES;
            if !permissions::has(resolve_member_perms(conn, member, channel_id, is_owner)?, needs) { return err("missing READ_MESSAGES permission"); }
            if !crate::forums::is_forum(conn, channel_id)? { return err("this channel is not a forum"); }
            ok(ServerResponse::Posts { posts: crate::forums::posts(conn, channel_id, newest, skip, limit, label, member)? })
        }

        ServerRequest::GetForum { channel_id } => {
            if !permissions::has(resolve_member_perms(conn, member, channel_id, is_owner)?, permissions::VIEW_CHANNEL | permissions::READ_MESSAGES) { return err("missing READ_MESSAGES permission"); }
            if !crate::forums::is_forum(conn, channel_id)? { return err("this channel is not a forum"); }
            ok(ServerResponse::Forum { forum: crate::forums::info(conn, channel_id)? })
        }

        ServerRequest::GetPost { thread_id } => {
            let Some((forum, start)) = crate::forums::of_thread(conn, thread_id)? else { return err("this post is gone") };
            if !permissions::has(resolve_member_perms(conn, member, forum, is_owner)?, permissions::VIEW_CHANNEL | permissions::READ_MESSAGES) { return err("this post is gone"); }
            ok(ServerResponse::Posts { posts: crate::forums::post(conn, forum, start, member)? })
        }

        ServerRequest::ChangeForum { channel_id, forum } => {
            if !permissions::has(resolve_member_perms(conn, member, channel_id, is_owner)?, permissions::EDIT_CHANNELS) { return err("missing EDIT_CHANNELS permission"); }
            let Some(channel) = channels::get_channel(conn, channel_id)?.filter(|_| crate::forums::is_forum(conn, channel_id).unwrap_or(false)) else { return err("this channel is not a forum") };
            if let Err(why) = crate::forums::change(conn, channel_id, &forum)? { return err(why); }
            let forum = crate::forums::info(conn, channel_id)?;
            let mut events = vec![BroadcastEvent { target: EventTarget::Subscribers(channel_id), event: ServerEvent::PostChanged { channel_id, thread_id: 0, closed: false } }];
            let names: Vec<&str> = forum.labels.iter().map(|l| l.name.as_str()).collect();
            events.extend(audit_emit(conn, member, None, "forum_settings", json!({ "channel_id": channel_id, "channel_name": channel.name, "labels": names, "staff_posts": forum.staff_posts })));
            ok_with(ServerResponse::Forum { forum }, events)
        }

        ServerRequest::LabelPost { message_id, labels } => {
            let Some(post) = messages::get_message(conn, message_id, member)? else { return err("this post is gone") };
            let forum = post.channel_id;
            let perms = resolve_member_perms(conn, member, forum, is_owner)?;
            if !crate::forums::is_forum(conn, forum)? || !permissions::has(perms, permissions::VIEW_CHANNEL | permissions::READ_MESSAGES) { return err("this post is gone"); }
            let moderates = permissions::has(perms, permissions::MANAGE_MESSAGES);
            if !moderates && post.author != *member { return err("missing MANAGE_MESSAGES permission"); }
            if let Err(why) = crate::forums::label(conn, forum, message_id, &labels, moderates)? { return err(why); }
            let thread_id = post.thread_id.unwrap_or(0);
            let closed = crate::forums::closed_by(conn, thread_id)?.is_some();
            ok_with(ServerResponse::Ok, vec![BroadcastEvent { target: EventTarget::Subscribers(forum), event: ServerEvent::PostChanged { channel_id: forum, thread_id, closed } }])
        }

        ServerRequest::FollowPost { thread_id, on } => {
            let Some((forum, _)) = crate::forums::of_thread(conn, thread_id)? else { return err("this post is gone") };
            if !permissions::has(resolve_member_perms(conn, member, forum, is_owner)?, permissions::VIEW_CHANNEL | permissions::READ_MESSAGES) { return err("this post is gone"); }
            crate::forums::follow(conn, thread_id, member, on)?;
            ok(ServerResponse::Ok)
        }

        ServerRequest::SetPostClosed { thread_id, closed } => {
            let Some((forum, start)) = crate::forums::of_thread(conn, thread_id)? else { return err("this post is gone") };
            let perms = resolve_member_perms(conn, member, forum, is_owner)?;
            if !permissions::has(perms, permissions::VIEW_CHANNEL | permissions::READ_MESSAGES) { return err("this post is gone"); }
            if !permissions::has(perms, permissions::MANAGE_MESSAGES) {
                if messages::get_message(conn, start, member)?.map(|m| m.author) != Some(member.clone()) { return err("missing MANAGE_MESSAGES permission"); }
                if crate::forums::closed_by(conn, thread_id)?.is_some_and(|by| by != member.as_bytes().as_slice()) { return err("a moderator closed this post"); }
            }
            crate::forums::set_closed(conn, thread_id, closed.then_some(member))?;
            ok_with(ServerResponse::Ok, vec![BroadcastEvent { target: EventTarget::Subscribers(forum), event: ServerEvent::PostChanged { channel_id: forum, thread_id, closed } }])
        }

        ServerRequest::GetSetup | ServerRequest::AddSetup { .. } if !is_owner => err("only the owner of the server can do this"),

        ServerRequest::GetSetup => ok(ServerResponse::Setup { setup: serde_json::to_string_pretty(&crate::setup::read(conn)?)? }),

        ServerRequest::AddSetup { setup, everybody, look } => {
            let tx = conn.unchecked_transaction()?;
            let added = match crate::setup::add(&tx, &setup, everybody)? { Ok(a) => a, Err(why) => return err(&why) };
            // Dropped, it is as if nothing had happened.
            if look { return ok(ServerResponse::SetupAdded { added }); }
            tx.commit()?;
            let mut events = vec![BroadcastEvent { target: EventTarget::All, event: ServerEvent::PermissionsChanged }];
            events.extend(audit_emit(conn, member, None, "setup_added", json!({ "roles": added.roles.len(), "categories": added.categories.len(), "channels": added.channels.len(), "everybody": everybody && added.everybody })));
            ok_with(ServerResponse::SetupAdded { added }, events)
        }

        ServerRequest::GetKept => ok(ServerResponse::Kept { message_log_days: crate::helpers::get(conn)?.message_log.days }),

        ServerRequest::GetChannelOverrides { channel_id } => {
            let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
            if !permissions::has(perms, permissions::MANAGE_CHANNEL) { return err("missing MANAGE_CHANNEL permission"); }
            ok(ServerResponse::ChannelOverrides { overrides: channels::get_channel_overrides(conn, channel_id)? })
        }

        ServerRequest::SetCategoryOverride {
            category_id,
            role_id,
            allow,
            deny,
        } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            channels::set_category_override(conn, category_id, role_id, allow, deny)?;
            let event = BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::PermissionsChanged,
            };
            ok_with(ServerResponse::Ok, vec![event])
        }

        // ----------------------------------------------------------------
        // Subscribe (connection-level, handler just acks)
        // ----------------------------------------------------------------
        ServerRequest::Subscribe { .. } => ok(ServerResponse::Ok),
        // Answered in connection.rs, which knows over which line it came.
        ServerRequest::OwnLetter { .. } => err("not here"),

        // ----------------------------------------------------------------
        // Threads and reactions
        // ----------------------------------------------------------------
        ServerRequest::CreateThread { message_id, name } => {
            let msg = messages::get_message(conn, message_id, member)?
                .ok_or_else(|| anyhow::anyhow!("message not found"))?;
            let perms = resolve_member_perms(conn, member, msg.channel_id, is_owner)?;
            if !permissions::has(perms, permissions::SEND_MESSAGES) {
                return err("missing SEND_MESSAGES permission");
            }
            if let Some(reason) = crate::word_filter::not_allowed(conn, member, is_owner, msg.channel_id, name.as_deref().unwrap_or_default())? { return refused(conn, state, member, is_owner, reason); }
            if let Some(stopped) = stopped_by_rule(conn, state, member, msg.channel_id, name.as_deref().unwrap_or_default()) { return Ok(stopped); }
            // A thread off a sealed parent is created through the LEGACY path —
            // i.e. a plaintext channel hanging under a sealed message, whose
            // every post the host can read (spec Coexistence row 12). Refused
            // this rung; E2EE thread groups are a later build.
            if let Some(denied) = require_plaintext_channel(conn, state, member, msg.channel_id) {
                return denied;
            }
            let parent_channel = channels::get_channel(conn, msg.channel_id)?
                .ok_or_else(|| anyhow::anyhow!("parent channel not found"))?;
            if parent_channel.channel_type == ChannelType::Thread {
                return err("cannot create threads inside threads");
            }
            // A direct message is encrypted between two people; a thread would be a plain channel next to it.
            if parent_channel.channel_type == ChannelType::Dm {
                return err("direct messages have no threads");
            }
            if crate::channels::get_thread_for_message(conn, message_id)?.is_some() {
                return err("thread already exists for this message");
            }
            let thread_name = name.unwrap_or_else(|| {
                let t: String = without_spoilers(&msg.content).chars().take(50).collect();
                if t.is_empty() { "Thread".to_string() } else { t }
            });
            let thread_id = channels::create_thread(conn, &thread_name, msg.channel_id, message_id)?;
            let thread = channels::get_channel(conn, thread_id)?.unwrap();
            // To the parent channel's readers only: the thread's name is the start of the message.
            ok_with(ServerResponse::Ok, vec![BroadcastEvent {
                target: EventTarget::Subscribers(msg.channel_id),
                event: ServerEvent::ChannelCreated { channel: thread },
            }])
        }

        ServerRequest::AddReaction { message_id, emoji, file_id } => {
            if let Some(denied) = require_not_timed_out(conn, member)? {
                return Ok(denied);
            }
            let msg = messages::get_message(conn, message_id, member)?
                .ok_or_else(|| anyhow::anyhow!("message not found"))?;
            let perms = resolve_member_perms(conn, member, msg.channel_id, is_owner)?;
            if !permissions::has(perms, permissions::READ_MESSAGES) {
                return err("missing READ_MESSAGES permission");
            }
            // `ReactionAdded { message_id, emoji, public_key }` would tell the
            // host exactly WHO reacted WITH WHAT to WHICH sealed message — a
            // content leak dressed as metadata (spec Coexistence row 11).
            if let Some(denied) = require_plaintext_channel(conn, state, member, msg.channel_id) {
                return denied;
            }
            let inserted = crate::reactions::add_reaction(conn, message_id, member, &emoji, file_id)?;
            // A duplicate (INSERT OR IGNORE no-op) must NOT broadcast: phantom
            // ReactionAdded events made clients stack counts for re-clicks.
            let events = if inserted {
                vec![BroadcastEvent {
                    target: EventTarget::Subscribers(msg.channel_id),
                    event: ServerEvent::ReactionAdded {
                        message_id, channel_id: msg.channel_id, emoji, public_key: member.clone(), file_id,
                    },
                }]
            } else {
                vec![]
            };
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::RemoveReaction { message_id, emoji, file_id } => {
            let msg = messages::get_message(conn, message_id, member)?
                .ok_or_else(|| anyhow::anyhow!("message not found"))?;
            // Symmetric with AddReaction: `ReactionRemoved` carries the same
            // (who, what, which sealed message) triple.
            if let Some(denied) = require_plaintext_channel(conn, state, member, msg.channel_id) {
                return denied;
            }
            crate::reactions::remove_reaction(conn, message_id, member, &emoji, file_id)?;
            ok_with(ServerResponse::Ok, vec![BroadcastEvent {
                target: EventTarget::Subscribers(msg.channel_id),
                event: ServerEvent::ReactionRemoved {
                    message_id, channel_id: msg.channel_id, emoji, public_key: member.clone(), file_id,
                },
            }])
        }

        // ----------------------------------------------------------------
        // Data deletion (Phase 3.3)
        // ----------------------------------------------------------------
        ServerRequest::RequestDeletion => {
            if is_owner {
                return err("server owner cannot request deletion — transfer ownership first");
            }
            if members::get_deletion_request(conn, member)?.is_some() {
                return err("deletion request already pending");
            }
            members::create_deletion_request(conn, member)?;
            ok_with(ServerResponse::Ok, vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::DeletionRequested { public_key: member.clone() },
            }])
        }
        ServerRequest::CancelDeletion => {
            if members::get_deletion_request(conn, member)?.is_none() {
                return err("no pending deletion request");
            }
            members::cancel_deletion_request(conn, member)?;
            ok_with(ServerResponse::Ok, vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::DeletionCancelled { public_key: member.clone() },
            }])
        }
        ServerRequest::GetDeletionStatus => {
            let status = match members::get_deletion_request(conn, member)? {
                Some(req) => DeletionStatus { pending: true, requested_at: Some(req.requested_at), expires_at: Some(req.expires_at) },
                None => DeletionStatus { pending: false, requested_at: None, expires_at: None },
            };
            ok(ServerResponse::DeletionStatusResp { status })
        }

        // FetchUrl is handled async in connection.rs, not here
        ServerRequest::FetchUrl { .. } => {
            err("FetchUrl must be handled at the connection level")
        }

        // ----------------------------------------------------------------
        // DM and block operations
        // ----------------------------------------------------------------
        ServerRequest::OpenDm { target_key } => {
            // Cannot DM yourself.
            if *member == target_key {
                return err("cannot open a DM with yourself");
            }

            // Target must be a member.
            if members::get_member(conn, &target_key)?.is_none() {
                return err("target user is not a member");
            }

            // Check not blocked (bidirectional).
            if members::is_blocked(conn, member, &target_key)? {
                return err("this user is blocked");
            }

            // Find or create DM channel.
            let (channel_id, was_created) = channels::open_dm_channel(conn, member, &target_key)?;
            let channel = channels::get_channel(conn, channel_id)?
                .ok_or_else(|| anyhow::anyhow!("DM channel not found after creation"))?;

            // Build MemberInfo for participant (shared helper; also used by bots::send_bot_dm).
            let participant = build_member_info(conn, state, &target_key)?;

            let mut events = Vec::new();
            if was_created {
                // Tell ONLY the other person, and name the person who opened it as
                // the "participant" (each side sees the OTHER one). Announcing it to
                // everyone told the whole server that a private conversation exists
                // and left the person it was opened with without a conversation.
                let opener = build_member_info(conn, state, member)?;
                events.push(BroadcastEvent {
                    target: EventTarget::Members(vec![target_key.clone()]),
                    event: ServerEvent::DmCreated {
                        channel: channel.clone(),
                        participant: opener,
                    },
                });
            }

            ok_with(ServerResponse::DmOpened { channel, participant }, events)
        }

        ServerRequest::ListDms => {
            let dm_list = channels::list_dm_channels(conn, member)?;

            let mut entries = Vec::new();
            for (ch, other_key) in dm_list {
                let other_record = match members::get_member(conn, &other_key)? {
                    Some(r) => r,
                    None => continue,
                };
                let role_ids = members::get_member_role_ids(conn, &other_key)?;
                let (timeout_until, timeout_reason) = match members::is_timed_out(conn, &other_key, current_unix_ms())? {
                    Some((until, reason)) => (Some(until), reason),
                    None => (None, None),
                };
                let participant = MemberInfo {
                    public_key: other_key.clone(),
                    display_name: other_record.display_name,
                    joined_at: other_record.joined_at,
                    role_ids,
                    timeout_until,
                    timeout_reason,
                    profile_hash: other_record.profile_hash.clone(),
                    presence: state.presences.read().unwrap().get(other_key.as_bytes()).cloned(),
                    is_bot: other_record.is_bot,
                    session_id: None,
                    online: Some(other_record.is_bot || state.lines.read().unwrap().is_online(other_key.as_bytes())),
                    availability: state.availabilities.read().unwrap().get(other_key.as_bytes()).cloned(),
                    program: members::is_program(conn, &other_key),
                };
                let ch_id = ch.id;
                let last_msgs = messages::fetch_history(conn, ch_id, None, 1, member)?;
                let last_message = last_msgs.into_iter().next();
                entries.push(DmEntry {
                    channel: ch,
                    participant,
                    last_message,
                });
            }

            // Sort by last message timestamp (most recent first). DMs with no
            // messages go last.
            entries.sort_by(|a, b| {
                let ts_a = a.last_message.as_ref().map(|m| m.timestamp).unwrap_or(0);
                let ts_b = b.last_message.as_ref().map(|m| m.timestamp).unwrap_or(0);
                ts_b.cmp(&ts_a)
            });

            ok(ServerResponse::DmList { dms: entries })
        }

        ServerRequest::CreateGroup { name, members: people } => {
            if let Some(denied) = require_not_timed_out(conn, member)? {
                return Ok(denied);
            }
            match crate::groups::create(conn, member, &name, &people)? {
                Err(reason) => err(&reason),
                Ok(channel_id) => {
                    let group = crate::groups::entry(conn, state, channel_id, member)?;
                    ok_with(ServerResponse::Groups { groups: vec![group] }, crate::groups::announce(conn, state, channel_id)?)
                }
            }
        }

        ServerRequest::ChangeGroup { channel_id, change } => {
            // Leaving is always possible.
            let leaving = matches!(&change, farder_protocol::server::GroupChange::Remove(pk) if pk == member);
            if !leaving {
                if let Some(denied) = require_not_timed_out(conn, member)? {
                    return Ok(denied);
                }
            }
            let gone = match &change { farder_protocol::server::GroupChange::Remove(pk) => Some(pk.clone()), _ => None };
            let was_in = match &gone { Some(pk) => channels::get_voice_participants(conn, channel_id)?.iter().any(|(p, _)| p == pk), None => false }.then_some(channel_id);
            if let Err(reason) = crate::groups::change(conn, member, channel_id, change)? {
                return err(&reason);
            }
            let mut events = crate::groups::announce(conn, state, channel_id)?;
            if let Some(pk) = gone {
                events.extend(out_of_calls(conn, state, &pk, Some(channel_id), was_in.as_slice())?);
                events.push(BroadcastEvent { target: EventTarget::Members(vec![pk]), event: ServerEvent::GroupGone { channel_id } });
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::ListGroups => {
            let mut groups = Vec::new();
            for id in crate::groups::of(conn, member)? {
                groups.push(crate::groups::entry(conn, state, id, member)?);
            }
            ok(ServerResponse::Groups { groups })
        }

        ServerRequest::BlockUser { target_key } => {
            members::block_user(conn, member, &target_key)?;
            ok(ServerResponse::Ok)
        }

        ServerRequest::UnblockUser { target_key } => {
            members::unblock_user(conn, member, &target_key)?;
            ok(ServerResponse::Ok)
        }

        ServerRequest::ReportMessage { channel_id, message_id, event_hash, reason, evidence } => {
            // Any member may report; that is the point. The only gate is the one
            // that already applies to the channel — you cannot report what you
            // could not see.
            let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
            if !permissions::has(perms, permissions::VIEW_CHANNEL | permissions::READ_MESSAGES) {
                return err("cannot see that channel");
            }
            let reason = reason.trim();
            if reason.is_empty() || reason.chars().count() > 500 {
                return err("a report needs a reason, of at most 500 characters");
            }
            // The evidence is the reporter's decrypted copy. Bounded like any
            // other client-supplied text, and stored exactly as sent.
            if let Some(ev) = &evidence {
                if ev.chars().count() > 8_000 {
                    return err("the attached copy is too long");
                }
            }
            let report = reports::create(
                conn, member, channel_id, message_id,
                event_hash.as_deref(), reason, evidence.as_deref(),
            )?;
            // Moderators are told immediately: a queue nobody knows about is a
            // queue nobody reads.
            ok_with(ServerResponse::Ok, vec![BroadcastEvent {
                target: EventTarget::PermissionHolders(permissions::MANAGE_MESSAGES),
                event: ServerEvent::ReportCreated { report },
            }])
        }

        ServerRequest::ListReports { before_id, limit } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_MESSAGES, "MANAGE_MESSAGES")? {
                return Ok(denied);
            }
            ok(ServerResponse::ReportList { reports: reports::list(conn, before_id, limit)? })
        }

        ServerRequest::ResolveReport { id, outcome } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_MESSAGES, "MANAGE_MESSAGES")? {
                return Ok(denied);
            }
            let outcome = outcome.trim();
            if outcome.is_empty() || outcome.chars().count() > 200 {
                return err("an outcome is required, of at most 200 characters");
            }
            if !reports::resolve(conn, id, outcome, member)? {
                return err("no such report");
            }
            ok(ServerResponse::Ok)
        }

        ServerRequest::GetCapabilities => {
            let guard = state.log_state.lock().unwrap();
            let Some(ls) = guard.as_ref() else {
                return err("server is not running the event log (no genesis yet)");
            };
            // The owner manages these, so sees all of them. Anyone else sees only
            // their own, which is what their own menus need.
            let see_all = ls.is_owner(member);
            let holders = ls
                .all_capabilities()
                .into_iter()
                .filter(|(pk, _)| see_all || pk == member)
                .map(|(member, capabilities)| farder_protocol::server::CapabilityHolder { member, capabilities })
                .collect();
            ok(ServerResponse::Capabilities { holders })
        }

        ServerRequest::GetGarbleState => {
            // What garbling touches the CALLER. A rule is visible to its target,
            // to whoever set it, and to a holder of "garble" (a moderator needs
            // to see what is running to end it); a consent only to the two people
            // it names. Nobody else learns that a rule exists.
            let guard = state.log_state.lock().unwrap();
            let Some(ls) = guard.as_ref() else {
                return err("server is not running the event log (no genesis yet)");
            };
            let moderator = ls.has_capability(member, "garble");
            let rules = ls
                .garble_rules()
                .into_iter()
                .filter(|(target, r)| moderator || target == member || &r.by == member)
                .map(|(target, r)| farder_protocol::server::GarbleRuleInfo {
                    target,
                    mode: r.mode,
                    phrase: r.phrase,
                    remaining: r.remaining,
                    by: r.by,
                    moderation: r.moderation,
                })
                .collect();
            let consents = ls
                .garble_consents()
                .into_iter()
                .filter(|(target, controller, _)| target == member || controller == member)
                .map(|(target, controller, max_messages)| farder_protocol::server::GarbleConsentInfo {
                    target,
                    controller,
                    max_messages,
                })
                .collect();
            ok(ServerResponse::GarbleState { rules, consents, can_moderate: moderator })
        }

        ServerRequest::ListBlocked => {
            // The caller's own list only. `member` is the authenticated
            // connection's key, never a parameter, so there is no request shape
            // that asks about somebody else.
            ok(ServerResponse::BlockedList { blocked: members::list_blocked(conn, member)? })
        }

        ServerRequest::TimeoutMember { member_key, until_ms, reason } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::TIMEOUT_MEMBERS, "TIMEOUT_MEMBERS")? {
                return Ok(denied);
            }
            if let Some(denied) = require_member_hierarchy(conn, member, is_owner, &member_key)? {
                return Ok(denied);
            }
            let now = current_unix_ms();
            const MAX_TIMEOUT_MS: u64 = 28 * 24 * 60 * 60 * 1000;
            if until_ms <= now || until_ms > now + MAX_TIMEOUT_MS {
                return err("timeout duration out of range (must be in the future, max 28 days)");
            }
            members::set_timeout(conn, &member_key, until_ms, reason.as_deref())?;
            let reason_for_audit = reason.clone();
            let target_for_audit = member_key.clone();
            let mut events = vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::MemberTimeoutChanged {
                    public_key: member_key,
                    until_ms: Some(until_ms),
                    reason: reason.clone(),
                },
            }];
            if let Some(audit_evt) = audit_emit(
                conn,
                member,
                Some(&target_for_audit),
                "timeout",
                json!({ "until_ms": until_ms, "reason": reason_for_audit }),
            ) {
                events.push(audit_evt);
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::RemoveTimeout { member_key } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::TIMEOUT_MEMBERS, "TIMEOUT_MEMBERS")? {
                return Ok(denied);
            }
            if let Some(denied) = require_member_hierarchy(conn, member, is_owner, &member_key)? {
                return Ok(denied);
            }
            members::clear_timeout(conn, &member_key)?;
            let target_for_audit = member_key.clone();
            let mut events = vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::MemberTimeoutChanged {
                    public_key: member_key,
                    until_ms: None,
                    reason: None,
                },
            }];
            if let Some(audit_evt) = audit_emit(conn, member, Some(&target_for_audit), "untimeout", json!({})) {
                events.push(audit_evt);
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::ListAuditEvents { before_id, limit } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            let events = audit::list(conn, before_id, limit)?;
            ok(ServerResponse::AuditEventsList { events })
        }

        ServerRequest::ListActivityEvents { before_id, limit } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            let events = audit::list_activity(conn, before_id, limit)?;
            ok(ServerResponse::AuditEventsList { events })
        }

        ServerRequest::GetActivityLogging => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            ok(ServerResponse::ActivityLogging {
                enabled: audit::logging_enabled(conn),
                retention_days: audit::retention_days(conn),
            })
        }

        ServerRequest::SetActivityLogging { enabled, retention_days } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            audit::set_logging(conn, enabled, retention_days)?;
            // Changing who is being recorded is itself an act of authority, and
            // it belongs in the half of the log that is never pruned — otherwise
            // "logging was off that week" is a claim with nothing behind it.
            let mut events = Vec::new();
            if let Some(evt) = audit_emit(conn, member, None, "activity_logging_changed", json!({
                "enabled": enabled,
                "retention_days": audit::clamp_retention_days(retention_days),
            })) {
                events.push(evt);
            }
            ok_with(ServerResponse::Ok, events)
        }

        // Lobby-presence arms: join/leave/query the media channel participant list.
        ServerRequest::JoinChannelMedia { channel_id } => {
            if let Some(denied) = require_not_timed_out(conn, member)? {
                return Ok(denied);
            }
            let channel = channels::get_channel(conn, channel_id)?
                .ok_or_else(|| anyhow::anyhow!("channel not found"))?;
            // A direct message is also a call between its two people, a group one between all of them.
            let callees = if channel.channel_type == ChannelType::Dm {
                match call_partners(conn, member, channel_id)? {
                    Ok(others) => Some(others),
                    Err(reason) => return err(reason),
                }
            } else {
                None
            };
            if callees.is_none() {
                if channel.channel_type != ChannelType::Voice {
                    return err("not a voice channel");
                }
                let perms = resolve_member_perms(conn, member, channel_id, is_owner)?;
                if !permissions::has(perms, TO_BE_IN_VOICE) {
                    return err("you may not join this voice channel");
                }
            }
            // Whoever comes second answers: only the first one makes it ring.
            let rings = callees.is_some() && channels::get_voice_participants(conn, channel_id)?.iter().all(|(pk, _)| pk == member);
            state.lines.write().unwrap().join_call(member.as_bytes(), line);
            let left_channels = channels::leave_all_voice(conn, member)?;
            let mut events: Vec<BroadcastEvent> = Vec::new();
            for left_ch in left_channels {
                events.push(BroadcastEvent {
                    target: voice_audience(conn, left_ch)?,
                    event: ServerEvent::MediaLeft { channel_id: left_ch, public_key: member.clone() },
                });
                if left_ch != channel_id {
                    events.extend(call_over(conn, member, left_ch, true)?);
                }
                // Joining one voice channel leaves the other. Without this the
                // activity log shows a member joining three channels and never
                // leaving any of them, which reads as three people present.
                //
                // Except when it IS the same channel: re-joining one you are
                // already in (a double-click) would otherwise record a leave
                // the person never made.
                //
                // `.ok().flatten()` and not `?`: a failed lookup here must not
                // fail the join. The log describes the action; it does not get
                // to veto it.
                if left_ch != channel_id {
                    let left_info = channels::get_channel(conn, left_ch).ok().flatten();
                    if voice_activity_is_loggable(left_info.as_ref()) {
                        log_activity(conn, member, "voice_left", json!({
                            "channel_id": left_ch,
                            "channel_name": left_info.map(|c| c.name),
                        }));
                    }
                }
            }
            channels::join_voice(conn, channel_id, member)?;
            let display_name = members::get_member(conn, member)?
                .map(|m| m.display_name).unwrap_or_default();
            if voice_activity_is_loggable(Some(&channel)) {
                log_activity(conn, member, "voice_joined", json!({
                    "channel_id": channel_id,
                    "channel_name": channel.name.clone(),
                }));
            }
            events.push(BroadcastEvent {
                target: voice_audience(conn, channel_id)?,
                event: ServerEvent::MediaJoined { channel_id, public_key: member.clone(), display_name: display_name.clone() },
            });
            if let (true, Some(mut others)) = (rings, callees) {
                // An app from before groups has nothing to show for it.
                if crate::groups::is_group(conn, channel_id)? {
                    others.retain(|p| crate::lines::best_version(state, p.as_bytes()) >= farder_protocol::server::MIN_VERSION_FOR_GROUPS);
                }
                events.push(BroadcastEvent {
                    target: EventTarget::Members(others),
                    event: ServerEvent::StreamCallIncoming { channel_id, caller: member.clone(), caller_name: display_name },
                });
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::LeaveChannelMedia { channel_id } => {
            let channel = channels::get_channel(conn, channel_id)?;
            if channel.as_ref().is_some_and(|c| c.channel_type == ChannelType::Dm) && !channels::is_dm_participant(conn, channel_id, member)? {
                return err("not a participant in this DM");
            }
            // They are in it with another device: this one closing, or not answering, does not hang up for that one.
            if state.lines.read().unwrap().in_call_elsewhere(member.as_bytes(), line) { return ok(ServerResponse::Ok); }
            state.lines.write().unwrap().leave_call(member.as_bytes(), line);
            // `was_in` gates the log row: the client calls leave defensively
            // (cleanup after a failed join), and a "left voice" for a channel
            // nobody was in is an event that did not happen.
            let was_in = channels::leave_voice(conn, channel_id, member)?;
            if was_in && voice_activity_is_loggable(channel.as_ref()) {
                log_activity(conn, member, "voice_left", json!({
                    "channel_id": channel_id,
                    "channel_name": channel.as_ref().map(|c| c.name.clone()),
                }));
            }
            let mut events = vec![BroadcastEvent {
                target: voice_audience(conn, channel_id)?,
                event: ServerEvent::MediaLeft { channel_id, public_key: member.clone() },
            }];
            // Hanging up, giving up before an answer, and declining (leaving a call one was never in) are the same to the other one.
            events.extend(call_over(conn, member, channel_id, was_in)?);
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::GetMediaState { channel_id } => {
            if let Some(reason) = voice_refused(conn, member, channel_id, is_owner, permissions::VIEW_CHANNEL)? {
                return err(reason);
            }
            let participants = channels::get_voice_participants(conn, channel_id)?;
            let mut voice_members = Vec::new();
            for (pk, joined_at) in participants {
                let name = members::get_member(conn, &pk)?
                    .map(|m| m.display_name).unwrap_or_default();
                voice_members.push(VoiceMember { public_key: pk, display_name: name, joined_at });
            }
            ok(ServerResponse::MediaStateResp { participants: voice_members })
        }

        ServerRequest::JoinStream { channel_id } => {
            use crate::media_stream::ServerSession;
            if let Some(reason) = voice_refused(conn, member, channel_id, is_owner, TO_BE_IN_VOICE)? {
                return err(reason);
            }
            let display_name = members::get_member(conn, member)?
                .map(|m| m.display_name).unwrap_or_default();
            let mut channels_map = state.media.channels.write().unwrap();
            // The device that joins last has the call: also somebody who is back before their old connection was found dead.
            // Wherever the other one was: it must not go on listening where nobody sees them any more.
            let mut before = Vec::new();
            for (ch, st) in channels_map.iter_mut() {
                let theirs: Vec<_> = st.sessions.iter().filter(|(_, s)| &s.public_key == member && s.connection_pk != *line).map(|(sid, _)| *sid).collect();
                for sid in theirs { st.sessions.remove(&sid); st.deafened.remove(&sid); st.muted.remove(&sid); before.push((*ch, sid)); }
            }
            let stream_state = channels_map.entry(channel_id).or_default();
            let session_id = stream_state.allocate_session_id();
            stream_state.sessions.insert(session_id, ServerSession {
                connection_pk: *line,
                channel_id,
                public_key: member.clone(),
                display_name: display_name.clone(),
                active_tracks: std::collections::HashSet::new(),
                buckets: std::collections::HashMap::new(),
                last_audio_frame_ms: None,
                last_video_frame_ms: None,
                last_screen_audio_frame_ms: None,
            });
            drop(channels_map);

            let mut events = Vec::new();
            for (ch, sid) in before {
                if channels::get_channel(conn, ch)?.is_none() { continue; }
                events.push(BroadcastEvent { target: voice_audience(conn, ch)?, event: ServerEvent::StreamLeft { channel_id: ch, session_id: sid } });
            }
            events.push(BroadcastEvent {
                target: voice_audience(conn, channel_id)?,
                event: ServerEvent::StreamJoined {
                    channel_id,
                    public_key: member.clone(),
                    display_name,
                    session_id,
                    active_tracks: vec![],
                    muted: false,
                    deafened: false,
                },
            });
            ok_with(ServerResponse::StreamSessionStarted { session_id }, events)
        }

        ServerRequest::LeaveStream => {
            let mut channels_map = state.media.channels.write().unwrap();
            let mut events: Vec<BroadcastEvent> = Vec::new();
            for (ch_id, stream_state) in channels_map.iter_mut() {
                let to_remove: Vec<_> = stream_state.sessions.iter()
                    .filter(|(_, s)| s.connection_pk == *line)
                    .map(|(sid, _)| *sid).collect();
                for sid in to_remove {
                    stream_state.sessions.remove(&sid);
                    stream_state.deafened.remove(&sid);
                    stream_state.muted.remove(&sid);
                    events.push(BroadcastEvent {
                        target: voice_audience(conn, *ch_id)?,
                        event: ServerEvent::StreamLeft { channel_id: *ch_id, session_id: sid },
                    });
                }
            }
            drop(channels_map);
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::EnableTrack { kind } => {
            let mut channels_map = state.media.channels.write().unwrap();
            let mut events: Vec<BroadcastEvent> = Vec::new();
            let mut refused = None;
            for (ch_id, stream_state) in channels_map.iter_mut() {
                for (sid, session) in stream_state.sessions.iter_mut() {
                    if session.connection_pk == *line {
                        if let Some(reason) = track_refused(conn, member, *ch_id, is_owner, kind)? {
                            session.active_tracks.remove(&kind);
                            refused = Some(reason);
                            continue;
                        }
                        session.active_tracks.insert(kind);
                        events.push(BroadcastEvent {
                            target: voice_audience(conn, *ch_id)?,
                            event: ServerEvent::TrackEnabled {
                                channel_id: *ch_id, session_id: *sid, kind,
                            },
                        });
                    }
                }
            }
            drop(channels_map);
            if let (Some(reason), true) = (refused, events.is_empty()) {
                return err(reason);
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::DisableTrack { kind } => {
            let mut channels_map = state.media.channels.write().unwrap();
            let mut events: Vec<BroadcastEvent> = Vec::new();
            for (ch_id, stream_state) in channels_map.iter_mut() {
                for (sid, session) in stream_state.sessions.iter_mut() {
                    if session.connection_pk == *line {
                        session.active_tracks.remove(&kind);
                        events.push(BroadcastEvent {
                            target: voice_audience(conn, *ch_id)?,
                            event: ServerEvent::TrackDisabled {
                                channel_id: *ch_id, session_id: *sid, kind,
                            },
                        });
                    }
                }
            }
            drop(channels_map);
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::SetDeafen { deafened } => {
            let mut channels_map = state.media.channels.write().unwrap();
            let mut events: Vec<BroadcastEvent> = Vec::new();
            for (ch_id, stream_state) in channels_map.iter_mut() {
                let session_ids: Vec<_> = stream_state.sessions.iter()
                    .filter(|(_, s)| s.connection_pk == *line)
                    .map(|(sid, _)| *sid).collect();
                for sid in session_ids {
                    if deafened { stream_state.deafened.insert(sid); }
                    else { stream_state.deafened.remove(&sid); }
                    let muted = stream_state.muted.contains(&sid);
                    events.push(BroadcastEvent {
                        target: voice_audience(conn, *ch_id)?,
                        event: ServerEvent::StreamStateChanged {
                            channel_id: *ch_id, session_id: sid, muted, deafened,
                        },
                    });
                }
            }
            drop(channels_map);
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::SetMute { muted } => {
            let mut channels_map = state.media.channels.write().unwrap();
            let mut events: Vec<BroadcastEvent> = Vec::new();
            for (ch_id, stream_state) in channels_map.iter_mut() {
                let session_ids: Vec<_> = stream_state.sessions.iter()
                    .filter(|(_, s)| s.connection_pk == *line)
                    .map(|(sid, _)| *sid).collect();
                for sid in session_ids {
                    if muted { stream_state.muted.insert(sid); }
                    else { stream_state.muted.remove(&sid); }
                    let deafened = stream_state.deafened.contains(&sid);
                    events.push(BroadcastEvent {
                        target: voice_audience(conn, *ch_id)?,
                        event: ServerEvent::StreamStateChanged {
                            channel_id: *ch_id, session_id: sid, muted, deafened,
                        },
                    });
                }
            }
            drop(channels_map);
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::OfferStreamKey { kind, wrapped_keys } => {
            let channels_map = state.media.channels.read().unwrap();
            let mut sender_info: Option<(u64, [u8; 16])> = None;
            for (ch_id, stream_state) in channels_map.iter() {
                if let Some((sid, _)) = stream_state.sessions.iter()
                    .find(|(_, s)| s.connection_pk == *line)
                {
                    sender_info = Some((*ch_id, *sid));
                    break;
                }
            }
            drop(channels_map);
            let (channel_id, session_id) = match sender_info {
                Some(x) => x,
                None => return err("must call JoinStream before OfferStreamKey"),
            };
            // A temporary member may hand keys only to the people in their session's voice channel.
            if crate::sessions::has_mark(conn, member) {
                let in_voice = channels::get_voice_participants(conn, channel_id)?;
                if wrapped_keys.iter().any(|(pk, _)| !in_voice.iter().any(|(v, _)| v == pk)) {
                    return err(crate::sessions::NOT_IN_SESSION);
                }
            }

            let events: Vec<BroadcastEvent> = wrapped_keys.into_iter()
                .map(|(peer_pk, wrapped_key)| BroadcastEvent {
                    target: EventTarget::Members(vec![peer_pk]),
                    event: ServerEvent::StreamKeyOffer {
                        channel_id,
                        sender: member.clone(),
                        session_id,
                        kind,
                        wrapped_key,
                    },
                })
                .collect();
            ok_with(ServerResponse::Ok, events)
        }

        // ----------------------------------------------------------------
        // Profile sync (storage wired in Task 3/4)
        // ----------------------------------------------------------------
        ServerRequest::UpdateProfile { profile } => {
            // 2.5 MB ceiling on the whole signed blob (avatar cap is 2 MB inside).
            if profile.len() > 2_621_440 {
                return err("profile too large (max 2.5 MB)");
            }
            let signed = match farder_crypto::profile::SignedProfile::from_bytes(&profile) {
                Ok(p) => p,
                Err(_) => return err("malformed profile"),
            };
            if &signed.data.public_key != member {
                return err("profile public key does not match authenticated member");
            }
            if signed.verify().is_err() {
                return err("profile signature invalid");
            }
            if signed.data.display_name.chars().count() > 128 {
                return err("display name too long (max 128 characters)");
            }
            if let Some(status) = &signed.data.status {
                if status.chars().count() > 128 {
                    return err("status too long (max 128 characters)");
                }
            }
            if let Some(avatar) = &signed.data.avatar {
                if let Err(e) = crate::image_validation::validate_image(avatar, true) {
                    return err(&format!("avatar rejected: {}", e));
                }
            }

            let hash = crate::attachments::compute_sha256(&profile);
            if is_waiting(state, member) {
                // A stranger still. Whoever decides sees a name and nothing more of them, and hears of it only when that is another one.
                if !state.widget_limiter.allow(member.as_bytes()) { return err("slow down — too many changes"); }
                let was = members::get_member(conn, member)?.map(|m| m.display_name);
                members::set_member_name(conn, member, &signed.data.display_name)?;
                let events = if was.as_deref() == Some(signed.data.display_name.as_str()) { vec![] } else {
                    vec![BroadcastEvent { target: EventTarget::PermissionHolders(permissions::KICK_MEMBERS), event: ServerEvent::MembershipChanged { public_key: member.clone() } }]
                };
                return ok_with(ServerResponse::Ok, events);
            }
            members::set_member_profile(conn, member, &signed.data.display_name, &profile, &hash)?;
            let greeting = crate::helpers::named(conn, crate::rules::Here { server: &state.server_name(), owner: state.owner_now().as_ref() }, member).unwrap_or_else(|e| { tracing::warn!("greeting failed: {e}"); vec![] });
            ok_with(
                ServerResponse::Ok,
                std::iter::once(BroadcastEvent {
                    target: EventTarget::All,
                    event: ServerEvent::MemberProfileUpdated {
                        public_key: member.clone(),
                        profile_hash: Some(hash),
                    },
                }).chain(greeting).collect(),
            )
        }

        ServerRequest::SayProgram => {
            if is_owner { return err("the owner of a server is a person"); }
            members::set_program(conn, member)?;
            let profile_hash = members::get_member(conn, member)?.and_then(|m| m.profile_hash);
            ok_with(ServerResponse::Ok, vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::MemberProfileUpdated { public_key: member.clone(), profile_hash },
            }])
        }

        ServerRequest::GetMemberProfile { member_key } => {
            let profile = members::get_member_profile(conn, &member_key)?;
            ok(ServerResponse::MemberProfile { member_key, profile })
        }

        ServerRequest::SetAbout { about } => {
            use farder_crypto::about::SignedAbout;
            if !state.widget_limiter.allow(member.as_bytes()) { return err("slow down — too many changes"); }
            let new = match SignedAbout::read(&about, member) { Ok(a) => a, Err(e) => return err(&format!("about you: {e}")) };
            if new.at > crate::db::now() + 86_400 { return err("about you: the clock of that device is wrong"); }
            // An older one, from another device of theirs that did not hear of the change yet.
            let had = members::about(conn, member)?.and_then(|b| SignedAbout::read(&b, member).ok());
            if had.is_some_and(|h| h.at > new.at) { return err("about you: there is a newer one"); }
            members::set_about(conn, member, &about)?;
            ok(ServerResponse::Ok)
        }
        ServerRequest::GetAbout { member_key } => {
            let since = match channels::find_dm_channel(conn, member, &member_key)? {
                Some(c) => conn.query_row("SELECT MIN(timestamp) FROM messages WHERE channel_id = ?1", [c.id as i64], |r| r.get::<_, Option<i64>>(0))?,
                None => None,
            };
            ok(ServerResponse::About { about: members::about(conn, &member_key)?, writing_since: since.map(|t| t as u64) })
        }

        // ----------------------------------------------------------------
        // Rich presence
        // ----------------------------------------------------------------
        ServerRequest::UpdatePresence { presence, availability } => {
            let pk_bytes = *member.as_bytes();
            // Rate-limit: silently return Ok if the user is over the cap.
            if !state.presence_limiter.allow(&pk_bytes) {
                tracing::debug!(member = %member, "presence update rate-limited (dropped)");
                return ok(ServerResponse::Ok);
            }
            // Validate field lengths.
            if let Some(p) = &presence {
                if p.details.chars().count() > 128 {
                    return err("presence details too long (max 128 characters)");
                }
                if p.state.as_ref().is_some_and(|s| s.chars().count() > 128) {
                    return err("presence state too long (max 128 characters)");
                }
            }
            if availability.as_deref().is_some_and(|a| a != "away" && a != "busy") {
                return err("availability must be away, busy or nothing");
            }
            // What others see is made of all their devices.
            let (presence, availability) = state.lines.write().unwrap().say(&pk_bytes, line, presence, availability);
            {
                let mut map = state.presences.write().unwrap();
                match &presence {
                    Some(p) => { map.insert(pk_bytes, p.clone()); }
                    None => { map.remove(&pk_bytes); }
                }
            }
            {
                let mut map = state.availabilities.write().unwrap();
                match &availability {
                    Some(a) => { map.insert(pk_bytes, a.clone()); }
                    None => { map.remove(&pk_bytes); }
                }
            }
            tracing::info!(member = %member, presence = ?presence, "presence updated; broadcasting");
            ok_with(
                ServerResponse::Ok,
                vec![BroadcastEvent {
                    target: EventTarget::All,
                    event: ServerEvent::MemberPresenceUpdated {
                        public_key: member.clone(),
                        presence,
                        availability,
                    },
                }],
            )
        }
        ServerRequest::CreateGuestInvite { max_uses, expires_in_secs } => {
            if crate::db::get_setting(conn, "guest_links")?.as_deref() != Some("1") {
                return err("guest links are turned off; the owner can turn them on in Server Settings");
            }
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::CREATE_INVITES, "CREATE_INVITES")? {
                return Ok(denied);
            }
            let code = invites::create_guest_invite(conn, member, max_uses, expires_in_secs)?;
            ok(ServerResponse::InviteCreated { code })
        }
        ServerRequest::SetGuestLinks { enabled } => {
            if !is_owner {
                return err("only the owner can turn guest links on or off");
            }
            crate::db::set_setting(conn, "guest_links", if enabled { "1" } else { "0" })?;
            ok(ServerResponse::GuestLinks { enabled })
        }
        ServerRequest::GetGuestLinks => {
            let enabled = crate::db::get_setting(conn, "guest_links")?.as_deref() == Some("1");
            ok(ServerResponse::GuestLinks { enabled })
        }
        ServerRequest::FetchLog { after, limit } => {
            // Owner only: the raw history holds every channel's messages, including ones a member
            // cannot see through the normal history request.
            if !is_owner && !members::is_replica(conn, member) {
                return err("only the owner (or a replica the owner allowed) can fetch the server's full history");
            }
            let Some(genesis) = crate::event_ingest::load_genesis(conn)? else {
                return err("this server has no signed history yet");
            };
            let (events, done) = crate::event_ingest::load_events_page(conn, after, limit)?;
            ok(ServerResponse::LogPage { genesis, events, done })
        }
        ServerRequest::GetOwnChainHead { device } => {
            // Only the caller's own devices: the head names the device's chain, which is theirs.
            let guard = state.log_state.lock().unwrap();
            let Some(ls) = guard.as_ref() else {
                return err("server is not running the event log (no genesis yet)");
            };
            // A device the log knows for ANOTHER identity is refused; one it does not know yet has
            // no events of ours, so it simply answers `None`.
            if ls.device_owner(&device).is_some_and(|owner| owner != member) {
                return err("that device does not belong to your account");
            }
            let kept = state.stand_in.get().and_then(|s| s.head(member, &device));
            let event = match kept { Some(e) => Some(e), None => crate::event_ingest::load_chain_head(conn, member, &device)? };
            ok(ServerResponse::OwnChainHead { event })
        }
        ServerRequest::FetchHeld { from } => {
            // They are from every ordinary channel, also those a member may not read.
            if !(is_owner || members::is_replica(conn, member)) { return err("only for those who may keep a copy of this server"); }
            let Some(s) = state.stand_in.get() else { return err("nothing is kept for the host here") };
            let (events, next) = s.since(from)?;
            ok(ServerResponse::HeldEvents { events, next })
        }
        ServerRequest::GetHostTerm => {
            // Any member; the host and a read-only copy answer the same way. `None` = original host.
            ok(ServerResponse::HostTerm { term: crate::promotion::stored_term(conn)? })
        }
        ServerRequest::GetPromotionInfo => {
            let host_key = state.host_identity.lock().unwrap().map(hex::encode).unwrap_or_default();
            let head_event = crate::promotion::log_head(conn)?;
            let term = crate::promotion::stored_term(conn)?.map_or(0, |t| t.term);
            ok(ServerResponse::PromotionInfo { host_key, head_event, term, read_only: state.is_read_only(), address: crate::address::movable(conn, state).map(hex::encode).unwrap_or_default() })
        }
        ServerRequest::PromoteToHost { .. } if state.stand_in.get().is_some() => err("this copy stands in for the host and cannot become the host itself"),
        ServerRequest::PromoteToHost { term } => {
            // The signed term is the authority, not the sender: anyone connected may carry it.
            match crate::promotion::promote(conn, state, term) {
                Ok(()) => ok(ServerResponse::Ok),
                Err(reason) => err(&reason),
            }
        }
        ServerRequest::NotifyHostTerm { term } => {
            // Like PromoteToHost, the signed term is the authority, not the sender.
            match crate::promotion::notify(conn, state, term) {
                Ok(()) => ok(ServerResponse::Ok),
                Err(reason) => err(&reason),
            }
        }
        // ----------------------------------------------------------------
        // Temporary sessions (docs/modules/sessions.md)
        // ----------------------------------------------------------------
        ServerRequest::CreateSession { name, end_mode, duration_secs, allow_sharing, max_uses } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::CREATE_INVITES, "CREATE_INVITES")? {
                return Ok(denied);
            }
            // Made like `CreateChannel` (the same `channels::create_channel`) but NOT through the brake:
            // making a session destroys nothing.
            let (session, code) = match crate::sessions::create(conn, member, &name, end_mode, duration_secs, allow_sharing, max_uses)? {
                Ok(x) => x,
                Err(reason) => return err(&reason),
            };
            let channel = channels::get_channel(conn, session.channel_id)?
                .ok_or_else(|| anyhow::anyhow!("session channel vanished after creation"))?;
            let mut events = vec![
                BroadcastEvent { target: EventTarget::All, event: ServerEvent::ChannelCreated { channel } },
                BroadcastEvent {
                    target: EventTarget::Members(vec![member.clone()]),
                    event: ServerEvent::SessionUpdated { session: session.info() },
                },
            ];
            if let Some(a) = audit_emit(conn, member, None, "session_created", json!({
                "session_id": session.id, "channel_id": session.channel_id, "name": session.name,
            })) {
                events.push(a);
            }
            ok_with(ServerResponse::SessionCreated { session: session.info(), code }, events)
        }

        ServerRequest::EndSession { session_id } => {
            let Some(session) = crate::sessions::get(conn, session_id)? else {
                return err("that session does not exist");
            };
            if !crate::sessions::can_manage(&session, member, is_owner) {
                return err("only the person who started this session, or the owner, can end it");
            }
            // Not through the brake either: ending a session is how it is meant to finish.
            let Some(ended) = crate::sessions::end(conn, session_id)? else {
                return err("that session has already ended");
            };
            // Told, out of voice, streams stopped, connections queued to close: shared with the sweeper.
            let mut events = crate::sessions::end_events(state, &ended);
            if let Some(a) = audit_emit(conn, member, None, "session_ended", json!({
                "session_id": session_id, "members": ended.members.len(),
            })) {
                events.push(a);
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::ExtendSession { session_id } => {
            let Some(session) = crate::sessions::get(conn, session_id)? else {
                return err("that session does not exist");
            };
            let in_it = crate::sessions::member_session(conn, member).is_some_and(|s| s.id == session_id);
            if !(is_owner || in_it || &session.creator == member) {
                return err("only people in this session, or the owner, can add time");
            }
            let session = match crate::sessions::extend(conn, session_id, crate::db::now())? {
                Ok(s) => s,
                Err(reason) => return err(&reason),
            };
            let to = crate::sessions::marked_members(conn, session_id)?.into_iter().chain(std::iter::once(session.creator.clone())).collect();
            ok_with(ServerResponse::Ok, vec![BroadcastEvent {
                target: EventTarget::Members(to),
                event: ServerEvent::SessionUpdated { session: session.info() },
            }])
        }

        ServerRequest::ListSessions => {
            let open = crate::sessions::list_open(conn)?;
            // A temporary member sees only their own session.
            let mine = crate::sessions::member_session(conn, member);
            let sessions = open.into_iter()
                .filter(|s| mine.as_ref().map_or(true, |m| m.id == s.id))
                .map(|s| {
                    // The link: always for its creator and the owner; for everyone else only when friends may
                    // bring friends (then it is meant to be passed on anyway).
                    let show = s.allow_sharing || crate::sessions::can_manage(&s, member, is_owner);
                    let mut info = s.info();
                    if show { info.invite_code = crate::sessions::invite_code(conn, s.id); }
                    info
                })
                .collect();
            ok(ServerResponse::Sessions { sessions })
        }

        ServerRequest::KeepSessionMember { member: target } => {
            let Some(session) = crate::sessions::member_session(conn, &target) else {
                return err("that person is not a temporary member");
            };
            if !crate::sessions::can_manage(&session, member, is_owner) {
                return err("only the person who started this session, or the owner, can keep its members");
            }
            crate::sessions::set_member_session(conn, &target, None)?;
            state.session_scope.write().unwrap().remove(target.as_bytes());
            let mut events = Vec::new();
            if let Some(a) = audit_emit(conn, member, Some(&target), "session_member_kept", json!({ "session_id": session.id })) {
                events.push(a);
            }
            ok_with(ServerResponse::Ok, events)
        }

        ServerRequest::AnnounceCopy { address } => {
            if !is_owner && !members::is_replica(conn, member) {
                return err("only the owner (or a replica the owner allowed) can announce a copy");
            }
            match crate::promotion::add_known_copy(conn, &address) {
                Ok(()) => ok(ServerResponse::Ok),
                Err(reason) => err(&reason),
            }
        }
        ServerRequest::SetReplica { member: target, enabled } => {
            if !is_owner { return err("only the owner can allow a replica"); }
            if members::get_member(conn, &target)?.is_none() { return err("that account is not a member of this server"); }
            let had_door = members::has_door(conn, &target)?;
            members::set_replica(conn, &target, enabled)?;
            let mut events: Vec<BroadcastEvent> = audit_emit(conn, member, Some(&target), if enabled { "replica_allowed" } else { "replica_removed" }, json!({})).into_iter().collect();
            events.push(BroadcastEvent { target: EventTarget::Members(vec![target]), event: ServerEvent::CopyAnswered { allowed: enabled } });
            if had_door && !enabled { events.push(doors_changed(conn, state)?); }
            ok_with(replicas(conn)?, events)
        }
        ServerRequest::ListReplicas => {
            if !is_owner { return err("only the owner can see the replicas"); }
            ok(replicas(conn)?)
        }
        ServerRequest::AskForCopy { wanted } => {
            let mut events = Vec::new();
            if !wanted {
                let had_door = members::has_door(conn, member)?;
                members::set_replica(conn, member, false)?;
                if had_door { events.push(doors_changed(conn, state)?); }
            } else if !is_owner && !members::is_replica(conn, member) && members::ask_for_copy(conn, member)? {
                if let Some(owner) = state.owner_now() {
                    events.push(BroadcastEvent { target: EventTarget::Members(vec![owner]), event: ServerEvent::CopyAsked { member: member.clone() } });
                }
            }
            ok_with(copy_status(conn, state, member, is_owner)?, events)
        }
        ServerRequest::GetCopyStatus => ok(copy_status(conn, state, member, is_owner)?),
        ServerRequest::OfferCopy { door } => {
            if door.is_some() && !is_owner && !members::is_replica(conn, member) {
                return err("only the owner (or somebody the owner allowed) can let others read a copy");
            }
            let changed = members::set_door(conn, member, door.as_ref())?;
            let events = if changed { vec![doors_changed(conn, state)?] } else { vec![] };
            ok_with(copy_status(conn, state, member, is_owner)?, events)
        }
        ServerRequest::CallLetter { channel_id, sealed } => {
            if sealed.len() > farder_protocol::server::MAX_CALL_LETTER { return err("too long"); }
            // Two people, both in the call, neither blocked: the same as for the call itself.
            let others = match call_partners(conn, member, channel_id)? { Ok(o) => o, Err(why) => return err(why) };
            if crate::groups::is_group(conn, channel_id)? { return err("only in a call between two people"); }
            let there = channels::get_voice_participants(conn, channel_id)?;
            let in_it = |who: &PublicKey| there.iter().any(|(p, _)| p == who);
            let [other] = others.as_slice() else { return err("only in a call between two people") };
            if !in_it(member) || !in_it(other) { return err("not in a call with them") }
            ok_with(ServerResponse::Ok, vec![BroadcastEvent {
                target: EventTarget::Members(vec![other.clone()]),
                event: ServerEvent::CallLetter { channel_id, from: member.clone(), sealed },
            }])
        }
        ServerRequest::SnapshotBegin => {
            if !is_owner && !members::is_replica(conn, member) {
                return err("only the owner (or a replica the owner allowed) can take a snapshot");
            }
            let dir = if storage_dir.is_empty() { std::env::temp_dir().join("farder-snapshots") } else { std::path::Path::new(storage_dir).join(".snapshots") };
            // Every copy carries the newest word on whose address this is.
            if let Err(e) = crate::address::renew(conn, state) { tracing::error!("could not renew the claim to the address: {e:#}"); }
            match state.snapshots.begin(conn, &dir) {
                Ok((id, size, sha256)) => ok(ServerResponse::SnapshotInfo { id, size, sha256 }),
                Err(e) => err(&e.to_string()),
            }
        }
        ServerRequest::SnapshotChunk { id, offset, len } => {
            if !is_owner && !members::is_replica(conn, member) {
                return err("only the owner (or a replica the owner allowed) can fetch a snapshot");
            }
            match state.snapshots.chunk(id, offset, len) {
                Ok(data) => ok(ServerResponse::SnapshotData { data }),
                Err(e) => err(&e.to_string()),
            }
        }
        ServerRequest::SetAccountBackup { recovery_id, secret, blob, code, time, signature } => {
            let server = state.genesis.lock().unwrap().as_ref().map(|g| g.server_id()).unwrap_or_default();
            let new = crate::account_backup::New { recovery_id: &recovery_id, secret: &secret.0, blob: &blob.0, code: &code.0, time, signature: &signature };
            match crate::account_backup::set(conn, member, &server, new, crate::account_backup::now_secs())? {
                Ok(info) => ok(ServerResponse::AccountBackupStatus { info: Some(info) }),
                Err(why) => err(why),
            }
        }
        ServerRequest::GetAccountBackup => ok(ServerResponse::AccountBackupStatus { info: crate::account_backup::status(conn, member)? }),
        ServerRequest::RemoveAccountBackup { recovery_id, time, signature } => {
            let server = state.genesis.lock().unwrap().as_ref().map(|g| g.server_id()).unwrap_or_default();
            match crate::account_backup::remove(conn, member, &server, &recovery_id, time, &signature, crate::account_backup::now_secs())? {
                Ok(()) => ok(ServerResponse::AccountBackupStatus { info: None }),
                Err(why) => err(why),
            }
        }
        ServerRequest::GetRecoveryStatus => {
            let guard = state.log_state.lock().unwrap();
            let Some(ls) = guard.as_ref() else {
                return err("this server has no signed history, so it has no recovery key");
            };
            let pending = match ls.pending_claim() {
                Some(p) => {
                    let accepted: Option<i64> = conn
                        .query_row("SELECT created_at FROM events WHERE event_hash = ?1", rusqlite::params![p.claim], |r| r.get(0))
                        .optional()?;
                    let accepted_at = accepted.unwrap_or(0) as u64;
                    Some(RecoveryPendingInfo {
                        claim: p.claim.clone(),
                        new_owner: p.new_owner.clone(),
                        accepted_at,
                        ready_at: accepted_at.saturating_add(state.recovery_wait_secs),
                    })
                }
                None => None,
            };
            ok(ServerResponse::RecoveryStatus {
                key_set: ls.recovery_key().is_some(),
                recovery_key: ls.recovery_key().cloned(),
                wait_secs: state.recovery_wait_secs,
                pending,
            })
        }

        ServerRequest::SubmitEvent { event } => {
            // 1. The server must be in log mode (genesis established).
            let mut ls_guard = state.log_state.lock().unwrap();
            let ls = match ls_guard.as_ref() {
                Some(ls) => ls,
                None => return err("server is not running the event log (no genesis yet)"),
            };
            // Handed in twice: by its author and by whoever stood in for this host (`stand_in.rs`), or the first answer got lost.
            let hash = event.hash();
            if crate::event_ingest::is_stored(conn, &hash)? {
                return ok(ServerResponse::EventAccepted { event_hash: hash, timestamp: event.core.timestamp });
            }

            // 1a. A guest (browser-link joiner) may only join and post. The signed history gives
            //     ordinary members more (making invites, for one); a guest must not reach any of it,
            //     or the permission cap on the request side would be a locked door beside an open one.
            if members::guest_expiry(conn, member).is_some() || members::guest_expiry(conn, &event.core.author).is_some() {
                let kind = crate::event_ingest::payload_type(&event.core.payload);
                if !matches!(kind, "DeviceAuthorized" | "MemberJoined" | "MessagePosted") {
                    return err("guests can only join and post messages");
                }
            }
            // A temporary session member is held to the same: join, and post in the session's channel only.
            for who in [member, &event.core.author] {
                if let Some(session) = crate::sessions::member_session(conn, who) {
                    let kind = crate::event_ingest::payload_type(&event.core.payload);
                    if !matches!(kind, "DeviceAuthorized" | "MemberJoined" | "MessagePosted") {
                        return err("temporary members can only join and post messages");
                    }
                    if kind == "MessagePosted" && payload_channel(&event.core.payload) != Some(session.channel_id) {
                        return err(crate::sessions::NOT_IN_SESSION);
                    }
                }
            }

            // 1b. INGEST CAPS, before anything allocation-heavy. `LogState::apply`
            //     runs on a CLONE of the whole fold state, so the clone is what a
            //     cap breach would otherwise buy; and the fold checks no size caps
            //     at all by design (sub-2 ambiguity #9). Blind: byte counts,
            //     vector lengths and one clock comparison, nothing else.
            if let Err(e) = crate::event_ingest::check_ingest_caps(&event) {
                return err(&format!("event rejected: {}", e));
            }

            // 1c. STALE-EPOCH, before the fold. A commit that lost the epoch CAS is
            //     an ACCEPTED no-op in the fold (Rung-3 replay determinism needs
            //     every replica to fold a converged event set identically), but the
            //     author's client must not believe it landed. Ingest bounces it with
            //     a distinct, machine-readable code its resync loop keys on:
            //     process winner -> rebuild -> resubmit. Never stored, so the fold's
            //     no-op path is unreachable through ingest.
            //
            //     The same remedy applies to the two sealed payloads that cite a
            //     `(generation, epoch)` (`MessagePostedE2ee` / `MessageEditedE2ee`):
            //     a message sealed at an epoch another member's commit has already
            //     moved past must also resync and resubmit. Without this, a stale
            //     sealed send fell through to the fold and came back as the prose
            //     `"event rejected: sealed content does not cite the group's current
            //     epoch"` — which the resync loop's exact `"stale-epoch"` predicate
            //     would never match, silently disabling resync for the single most
            //     common way to lose an epoch race. The fold's own `check_sealed_send`
            //     epoch check stays as the authoritative backstop; this is an early,
            //     machine-readable bounce, not a replacement for validation.
            //
            //     This runs BEFORE signature/authz, so an unauthenticated submitter
            //     can distinguish "current epoch" from "not current". That leaks
            //     nothing: the whole commit/Welcome stream is already public
            //     server-wide by this rung's design (spec §"What is still visible"),
            //     so the group's epoch is public log state, not a secret.
            if let Some((channel_id, generation, epoch)) = epoch_claim(&event.core.payload) {
                if let Some((cur_gen, cur_epoch)) = ls.mls_current_epoch(channel_id) {
                    if generation != cur_gen || epoch != cur_epoch {
                        return err("stale-epoch");
                    }
                }
            }

            // 2. Validate on a CLONE — apply runs the full envelope + authz; on
            //    error nothing is mutated and we reject.
            let mut trial = ls.clone();
            if let Err(e) = trial.apply(&event) {
                return err(&format!("event rejected: {}", e));
            }

            // 2a. RECOVERY TAKEOVER WAITING PERIOD. The fold cannot measure real time (event
            //     timestamps are chosen by their author, and someone who has stolen the recovery
            //     key could simply claim an early date), so the SERVER enforces it with its own
            //     clock: a takeover may only be finished once `recovery_wait_secs` have passed
            //     since THIS server stored the claim. The claim's stored time is the
            //     `created_at` of its row in `events`.
            if let EventPayload::RecoveryFinalize { claim } = &event.core.payload {
                let accepted: Option<i64> = conn
                    .query_row("SELECT created_at FROM events WHERE event_hash = ?1", rusqlite::params![claim], |r| r.get(0))
                    .optional()?;
                let Some(accepted) = accepted else {
                    return err("event rejected: the takeover claim is not in this server's history");
                };
                let ready_at = (accepted as u64).saturating_add(state.recovery_wait_secs);
                let now = crate::db::now();
                if now < ready_at {
                    return err(&format!(
                        "event rejected: the takeover cannot finish yet: {} more seconds of the waiting period",
                        ready_at - now
                    ));
                }
            }

            // 2b. Garbling is a display effect on someone else's words, so a
            //     MODERATION garble is an act of authority and goes in the
            //     moderation audit log (kept forever). A consensual one is play
            //     between two people who agreed and is not an act of authority,
            //     so it is not. `ls` is still the state BEFORE this event, which
            //     is what tells us whether a clear ended a moderation rule.
            let garble_audit: Option<(&'static str, PublicKey, serde_json::Value)> = match &event.core.payload {
                EventPayload::GarbleSet { target, mode, messages, consensual: false, .. } => Some((
                    "garble_set",
                    target.clone(),
                    serde_json::json!({ "mode": mode, "messages": messages }),
                )),
                EventPayload::GarbleCleared { target }
                    if ls.active_garble(target).is_some_and(|r| r.moderation) =>
                {
                    Some(("garble_cleared", target.clone(), serde_json::json!({})))
                }
                _ => None,
            };
            // Granting or taking away a power is an act of authority: audit it.
            // Every recovery step is an act of authority over the whole server: it goes in the
            // moderation audit log, which is kept forever.
            let recovery_audit: Option<(&'static str, PublicKey, serde_json::Value)> = match &event.core.payload {
                EventPayload::RecoveryKeySet { recovery } => Some(("recovery_key_set", recovery.clone(), serde_json::json!({}))),
                EventPayload::RecoveryClaim { new_owner } => Some(("recovery_claim", new_owner.clone(), serde_json::json!({ "wait_secs": state.recovery_wait_secs }))),
                EventPayload::RecoveryCancel { .. } => Some(("recovery_cancel", event.core.author.clone(), serde_json::json!({}))),
                EventPayload::RecoveryFinalize { .. } => Some(("recovery_finalize", ls.pending_claim().map(|p| p.new_owner.clone()).unwrap_or_else(|| event.core.author.clone()), serde_json::json!({}))),
                _ => None,
            };
            let capability_audit: Option<(&'static str, PublicKey, serde_json::Value)> = match &event.core.payload {
                EventPayload::PermissionGranted { member, capability } => Some((
                    "capability_granted", member.clone(), serde_json::json!({ "capability": capability }),
                )),
                EventPayload::PermissionRevoked { member, capability } => Some((
                    "capability_revoked", member.clone(), serde_json::json!({ "capability": capability }),
                )),
                _ => None,
            };
            // Whose garble state changed, so every client can re-ask for it.
            let garble_changed: Option<PublicKey> = match &event.core.payload {
                EventPayload::GarbleSet { target, .. } | EventPayload::GarbleCleared { target } => Some(target.clone()),
                EventPayload::GarbleConsent { .. } => Some(event.core.author.clone()),
                _ => None,
            };

            // 3. For a message event, the referenced channel must exist (channels
            //    are still legacy DB state this slice).
            if let EventPayload::MessagePosted { channel_id, content, .. } = &event.core.payload {
                if content.len() > 8000 {
                    return err("message content too long (max 8000 characters)");
                }
                if channels::get_channel(conn, *channel_id)?.is_none() {
                    return err("channel not found");
                }
            }
            let (mut leave, mut rules, mut said, mut handed_over) = (None, crate::rules::Heard::default(), crate::counting::Said::default(), false);
            // The history says who is a member; roles, channel rules and timeouts are the server's own, so they are asked here.
            if let EventPayload::MessagePosted { channel_id, .. } | EventPayload::MessagePostedE2ee { channel_id, .. }
                | EventPayload::MessageEditedE2ee { channel_id, .. } = &event.core.payload
            {
                let author = &event.core.author;
                if let Some(denied) = require_not_timed_out(conn, author)? { return Ok(denied); }
                if let Some(reason) = may_write(conn, author, ls.is_owner(author), *channel_id)? { return err(&reason); }
                // Not for what somebody who keeps a copy hands over: that was written over a longer time while the host was off.
                // Anybody else carrying it changes nothing: it counts for who wrote it.
                handed_over = author != member && (is_owner || members::is_replica(conn, member));
                // Whoever brings it: a copy may have had older rules.
                if let EventPayload::MessagePosted { content, .. } = &event.core.payload {
                    if let Some(reason) = crate::word_filter::not_allowed(conn, author, ls.is_owner(author), *channel_id, content)? {
                        // The same signed message can be brought again by anybody: only its writer's own try counts.
                        return if author == member { refused_by(conn, state, author, ls.is_owner(author), reason, Some(ls.owner().clone())) } else { err(&reason) };
                    }
                }
                if !handed_over && !matches!(event.core.payload, EventPayload::MessageEditedE2ee { .. }) {
                    leave = match crate::pace::may(conn, state, author, ls.is_owner(author), *channel_id, Some(event.core.timestamp))? {
                        Ok(l) => l,
                        Err(reason) => return if author == member { refused_by(conn, state, author, ls.is_owner(author), reason, Some(ls.owner().clone())) } else { err(&reason) },
                    };
                }
                if let EventPayload::MessagePosted { content, .. } = &event.core.payload {
                    let server = state.server_name();
                    let here = crate::rules::Here { server: &server, owner: Some(ls.owner()) };
                    let heard = crate::rules::heard(conn, here, author, *channel_id, content, None);
                    if let Some(reason) = heard.stops() {
                        let events = if handed_over { vec![] } else { heard.run(conn, here, author, *channel_id, None) };
                        return Ok(HandleResult { response: ServerResponse::Error { reason }, events, orphaned_file_ids: vec![] });
                    }
                    // Hours later nobody waits for an answer any more.
                    if !handed_over { rules = heard; }
                    // Written while the host was off, others may have counted on meanwhile. What a copy hands over is kept in any case.
                    let late = handed_over || event.core.timestamp + 60 < crate::db::now();
                    said = crate::counting::look(conn, *channel_id, author, content, late)?;
                    if let crate::counting::Said::No(reason) = &said { if !handed_over { return err(reason); } }
                }
            }

            // 4. Persist the event (source of truth) + derive the message row + its
            //    validated attachments — atomically, so a crash never leaves a message
            //    without its attachment rows.
            let owner_pk = state.genesis.lock().unwrap().as_ref().map(|g| g.owner.clone());

            // Compute by_moderator from `trial` BEFORE it is moved into ls_guard.
            let redaction_info: Option<(String, bool)> = if let EventPayload::AttachmentRedacted { content_hash } = &event.core.payload {
                let by_moderator = trial
                    .attachment_uploader(content_hash)
                    .map(|up| up != &event.core.author)
                    .unwrap_or(true);
                Some((content_hash.clone(), by_moderator))
            } else {
                None
            };

            let (derived_id, edited_id, created_class, tombstoned) = {
                let tx = conn.unchecked_transaction()
                    .map_err(|e| anyhow::anyhow!("failed to begin tx: {}", e))?;
                crate::event_ingest::store_event(&tx, &event)
                    .map_err(|e| anyhow::anyhow!("failed to store event: {}", e))?;
                // `ChannelCreated` materializes its `channels` row — with its
                // content class — inside THIS transaction, so the log and its
                // mirror can never disagree across a crash, and any refusal here
                // rolls back the stored event too (no channel row, no log advance).
                let created_class = match crate::event_ingest::materialize_channel_created(&tx, &event) {
                    Ok(c) => c,
                    Err(e) => return err(&format!("event rejected: {}", e)),
                };
                // Leaving or being banned through the signed history ends the member's account backup here too.
                if let EventPayload::MemberRemoved { member } | EventPayload::MemberBanned { member } = &event.core.payload {
                    crate::account_backup::forget(&tx, member)?;
                    // And their leave to keep a copy.
                    members::set_replica(&tx, member, false)?;
                }
                let id = crate::event_ingest::derive_message_row(&tx, &event)
                    .map_err(|e| anyhow::anyhow!("failed to derive message: {}", e))?;
                if id.is_some() {
                    // Same transaction as the row, so a message and the mark that
                    // says how to draw it are never out of step.
                    let hash = event.hash();
                    crate::messages::record_garble(&tx, &hash, trial.garble_mark(&hash))
                        .map_err(|e| anyhow::anyhow!("failed to record garble mark: {}", e))?;
                }
                if let (Some(mid), Some(owner)) = (id, owner_pk.as_ref()) {
                    crate::event_ingest::derive_attachments(&tx, mid, &event, owner)
                        .map_err(|e| anyhow::anyhow!("failed to derive attachments: {}", e))?;
                }
                if let EventPayload::AttachmentRedacted { content_hash } = &event.core.payload {
                    crate::attachments::redact_blob(&tx, &state.storage_dir, content_hash, &event.core.author)
                        .map_err(|e| anyhow::anyhow!("failed to redact attachment: {}", e))?;
                }
                // A sealed EDIT rewrites its target's ciphertext in place, and a
                // tombstone HARD-DELETES its target's row. Both address the row
                // through `messages.event_hash` and both REFUSE an unknown target,
                // which rolls this transaction back — nothing stored, no log
                // advance. That refusal is what bounds the fold's `tombstones` set
                // and keeps `MessageEditedE2ee` from being a free write: the fold
                // authorizes them on the send gates and leaves target existence +
                // authorship to ingest, which owns the only per-message index.
                let edited_id = match crate::event_ingest::apply_sealed_edit(&tx, &event) {
                    Ok(id) => id,
                    Err(e) => return err(&format!("event rejected: {}", e)),
                };
                let tombstoned = match crate::event_ingest::apply_tombstone(&tx, &event) {
                    Ok(t) => t,
                    Err(e) => return err(&format!("event rejected: {}", e)),
                };
                tx.commit().map_err(|e| anyhow::anyhow!("failed to commit event: {}", e))?;
                (id, edited_id, created_class, tombstoned)
            };

            state.pace.wrote(leave);

            // 5. Commit the advanced authorization state in memory.
            let timestamp = event.core.timestamp;
            *ls_guard = Some(trial);
            drop(ls_guard);

            // 6. Broadcast.
            let mut events = Vec::new();

            // A derived PLAINTEXT message rides `NewMessage`, so the existing v1
            // render path works unchanged. A derived SEALED message cannot ride it
            // — `NewMessage` carries a `String` body and ciphertext is not a
            // string — so it rides `SealedMessage`, which `may_receive` withholds
            // from unnegotiated (v1) connections.
            if let Some(mid) = derived_id {
                match &event.core.payload {
                    EventPayload::MessagePosted { channel_id, .. } => {
                        if let Some(msg) = messages::get_message(conn, mid, member)? {
                            events.push(BroadcastEvent {
                                target: EventTarget::Subscribers(*channel_id),
                                event: ServerEvent::NewMessage { message: msg },
                            });
                        }
                        events.extend(rules.run(conn, crate::rules::Here { server: &state.server_name(), owner: state.owner_now().as_ref() }, &event.core.author, *channel_id, Some(mid)));
                        events.extend(crate::counting::stored(conn, &said, &event.core.author, mid)?);
                    }
                    EventPayload::MessagePostedE2ee { channel_id, .. } => {
                        if let Some(msg) = messages::get_message_v2(conn, mid, member)? {
                            events.push(BroadcastEvent {
                                target: EventTarget::Subscribers(*channel_id),
                                event: ServerEvent::SealedMessage { channel_id: *channel_id, message: msg },
                            });
                        }
                    }
                    _ => {}
                }
            }

            // Not what a copy hands over: that was written over a longer time.
            if let (Some(_), false, EventPayload::MessagePosted { channel_id, .. } | EventPayload::MessagePostedE2ee { channel_id, .. }) = (derived_id, handed_over, &event.core.payload) {
                events.extend(crate::levels::wrote(conn, crate::rules::Here { server: &state.server_name(), owner: state.owner_now().as_ref() }, &event.core.author, *channel_id));
            }

            // A sealed edit rewrites its target row in place; announce the whole
            // row (not a diff — the server cannot read either version) so v2
            // subscribers re-render without a refetch. `edited_id` is `Some` only
            // for `MessageEditedE2ee`, and the payload match is kept for the same
            // belt-and-braces clarity as the post arm above.
            if let Some(edited_id) = edited_id {
                if let EventPayload::MessageEditedE2ee { channel_id, .. } = &event.core.payload {
                    if let Some(msg) = messages::get_message_v2(conn, edited_id, member)? {
                        events.push(BroadcastEvent {
                            target: EventTarget::Subscribers(*channel_id),
                            event: ServerEvent::SealedMessageEdited { channel_id: *channel_id, message: msg },
                        });
                    }
                }
            }

            // MLS control events: members learn of epoch/key changes live instead
            // of polling `FetchWelcomes` / `FetchKeyPackages`. The channel-scoped
            // variants ride `Subscribers(channel_id)` — the same fan-out as sealed
            // content, and exactly the parties that must know (every server member
            // belongs to every E2EE group this rung, so subscribers are the group).
            // `MlsKeyPackagePublished` has no channel; it rides `All`, which is
            // consistent with `FetchKeyPackages`: KeyPackages are public WITHIN the
            // server by design (a committer must be able to fetch the packages of
            // the member it is adding), so a server-wide pointer leaks nothing the
            // fetch surface does not already expose. `DeviceRevoked` is likewise
            // server-scoped (revocation is not a channel fact — the fold freezes a
            // device's chain server-wide), so it rides `All` with `channel_id:
            // None` for the same reason, and the pointer leaks nothing beyond what
            // `FetchDeviceCerts` already exposes to members.
            let mls_control: Option<Option<u64>> = match &event.core.payload {
                EventPayload::MlsCommit { channel_id, .. }
                | EventPayload::MlsWelcome { channel_id, .. }
                | EventPayload::MlsLeafConfirmed { channel_id, .. }
                | EventPayload::MlsGroupReset { channel_id, .. } => Some(Some(*channel_id)),
                EventPayload::MlsKeyPackagePublished { .. }
                | EventPayload::DeviceRevoked { .. } => Some(None),
                _ => None,
            };
            if let Some(channel_id) = mls_control {
                events.push(BroadcastEvent {
                    target: match channel_id {
                        Some(id) => EventTarget::Subscribers(id),
                        None => EventTarget::All,
                    },
                    event: ServerEvent::MlsControlEvent {
                        channel_id,
                        event_hash: event.hash(),
                        payload_type: crate::event_ingest::payload_type(&event.core.payload).to_string(),
                    },
                });
            }

            // A log-declared channel is announced according to its class. A
            // PLAINTEXT channel rides the shipped `ChannelCreated`: `ChannelInfo`
            // has no class field and cannot gain one without breaking every
            // un-updated client's decode of plaintext channels too (spec M2). An
            // E2EE channel rides `ChannelCreatedV2`, which carries `ChannelInfoV2`
            // and is withheld from v1 connections by `may_receive` — so a v1 client
            // is never handed a normal-looking channel with a working composer for
            // a channel it cannot write plaintext into.
            if let EventPayload::ChannelCreated { channel_id, .. } = &event.core.payload {
                if let Some(channel) = channels::get_channel(conn, *channel_id)? {
                    match created_class {
                        Some(farder_crypto::event_log::ChannelClass::Plaintext) => {
                            events.push(BroadcastEvent {
                                target: EventTarget::All,
                                event: ServerEvent::ChannelCreated { channel },
                            });
                        }
                        Some(farder_crypto::event_log::ChannelClass::E2ee) => {
                            events.push(BroadcastEvent {
                                target: EventTarget::All,
                                event: ServerEvent::ChannelCreatedV2 {
                                    channel: ChannelInfoV2 {
                                        base: channel,
                                        class: farder_crypto::event_log::ChannelClass::E2ee,
                                    },
                                },
                            });
                        }
                        None => {}
                    }
                }
            }

            // Broadcast a membership change so every client re-fetches its own
            // status + the member list + the pending queue.
            let membership_pk: Option<PublicKey> = match &event.core.payload {
                // A recovery step changes who may do what (and, at the end, who owns the server).
                EventPayload::RecoveryKeySet { recovery } => Some(recovery.clone()),
                EventPayload::RecoveryClaim { new_owner } => Some(new_owner.clone()),
                EventPayload::RecoveryCancel { .. } | EventPayload::RecoveryFinalize { .. } => Some(event.core.author.clone()),
                EventPayload::MemberJoined { member, .. }
                | EventPayload::MemberApproved { member }
                | EventPayload::MemberRemoved { member }
                | EventPayload::MemberBanned { member }
                // A power granted or taken away changes what that member may
                // do; clients re-ask (the capability screen, the garble menu).
                | EventPayload::PermissionGranted { member, .. }
                | EventPayload::PermissionRevoked { member, .. } => Some(member.clone()),
                _ => None,
            };
            if let Some(pk) = membership_pk {
                events.push(BroadcastEvent {
                    target: EventTarget::All,
                    event: ServerEvent::MembershipChanged { public_key: pk },
                });
            }
            // It is signed and stored by now: a failure in any of this must not say otherwise.
            if let EventPayload::MemberApproved { member } | EventPayload::MemberRemoved { member } | EventPayload::MemberBanned { member } = &event.core.payload {
                if let Err(e) = crate::helpers::forget_answers(conn, member) { tracing::warn!("answers not deleted: {e}"); }
            }
            // The server's own words about it. A failure here must not undo a membership that is already signed and stored.
            let words = match &event.core.payload {
                EventPayload::MemberJoined { member, .. } | EventPayload::MemberApproved { member } if state.log_state.lock().unwrap().as_ref().is_some_and(|ls| ls.is_member(member)) =>
                    crate::helpers::joined(conn, crate::rules::Here { server: &state.server_name(), owner: state.owner_now().as_ref() }, member),
                EventPayload::MemberRemoved { member } | EventPayload::MemberBanned { member } => crate::helpers::left(conn, crate::rules::Here { server: &state.server_name(), owner: state.owner_now().as_ref() }, member),
                _ => Ok(vec![]),
            };
            match words { Ok(more) => events.extend(more), Err(e) => tracing::warn!("greeting failed: {e}") }

            if let Some((action, target, meta)) = garble_audit {
                if let Some(ev) = audit_emit(conn, &event.core.author, Some(&target), action, meta) {
                    events.push(ev);
                }
            }
            if let Some((action, target, meta)) = capability_audit {
                if let Some(ev) = audit_emit(conn, &event.core.author, Some(&target), action, meta) {
                    events.push(ev);
                }
            }
            if let Some((action, target, meta)) = recovery_audit {
                if let Some(ev) = audit_emit(conn, &event.core.author, Some(&target), action, meta) {
                    events.push(ev);
                }
            }
            if let Some(target) = garble_changed {
                events.push(BroadcastEvent {
                    target: EventTarget::All,
                    event: ServerEvent::GarbleChanged { target },
                });
            }

            // Broadcast redaction so connected clients flip the placeholder.
            if let Some((content_hash, by_moderator)) = redaction_info {
                events.push(BroadcastEvent {
                    target: EventTarget::All,
                    event: ServerEvent::AttachmentRedacted { content_hash, by_moderator },
                });
            }

            // A tombstone takes effect live. The shipped `MessageDeleted` stays so
            // v1 clients act on it too (payload is an id and a channel — public
            // metadata, content-blind in a sealed channel exactly as in a plaintext
            // one). A sealed-channel tombstone ALSO emits `MessageTombstoned`, which
            // `may_receive` withholds from v1: its whole job is to let a v2 client
            // tell the durable log-tombstone path apart from the legacy
            // `DeleteMessage` path. Both carry the same id, so a v2 client's removal
            // is idempotent; the extra event is a marker, not a second deletion.
            let mut orphaned_file_ids = Vec::new();
            if let Some(t) = tombstoned {
                orphaned_file_ids = t.orphaned_file_ids;
                events.push(BroadcastEvent {
                    target: EventTarget::Subscribers(t.channel_id),
                    event: ServerEvent::MessageDeleted {
                        message_id: t.message_id,
                        channel_id: t.channel_id,
                    },
                });
                events.extend(crate::counting::deleted(conn, t.message_id)?);
                if crate::channel_class::resolve(conn, t.channel_id).refuses_server_authored_content() {
                    events.push(BroadcastEvent {
                        target: EventTarget::Subscribers(t.channel_id),
                        event: ServerEvent::MessageTombstoned {
                            message_id: t.message_id,
                            channel_id: t.channel_id,
                        },
                    });
                }
            }

            Ok(HandleResult {
                response: ServerResponse::EventAccepted { event_hash: event.hash(), timestamp },
                events,
                orphaned_file_ids,
            })
        }

        ServerRequest::AddBot { coin_id, label } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            let coin_id = coin_id.trim().to_lowercase();
            if coin_id.is_empty()
                || coin_id.len() > 64
                || !coin_id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            {
                return err("invalid coin id (use a CoinGecko id: lowercase letters, digits, hyphens)");
            }
            let label = label.trim().to_string();
            if label.is_empty() || label.len() > 64 {
                return err("bot label must be 1-64 characters");
            }
            let kp = farder_crypto::identity::Keypair::generate();
            let pk = kp.public_key();
            members::register_bot_member(conn, &pk, &label)?;
            crate::bots::register_bot(conn, &pk, kp.signing_key_bytes().as_slice(), &coin_id, &label)?;
            ok_with(ServerResponse::Ok, vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::MemberJoined { public_key: pk, display_name: label },
            }])
        }

        ServerRequest::RemoveBot { bot_public_key } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            // Defense in depth: the system identity is never listed, so a stock
            // client cannot name it — but a modified one could.
            if crate::bots::is_system_identity(conn, &bot_public_key)? {
                return err("that identity can't be removed");
            }
            crate::bots::remove_bot(conn, &bot_public_key)?;
            members::remove_member_row(conn, &bot_public_key)?;
            {
                let mut map = state.presences.write().unwrap();
                map.remove(bot_public_key.as_bytes());
            }
            ok_with(ServerResponse::Ok, vec![BroadcastEvent {
                target: EventTarget::All,
                event: ServerEvent::MemberLeft { public_key: bot_public_key },
            }])
        }

        ServerRequest::SetBotPollInterval { secs } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            crate::bots::set_poll_interval(conn, secs)?;
            ok(ServerResponse::Ok)
        }

        ServerRequest::GetBotPollInterval => {
            ok(ServerResponse::BotPollInterval { secs: crate::bots::get_poll_interval(conn) })
        }

        ServerRequest::AddBotAlert { bot_public_key, metric, comparator, threshold } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            if metric != "price_usd" && metric != "change_24h" && metric != "value" {
                return err("invalid metric: must be 'price_usd', 'change_24h', or 'value'");
            }
            if comparator != "above" && comparator != "below" {
                return err("invalid comparator: must be 'above' or 'below'");
            }
            let _id = crate::bots::add_alert(conn, &bot_public_key, &metric, &comparator, threshold)?;
            ok(ServerResponse::Ok)
        }

        ServerRequest::RemoveBotAlert { alert_id } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            crate::bots::remove_alert(conn, alert_id)?;
            ok(ServerResponse::Ok)
        }

        ServerRequest::ListBotAlerts { bot_public_key } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            let rows = crate::bots::list_alerts_for_bot(conn, &bot_public_key)?;
            let alerts = rows.into_iter().map(|a| BotAlertInfo {
                id: a.id,
                metric: a.metric,
                comparator: a.comparator,
                threshold: a.threshold,
            }).collect();
            ok(ServerResponse::BotAlerts { alerts })
        }

        // SubscribeBot/UnsubscribeBot/ListMySubscriptions: any member, no permission gate.
        // The subscriber is always the authenticated `member` — never a client-supplied key.
        ServerRequest::SubscribeBot { bot_public_key } => {
            crate::bots::subscribe(conn, &bot_public_key, member)?;
            ok(ServerResponse::Ok)
        }

        ServerRequest::UnsubscribeBot { bot_public_key } => {
            crate::bots::unsubscribe(conn, &bot_public_key, member)?;
            ok(ServerResponse::Ok)
        }

        ServerRequest::ListMySubscriptions => {
            let bot_public_keys = crate::bots::list_subscriptions_for_user(conn, member)?;
            ok(ServerResponse::MySubscriptions { bot_public_keys })
        }

        // ----------------------------------------------------------------
        // Webhook management (MANAGE_SERVER gated)
        // ----------------------------------------------------------------
        ServerRequest::CreateWebhook { channel_id, name } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            if channels::get_channel(conn, channel_id)?.is_none() {
                return err("channel not found");
            }
            // An external webhook sender has no group key, so anything it posts
            // is host-readable by construction (spec Coexistence row 3).
            // Refused at CREATE here and again at DELIVERY (`webhooks::deliver`)
            // so an already-issued token cannot survive a class change.
            if let Some(denied) = require_plaintext_channel(conn, state, member, channel_id) {
                return denied;
            }
            let name = name.trim().to_string();
            if name.is_empty() || name.len() > 64 {
                return err("webhook name must be 1-64 characters");
            }
            let (id, token) = crate::webhooks::create(conn, channel_id, &name)?;
            let server_id_hex = state.relay_server_id.lock().unwrap().clone();
            ok(ServerResponse::WebhookToken { id, token, server_id_hex })
        }

        ServerRequest::RegenerateWebhookToken { id } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            match crate::webhooks::regenerate_token(conn, id)? {
                Some(token) => {
                    let server_id_hex = state.relay_server_id.lock().unwrap().clone();
                    ok(ServerResponse::WebhookToken { id, token, server_id_hex })
                }
                None => err("webhook not found"),
            }
        }

        ServerRequest::DeleteWebhook { id } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            crate::webhooks::delete(conn, id)?;
            ok(ServerResponse::Ok)
        }

        ServerRequest::ListWebhooks { channel_id } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            let rows = crate::webhooks::list_for_channel(conn, channel_id)?;
            let webhooks = rows.into_iter().map(|r| WebhookInfo {
                id: r.id,
                channel_id: r.channel_id,
                name: r.name,
            }).collect();
            ok(ServerResponse::Webhooks { webhooks })
        }

        ServerRequest::AddCustomBot { name, source_url, value_path, unit } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            let name = name.trim().to_string();
            let source_url = source_url.trim().to_string();
            let value_path = value_path.trim().to_string();
            if name.is_empty() || name.len() > 64 { return err("bot name must be 1-64 characters"); }
            if !(source_url.starts_with("http://") || source_url.starts_with("https://")) || source_url.len() > 2048 {
                return err("source url must be http(s) and <= 2048 chars");
            }
            if value_path.is_empty() || value_path.len() > 256 { return err("value path required (<=256 chars)"); }
            let unit = unit.map(|u| u.trim().chars().take(24).collect::<String>()).filter(|u| !u.is_empty());
            let kp = farder_crypto::identity::Keypair::generate();
            let pk = kp.public_key();
            crate::members::register_bot_member(conn, &pk, &name)?;
            crate::bots::register_custom_bot(conn, &pk, kp.signing_key_bytes().as_slice(), &name, &source_url, &value_path, unit.as_deref())?;
            ok_with(ServerResponse::Ok, vec![BroadcastEvent { target: EventTarget::All, event: ServerEvent::MemberJoined { public_key: pk, display_name: name } }])
        }

        // ----------------------------------------------------------------
        // Slash commands
        // ----------------------------------------------------------------
        ServerRequest::ListCommands {} => {
            let mut commands = crate::commands::list_infos(conn)?;
            // One of the server's own with the same name goes first.
            if crate::games::allowed(conn)? { for c in crate::games::commands() { if !commands.iter().any(|x| x.trigger == c.trigger) { commands.push(c); } } }
            ok(ServerResponse::Commands { commands })
        }

        ServerRequest::DeleteCommand { id } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            crate::commands::delete(conn, id)?;
            ok(ServerResponse::Ok)
        }

        // RunCommand is async (may fetch a remote JSON API) and must be handled at the
        // connection level (like FetchUrl). This arm is here solely for exhaustive match.
        ServerRequest::RunCommand { .. } => {
            err("RunCommand must be handled at the connection level")
        }

        ServerRequest::AddCommand { name, trigger, description, kind, body_text, url_template, value_path, response_template, unit } => {
            if let Some(denied) = require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")? {
                return Ok(denied);
            }
            let name = name.trim().to_string();
            let trigger = trigger.trim().to_lowercase();
            if name.is_empty() || name.len() > 48 { return err("command name must be 1-48 chars"); }
            if trigger.is_empty() || trigger.len() > 32 || !trigger.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                return err("trigger must be 1-32 chars of a-z 0-9 _ -");
            }
            if description.len() > 160 { return err("description too long"); }
            if crate::commands::find_by_trigger(conn, &trigger)?.is_some() { return err("a command with that trigger already exists"); }
            match kind.as_str() {
                "text" => {
                    if body_text.as_deref().map(|s| s.trim().is_empty()).unwrap_or(true) {
                        return err("text command needs body text");
                    }
                }
                "api" => {
                    let u = url_template.as_deref().unwrap_or("");
                    if !(u.starts_with("http://") || u.starts_with("https://")) || u.len() > 2048 {
                        return err("api command needs an http(s) url template (<=2048)");
                    }
                    if value_path.as_deref().map(|s| s.trim().is_empty()).unwrap_or(true) {
                        return err("api command needs a value path");
                    }
                }
                // Interactive widget kinds need no kind-specific fields — the arg
                // string is parsed at dispatch.
                "poll" | "giveaway" | "event" | "reminder" => {}
                _ => {
                    return err(
                        "kind must be 'text', 'api', 'poll', 'giveaway', 'event' or 'reminder'",
                    )
                }
            }
            crate::commands::create(
                conn,
                &name,
                &trigger,
                description.trim(),
                &kind,
                body_text.as_deref(),
                url_template.as_deref(),
                value_path.as_deref(),
                response_template.as_deref(),
                unit.as_deref(),
            )?;
            ok(ServerResponse::Ok)
        }

        // ----------------------------------------------------------------
        // Polls (widget interactions — actor is ALWAYS the authenticated
        // connection key; membership-gated by default-deny above; visibility
        // failures return the same opaque "poll not found" as a missing row)
        // ----------------------------------------------------------------
        ServerRequest::GetPoll { poll_id } => {
            // Read: no timeout gate (reads are allowed while timed out).
            let row = match crate::polls::get(conn, poll_id)? {
                Some(r) => r,
                None => return err("poll not found"),
            };
            if !widget_channel_visible(conn, member, row.channel_id as u64, is_owner)? {
                return err("poll not found");
            }
            let info = crate::polls::build_info(conn, &row)?;
            let mine = crate::polls::my_vote(conn, poll_id, member)?;
            ok(ServerResponse::Poll { poll: info, my_vote: mine })
        }

        ServerRequest::GetPollMore { poll_id } => {
            let Some(row) = crate::polls::get(conn, poll_id)? else { return err("poll not found") };
            if !widget_channel_visible(conn, member, row.channel_id as u64, is_owner)? {
                return err("poll not found");
            }
            ok(ServerResponse::PollMore { more: crate::polls::more(conn, &row)?, mine: crate::polls::picked(conn, poll_id, member)? })
        }

        ServerRequest::VotePoll { poll_id, option_index } => vote_in_poll(conn, state, member, is_owner, poll_id, &[option_index], true),
        ServerRequest::RetractVote { poll_id } => vote_in_poll(conn, state, member, is_owner, poll_id, &[], true),
        ServerRequest::VotePollFor { poll_id, options } => vote_in_poll(conn, state, member, is_owner, poll_id, &options, false),

        ServerRequest::ClosePoll { poll_id } => {
            if let Some(denied) = require_not_timed_out(conn, member)? {
                return Ok(denied);
            }
            let row = match crate::polls::get(conn, poll_id)? {
                Some(r) => r,
                None => return err("poll not found"),
            };
            if !widget_channel_visible(conn, member, row.channel_id as u64, is_owner)? {
                return err("poll not found");
            }
            if row.closed_at.is_some() {
                return err("poll already closed");
            }
            // Authz: creator OR MANAGE_SERVER.
            if row.creator != *member {
                if let Some(denied) =
                    require_base_perm(conn, member, is_owner, permissions::MANAGE_SERVER, "MANAGE_SERVER")?
                {
                    return Ok(denied);
                }
            }
            crate::polls::close(conn, poll_id, crate::db::now() as i64)?;
            let closed_row = crate::polls::get(conn, poll_id)?
                .ok_or_else(|| anyhow::anyhow!("poll row vanished during close"))?;
            let info = crate::polls::build_info(conn, &closed_row)?;
            ok_with(
                ServerResponse::Ok,
                vec![BroadcastEvent {
                    target: EventTarget::Subscribers(row.channel_id as u64),
                    event: ServerEvent::PollUpdated { poll: info },
                }],
            )
        }

        // ----------------------------------------------------------------
        // Giveaways (widget interactions — same rules as polls: actor is
        // ALWAYS the authenticated connection key; membership-gated by the
        // default-deny above; visibility failures return the same opaque
        // "giveaway not found" as a missing row)
        // ----------------------------------------------------------------
        ServerRequest::GetGiveaway { giveaway_id } => {
            // Read: no timeout gate (reads are allowed while timed out).
            let row = match crate::giveaways::get(conn, giveaway_id)? {
                Some(r) => r,
                None => return err("giveaway not found"),
            };
            if !widget_channel_visible(conn, member, row.channel_id as u64, is_owner)? {
                return err("giveaway not found");
            }
            let info = crate::giveaways::build_info(conn, &row)?;
            let mine = crate::giveaways::my_entered(conn, giveaway_id, member)?;
            ok(ServerResponse::Giveaway { giveaway: info, my_entered: mine })
        }

        ServerRequest::GetGiveawayMore { giveaway_id } => {
            let Some(row) = crate::giveaways::get(conn, giveaway_id)? else { return err("giveaway not found") };
            if !widget_channel_visible(conn, member, row.channel_id as u64, is_owner)? { return err("giveaway not found"); }
            ok(ServerResponse::GiveawayMore { more: crate::giveaways::more(conn, &row)? })
        }

        ServerRequest::EnterGiveaway { giveaway_id } => {
            if !state.widget_limiter.allow(member.as_bytes()) {
                return err("slow down — too many interactions");
            }
            if let Some(denied) = require_not_timed_out(conn, member)? {
                return Ok(denied);
            }
            let row = match crate::giveaways::get(conn, giveaway_id)? {
                Some(r) => r,
                None => return err("giveaway not found"),
            };
            if !widget_channel_visible(conn, member, row.channel_id as u64, is_owner)? {
                return err("giveaway not found");
            }
            if row.status == "cancelled" {
                return err("this giveaway was cancelled");
            }
            // Belt-and-braces against sweeper tick lag: past ends_at counts as
            // ended even before the draw, so no late entries can land.
            let now = crate::db::now() as i64;
            if row.status != "open" || now >= row.ends_at {
                return err("this giveaway has ended");
            }
            if let Some(reason) = crate::giveaways::why_not(conn, giveaway_id, member, now)? { return err(&reason); }
            if !crate::giveaways::enter(conn, giveaway_id, member, now)? {
                // Idempotent: already entered → plain Ok, no broadcast noise.
                return ok(ServerResponse::Ok);
            }
            let info = crate::giveaways::build_info(conn, &row)?;
            ok_with(
                ServerResponse::Ok,
                vec![BroadcastEvent {
                    target: EventTarget::Subscribers(row.channel_id as u64),
                    event: ServerEvent::GiveawayUpdated { giveaway: info },
                }],
            )
        }

        ServerRequest::LeaveGiveaway { giveaway_id } => {
            if !state.widget_limiter.allow(member.as_bytes()) {
                return err("slow down — too many interactions");
            }
            if let Some(denied) = require_not_timed_out(conn, member)? {
                return Ok(denied);
            }
            let row = match crate::giveaways::get(conn, giveaway_id)? {
                Some(r) => r,
                None => return err("giveaway not found"),
            };
            if !widget_channel_visible(conn, member, row.channel_id as u64, is_owner)? {
                return err("giveaway not found");
            }
            if row.status == "cancelled" {
                return err("this giveaway was cancelled");
            }
            // Entries are frozen once ended — leaving after the draw is meaningless.
            if row.status != "open" {
                return err("this giveaway has ended");
            }
            if !crate::giveaways::leave(conn, giveaway_id, member)? {
                // Idempotent: no entry existed → plain Ok, no event.
                return ok(ServerResponse::Ok);
            }
            let info = crate::giveaways::build_info(conn, &row)?;
            ok_with(
                ServerResponse::Ok,
                vec![BroadcastEvent {
                    target: EventTarget::Subscribers(row.channel_id as u64),
                    event: ServerEvent::GiveawayUpdated { giveaway: info },
                }],
            )
        }

        ServerRequest::CancelGiveaway { giveaway_id } => {
            if let Some(denied) = require_not_timed_out(conn, member)? {
                return Ok(denied);
            }
            let row = match crate::giveaways::get(conn, giveaway_id)? {
                Some(r) => r,
                None => return err("giveaway not found"),
            };
            if !widget_channel_visible(conn, member, row.channel_id as u64, is_owner)? {
                return err("giveaway not found");
            }
            // Authz: creator OR MANAGE_SERVER.
            if row.creator != *member {
                let perms = resolve_member_server_perms(conn, member, is_owner)?;
                if !permissions::has(perms, permissions::MANAGE_SERVER) {
                    return err("only the creator or a moderator can cancel");
                }
            }
            if row.status != "open" {
                return err("giveaway already ended");
            }
            crate::giveaways::cancel(conn, giveaway_id)?;
            let updated = crate::giveaways::get(conn, giveaway_id)?
                .ok_or_else(|| anyhow::anyhow!("giveaway row vanished during cancel"))?;
            let info = crate::giveaways::build_info(conn, &updated)?;
            // No announcement — the card flip is the record.
            ok_with(
                ServerResponse::Ok,
                vec![BroadcastEvent {
                    target: EventTarget::Subscribers(row.channel_id as u64),
                    event: ServerEvent::GiveawayUpdated { giveaway: info },
                }],
            )
        }

        request @ (ServerRequest::RerollGiveaway { .. } | ServerRequest::RerollGiveawayFor { .. }) => {
            let (giveaway_id, instead_of) = match request {
                ServerRequest::RerollGiveawayFor { giveaway_id, winner } => (giveaway_id, Some(winner)),
                ServerRequest::RerollGiveaway { giveaway_id } => (giveaway_id, None),
                _ => unreachable!(),
            };
            if let Some(denied) = require_not_timed_out(conn, member)? {
                return Ok(denied);
            }
            let row = match crate::giveaways::get(conn, giveaway_id)? {
                Some(r) => r,
                None => return err("giveaway not found"),
            };
            if !widget_channel_visible(conn, member, row.channel_id as u64, is_owner)? {
                return err("giveaway not found");
            }
            // Authz: creator OR MANAGE_SERVER.
            if row.creator != *member {
                let perms = resolve_member_server_perms(conn, member, is_owner)?;
                if !permissions::has(perms, permissions::MANAGE_SERVER) {
                    return err("only the creator or a moderator can reroll");
                }
            }
            if row.status != "ended" || row.winner.is_none() {
                return err("can only reroll a finished giveaway with a winner");
            }
            match crate::giveaways::reroll_and_announce(conn, &row, instead_of.as_ref())? {
                // Eligible set empty → previous winner stands, nothing written.
                None => err("no eligible entries to reroll"),
                Some((info, msg)) => ok_with(
                    ServerResponse::Ok,
                    vec![
                        BroadcastEvent {
                            target: EventTarget::Subscribers(row.channel_id as u64),
                            event: ServerEvent::GiveawayUpdated { giveaway: info },
                        },
                        BroadcastEvent {
                            target: EventTarget::Subscribers(row.channel_id as u64),
                            event: ServerEvent::NewMessage { message: msg },
                        },
                    ],
                ),
            }
        }

        // ----------------------------------------------------------------
        // Events (RSVP cards — actor is ALWAYS the authenticated connection
        // key, never a request field; membership-gated by default-deny above;
        // every arm funnels through `visible_event`, so a missing row, a gone
        // channel, a non-participant DM and a missing VIEW_CHANNEL all return
        // the byte-identical EVENT_NOT_FOUND — an event id is never an
        // existence oracle)
        // ----------------------------------------------------------------
        ServerRequest::GetEvent { event_id } => {
            // Read: no timeout gate (reads are allowed while timed out, matching
            // GetPoll), no rate limit.
            let row = match visible_event(conn, member, is_owner, event_id)? {
                Some(r) => r,
                None => return err(EVENT_NOT_FOUND),
            };
            let info = crate::channel_events::build_info(conn, &row)?;
            let mine = crate::channel_events::my_rsvp(conn, event_id, member)?;
            ok(ServerResponse::Event { event: info, my_rsvp: mine })
        }

        ServerRequest::RsvpEvent { event_id, response } => {
            if !state.widget_limiter.allow(member.as_bytes()) {
                return err("slow down — too many interactions");
            }
            if let Some(denied) = require_not_timed_out(conn, member)? {
                return Ok(denied);
            }
            let row = match visible_event(conn, member, is_owner, event_id)? {
                Some(r) => r,
                None => return err(EVENT_NOT_FOUND),
            };
            if !matches!(response.as_str(), "going" | "maybe" | "no") {
                return err("invalid RSVP");
            }
            let now = crate::db::now() as i64;
            if row.status == "cancelled" {
                return err("this event was cancelled");
            }
            // The `now >= starts_at` half makes the cutoff exact even before the
            // sweeper ticks (the RSVP-races-the-start edge case).
            if row.status != "upcoming" || now >= row.starts_at {
                return err("this event has already started");
            }
            // Upsert: an identical response rewrites the same row and still
            // emits — harmless, and keeps one code path.
            crate::channel_events::rsvp(conn, event_id, member, &response, now)?;
            let info = crate::channel_events::build_info(conn, &row)?;
            ok_with(
                ServerResponse::Ok,
                vec![BroadcastEvent {
                    target: EventTarget::Subscribers(row.channel_id as u64),
                    event: ServerEvent::EventUpdated { event: info },
                }],
            )
        }

        ServerRequest::ClearRsvp { event_id } => {
            if !state.widget_limiter.allow(member.as_bytes()) {
                return err("slow down — too many interactions");
            }
            if let Some(denied) = require_not_timed_out(conn, member)? {
                return Ok(denied);
            }
            let row = match visible_event(conn, member, is_owner, event_id)? {
                Some(r) => r,
                None => return err(EVENT_NOT_FOUND),
            };
            let now = crate::db::now() as i64;
            if row.status == "cancelled" {
                return err("this event was cancelled");
            }
            if row.status != "upcoming" || now >= row.starts_at {
                return err("this event has already started");
            }
            if !crate::channel_events::clear_rsvp(conn, event_id, member)? {
                // Idempotent: no RSVP existed → plain Ok, no broadcast noise
                // (the RetractVote rule).
                return ok(ServerResponse::Ok);
            }
            let info = crate::channel_events::build_info(conn, &row)?;
            ok_with(
                ServerResponse::Ok,
                vec![BroadcastEvent {
                    target: EventTarget::Subscribers(row.channel_id as u64),
                    event: ServerEvent::EventUpdated { event: info },
                }],
            )
        }

        ServerRequest::CancelEvent { event_id } => {
            // Spec §10: RSVP/clear/cancel/edit/cancel-reminder all take the
            // widget limiter. Cancel self-limits (the second call hits the
            // status guard), but keep the gate uniform.
            if !state.widget_limiter.allow(member.as_bytes()) {
                return err("slow down — too many interactions");
            }
            if let Some(denied) = require_not_timed_out(conn, member)? {
                return Ok(denied);
            }
            let row = match visible_event(conn, member, is_owner, event_id)? {
                Some(r) => r,
                None => return err(EVENT_NOT_FOUND),
            };
            if row.status != "upcoming" {
                return err("event already ended or cancelled");
            }
            // Authz: creator OR MANAGE_SERVER.
            if row.creator != *member {
                if let Some(denied) = require_base_perm(
                    conn,
                    member,
                    is_owner,
                    permissions::MANAGE_SERVER,
                    "MANAGE_SERVER",
                )? {
                    return Ok(denied);
                }
            }
            crate::channel_events::cancel(conn, event_id, crate::db::now() as i64)?;
            let updated = crate::channel_events::get(conn, event_id)?
                .ok_or_else(|| anyhow::anyhow!("event row vanished during cancel"))?;
            let info = crate::channel_events::build_info(conn, &updated)?;
            // The DMs to the Going list are NOT sent here — a sync handler cannot
            // .await. The sweeper's cancel-notify pass drains
            // `cancel_notified_at IS NULL` within one tick, so every DM keeps to
            // one code path with one crash-safety guard.
            ok_with(
                ServerResponse::Ok,
                vec![BroadcastEvent {
                    target: EventTarget::Subscribers(row.channel_id as u64),
                    event: ServerEvent::EventUpdated { event: info },
                }],
            )
        }

        ServerRequest::EditEvent {
            event_id,
            title,
            description,
            location,
            starts_at,
            remind_lead,
        } => {
            // Spec §10. Edit is idempotent-but-repeatable and open to any
            // ordinary member who created the event: each call is a DB write
            // plus up to 30 member lookups under the db mutex plus a full
            // EventInfo broadcast to every channel subscriber. Unlike cancel it
            // does not self-limit, so this gate is the only bound.
            if !state.widget_limiter.allow(member.as_bytes()) {
                return err("slow down — too many interactions");
            }
            if let Some(denied) = require_not_timed_out(conn, member)? {
                return Ok(denied);
            }
            let row = match visible_event(conn, member, is_owner, event_id)? {
                Some(r) => r,
                None => return err(EVENT_NOT_FOUND),
            };
            if row.status != "upcoming" {
                return err("only an upcoming event can be edited");
            }
            let said = [title.as_str(), description.as_deref().unwrap_or_default(), location.as_deref().unwrap_or_default()].join("\n");
            if let Some(reason) = crate::word_filter::not_allowed(conn, member, is_owner, row.channel_id as u64, &said)? { return err(&reason); }
            if let Some(stopped) = stopped_by_rule(conn, state, member, row.channel_id as u64, &said) { return Ok(stopped); }
            // Authz: creator OR MANAGE_SERVER (same expression as Cancel).
            if row.creator != *member {
                if let Some(denied) = require_base_perm(
                    conn,
                    member,
                    is_owner,
                    permissions::MANAGE_SERVER,
                    "MANAGE_SERVER",
                )? {
                    return Ok(denied);
                }
            }
            // Full replace, re-running the SAME validation as creation.
            let title = title.trim().to_string();
            let description = description
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let location = location
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if let Err(reason) = crate::channel_events::validate_event_fields(
                &title,
                description.as_deref(),
                location.as_deref(),
            ) {
                return err(&reason);
            }
            let now = crate::db::now();
            if let Err(reason) = crate::channel_events::resolve_start(
                &crate::channel_events::WhenSpec::Absolute(starts_at),
                now,
            ) {
                return err(&reason);
            }
            if let Some(lead) = remind_lead {
                if !crate::channel_events::REMIND_LEADS.contains(&lead) {
                    return err("invalid reminder lead");
                }
            }
            // A moved start time re-arms the lead DM (reminded_at = NULL). If the
            // new lead moment is already past but the start is still future the
            // next sweep fires it immediately — deliberate.
            let rearm = starts_at as i64 != row.starts_at;
            crate::channel_events::edit(
                conn,
                event_id,
                &title,
                description.as_deref(),
                location.as_deref(),
                starts_at as i64,
                remind_lead.map(|l| l as i64),
                rearm,
            )?;
            let updated = crate::channel_events::get(conn, event_id)?
                .ok_or_else(|| anyhow::anyhow!("event row vanished during edit"))?;
            let info = crate::channel_events::build_info(conn, &updated)?;
            ok_with(
                ServerResponse::Ok,
                vec![BroadcastEvent {
                    target: EventTarget::Subscribers(row.channel_id as u64),
                    event: ServerEvent::EventUpdated { event: info },
                }],
            )
        }

        // ----------------------------------------------------------------
        // Active widgets (read — actor is ALWAYS the authenticated
        // connection key; membership-gated by the default-deny above;
        // `channel_id` is the only client-supplied field)
        // ----------------------------------------------------------------
        ServerRequest::ListActiveWidgets { channel_id } => {
            // Read: no timeout gate, no rate limit (GetPoll-class bounded read).
            // Opaque visibility: the SAME "channel not found" for a nonexistent
            // channel and a channel the caller can't see (channel_visible
            // returns false for channel-gone) — channel ids are not an
            // existence oracle.
            if !widget_channel_visible(conn, member, channel_id, is_owner)? {
                return err("channel not found");
            }
            const ACTIVE_WIDGETS_CAP: usize = 20;
            let now = crate::db::now() as i64;
            let poll_rows = crate::polls::list_open_in_channel(
                conn,
                channel_id as i64,
                now,
                ACTIVE_WIDGETS_CAP as u32,
            )?;
            let giveaway_rows = crate::giveaways::list_open_in_channel(
                conn,
                channel_id as i64,
                ACTIVE_WIDGETS_CAP as u32,
            )?;
            // Upcoming events only: `starts_at > now` excludes a due-but-unswept
            // event, matching the RSVP cutoff's exactness.
            let event_rows = crate::channel_events::list_upcoming_in_channel(
                conn,
                channel_id as i64,
                now,
                ACTIVE_WIDGETS_CAP as u32,
            )?;
            // Three-way merge by created_at ascending (each list is already id
            // ASC = creation order; ties take poll, then giveaway, then event —
            // deterministic), truncated to 20 COMBINED and split back apart.
            let (mut pi, mut gi, mut ei) = (0usize, 0usize, 0usize);
            let mut polls = Vec::new();
            let mut giveaways = Vec::new();
            let mut events = Vec::new();
            while polls.len() + giveaways.len() + events.len() < ACTIVE_WIDGETS_CAP {
                // 0 = poll, 1 = giveaway, 2 = event; None = all three drained.
                let mut pick: Option<(u8, i64)> = None;
                if let Some(p) = poll_rows.get(pi) {
                    pick = Some((0, p.created_at));
                }
                if let Some(g) = giveaway_rows.get(gi) {
                    if pick.map_or(true, |(_, c)| g.created_at < c) {
                        pick = Some((1, g.created_at));
                    }
                }
                if let Some(e) = event_rows.get(ei) {
                    if pick.map_or(true, |(_, c)| e.created_at < c) {
                        pick = Some((2, e.created_at));
                    }
                }
                match pick {
                    Some((0, _)) => {
                        polls.push(crate::polls::build_info(conn, &poll_rows[pi])?);
                        pi += 1;
                    }
                    Some((1, _)) => {
                        giveaways.push(crate::giveaways::build_info(conn, &giveaway_rows[gi])?);
                        gi += 1;
                    }
                    Some((2, _)) => {
                        events.push(crate::channel_events::build_info(conn, &event_rows[ei])?);
                        ei += 1;
                    }
                    _ => break,
                }
            }
            // No per-viewer fields; no broadcasts.
            ok(ServerResponse::ActiveWidgets { polls, giveaways, events })
        }

        // ----------------------------------------------------------------
        // Personal reminders (owner is ALWAYS the authenticated connection
        // key — no request carries an owner field; membership-gated by
        // default-deny above; not channel content, so no visibility check)
        // ----------------------------------------------------------------
        ServerRequest::ListMyReminders => {
            // Read: no timeout gate (reads are allowed while timed out), no rate
            // limit (GetPoll-class bounded read — LIMIT 20 in SQL).
            let rows = crate::reminders::list_pending_for(conn, member)?;
            let reminders = rows.iter().map(crate::reminders::to_info).collect();
            ok(ServerResponse::MyReminders { reminders })
        }

        ServerRequest::CancelReminder { reminder_id } => {
            if !state.widget_limiter.allow(member.as_bytes()) {
                return err("slow down — too many interactions");
            }
            // No timeout gate: managing your own private nudges is not channel
            // content, and a timed-out member is not silenced from doing it.
            if !crate::reminders::cancel(conn, reminder_id, member)? {
                // Byte-identical for a foreign id, an already-fired one and a
                // nonexistent one — no oracle for other members' reminder ids.
                return err("reminder not found");
            }
            ok(ServerResponse::Ok)
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use farder_crypto::identity::Keypair;

    fn setup() -> (Connection, PublicKey) {
        let conn = db::open_in_memory().unwrap();
        let everyone_id = members::create_role(
            &conn,
            "@everyone",
            permissions::DEFAULT_EVERYONE,
            None,
            0,
            true,
            false,
        )
        .unwrap();
        let owner_kp = Keypair::generate();
        members::register_member(&conn, &owner_kp.public_key(), "Owner").unwrap();
        members::assign_role(&conn, &owner_kp.public_key(), everyone_id).unwrap();
        (conn, owner_kp.public_key())
    }

    fn add_member(conn: &Connection, name: &str) -> PublicKey {
        let kp = Keypair::generate();
        members::register_member(conn, &kp.public_key(), name).unwrap();
        let everyone_id: u64 = conn
            .query_row(
                "SELECT id FROM roles WHERE name = '@everyone'",
                [],
                |row| Ok(row.get::<_, i64>(0)? as u64),
            )
            .unwrap();
        members::assign_role(conn, &kp.public_key(), everyone_id).unwrap();
        kp.public_key()
    }

    fn make_channel(conn: &Connection) -> u64 {
        channels::create_channel(conn, "general", ChannelType::Text, None, 0).unwrap()
    }

    fn fake_state() -> Arc<ServerState> {
        Arc::new(ServerState::new_for_test().unwrap())
    }

    /// A state in which `who` has negotiated v2.
    ///
    /// The class-gate tests use this deliberately: refusing a v1 client is the
    /// easy half. The property worth pinning is that a FULLY CAPABLE, v2-aware
    /// client still cannot write server-readable content into a sealed channel —
    /// the class gate is about the channel, not about the client's vintage.
    fn fake_state_v2(who: &PublicKey) -> Arc<ServerState> {
        let state = Arc::new(ServerState::new_for_test().unwrap());
        state
            .client_protocol
            .write()
            .unwrap()
            .insert(*who.as_bytes(), farder_protocol::server::SERVER_PROTOCOL_VERSION);
        state
    }

    // -----------------------------------------------------------------------
    // Tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_handle_send_message() {
        let (conn, owner_pk) = setup();
        let channel_id = make_channel(&conn);

        let result = handle_request(
            &conn,
            &owner_pk,
            true, // is_owner
            ServerRequest::SendMessage {
                channel_id,
                content: "Hello, world!".to_string(),
                reply_to: None,
                attachment_ids: vec![],
            },
            "",
            &fake_state(),
        )
        .unwrap();

        match result.response {
            ServerResponse::MessageSent { id, .. } => {
                assert!(id > 0, "message id should be > 0");
            }
            other => panic!("expected MessageSent, got {:?}", other),
        }
        assert!(!result.events.is_empty(), "should have broadcast events");
    }

    #[test]
    fn test_handle_send_message_no_permission() {
        let (conn, _owner_pk) = setup();
        let channel_id = make_channel(&conn);

        // Strip SEND_MESSAGES from @everyone so any member without extra roles can't send.
        conn.execute(
            "UPDATE roles SET permissions = ?1 WHERE name = '@everyone' AND builtin = 1",
            rusqlite::params![permissions::VIEW_CHANNEL as i64 | permissions::READ_MESSAGES as i64],
        )
        .unwrap();

        // Create a regular member (only @everyone via add_member).
        let restricted = add_member(&conn, "Restricted");

        let result = handle_request(
            &conn,
            &restricted,
            false,
            ServerRequest::SendMessage {
                channel_id,
                content: "Should fail".to_string(),
                reply_to: None,
                attachment_ids: vec![],
            },
            "",
            &fake_state(),
        )
        .unwrap();

        match result.response {
            ServerResponse::Error { reason } => {
                assert!(
                    reason.contains("SEND_MESSAGES"),
                    "expected SEND_MESSAGES error, got: {}",
                    reason
                );
            }
            other => panic!("expected Error, got {:?}", other),
        }
    }

    #[test]
    fn test_handle_fetch_history() {
        let (conn, owner_pk) = setup();
        let channel_id = make_channel(&conn);

        // Insert 2 messages directly.
        messages::insert_message(&conn, channel_id, &owner_pk, "msg1", None).unwrap();
        messages::insert_message(&conn, channel_id, &owner_pk, "msg2", None).unwrap();

        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::FetchHistory {
                channel_id,
                before_id: None,
                limit: 50,
            },
            "",
            &fake_state(),
        )
        .unwrap();

        match result.response {
            ServerResponse::History { messages: msgs } => {
                assert_eq!(msgs.len(), 2, "should return 2 messages");
            }
            other => panic!("expected History, got {:?}", other),
        }
    }

    #[test]
    fn test_handle_create_channel() {
        let (conn, owner_pk) = setup();

        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::CreateChannel {
                name: "new-channel".to_string(),
                channel_type: ChannelType::Text,
                category_id: None,
                position: Some(0),
            },
            "",
            &fake_state(),
        )
        .unwrap();

        assert!(
            matches!(result.response, ServerResponse::Ok),
            "expected Ok response"
        );
        assert!(!result.events.is_empty(), "should have ChannelCreated event");

        let all = channels::list_channels(&conn).unwrap();
        assert!(
            all.iter().any(|ch| ch.name == "new-channel"),
            "channel should appear in list"
        );
    }

    #[test]
    fn test_handle_create_role() {
        let (conn, owner_pk) = setup();

        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::CreateRole {
                name: "Moderator".to_string(),
                permissions: permissions::MANAGE_MESSAGES,
                color: Some("#FF0000".to_string()),
                position: Some(1),
                hoist: None,
            },
            "",
            &fake_state(),
        )
        .unwrap();

        assert!(
            matches!(result.response, ServerResponse::Ok),
            "expected Ok response"
        );

        let roles = members::list_roles(&conn).unwrap();
        assert!(
            roles.iter().any(|r| r.name == "Moderator"),
            "Moderator role should exist"
        );
    }

    #[test]
    fn test_handle_create_invite() {
        let (conn, owner_pk) = setup();

        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::CreateInvite {
                max_uses: None,
                expires_in_secs: None,
                target_channel: None,
            },
            "",
            &fake_state(),
        )
        .unwrap();

        match result.response {
            ServerResponse::InviteCreated { code } => {
                assert_eq!(code.len(), 8, "invite code should be 8 chars");
            }
            other => panic!("expected InviteCreated, got {:?}", other),
        }
    }

    #[test]
    fn test_handle_get_server_info() {
        let (conn, owner_pk) = setup();
        let _channel_id = make_channel(&conn);

        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::GetServerInfo,
            "",
            &fake_state(),
        )
        .unwrap();

        match result.response {
            ServerResponse::ServerInfo {
                member_count,
                channels,
                roles,
                ..
            } => {
                assert!(member_count >= 1, "at least 1 member (owner)");
                assert!(!channels.is_empty(), "should have at least 1 channel");
                assert!(!roles.is_empty(), "should have at least @everyone role");
            }
            other => panic!("expected ServerInfo, got {:?}", other),
        }
    }

    #[test]
    fn test_handle_edit_own_message() {
        let (conn, owner_pk) = setup();
        let channel_id = make_channel(&conn);

        // Send a message first.
        let send_result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::SendMessage {
                channel_id,
                content: "Original content".to_string(),
                reply_to: None,
                attachment_ids: vec![],
            },
            "",
            &fake_state(),
        )
        .unwrap();

        let msg_id = match send_result.response {
            ServerResponse::MessageSent { id, .. } => id,
            other => panic!("expected MessageSent, got {:?}", other),
        };

        // Edit the message.
        let edit_result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::EditMessage {
                message_id: msg_id,
                new_content: "Edited content".to_string(),
            },
            "",
            &fake_state(),
        )
        .unwrap();

        assert!(
            matches!(edit_result.response, ServerResponse::Ok),
            "expected Ok"
        );

        // Verify content changed.
        let msg = messages::get_message(&conn, msg_id, &owner_pk).unwrap().unwrap();
        assert_eq!(msg.content, "Edited content");
    }

    #[test]
    fn test_handle_search() {
        let (conn, owner_pk) = setup();
        let channel_id = make_channel(&conn);

        messages::insert_message(&conn, channel_id, &owner_pk, "hello world", None).unwrap();
        messages::insert_message(&conn, channel_id, &owner_pk, "goodbye world", None).unwrap();

        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::Search {
                query: "hello".to_string(),
                channel_id: Some(channel_id),
                limit: 50,
            },
            "",
            &fake_state(),
        )
        .unwrap();

        match result.response {
            ServerResponse::SearchResults { messages: msgs } => {
                assert_eq!(msgs.len(), 1, "should find 1 message matching 'hello'");
                assert!(msgs[0].content.contains("hello"));
            }
            other => panic!("expected SearchResults, got {:?}", other),
        }
    }

    #[test]
    fn test_timed_out_send_message_rejected() {
        let (conn, _owner_pk) = setup();
        let actor = add_member(&conn, "Talker");
        let channel_id = make_channel(&conn);

        // Time out the actor for 60 seconds.
        members::set_timeout(&conn, &actor, current_unix_ms() + 60_000, Some("spam")).unwrap();

        let result = handle_request(
            &conn,
            &actor,
            false,
            ServerRequest::SendMessage {
                channel_id,
                content: "hi".to_string(),
                reply_to: None,
                attachment_ids: vec![],
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();

        match result.response {
            ServerResponse::Error { reason } => {
                assert!(reason.contains("timed out"), "got: {reason}");
            }
            other => panic!("expected error, got {other:?}"),
        }
    }

    #[test]
    fn test_handle_ban_member() {
        let (conn, owner_pk) = setup();
        let victim = add_member(&conn, "Victim");

        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::BanMember {
                member_key: victim.clone(),
                reason: None,
            },
            "",
            &fake_state(),
        )
        .unwrap();

        assert!(
            matches!(result.response, ServerResponse::Ok),
            "expected Ok"
        );

        // Verify banned flag is set.
        let rec = members::get_member(&conn, &victim).unwrap().unwrap();
        assert!(rec.banned, "member should be banned");
    }

    #[test]
    fn test_cannot_create_role_above_own_position() {
        let (conn, _owner) = setup();
        // Create a mod role at position 2
        let mod_role_id = members::create_role(&conn, "Mod", permissions::MANAGE_ROLES | permissions::DEFAULT_EVERYONE, None, 2, false, false).unwrap();
        let moderator = add_member(&conn, "Moderator");
        members::assign_role(&conn, &moderator, mod_role_id).unwrap();

        // Mod tries to create a role at position 3 (above their position 2) — should fail
        let result = handle_request(&conn, &moderator, false, ServerRequest::CreateRole {
            name: "SuperAdmin".to_string(),
            permissions: permissions::ALL_PERMISSIONS,
            color: None,
            position: Some(3),
            hoist: None,
        }, "", &fake_state()).unwrap();
        match result.response {
            ServerResponse::Error { .. } => {}
            other => panic!("expected Error, got {:?}", other),
        }
    }

    #[test]
    fn test_cannot_kick_member_with_higher_role() {
        let (conn, _owner) = setup();
        // Create admin role at position 3, mod role at position 2
        let admin_role = members::create_role(&conn, "Admin", permissions::ALL_PERMISSIONS, None, 3, false, false).unwrap();
        let mod_role = members::create_role(&conn, "Mod", permissions::KICK_MEMBERS | permissions::DEFAULT_EVERYONE, None, 2, false, false).unwrap();

        let admin = add_member(&conn, "Admin");
        members::assign_role(&conn, &admin, admin_role).unwrap();

        let moderator = add_member(&conn, "Moderator");
        members::assign_role(&conn, &moderator, mod_role).unwrap();

        // Mod tries to kick Admin — should fail (admin position 3 > mod position 2)
        let result = handle_request(&conn, &moderator, false, ServerRequest::KickMember {
            member_key: admin.clone(),
        }, "", &fake_state()).unwrap();
        match result.response {
            ServerResponse::Error { .. } => {}
            other => panic!("expected Error, got {:?}", other),
        }

        // Mod can kick a regular member (position 0, below mod's 2)
        let regular = add_member(&conn, "Regular");
        let result = handle_request(&conn, &moderator, false, ServerRequest::KickMember {
            member_key: regular.clone(),
        }, "", &fake_state()).unwrap();
        match result.response {
            ServerResponse::Ok => {}
            other => panic!("expected Ok, got {:?}", other),
        }
    }

    #[test]
    fn test_system_identity_cannot_be_kicked_or_banned() {
        let (conn, owner) = setup();
        let system = crate::bots::get_or_create_system_identity(&conn).unwrap();

        // The owner bypasses every hierarchy check, and the system identity
        // holds no roles — so only the explicit guard can stop this.
        for req in [
            ServerRequest::KickMember { member_key: system.clone() },
            ServerRequest::BanMember { member_key: system.clone(), reason: None },
        ] {
            let result = handle_request(&conn, &owner, true, req, "", &fake_state()).unwrap();
            match result.response {
                ServerResponse::Error { ref reason } => {
                    assert_eq!(reason, "that identity can't be removed");
                }
                ref other => panic!("expected Error, got {:?}", other),
            }
        }

        // Both rows intact => system DMs still work.
        let member = members::get_member(&conn, &system).unwrap().expect("members row survives");
        assert!(!member.banned, "system identity not banned");
        assert!(crate::bots::is_system_identity(&conn, &system).unwrap());
    }

    #[test]
    fn test_owner_bypasses_hierarchy() {
        let (conn, owner) = setup();
        // Owner can create roles at any position
        let result = handle_request(&conn, &owner, true, ServerRequest::CreateRole {
            name: "HighRole".to_string(),
            permissions: 0xFF,
            color: None,
            position: Some(999),
            hoist: None,
        }, "", &fake_state()).unwrap();
        match result.response {
            ServerResponse::Ok => {}
            other => panic!("expected Ok, got {:?}", other),
        }
    }

    #[test]
    fn test_handle_send_message_with_attachments() {
        let (conn, owner) = setup();
        let ch_id = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();
        let dir = std::env::temp_dir().join(format!("farder-handler-test-{}", rand::random::<u32>()));
        std::fs::create_dir_all(&dir).unwrap();
        let data = b"image bytes here";
        let hash = crate::attachments::compute_sha256(data);
        let file_id = crate::attachments::store_file(
            &conn, &dir.to_string_lossy(), &owner, "pic.png", data, &hash, "application/octet-stream", None, None, None
        ).unwrap();

        let result = handle_request(&conn, &owner, true, ServerRequest::SendMessage {
            channel_id: ch_id,
            content: "check this".to_string(),
            reply_to: None,
            attachment_ids: vec![file_id],
        }, "", &fake_state()).unwrap();
        match result.response {
            ServerResponse::MessageSent { id, .. } => {
                let msg = messages::get_message(&conn, id, &owner).unwrap().unwrap();
                assert_eq!(msg.attachments.len(), 1);
                assert_eq!(msg.attachments[0].name, "pic.png");
                let file = crate::attachments::get_file(&conn, file_id).unwrap().unwrap();
                assert_eq!(file.ref_count, 1);
            }
            other => panic!("expected MessageSent, got {:?}", other),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_handle_send_message_too_many_attachments() {
        let (conn, owner) = setup();
        let ch_id = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();
        let result = handle_request(&conn, &owner, true, ServerRequest::SendMessage {
            channel_id: ch_id,
            content: "too many".to_string(),
            reply_to: None,
            attachment_ids: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        }, "", &fake_state()).unwrap();
        match result.response {
            ServerResponse::Error { .. } => {}
            other => panic!("expected Error, got {:?}", other),
        }
    }

    #[test]
    fn test_handle_create_thread() {
        let (conn, owner) = setup();
        let ch_id = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();
        let msg_id = messages::insert_message(&conn, ch_id, &owner, "thread me", None).unwrap();
        let result = handle_request(&conn, &owner, true, ServerRequest::CreateThread {
            message_id: msg_id, name: Some("discussion".to_string()),
        }, "", &fake_state()).unwrap();
        match result.response { ServerResponse::Ok => {} other => panic!("expected Ok, got {:?}", other) }
        assert!(!result.events.is_empty());
    }

    #[test]
    fn a_setup_is_for_the_owner_and_looking_changes_nothing() {
        let (conn, owner) = setup();
        let bob = add_member(&conn, "Bob");
        let ask = |who: &PublicKey, r: ServerRequest| handle_request(&conn, who, *who == owner, r, "", &fake_state()).unwrap();
        for r in [ServerRequest::GetSetup, ServerRequest::AddSetup { setup: "{\"farder_setup\":1}".into(), everybody: true, look: true }] { assert!(matches!(ask(&bob, r).response, ServerResponse::Error { reason } if reason.contains("owner"))); }
        let add = |look| ServerRequest::AddSetup { setup: json!({ "farder_setup": 1, "channels": [{ "name": "hall" }] }).to_string(), everybody: true, look };
        let before = channels::list_channels(&conn).unwrap().len();
        let r = ask(&owner, add(true));
        assert!(matches!(&r.response, ServerResponse::SetupAdded { added } if added.channels == ["hall"]) && r.events.is_empty());
        assert_eq!(channels::list_channels(&conn).unwrap().len(), before);
        let r = ask(&owner, add(false));
        assert!(matches!(r.events[0].event, ServerEvent::PermissionsChanged));
        assert_eq!(channels::list_channels(&conn).unwrap().len(), before + 1);
        assert!(matches!(ask(&owner, ServerRequest::GetSetup).response, ServerResponse::Setup { setup } if setup.contains("hall")));
    }

    #[test]
    fn rules_hang_on_every_way_in() {
        use farder_protocol::server::{Every, NewCard, PlanWhat, Rule, RoleMenu, RulePart};
        let (conn, owner) = setup();
        let bob = add_member(&conn, "Bob");
        let state = fake_state();
        *state.owner.try_write().unwrap() = Some(owner.clone());
        let ask = |who: &PublicKey, r: ServerRequest| handle_request(&conn, who, *who == owner, r, "", &state).unwrap();
        let said = |r: &HandleResult| r.events.iter().filter_map(|e| match &e.event { ServerEvent::NewMessage { message } => Some(message.content.clone()), _ => None }).collect::<Vec<_>>();
        let part = |kind: &str| RulePart { kind: kind.into(), ..Default::default() };
        let save = |when: RulePart, steps: Vec<RulePart>| ServerRequest::SaveRule { id: None, rule: Rule { name: "R".into(), when, steps } };
        let write = |channel_id, content: &str| ServerRequest::SendMessage { channel_id, content: content.into(), reply_to: None, attachment_ids: vec![] };
        let hall = make_channel(&conn);
        let role = members::create_role(&conn, "Fan", 0, None, 1, false, false).unwrap();
        let say = |text: &str| RulePart { text: text.into(), channels: vec![hall], ..part("say") };
        for r in [ServerRequest::ListRules, save(part("joins"), vec![say("a")]), ServerRequest::SwitchRule { id: 1, on: false }, ServerRequest::RemoveRule { id: 1 }] {
            assert!(matches!(ask(&bob, r).response, ServerResponse::Error { reason } if reason.contains("MANAGE_SERVER")));
        }
        for (when, step) in [
            (RulePart { words: vec!["spam".into()], ..part("says") }, vec![part("stop_message"), say("not here")]),
            (RulePart { words: vec!["hours".into()], ..part("says") }, vec![RulePart { text: "nine to five".into(), ..part("say") }]),
            (RulePart { role: Some(role), ..part("gets_role") }, vec![say("{name} is a fan")]),
            (RulePart { role: Some(role), ..part("loses_role") }, vec![say("{name} was a fan")]),
        ] { let r = ask(&owner, save(when, step)); assert!(matches!(&r.response, ServerResponse::Rules { rules } if rules.iter().all(|r| r.on && r.trouble.is_none())), "{:?}", r.response); }

        // Stopped: not stored, and the server still speaks.
        let r = ask(&bob, write(hall, "buy spam"));
        assert!(matches!(&r.response, ServerResponse::Error { reason } if !reason.contains("spam")));
        assert_eq!(said(&r), ["not here"]);
        let r = ask(&bob, write(hall, "which hours?"));
        assert_eq!(said(&r), ["which hours?", "nine to five"]);
        let ServerResponse::MessageSent { id, .. } = r.response else { panic!() };
        // Not a way round it.
        assert!(matches!(ask(&bob, ServerRequest::EditMessage { message_id: id, new_content: "spam".into() }).response, ServerResponse::Error { .. }));
        assert_eq!(messages::get_message(&conn, id, &bob).unwrap().unwrap().content, "which hours?");
        // Nor are the other ways to put words into a channel.
        let suggestions = NewCard::Suggestions(farder_protocol::server::SuggestionBox { title: "Ideas".into(), text: String::new(), to: None });
        let ServerResponse::Card { card: ideas, .. } = ask(&owner, ServerRequest::PostCard { channel_id: hall, card: suggestions, card_id: None }).response else { panic!() };
        let soon = crate::db::now() + 3600;
        ask(&owner, ServerRequest::MakePlan { channel_id: hall, what: PlanWhat::Event { title: "tea".into(), description: None, location: None, remind_lead: None }, every: Every::Week, times: vec![soon, soon + 604_800] });
        let event_id: i64 = conn.query_row("SELECT MAX(id) FROM channel_events", [], |r| r.get(0)).unwrap();
        conn.execute("UPDATE channel_events SET creator = ?1 WHERE id = ?2", rusqlite::params![bob.as_bytes().as_slice(), event_id]).unwrap();
        for r in [
            ServerRequest::CreateThread { message_id: id, name: Some("spam".into()) },
            ServerRequest::PressCard { card_id: ideas.id, button: 1, answers: vec!["more spam".into()] },
            ServerRequest::EditEvent { event_id, title: "spam".into(), description: None, location: None, starts_at: soon, remind_lead: None },
        ] {
            let what = format!("{r:?}");
            let r = ask(&bob, r);
            assert!(matches!(&r.response, ServerResponse::Error { reason } if reason.contains("does not let this through")), "{what}: {:?}", r.response);
        }
        // In a forum the answer goes under the post.
        let ServerEvent::ForumChanged { channel_id: forum, .. } = ask(&owner, ServerRequest::CreateForum { name: "help".into(), category_id: None }).events[1].event else { panic!() };
        let r = ask(&bob, write(forum, "your hours"));
        let places: Vec<u64> = r.events.iter().filter_map(|e| match &e.event { ServerEvent::NewMessage { message } => Some(message.channel_id), _ => None }).collect();
        assert!(places.len() == 2 && places[0] == forum && places[1] != forum);

        // Given by a person, given again (nothing new), and picked from a menu.
        assert_eq!(said(&ask(&owner, ServerRequest::AssignRole { member_key: bob.clone(), role_id: role })), ["Bob is a fan"]);
        assert!(said(&ask(&owner, ServerRequest::AssignRole { member_key: bob.clone(), role_id: role })).is_empty());
        assert_eq!(said(&ask(&owner, ServerRequest::RemoveRole { member_key: bob.clone(), role_id: role })), ["Bob was a fan"]);
        let gone = ask(&owner, ServerRequest::AssignRole { member_key: Keypair::generate().public_key(), role_id: role }).response;
        assert!(matches!(&gone, ServerResponse::Error { reason } if reason.contains("not on this server")), "{gone:?}");
        let card = NewCard::Roles(RoleMenu { title: "Pick".into(), text: String::new(), roles: vec![role], one_only: false });
        let ServerResponse::Card { card, .. } = ask(&owner, ServerRequest::PostCard { channel_id: hall, card, card_id: None }).response else { panic!() };
        assert_eq!(said(&ask(&bob, ServerRequest::PressCard { card_id: card.id, button: role, answers: vec![] })), ["Bob is a fan"]);

        let ServerResponse::Rules { rules } = ask(&owner, ServerRequest::ListRules).response else { panic!() };
        ask(&owner, ServerRequest::SwitchRule { id: rules[0].id, on: false });
        assert!(matches!(ask(&bob, write(hall, "buy spam")).response, ServerResponse::MessageSent { .. }));
        assert!(matches!(ask(&owner, ServerRequest::RemoveRule { id: rules[0].id }).response, ServerResponse::Rules { rules } if rules.len() == 3));
    }

    #[test]
    fn a_forum_is_made_listed_closed_and_kept_from_who_may_not_read_it() {
        let (conn, owner) = setup();
        let (ann, bob) = (add_member(&conn, "Ann"), add_member(&conn, "Bob"));
        let state = fake_state();
        let ask = |who: &PublicKey, r: ServerRequest| handle_request(&conn, who, *who == owner, r, "", &state).unwrap();
        let no = |who: &PublicKey, r: ServerRequest| match ask(who, r).response { ServerResponse::Error { reason } => reason, other => panic!("{other:?}") };
        let new = || ServerRequest::CreateForum { name: "help".into(), category_id: None };
        assert!(no(&bob, new()).contains("CREATE_CHANNELS"));
        let made = ask(&owner, new());
        let ServerEvent::ForumChanged { channel_id: forum, on: true } = made.events[1].event else { panic!("{:?}", made.events) };
        let forums = |who: &PublicKey| match ask(who, ServerRequest::ListForums).response { ServerResponse::Forums { channels } => channels, other => panic!("{other:?}") };
        assert_eq!(forums(&bob), [forum]);
        let say = |channel_id: u64, content: &str| ServerRequest::SendMessage { channel_id, content: content.into(), reply_to: None, attachment_ids: vec![] };
        ask(&ann, say(forum, "Question\nmore"));
        let list = |who: &PublicKey| match ask(who, ServerRequest::ListPosts { channel_id: forum, newest: false, skip: 0, limit: 50, label: None }).response { ServerResponse::Posts { posts } => posts, other => panic!("{other:?}") };
        let thread = list(&bob)[0].message.thread_id.unwrap();
        assert!(matches!(ask(&bob, say(thread, "answer")).response, ServerResponse::MessageSent { .. }));

        // Who wrote the post closes it, and nobody but a moderator answers then.
        let close = |closed: bool| ServerRequest::SetPostClosed { thread_id: thread, closed };
        assert!(no(&bob, close(true)).contains("MANAGE_MESSAGES"));
        assert!(matches!(ask(&ann, close(true)).response, ServerResponse::Ok));
        assert!(list(&bob)[0].closed);
        for who in [&ann, &bob] { assert_eq!(no(who, say(thread, "more")), crate::forums::CLOSED); }
        assert!(matches!(ask(&owner, say(thread, "a last word")).response, ServerResponse::MessageSent { .. }));
        ask(&ann, close(false));
        assert!(matches!(ask(&bob, say(thread, "thanks")).response, ServerResponse::MessageSent { .. }));
        ask(&owner, close(true));
        assert_eq!(no(&ann, close(false)), "a moderator closed this post");

        // Labels, and a forum where only moderators start posts.
        use farder_protocol::server::{ForumInfo, PostLabel};
        let labels = |staff_posts| ServerRequest::ChangeForum { channel_id: forum, forum: ForumInfo { labels: vec![PostLabel { id: 0, name: "Bug".into(), staff: false }], staff_posts } };
        assert!(no(&bob, labels(true)).contains("EDIT_CHANNELS"));
        let ServerResponse::Forum { forum: set_up } = ask(&owner, labels(true)).response else { panic!() };
        let ServerResponse::Forum { forum: seen } = ask(&bob, ServerRequest::GetForum { channel_id: forum }).response else { panic!() };
        assert_eq!((set_up.labels.len(), &seen), (1, &set_up));
        let post = list(&bob)[0].message.id;
        let give = || ServerRequest::LabelPost { message_id: post, labels: vec![set_up.labels[0].id] };
        assert!(no(&bob, give()).contains("MANAGE_MESSAGES"));
        assert!(matches!(ask(&ann, give()).response, ServerResponse::Ok));
        assert_eq!(list(&bob)[0].labels, [set_up.labels[0].id]);
        let one = |who: &PublicKey| ask(who, ServerRequest::GetPost { thread_id: thread }).response;
        assert!(matches!(one(&bob), ServerResponse::Posts { posts } if posts == vec![list(&bob).remove(0)]));
        ask(&owner, close(false));
        assert_eq!(no(&bob, say(forum, "another")), crate::forums::STAFF_POSTS);
        for who in [&bob, &ann] { assert!(matches!(ask(who, say(thread, "answering is fine")).response, ServerResponse::MessageSent { .. })); }
        assert!(matches!(ask(&owner, say(forum, "news")).response, ServerResponse::MessageSent { .. }));
        assert!(matches!(ask(&bob, ServerRequest::FollowPost { thread_id: thread, on: false }).response, ServerResponse::Ok));
        assert!(!list(&bob).iter().find(|p| p.message.id == post).unwrap().following);

        // Voice channels are no forums, and an ordinary channel has no posts.
        let voice = channels::create_channel(&conn, "talk", ChannelType::Voice, None, 0).unwrap();
        assert!(no(&owner, ServerRequest::SetForum { channel_id: voice, on: true }).contains("text channel"));
        assert!(no(&bob, ServerRequest::SetForum { channel_id: forum, on: false }).contains("EDIT_CHANNELS"));

        let everyone: u64 = conn.query_row("SELECT id FROM roles WHERE name = '@everyone' AND builtin = 1", [], |r| r.get::<_, i64>(0)).unwrap() as u64;
        channels::set_channel_override(&conn, forum, everyone, 0, permissions::VIEW_CHANNEL | permissions::READ_MESSAGES | permissions::SEND_MESSAGES).unwrap();
        assert!(forums(&bob).is_empty());
        assert!(no(&bob, ServerRequest::ListPosts { channel_id: forum, newest: false, skip: 0, limit: 50, label: None }).contains("READ_MESSAGES"));
        assert_eq!(no(&ann, give()), "this post is gone");
        assert!(matches!(one(&bob), ServerResponse::Error { .. }));
        assert_eq!(no(&bob, ServerRequest::FollowPost { thread_id: thread, on: true }), "this post is gone");
        assert!(no(&bob, ServerRequest::GetForum { channel_id: forum }).contains("READ_MESSAGES"));
        assert_eq!(no(&ann, close(true)), "this post is gone");
        ask(&owner, ServerRequest::SetForum { channel_id: forum, on: false });
        assert!(no(&owner, ServerRequest::ListPosts { channel_id: forum, newest: false, skip: 0, limit: 50, label: None }).contains("not a forum"));
    }

    /// A thread under a private channel is as private as that channel: its name (the start of the message), its
    /// messages and writing in it are only for people who may read the parent. It used to have no restrictions at all.
    #[test]
    fn a_thread_is_as_private_as_the_channel_it_hangs_under() {
        let (conn, owner) = setup();
        let bob = add_member(&conn, "bob");
        let ch = channels::create_channel(&conn, "private", ChannelType::Text, None, 0).unwrap();
        let everyone: u64 = conn.query_row("SELECT id FROM roles WHERE name = '@everyone' AND builtin = 1", [], |r| r.get::<_, i64>(0)).unwrap() as u64;
        let mid = messages::insert_message(&conn, ch, &owner, "the secret plan", None).unwrap();
        let made = handle_request(&conn, &owner, true, ServerRequest::CreateThread { message_id: mid, name: None }, "", &fake_state()).unwrap();
        // Announced to the people reading the parent channel, not to the whole server.
        assert!(matches!(made.events[0].target, EventTarget::Subscribers(c) if c == ch), "{:?}", made.events[0].target);
        let thread = channels::get_thread_for_message(&conn, mid).unwrap().unwrap().id;
        messages::insert_message(&conn, thread, &owner, "step one", None).unwrap();
        // While the channel is open to everyone, so is the thread.
        assert!(permissions::has(resolve_member_perms(&conn, &bob, thread, false).unwrap(), permissions::READ_MESSAGES));

        channels::set_channel_override(&conn, ch, everyone, 0, permissions::VIEW_CHANNEL | permissions::READ_MESSAGES | permissions::SEND_MESSAGES).unwrap();
        assert!(!permissions::has(resolve_member_perms(&conn, &bob, ch, false).unwrap(), permissions::READ_MESSAGES), "the test's own setup");
        for req in [
            ServerRequest::FetchHistory { channel_id: thread, before_id: None, limit: 50 },
            ServerRequest::SendMessage { channel_id: thread, content: "hi".into(), reply_to: None, attachment_ids: vec![] },
        ] {
            let r = handle_request(&conn, &bob, false, req, "", &fake_state()).unwrap();
            assert!(matches!(r.response, ServerResponse::Error { .. }), "bob got {:?}", r.response);
        }
        // If the message it hangs under is gone, nobody can tell whose rules apply: closed, not open.
        conn.execute("UPDATE channels SET thread_parent_message_id = 999999 WHERE id = ?1", rusqlite::params![thread as i64]).unwrap();
        assert_eq!(resolve_member_perms(&conn, &bob, thread, false).unwrap(), 0);
    }

    #[test]
    fn test_handle_add_reaction() {
        let (conn, owner) = setup();
        let ch_id = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();
        let msg_id = messages::insert_message(&conn, ch_id, &owner, "react", None).unwrap();
        let result = handle_request(&conn, &owner, true, ServerRequest::AddReaction {
            message_id: msg_id, emoji: "👍".to_string(), file_id: None,
        }, "", &fake_state()).unwrap();
        match result.response { ServerResponse::Ok => {} other => panic!("expected Ok, got {:?}", other) }
        let msg = messages::get_message(&conn, msg_id, &owner).unwrap().unwrap();
        assert_eq!(msg.reactions.len(), 1);
    }

    #[test]
    fn test_handle_remove_reaction() {
        let (conn, owner) = setup();
        let ch_id = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();
        let msg_id = messages::insert_message(&conn, ch_id, &owner, "react", None).unwrap();
        crate::reactions::add_reaction(&conn, msg_id, &owner, "👍", None).unwrap();
        let result = handle_request(&conn, &owner, true, ServerRequest::RemoveReaction {
            message_id: msg_id, emoji: "👍".to_string(), file_id: None,
        }, "", &fake_state()).unwrap();
        match result.response { ServerResponse::Ok => {} other => panic!("expected Ok, got {:?}", other) }
    }

    #[test]
    fn test_handle_request_deletion() {
        let (conn, _owner_pk) = setup();
        let member = add_member(&conn, "Alice");

        let result = handle_request(&conn, &member, false, ServerRequest::RequestDeletion, "", &fake_state()).unwrap();
        match result.response {
            ServerResponse::Ok => {}
            other => panic!("expected Ok, got {:?}", other),
        }
        assert_eq!(result.events.len(), 1, "should broadcast DeletionRequested event");
        match &result.events[0].event {
            ServerEvent::DeletionRequested { public_key } => assert_eq!(public_key, &member),
            other => panic!("expected DeletionRequested event, got {:?}", other),
        }
    }

    #[test]
    fn test_handle_request_deletion_owner_rejected() {
        let (conn, owner_pk) = setup();

        let result = handle_request(&conn, &owner_pk, true, ServerRequest::RequestDeletion, "", &fake_state()).unwrap();
        match result.response {
            ServerResponse::Error { reason } => {
                assert!(reason.contains("owner"), "error should mention owner: {}", reason);
            }
            other => panic!("expected Error, got {:?}", other),
        }
    }

    #[test]
    fn test_handle_cancel_deletion() {
        let (conn, _owner_pk) = setup();
        let member = add_member(&conn, "Bob");

        // Request deletion first
        handle_request(&conn, &member, false, ServerRequest::RequestDeletion, "", &fake_state()).unwrap();

        // Cancel deletion
        let result = handle_request(&conn, &member, false, ServerRequest::CancelDeletion, "", &fake_state()).unwrap();
        match result.response {
            ServerResponse::Ok => {}
            other => panic!("expected Ok for CancelDeletion, got {:?}", other),
        }
        assert_eq!(result.events.len(), 1, "should broadcast DeletionCancelled event");
        match &result.events[0].event {
            ServerEvent::DeletionCancelled { public_key } => assert_eq!(public_key, &member),
            other => panic!("expected DeletionCancelled event, got {:?}", other),
        }
    }

    #[test]
    fn test_handle_get_deletion_status() {
        let (conn, _owner_pk) = setup();
        let member = add_member(&conn, "Carol");

        // Before requesting deletion: not pending
        let result = handle_request(&conn, &member, false, ServerRequest::GetDeletionStatus, "", &fake_state()).unwrap();
        match result.response {
            ServerResponse::DeletionStatusResp { status } => {
                assert!(!status.pending);
                assert!(status.requested_at.is_none());
                assert!(status.expires_at.is_none());
            }
            other => panic!("expected DeletionStatusResp, got {:?}", other),
        }

        // After requesting deletion: pending
        handle_request(&conn, &member, false, ServerRequest::RequestDeletion, "", &fake_state()).unwrap();
        let result = handle_request(&conn, &member, false, ServerRequest::GetDeletionStatus, "", &fake_state()).unwrap();
        match result.response {
            ServerResponse::DeletionStatusResp { status } => {
                assert!(status.pending);
                assert!(status.requested_at.is_some());
                assert!(status.expires_at.is_some());
            }
            other => panic!("expected DeletionStatusResp, got {:?}", other),
        }
    }

    // -----------------------------------------------------------------------
    // Group chats
    // -----------------------------------------------------------------------

    fn ask(conn: &Connection, who: &PublicKey, owner: bool, r: ServerRequest) -> HandleResult {
        handle_request(conn, who, owner, r, "", &fake_state()).unwrap()
    }
    fn refused(r: HandleResult) -> String {
        match r.response { ServerResponse::Error { reason } => reason, other => panic!("not refused: {other:?}") }
    }
    fn new_group(conn: &Connection, by: &PublicKey, people: &[&PublicKey]) -> u64 {
        match ask(conn, by, false, ServerRequest::CreateGroup { name: " Film ".into(), members: people.iter().map(|p| (*p).clone()).collect() }).response {
            ServerResponse::Groups { groups } => { assert_eq!(groups[0].name, "Film"); groups[0].channel.id }
            other => panic!("{other:?}"),
        }
    }
    fn groups_of(conn: &Connection, who: &PublicKey) -> Vec<farder_protocol::server::GroupEntry> {
        match ask(conn, who, false, ServerRequest::ListGroups).response { ServerResponse::Groups { groups } => groups, other => panic!("{other:?}") }
    }
    fn change(conn: &Connection, who: &PublicKey, channel_id: u64, change: farder_protocol::server::GroupChange) -> HandleResult {
        ask(conn, who, false, ServerRequest::ChangeGroup { channel_id, change })
    }

    #[test]
    fn a_line_for_a_group_is_locked_for_everybody_who_is_in_it_now() {
        let (conn, _) = setup();
        let (a, b, c) = (add_member(&conn, "A"), add_member(&conn, "B"), add_member(&conn, "C"));
        let group = new_group(&conn, &a, &[&b]);
        let sk: [u8; 32] = [7; 32];
        let locked = |people: &[&PublicKey]| farder_crypto::group_message::seal(&sk, group, &people.iter().map(|p| *p.as_bytes()).collect::<Vec<_>>(), "hi").unwrap();
        let say = |content: String| ask(&conn, &a, false, ServerRequest::SendMessage { channel_id: group, content, reply_to: None, attachment_ids: vec![] });
        let ServerResponse::MessageSent { id, .. } = say(locked(&[&a, &b])).response else { panic!("refused") };
        change(&conn, &a, group, farder_protocol::server::GroupChange::Add(c.clone()));
        // The writer's app has not heard of C yet.
        assert!(refused(say(locked(&[&a, &b]))).starts_with(crate::groups::CHANGED));
        assert!(refused(ask(&conn, &a, false, ServerRequest::EditMessage { message_id: id, new_content: locked(&[&a, &b]) })).starts_with(crate::groups::CHANGED));
        assert!(matches!(say(locked(&[&c, &a, &b])).response, ServerResponse::MessageSent { .. }));
        change(&conn, &a, group, farder_protocol::server::GroupChange::Remove(b.clone()));
        assert!(refused(say(locked(&[&a, &b, &c]))).starts_with(crate::groups::CHANGED), "B is out");
        assert!(matches!(say(locked(&[&a, &c])).response, ServerResponse::MessageSent { .. }));
    }

    #[test]
    fn a_direct_message_never_lands_in_a_group_of_the_same_two() {
        let (conn, _) = setup();
        let (a, b) = (add_member(&conn, "A"), add_member(&conn, "B"));
        let group = new_group(&conn, &a, &[&b]);
        let ServerResponse::DmOpened { channel, .. } = ask(&conn, &a, false, ServerRequest::OpenDm { target_key: b.clone() }).response else { panic!() };
        assert_ne!(channel.id, group);
        // Each list holds only its own.
        let ServerResponse::DmList { dms } = ask(&conn, &a, false, ServerRequest::ListDms).response else { panic!() };
        assert_eq!(dms.iter().map(|d| d.channel.id).collect::<Vec<_>>(), [channel.id]);
        assert_eq!(groups_of(&conn, &b).iter().map(|g| g.channel.id).collect::<Vec<_>>(), [group]);
    }

    #[test]
    fn a_group_is_only_for_its_people_not_even_for_the_owner_of_the_server() {
        let (conn, owner) = setup();
        let (a, b, c) = (add_member(&conn, "A"), add_member(&conn, "B"), add_member(&conn, "C"));
        let r = ask(&conn, &a, false, ServerRequest::CreateGroup { name: String::new(), members: vec![b.clone()] });
        let ServerResponse::Groups { groups } = &r.response else { panic!() };
        let group = groups[0].channel.id;
        // Only its people are told.
        assert_eq!(r.events.len(), 1);
        assert!(matches!(&r.events[0].target, EventTarget::Members(m) if m == &vec![a.clone(), b.clone()]));
        let say = |content: &str| ServerRequest::SendMessage { channel_id: group, content: content.into(), reply_to: None, attachment_ids: vec![] };
        assert!(matches!(ask(&conn, &b, false, say("x")).response, ServerResponse::MessageSent { .. }));
        for (who, is_owner) in [(&owner, true), (&c, false)] {
            refused(ask(&conn, who, is_owner, say("x")));
            refused(ask(&conn, who, is_owner, ServerRequest::FetchHistory { channel_id: group, before_id: None, limit: 5 }));
            assert!(!channel_visible(&conn, who, group, is_owner).unwrap());
            for ch in [farder_protocol::server::GroupChange::Name("x".into()), farder_protocol::server::GroupChange::Add(c.clone()), farder_protocol::server::GroupChange::Remove(b.clone())] {
                // The same answer as for a group that does not exist.
                assert_eq!(refused(ask(&conn, who, is_owner, ServerRequest::ChangeGroup { channel_id: group, change: ch.clone() })),
                    refused(ask(&conn, who, is_owner, ServerRequest::ChangeGroup { channel_id: 9999, change: ch })));
            }
            assert!(groups_of(&conn, who).is_empty());
        }
        assert!(channels::list_channels(&conn).unwrap().iter().all(|ch| ch.id != group));
    }

    #[test]
    fn people_come_and_go_in_a_group() {
        use farder_protocol::server::GroupChange::*;
        let (conn, _) = setup();
        let max = farder_crypto::group_message::GROUP_MAX;
        let p: Vec<PublicKey> = (0..max + 2).map(|i| add_member(&conn, &format!("P{i}"))).collect();
        let group = new_group(&conn, &p[0], &[&p[1], &p[2], &p[1], &p[0]]);
        let who = |conn: &Connection| groups_of(conn, &p[1]).pop().map(|g| (g.owner, g.members.into_iter().map(|m| m.public_key).collect::<Vec<_>>()));
        assert_eq!(who(&conn).unwrap(), (p[0].clone(), p[..3].to_vec()));
        // Anybody in it adds; only its maker takes others out.
        let r = change(&conn, &p[1], group, Add(p[3].clone()));
        assert!(matches!(&r.events[0].target, EventTarget::Members(m) if m.contains(&p[3])));
        refused(change(&conn, &p[1], group, Remove(p[2].clone())));
        let r = change(&conn, &p[0], group, Remove(p[2].clone()));
        assert!(matches!(&r.events[1], BroadcastEvent { target: EventTarget::Members(m), event: ServerEvent::GroupGone { channel_id } } if m == &vec![p[2].clone()] && *channel_id == group));
        assert!(!channel_visible(&conn, &p[2], group, false).unwrap());
        // Only so many.
        for pk in &p[4..] { if who(&conn).unwrap().1.len() < max { change(&conn, &p[1], group, Add(pk.clone())); } }
        assert_eq!(who(&conn).unwrap().1.len(), max);
        assert!(refused(change(&conn, &p[1], group, Add(p[max + 1].clone()))).contains(&format!("at most {max}")));
        for pk in &p[11..max + 1] { change(&conn, &p[0], group, Remove(pk.clone())); }
        // Its maker leaves: the one who has been in it the longest takes over. A kick or a ban from the server is leaving, too.
        change(&conn, &p[0], group, Remove(p[0].clone()));
        assert_eq!(who(&conn).unwrap().0, p[1]);
        members::remove_member(&conn, &p[3]).unwrap();
        members::ban_member(&conn, &p[4], None).unwrap();
        assert_eq!(who(&conn).unwrap().1, [&p[1..2], &p[5..11]].concat());
        // The last one out: nothing is left of it.
        for pk in p[5..11].iter().chain([&p[1]]) { change(&conn, pk, group, Remove(pk.clone())); }
        assert!(channels::get_channel(&conn, group).unwrap().is_none());
    }

    #[test]
    fn who_cannot_be_brought_into_a_group() {
        use farder_protocol::server::GroupChange::Add;
        let (conn, _) = setup();
        let (a, b, c) = (add_member(&conn, "A"), add_member(&conn, "B"), add_member(&conn, "C"));
        let stranger = Keypair::generate().public_key();
        let group = new_group(&conn, &a, &[&b]);
        members::block_user(&conn, &c, &a).unwrap();
        for pk in [&c, &stranger] {
            refused(ask(&conn, &a, false, ServerRequest::CreateGroup { name: String::new(), members: vec![pk.clone()] }));
            refused(change(&conn, &a, group, Add(pk.clone())));
        }
        refused(ask(&conn, &a, false, ServerRequest::CreateGroup { name: String::new(), members: vec![a.clone()] }));
        refused(ask(&conn, &a, false, ServerRequest::CreateGroup { name: "x".repeat(61), members: vec![b.clone()] }));
        members::set_timeout(&conn, &a, current_unix_ms() + 60_000, None).unwrap();
        refused(change(&conn, &a, group, farder_protocol::server::GroupChange::Name("x".into())));
        assert!(matches!(change(&conn, &a, group, farder_protocol::server::GroupChange::Remove(a.clone())).response, ServerResponse::Ok), "leaving is always possible");
    }

    // -----------------------------------------------------------------------
    // DM handler tests
    // -----------------------------------------------------------------------

    #[test]
    fn a_private_conversation_is_only_for_its_two_people() {
        let (conn, owner) = setup();
        let (a, b, c) = (add_member(&conn, "A"), add_member(&conn, "B"), add_member(&conn, "C"));
        let ask = |who: &PublicKey, r: ServerRequest| handle_request(&conn, who, *who == owner, r, "", &fake_state()).unwrap().response;
        let ServerResponse::DmOpened { channel, .. } = ask(&a, ServerRequest::OpenDm { target_key: b.clone() }) else { panic!() };
        let ch = channel.id;
        let ServerResponse::MessageSent { id, .. } = ask(&a, ServerRequest::SendMessage { channel_id: ch, content: "hush".into(), reply_to: None, attachment_ids: vec![] }) else { panic!() };
        for who in [&c, &owner] {
            for r in [
                ServerRequest::FetchHistory { channel_id: ch, before_id: None, limit: 50 },
                ServerRequest::Search { query: "hush".into(), channel_id: Some(ch), limit: 50 },
                ServerRequest::Typing { channel_id: ch },
                ServerRequest::AddReaction { message_id: id, emoji: "x".into(), file_id: None },
                ServerRequest::PinMessage { message_id: id },
                ServerRequest::DeleteMessage { message_id: id },
            ] {
                let said = format!("{r:?}");
                assert!(matches!(ask(who, r), ServerResponse::Error { .. }), "{said}");
            }
            let ServerResponse::SearchResults { messages } = ask(who, ServerRequest::Search { query: "hush".into(), channel_id: None, limit: 50 }) else { panic!() };
            assert!(messages.is_empty());
            // What is attached to it is guarded by the same.
            assert_eq!(resolve_member_perms_pub(&conn, who, ch, *who == owner).unwrap(), 0);
        }
        for who in [&a, &b] {
            let ServerResponse::History { messages } = ask(who, ServerRequest::FetchHistory { channel_id: ch, before_id: None, limit: 50 }) else { panic!() };
            assert_eq!(messages.len(), 1);
        }
    }

    #[test]
    fn test_handle_open_dm() {
        let (conn, owner_pk) = setup();
        let alice = add_member(&conn, "Alice");

        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::OpenDm { target_key: alice.clone() },
            "",
            &fake_state(),
        )
        .unwrap();

        match result.response {
            ServerResponse::DmOpened { channel, participant } => {
                assert_eq!(channel.channel_type, ChannelType::Dm);
                assert_eq!(participant.public_key, alice);
            }
            other => panic!("expected DmOpened, got {:?}", other),
        }
        // DmCreated event should be emitted.
        assert_eq!(result.events.len(), 1);
        match &result.events[0].event {
            // The other person is told, and sees the OPENER as their participant.
            ServerEvent::DmCreated { participant, .. } => assert_eq!(participant.public_key, owner_pk),
            other => panic!("expected DmCreated event, got {:?}", other),
        }
        // Only the other person hears about it, not the whole server.
        match &result.events[0].target {
            EventTarget::Members(keys) => assert_eq!(keys, &vec![alice.clone()]),
            _ => panic!("a new DM must be announced only to the person it was opened with"),
        }
    }

    #[test]
    fn test_handle_open_dm_idempotent() {
        let (conn, owner_pk) = setup();
        let alice = add_member(&conn, "Alice");

        let r1 = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::OpenDm { target_key: alice.clone() },
            "",
            &fake_state(),
        )
        .unwrap();
        let r2 = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::OpenDm { target_key: alice.clone() },
            "",
            &fake_state(),
        )
        .unwrap();

        let ch1 = match r1.response {
            ServerResponse::DmOpened { channel, .. } => channel.id,
            other => panic!("expected DmOpened, got {:?}", other),
        };
        let ch2 = match r2.response {
            ServerResponse::DmOpened { channel, .. } => channel.id,
            other => panic!("expected DmOpened, got {:?}", other),
        };
        assert_eq!(ch1, ch2, "should return the same channel");
        // Second open should not emit DmCreated.
        assert!(r2.events.is_empty(), "no events on second open");
    }

    #[test]
    fn test_handle_list_dms() {
        let (conn, owner_pk) = setup();
        let alice = add_member(&conn, "Alice");
        let bob = add_member(&conn, "Bob");

        // Open two DMs.
        handle_request(&conn, &owner_pk, true, ServerRequest::OpenDm { target_key: alice }, "", &fake_state()).unwrap();
        handle_request(&conn, &owner_pk, true, ServerRequest::OpenDm { target_key: bob }, "", &fake_state()).unwrap();

        let result = handle_request(&conn, &owner_pk, true, ServerRequest::ListDms, "", &fake_state()).unwrap();
        match result.response {
            ServerResponse::DmList { dms } => {
                assert_eq!(dms.len(), 2);
            }
            other => panic!("expected DmList, got {:?}", other),
        }
    }

    #[test]
    /// The request answers for the CALLER, and only the caller. There is no
    /// field to point it at anyone else — that is the whole design — so this
    /// pins that two members asking the same question get their own answers.
    /// A report is a pointer plus a reason; the evidence is the reporter's
    /// choice. Both shapes must work, because in an encrypted channel the
    /// no-evidence report is the one that keeps the plaintext off the server.
    #[test]
    fn a_report_reaches_moderators_and_keeps_the_reporters_choice_about_evidence() {
        let (conn, owner_pk) = setup();
        let alice = add_member(&conn, "Alice");
        let ch = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();
        let mid = messages::insert_message(&conn, ch, &alice, "something reportable", None).unwrap();

        // With evidence attached.
        let r = handle_request(&conn, &owner_pk, true, ServerRequest::ReportMessage {
            channel_id: ch, message_id: mid, event_hash: None,
            reason: "spam".into(), evidence: Some("the exact words".into()),
        }, "", &fake_state()).unwrap();
        // Moderators are told, and nobody else is.
        let ev = r.events.iter().find(|e| matches!(e.event, ServerEvent::ReportCreated { .. }))
            .expect("moderators are notified");
        assert!(matches!(ev.target, EventTarget::PermissionHolders(p) if p == permissions::MANAGE_MESSAGES));

        // Without: "act on my word" keeps the plaintext off the server entirely.
        handle_request(&conn, &owner_pk, true, ServerRequest::ReportMessage {
            channel_id: ch, message_id: mid, event_hash: Some("ab".repeat(32)),
            reason: "again".into(), evidence: None,
        }, "", &fake_state()).unwrap();

        let listed = match handle_request(&conn, &owner_pk, true,
            ServerRequest::ListReports { before_id: None, limit: 50 }, "", &fake_state()).unwrap().response {
            ServerResponse::ReportList { reports } => reports,
            other => panic!("expected ReportList, got {other:?}"),
        };
        assert_eq!(listed.len(), 2, "newest first");
        assert_eq!(listed[0].evidence, None, "the reporter declined to attach a copy");
        assert_eq!(listed[1].evidence.as_deref(), Some("the exact words"));
        // The author is resolved at read time, so a moderator sees who it is now.
        assert_eq!(listed[0].author.as_ref(), Some(&alice));
        assert_eq!(listed[0].author_name.as_deref(), Some("Alice"));
        assert!(listed[0].outcome.is_none(), "open until someone handles it");

        // Resolving KEEPS the row: "looked, did nothing" has to be showable.
        handle_request(&conn, &owner_pk, true,
            ServerRequest::ResolveReport { id: listed[0].id, outcome: "no action".into() },
            "", &fake_state()).unwrap();
        let after = match handle_request(&conn, &owner_pk, true,
            ServerRequest::ListReports { before_id: None, limit: 50 }, "", &fake_state()).unwrap().response {
            ServerResponse::ReportList { reports } => reports,
            other => panic!("expected ReportList, got {other:?}"),
        };
        assert_eq!(after.len(), 2, "resolving is not deleting");
        assert_eq!(after[0].outcome.as_deref(), Some("no action"));
        assert_eq!(after[0].resolved_by.as_ref(), Some(&owner_pk));
    }

    /// Hidden is gone for everybody: every way to read, answer or fetch it says no. A moderator can bring it back as it was.
    #[test]
    fn a_hidden_message_is_nowhere_until_it_is_shown_again() {
        let (conn, owner) = setup();
        let (alice, bob, state) = (add_member(&conn, "Alice"), add_member(&conn, "Bob"), fake_state());
        let ch = make_channel(&conn);
        let ask = |who: &PublicKey, r| handle_request(&conn, who, *who == owner, r, "", &state).unwrap();
        let no = |r: &HandleResult| matches!(r.response, ServerResponse::Error { .. });
        let keep = messages::insert_message(&conn, ch, &alice, "stays", None).unwrap();
        let id = messages::insert_message(&conn, ch, &alice, "needle in the hay", None).unwrap();
        let last = messages::insert_message(&conn, ch, &alice, "last", None).unwrap();
        conn.execute("INSERT INTO files (hash, size, mime_type, original_name, uploaded_by, uploaded_at) VALUES ('ab', 3, 'image/png', 'a.png', ?1, 1)", [alice.as_bytes().as_slice()]).unwrap();
        let file = conn.last_insert_rowid() as u64;
        crate::attachments::create_message_attachment(&conn, id, file, 0, "a.png", None, None, None).unwrap();
        let hide = |hidden| ServerRequest::SetMessageHidden { message_id: id, hidden };
        let seen = |who: &PublicKey| -> Vec<u64> {
            let ServerResponse::History { messages } = ask(who, ServerRequest::FetchHistory { channel_id: ch, before_id: None, limit: 50 }).response else { panic!() };
            let v2 = messages::fetch_history_v2(&conn, ch, None, 50, who).unwrap();
            assert_eq!(messages.iter().map(|m| m.id).collect::<Vec<_>>(), v2.iter().map(|m| m.base.id).collect::<Vec<_>>());
            messages.iter().map(|m| m.id).collect()
        };
        let found = |who: &PublicKey| { let ServerResponse::SearchResults { messages } = ask(who, ServerRequest::Search { query: "needle".into(), channel_id: None, limit: 9 }).response else { panic!() }; messages.len() };
        let all = vec![last, id, keep];
        assert!(seen(&bob) == all && found(&bob) == 1 && crate::attachments::can_open(&conn, &bob, file).unwrap());
        assert!(no(&ask(&bob, hide(true))), "Bob is no moderator");

        let r = ask(&owner, hide(true));
        assert!(matches!(r.events[0].event, ServerEvent::MessageDeleted { message_id, .. } if message_id == id));
        for who in [&owner, &alice, &bob] {
            assert!(seen(who) == [last, keep] && found(who) == 0 && !crate::attachments::can_open(&conn, who, file).unwrap());
            for r in [ServerRequest::AddReaction { message_id: id, emoji: "x".into(), file_id: None }, ServerRequest::PinMessage { message_id: id }, ServerRequest::EditMessage { message_id: id, new_content: "x".into() }] {
                assert!(handle_request(&conn, who, *who == owner, r, "", &state).map_or(true, |r| no(&r)));
            }
        }
        assert!(no(&ask(&alice, hide(false))), "not hers to bring back");
        assert!(no(&ask(&bob, ServerRequest::ListHiddenMessages)));
        let hidden = || { let ServerResponse::HiddenMessages { messages } = ask(&owner, ServerRequest::ListHiddenMessages).response else { panic!() }; messages };
        let h = hidden();
        assert!(h.len() == 1 && h[0].message.content == "needle in the hay" && h[0].hidden_by == owner && h[0].message.attachments.len() == 1);
        let r = ask(&owner, hide(false));
        assert!(matches!(&r.events[0].event, ServerEvent::MessageRestored { message } if message.id == id && message.attachments.len() == 1));
        assert!(seen(&bob) == all && found(&bob) == 1 && hidden().is_empty());

        // Her own delete, undone. While it is out of sight it is nobody else's to see or bring back.
        assert!(!no(&ask(&alice, hide(true))) && seen(&owner) == [last, keep] && hidden().is_empty() && no(&ask(&owner, hide(false))));
        assert!(!no(&ask(&alice, hide(false))) && seen(&bob) == all);
        assert!(!no(&ask(&alice, hide(true))) && !no(&ask(&alice, ServerRequest::DeleteMessage { message_id: id })));
        assert!(messages::get_even_hidden(&conn, id).unwrap().is_none(), "gone for good");
        let actions: Vec<_> = audit::list(&conn, None, 20).unwrap().into_iter().map(|e| e.action).collect();
        assert_eq!(actions, ["message_restored", "message_hidden"], "her own are nobody's business");
    }

    #[test]
    fn whoever_reported_something_gets_an_answer() {
        let (conn, owner) = setup();
        let alice = add_member(&conn, "Alice");
        let ch = make_channel(&conn);
        let r = reports::create(&conn, &alice, ch, 1, None, "rude", None).unwrap();
        assert!(reports::answer(&conn, r.id).unwrap().is_none());
        reports::resolve(&conn, r.id, "no action", &owner).unwrap();
        let (who, text) = reports::answer(&conn, r.id).unwrap().unwrap();
        assert!(who == alice && text.contains("leave it as it is") && !text.contains("rude"), "{text}");
    }

    /// Reading the queue is a moderator power; filing a report is not.
    #[test]
    fn the_report_queue_is_moderators_only() {
        let (conn, owner_pk) = setup();
        let alice = add_member(&conn, "Alice");
        let ch = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();
        let mid = messages::insert_message(&conn, ch, &owner_pk, "hello", None).unwrap();

        // Alice can report.
        let filed = handle_request(&conn, &alice, false, ServerRequest::ReportMessage {
            channel_id: ch, message_id: mid, event_hash: None,
            reason: "rude".into(), evidence: None,
        }, "", &fake_state()).unwrap();
        assert!(matches!(filed.response, ServerResponse::Ok));

        // Alice cannot read the queue or close anything in it.
        for req in [
            ServerRequest::ListReports { before_id: None, limit: 10 },
            ServerRequest::ResolveReport { id: 1, outcome: "nope".into() },
        ] {
            match handle_request(&conn, &alice, false, req, "", &fake_state()).unwrap().response {
                ServerResponse::Error { .. } => {}
                other => panic!("a non-moderator must be refused, got {other:?}"),
            }
        }
    }

    #[test]
    fn list_blocked_answers_only_for_the_caller() {
        let (conn, owner_pk) = setup();
        let alice = add_member(&conn, "Alice");

        handle_request(&conn, &owner_pk, true, ServerRequest::BlockUser { target_key: alice.clone() }, "", &fake_state()).unwrap();

        let mine = handle_request(&conn, &owner_pk, true, ServerRequest::ListBlocked, "", &fake_state()).unwrap();
        match mine.response {
            ServerResponse::BlockedList { blocked } => {
                assert_eq!(blocked.len(), 1);
                assert_eq!(blocked[0].public_key, alice);
                assert_eq!(blocked[0].display_name.as_deref(), Some("Alice"));
            }
            other => panic!("expected BlockedList, got {other:?}"),
        }

        // Alice asks the same question and learns nothing about being blocked.
        let theirs = handle_request(&conn, &alice, false, ServerRequest::ListBlocked, "", &fake_state()).unwrap();
        match theirs.response {
            ServerResponse::BlockedList { blocked } => assert!(blocked.is_empty()),
            other => panic!("expected BlockedList, got {other:?}"),
        }

        // And unblocking empties it.
        handle_request(&conn, &owner_pk, true, ServerRequest::UnblockUser { target_key: alice }, "", &fake_state()).unwrap();
        match handle_request(&conn, &owner_pk, true, ServerRequest::ListBlocked, "", &fake_state()).unwrap().response {
            ServerResponse::BlockedList { blocked } => assert!(blocked.is_empty()),
            other => panic!("expected BlockedList, got {other:?}"),
        }
    }

    #[test]
    fn test_handle_block_prevents_dm() {
        let (conn, owner_pk) = setup();
        let alice = add_member(&conn, "Alice");

        // First open the DM channel.
        let open_result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::OpenDm { target_key: alice.clone() },
            "",
            &fake_state(),
        )
        .unwrap();
        let dm_channel_id = match open_result.response {
            ServerResponse::DmOpened { channel, .. } => channel.id,
            other => panic!("expected DmOpened, got {:?}", other),
        };

        // Block alice.
        handle_request(&conn, &owner_pk, true, ServerRequest::BlockUser { target_key: alice.clone() }, "", &fake_state()).unwrap();

        // Sending a message in that DM should now fail.
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::SendMessage {
                channel_id: dm_channel_id,
                content: "hello".to_string(),
                reply_to: None,
                attachment_ids: vec![],
            },
            "",
            &fake_state(),
        )
        .unwrap();
        match result.response {
            ServerResponse::Error { reason } => {
                assert!(reason.contains("blocked"), "expected blocked error, got: {}", reason);
            }
            other => panic!("expected Error, got {:?}", other),
        }
    }

    #[test]
    fn test_send_message_in_dm() {
        let (conn, owner_pk) = setup();
        let alice = add_member(&conn, "Alice");

        // Open DM.
        let open_result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::OpenDm { target_key: alice.clone() },
            "",
            &fake_state(),
        )
        .unwrap();
        let dm_channel_id = match open_result.response {
            ServerResponse::DmOpened { channel, .. } => channel.id,
            other => panic!("expected DmOpened, got {:?}", other),
        };

        // Owner sends a message — should succeed without permission checks.
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::SendMessage {
                channel_id: dm_channel_id,
                content: "Hey Alice!".to_string(),
                reply_to: None,
                attachment_ids: vec![],
            },
            "",
            &fake_state(),
        )
        .unwrap();
        match result.response {
            ServerResponse::MessageSent { id, .. } => {
                assert!(id > 0);
            }
            other => panic!("expected MessageSent, got {:?}", other),
        }

        // Non-participant should not be able to send.
        let bob = add_member(&conn, "Bob");
        let result2 = handle_request(
            &conn,
            &bob,
            false,
            ServerRequest::SendMessage {
                channel_id: dm_channel_id,
                content: "Sneaky Bob".to_string(),
                reply_to: None,
                attachment_ids: vec![],
            },
            "",
            &fake_state(),
        )
        .unwrap();
        match result2.response {
            ServerResponse::Error { reason } => {
                assert!(reason.contains("participant"), "expected participant error, got: {}", reason);
            }
            other => panic!("expected Error, got {:?}", other),
        }
    }

    #[test]
    fn unban_member_clears_ban_and_emits_event() {
        let (conn, owner_pk) = setup();
        let victim = add_member(&conn, "Victim");

        // Ban the victim first.
        let _ = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::BanMember {
                member_key: victim.clone(),
                reason: Some("test".to_string()),
            },
            "",
            &fake_state(),
        )
        .unwrap();

        // Now unban.
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::UnbanMember { member_key: victim.clone() },
            "",
            &fake_state(),
        )
        .unwrap();

        assert!(matches!(result.response, ServerResponse::Ok));
        // Expect MemberUnbanned plus an AuditEventCreated row.
        assert!(
            result
                .events
                .iter()
                .any(|e| matches!(e.event, ServerEvent::MemberUnbanned { .. })),
            "missing MemberUnbanned event"
        );
        assert!(crate::members::list_banned(&conn).unwrap().is_empty());
    }

    #[test]
    fn test_timeout_member_requires_perm() {
        let (conn, _owner_pk) = setup();
        let actor_pk = add_member(&conn, "Actor");
        let target_pk = add_member(&conn, "Target");
        let result = handle_request(
            &conn,
            &actor_pk,
            false,
            ServerRequest::TimeoutMember {
                member_key: target_pk.clone(),
                until_ms: current_unix_ms() + 60_000,
                reason: None,
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        match result.response {
            ServerResponse::Error { reason } => {
                assert!(reason.contains("TIMEOUT_MEMBERS"), "got: {reason}")
            }
            other => panic!("expected error, got {other:?}"),
        }
    }

    #[test]
    fn test_timeout_member_rejects_invalid_duration() {
        let (conn, owner_pk) = setup();
        let target_pk = add_member(&conn, "Target");
        let now = current_unix_ms();

        // until_ms in the past.
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::TimeoutMember {
                member_key: target_pk.clone(),
                until_ms: now.saturating_sub(1000),
                reason: None,
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(
            matches!(&result.response, ServerResponse::Error { reason } if reason.contains("out of range")),
            "got: {:?}",
            result.response
        );

        // until_ms > now + 28d.
        let too_far = now + 29 * 24 * 60 * 60 * 1000;
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::TimeoutMember {
                member_key: target_pk.clone(),
                until_ms: too_far,
                reason: None,
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(
            matches!(&result.response, ServerResponse::Error { reason } if reason.contains("out of range"))
        );
    }

    #[test]
    fn test_timeout_member_happy_path() {
        let (conn, owner_pk) = setup();
        let target_pk = add_member(&conn, "Target");
        let until = current_unix_ms() + 60_000;

        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::TimeoutMember {
                member_key: target_pk.clone(),
                until_ms: until,
                reason: Some("warning".into()),
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        // Expect MemberTimeoutChanged plus an AuditEventCreated row.
        let timeout_evt = result
            .events
            .iter()
            .find(|e| matches!(e.event, ServerEvent::MemberTimeoutChanged { .. }))
            .expect("missing MemberTimeoutChanged event");
        match &timeout_evt.event {
            ServerEvent::MemberTimeoutChanged {
                until_ms: Some(u),
                reason: Some(r),
                ..
            } => {
                assert_eq!(*u, until);
                assert_eq!(r, "warning");
            }
            other => panic!("expected MemberTimeoutChanged, got {other:?}"),
        }
    }

    #[test]
    fn test_remove_timeout_clears() {
        let (conn, owner_pk) = setup();
        let target_pk = add_member(&conn, "Target");
        members::set_timeout(&conn, &target_pk, current_unix_ms() + 60_000, Some("oops")).unwrap();

        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::RemoveTimeout {
                member_key: target_pk.clone(),
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_eq!(
            members::is_timed_out(&conn, &target_pk, current_unix_ms()).unwrap(),
            None
        );
    }

    // -----------------------------------------------------------------------
    // Audit event emission tests (Task 7 / P2.7)
    // -----------------------------------------------------------------------

    use crate::audit;

    fn assert_has_audit_event(events: &[BroadcastEvent]) {
        let has = events
            .iter()
            .any(|e| matches!(e.event, ServerEvent::AuditEventCreated { .. }));
        assert!(has, "missing AuditEventCreated event in events vec");
    }

    #[test]
    fn test_kick_emits_audit_event() {
        let (conn, owner_pk) = setup();
        let target_pk = add_member(&conn, "Target");
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::KickMember { member_key: target_pk.clone() },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_has_audit_event(&result.events);
        let events = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "kick");
    }

    #[test]
    fn test_ban_emits_audit_event() {
        let (conn, owner_pk) = setup();
        let target_pk = add_member(&conn, "Target");
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::BanMember {
                member_key: target_pk.clone(),
                reason: Some("spam".into()),
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_has_audit_event(&result.events);
        let events = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "ban");
        assert_eq!(events[0].metadata["reason"], "spam");
    }

    #[test]
    fn test_kick_emits_you_were_kicked_to_target() {
        let (conn, owner_pk) = setup();
        let target_pk = add_member(&conn, "Target");
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::KickMember { member_key: target_pk.clone() },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        let has_targeted_kick = result.events.iter().any(|e| {
            matches!(e.event, ServerEvent::YouWereKicked)
                && matches!(&e.target, EventTarget::Members(pks) if pks.contains(&target_pk))
        });
        assert!(has_targeted_kick, "expected YouWereKicked targeted at the kicked member");
    }

    #[test]
    fn test_ban_emits_you_were_banned_to_target() {
        let (conn, owner_pk) = setup();
        let target_pk = add_member(&conn, "Target");
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::BanMember {
                member_key: target_pk.clone(),
                reason: Some("spam".into()),
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        let has_targeted_ban = result.events.iter().any(|e| {
            matches!(&e.event, ServerEvent::YouWereBanned { reason: Some(r) } if r == "spam")
                && matches!(&e.target, EventTarget::Members(pks) if pks.contains(&target_pk))
        });
        assert!(has_targeted_ban, "expected YouWereBanned targeted at banned member");
    }

    #[test]
    fn test_unban_emits_audit_event() {
        let (conn, owner_pk) = setup();
        let target_pk = add_member(&conn, "Target");
        members::ban_member(&conn, &target_pk, Some("test")).unwrap();
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::UnbanMember { member_key: target_pk.clone() },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_has_audit_event(&result.events);
        let events = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "unban");
    }

    #[test]
    fn test_timeout_emits_audit_event() {
        let (conn, owner_pk) = setup();
        let target_pk = add_member(&conn, "Target");
        let until = current_unix_ms() + 60_000;
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::TimeoutMember {
                member_key: target_pk.clone(),
                until_ms: until,
                reason: Some("warning".into()),
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_has_audit_event(&result.events);
        let events = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "timeout");
        assert_eq!(events[0].metadata["until_ms"], until);
        assert_eq!(events[0].metadata["reason"], "warning");
    }

    #[test]
    fn test_untimeout_emits_audit_event() {
        let (conn, owner_pk) = setup();
        let target_pk = add_member(&conn, "Target");
        members::set_timeout(&conn, &target_pk, current_unix_ms() + 60_000, None).unwrap();
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::RemoveTimeout { member_key: target_pk.clone() },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_has_audit_event(&result.events);
        let events = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "untimeout");
    }

    #[test]
    fn test_assign_role_emits_audit_event() {
        let (conn, owner_pk) = setup();
        let target_pk = add_member(&conn, "Target");
        let role_id = members::create_role(
            &conn,
            "Helper",
            permissions::DEFAULT_EVERYONE,
            None,
            1,
            false,
            false,
        )
        .unwrap();
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::AssignRole {
                member_key: target_pk.clone(),
                role_id,
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_has_audit_event(&result.events);
        let events = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "role_assigned");
        assert_eq!(events[0].metadata["role_id"], role_id);
        assert_eq!(events[0].metadata["role_name"], "Helper");
    }

    #[test]
    fn test_remove_role_emits_audit_event() {
        let (conn, owner_pk) = setup();
        let target_pk = add_member(&conn, "Target");
        let role_id = members::create_role(
            &conn,
            "Helper",
            permissions::DEFAULT_EVERYONE,
            None,
            1,
            false,
            false,
        )
        .unwrap();
        members::assign_role(&conn, &target_pk, role_id).unwrap();
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::RemoveRole {
                member_key: target_pk.clone(),
                role_id,
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_has_audit_event(&result.events);
        let events = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "role_removed");
        assert_eq!(events[0].metadata["role_id"], role_id);
        assert_eq!(events[0].metadata["role_name"], "Helper");
    }

    #[test]
    fn test_create_channel_emits_audit_event() {
        let (conn, owner_pk) = setup();
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::CreateChannel {
                name: "audit-test".into(),
                channel_type: ChannelType::Text,
                category_id: None,
                position: Some(0),
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_has_audit_event(&result.events);
        let events = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "channel_created");
        assert_eq!(events[0].metadata["channel_name"], "audit-test");
    }

    #[test]
    fn test_delete_channel_emits_audit_event() {
        let (conn, owner_pk) = setup();
        let channel_id = channels::create_channel(&conn, "doomed", ChannelType::Text, None, 0).unwrap();
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::DeleteChannel { channel_id },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_has_audit_event(&result.events);
        let events = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "channel_deleted");
        assert_eq!(events[0].metadata["channel_id"], channel_id);
        assert_eq!(events[0].metadata["channel_name"], "doomed");
    }

    #[test]
    fn test_update_channel_rename_emits_audit_event() {
        let (conn, owner_pk) = setup();
        let channel_id = channels::create_channel(&conn, "old-name", ChannelType::Text, None, 0).unwrap();
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::UpdateChannel {
                channel_id,
                name: Some("new-name".into()),
                topic: None,
                nsfw: None,
                slow_mode_secs: None,
                retention_secs: None,
                category_id: None,
                position: None,
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_has_audit_event(&result.events);
        let events = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "channel_renamed");
        assert_eq!(events[0].metadata["old_name"], "old-name");
        assert_eq!(events[0].metadata["new_name"], "new-name");

        // Updating without changing name should NOT emit a new audit row.
        let _ = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::UpdateChannel {
                channel_id,
                name: Some("new-name".into()),
                topic: Some("topic only".into()),
                nsfw: None,
                slow_mode_secs: None,
                retention_secs: None,
                category_id: None,
                position: None,
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        let events_after = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events_after.len(), 1, "no-op rename must not emit audit");
    }

    #[test]
    fn a_thread_is_not_named_after_a_spoiler() {
        assert_eq!(without_spoilers("he ||dies|| and ||she|| lives"), "he (spoiler) and (spoiler) lives");
        assert_eq!(without_spoilers("a || b"), "a || b");
        assert_eq!(without_spoilers("||x|| a || b"), "(spoiler) a || b");
        assert_eq!(without_spoilers("plain"), "plain");
    }

    #[test]
    fn a_copied_role_has_everything_of_the_first_and_only_those_above_it_may_copy() {
        let (conn, owner) = setup();
        let ch = make_channel(&conn);
        let role = members::create_role(&conn, "Mod", permissions::MANAGE_ROLES | permissions::MANAGE_MESSAGES, Some("#00ff00"), 3, false, true).unwrap();
        channels::set_channel_override(&conn, ch, role, 0, permissions::SEND_MESSAGES).unwrap();
        let of_the_role = add_member(&conn, "Mod");
        members::assign_role(&conn, &of_the_role, role).unwrap();
        let ask = |who: &PublicKey, owner| handle_request(&conn, who, owner, ServerRequest::CopyRole { role_id: role }, "", &fake_state()).unwrap();
        assert!(matches!(ask(&of_the_role, false).response, ServerResponse::Error { .. }));
        let r = ask(&owner, true);
        assert_has_audit_event(&r.events);
        let ServerEvent::RoleCreated { role: copy } = &r.events[0].event else { panic!() };
        let first = members::get_role(&conn, role).unwrap().unwrap();
        assert_eq!((copy.name.as_str(), copy.permissions, &copy.color, copy.position, copy.hoist), ("Mod (copy)", first.permissions, &first.color, 3, true));
        let set = channels::get_channel_overrides(&conn, ch).unwrap();
        assert!(set.iter().any(|o| o.role_id == copy.id && o.deny == permissions::SEND_MESSAGES && o.allow == 0));
    }

    #[test]
    fn test_create_role_emits_audit_event() {
        let (conn, owner_pk) = setup();
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::CreateRole {
                name: "AuditRole".into(),
                permissions: permissions::MANAGE_MESSAGES,
                color: None,
                position: Some(1),
                hoist: None,
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_has_audit_event(&result.events);
        let events = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "role_created");
        assert_eq!(events[0].metadata["role_name"], "AuditRole");
        assert_eq!(
            events[0].metadata["permissions"],
            permissions::MANAGE_MESSAGES.to_string()
        );
    }

    #[test]
    fn test_delete_role_emits_audit_event() {
        let (conn, owner_pk) = setup();
        let role_id = members::create_role(&conn, "Doomed", 0, None, 1, false, false).unwrap();
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::DeleteRole { role_id },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_has_audit_event(&result.events);
        let events = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "role_deleted");
        assert_eq!(events[0].metadata["role_id"], role_id);
        assert_eq!(events[0].metadata["role_name"], "Doomed");
    }

    #[test]
    fn test_update_role_perms_changed_emits_audit_event() {
        let (conn, owner_pk) = setup();
        let role_id = members::create_role(&conn, "Changeling", 0, None, 1, false, false).unwrap();
        let new_perms = permissions::MANAGE_MESSAGES | permissions::KICK_MEMBERS;
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::UpdateRole {
                role_id,
                name: None,
                permissions: Some(new_perms),
                color: None,
                position: None,
                hoist: None,
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_has_audit_event(&result.events);
        let events = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "role_perms_changed");
        assert_eq!(events[0].metadata["old_permissions"], "0");
        assert_eq!(events[0].metadata["new_permissions"], new_perms.to_string());

        // Calling UpdateRole with same permissions value should NOT emit another row.
        let _ = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::UpdateRole {
                role_id,
                name: None,
                permissions: Some(new_perms),
                color: None,
                position: None,
                hoist: None,
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        let events_after = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events_after.len(), 1, "no-op perms update must not emit audit");
    }

    #[test]
    fn test_set_channel_override_emits_audit_event() {
        let (conn, owner_pk) = setup();
        let channel_id = make_channel(&conn);
        let role_id = members::create_role(&conn, "OverrideRole", 0, None, 1, false, false).unwrap();
        let allow = permissions::SEND_MESSAGES;
        let deny = permissions::MANAGE_MESSAGES;
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::SetChannelOverride {
                channel_id,
                role_id,
                allow,
                deny,
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_has_audit_event(&result.events);
        let events = audit::list(&conn, None, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "channel_overrides_changed");
        assert_eq!(events[0].metadata["channel_id"], channel_id);
        assert_eq!(events[0].metadata["role_id"], role_id);
        assert_eq!(events[0].metadata["allow"], allow.to_string());
        assert_eq!(events[0].metadata["deny"], deny.to_string());
    }

    // -----------------------------------------------------------------------
    // ListAuditEvents handler tests (Task 8 / P2.8)
    // -----------------------------------------------------------------------

    #[test]
    fn test_list_audit_events_requires_manage_server() {
        let (conn, _owner_pk) = setup();
        let actor_pk = add_member(&conn, "Actor");
        let result = handle_request(
            &conn,
            &actor_pk,
            false,
            ServerRequest::ListAuditEvents {
                before_id: None,
                limit: 10,
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        match result.response {
            ServerResponse::Error { reason } => {
                assert!(reason.contains("MANAGE_SERVER"), "got: {reason}")
            }
            other => panic!("expected error, got {other:?}"),
        }
    }

    #[test]
    fn test_list_audit_events_returns_paginated() {
        let (conn, owner_pk) = setup();
        for _ in 0..3 {
            audit::insert(&conn, &owner_pk, None, "test", serde_json::json!({})).unwrap();
        }
        let result = handle_request(
            &conn,
            &owner_pk,
            true,
            ServerRequest::ListAuditEvents {
                before_id: None,
                limit: 2,
            },
            "/tmp",
            &fake_state(),
        )
        .unwrap();
        match result.response {
            ServerResponse::AuditEventsList { events } => {
                assert_eq!(events.len(), 2);
            }
            other => panic!("expected AuditEventsList, got {other:?}"),
        }
    }

    // -----------------------------------------------------------------------
    // Activity log
    // -----------------------------------------------------------------------

    #[test]
    fn joining_and_leaving_a_voice_channel_is_recorded() {
        let (conn, owner) = setup();
        let state = fake_state();
        let vc = channels::create_channel(&conn, "General VC", ChannelType::Voice, None, 0).unwrap();

        handle_request(&conn, &owner, true, ServerRequest::JoinChannelMedia { channel_id: vc }, "", &state).unwrap();
        handle_request(&conn, &owner, true, ServerRequest::LeaveChannelMedia { channel_id: vc }, "", &state).unwrap();

        let rows = audit::list_activity(&conn, None, 10).unwrap();
        let actions: Vec<&str> = rows.iter().map(|r| r.action.as_str()).collect();
        assert_eq!(actions, vec!["voice_left", "voice_joined"], "newest first");
        assert_eq!(rows[0].metadata["channel_name"], "General VC");
        assert_eq!(rows[0].metadata["channel_id"], vc);
    }

    #[test]
    fn moving_between_voice_channels_records_the_leave_too() {
        // `JoinChannelMedia` silently leaves whatever you were in. If only the
        // join is recorded, the log shows one member present in three channels
        // at once, which reads as three people.
        let (conn, owner) = setup();
        let state = fake_state();
        let a = channels::create_channel(&conn, "Alpha", ChannelType::Voice, None, 0).unwrap();
        let b = channels::create_channel(&conn, "Bravo", ChannelType::Voice, None, 1).unwrap();

        handle_request(&conn, &owner, true, ServerRequest::JoinChannelMedia { channel_id: a }, "", &state).unwrap();
        handle_request(&conn, &owner, true, ServerRequest::JoinChannelMedia { channel_id: b }, "", &state).unwrap();

        let rows = audit::list_activity(&conn, None, 10).unwrap();
        let actions: Vec<&str> = rows.iter().map(|r| r.action.as_str()).collect();
        assert_eq!(actions, vec!["voice_joined", "voice_left", "voice_joined"]);
        assert_eq!(rows[0].metadata["channel_name"], "Bravo", "the new channel");
        assert_eq!(rows[1].metadata["channel_name"], "Alpha", "the one vacated");
    }

    #[test]
    fn leaving_a_voice_channel_you_were_never_in_records_nothing() {
        // The client calls leave defensively — as cleanup after a failed join —
        // so this is a normal, successful request. A "left voice" row for it
        // would be an event that never happened.
        let (conn, owner) = setup();
        let state = fake_state();
        let vc = channels::create_channel(&conn, "VC", ChannelType::Voice, None, 0).unwrap();

        let res = handle_request(&conn, &owner, true,
            ServerRequest::LeaveChannelMedia { channel_id: vc }, "", &state).unwrap();
        assert!(matches!(res.response, ServerResponse::Ok), "leaving is idempotent");

        assert!(audit::list_activity(&conn, None, 10).unwrap().is_empty());
    }

    #[test]
    fn rejoining_the_channel_you_are_already_in_records_no_leave() {
        // A double-click on a voice channel. The member never left, so the log
        // must not say they did.
        let (conn, owner) = setup();
        let state = fake_state();
        let vc = channels::create_channel(&conn, "VC", ChannelType::Voice, None, 0).unwrap();

        handle_request(&conn, &owner, true, ServerRequest::JoinChannelMedia { channel_id: vc }, "", &state).unwrap();
        handle_request(&conn, &owner, true, ServerRequest::JoinChannelMedia { channel_id: vc }, "", &state).unwrap();

        let actions: Vec<String> = audit::list_activity(&conn, None, 10)
            .unwrap().into_iter().map(|r| r.action).collect();
        assert_eq!(actions, vec!["voice_joined", "voice_joined"], "two joins, no phantom leave");
    }

    #[test]
    fn a_second_device_neither_ends_a_call_nor_goes_on_listening_to_the_old_one() {
        let (conn, owner) = setup();
        let state = fake_state();
        let (pc, phone) = ([1; 32], [2; 32]);
        for l in [pc, phone] { state.lines.write().unwrap().open(*owner.as_bytes(), l); }
        let voice = |n| channels::create_channel(&conn, n, ChannelType::Voice, None, 0).unwrap();
        let (a, b) = (voice("A"), voice("B"));
        let go = |line: &LineId, req| {
            let r = handle_request_on(line, &conn, &owner, true, req, "", &state).unwrap();
            assert!(!matches!(r.response, ServerResponse::Error { .. }), "{:?}", r.response);
            r.events
        };
        let listed = |ch| !channels::get_voice_participants(&conn, ch).unwrap().is_empty();
        let sessions = |ch| state.media.channels.read().unwrap().get(&ch).map(|s| s.sessions.values().map(|s| s.connection_pk).collect::<Vec<_>>()).unwrap_or_default();
        go(&pc, ServerRequest::JoinChannelMedia { channel_id: a });
        go(&pc, ServerRequest::JoinStream { channel_id: a });

        // The phone cleans up after itself, as it does when it comes back: that is not the computer's call.
        assert!(go(&phone, ServerRequest::LeaveChannelMedia { channel_id: a }).is_empty());
        assert!(go(&phone, ServerRequest::LeaveStream).is_empty());
        assert!(go(&phone, ServerRequest::SetMute { muted: true }).is_empty(), "nor does it mute it");
        assert!(listed(a));
        assert_eq!(sessions(a), [pc]);

        // It joins another channel: they are there now, and the computer hears nothing more of the first.
        go(&phone, ServerRequest::JoinChannelMedia { channel_id: b });
        let told = go(&phone, ServerRequest::JoinStream { channel_id: b });
        assert!(told.iter().any(|e| matches!(e.event, ServerEvent::StreamLeft { channel_id, .. } if channel_id == a)));
        assert!(!listed(a) && listed(b));
        assert!(sessions(a).is_empty());
        assert_eq!(sessions(b), [phone]);

        // The computer's own cleaning up comes too late to matter; the phone's end counts.
        go(&pc, ServerRequest::LeaveChannelMedia { channel_id: b });
        assert!(listed(b));
        assert_eq!(state.lines.write().unwrap().close(owner.as_bytes(), &phone), (false, true));
        let told = out_of_every_call(&conn, &state, &owner).unwrap();
        assert!(told.iter().any(|e| matches!(e.event, ServerEvent::MediaLeft { channel_id, .. } if channel_id == b)));
        assert!(!listed(b) && sessions(b).is_empty());
    }

    #[test]
    fn a_dm_call_is_never_written_to_the_activity_log() {
        // The sharp edge of this whole feature. A server voice channel is a
        // public place and its name is already server-visible, so logging who
        // was in it tells an admin nothing they could not see by looking. A DM
        // call is the opposite: a log of who called whom and for how long is a
        // call-detail record, and building one into a privacy product by
        // accident is exactly how this feature goes wrong.
        //
        // Both halves are real calls: joining, answering, and switching over from and to a voice channel.
        let (conn, owner) = setup();
        let other = add_member(&conn, "Other");
        let state = fake_state();
        let dm = channels::create_dm_channel(&conn, &owner, &other).unwrap();

        let go = |who: &PublicKey, req| {
            let r = handle_request(&conn, who, who == &owner, req, "", &state).unwrap();
            assert!(matches!(r.response, ServerResponse::Ok), "{:?}", r.response);
        };
        go(&owner, ServerRequest::JoinChannelMedia { channel_id: dm });
        go(&other, ServerRequest::JoinChannelMedia { channel_id: dm });
        go(&owner, ServerRequest::LeaveChannelMedia { channel_id: dm });
        go(&other, ServerRequest::LeaveChannelMedia { channel_id: dm });
        assert!(
            audit::list_activity(&conn, None, 10).unwrap().is_empty(),
            "a DM call must leave no trace in the activity log"
        );
        // From a call into a voice channel: the channel is logged, the call before it is not.
        let vc = channels::create_channel(&conn, "VC", ChannelType::Voice, None, 0).unwrap();
        go(&owner, ServerRequest::JoinChannelMedia { channel_id: dm });
        go(&owner, ServerRequest::JoinChannelMedia { channel_id: vc });
        let rows = audit::list_activity(&conn, None, 10).unwrap();
        assert_eq!(rows.iter().map(|r| r.action.as_str()).collect::<Vec<_>>(), ["voice_joined"]);
    }

    #[test]
    fn turning_activity_logging_off_stops_the_rows() {
        let (conn, owner) = setup();
        let state = fake_state();
        let vc = channels::create_channel(&conn, "VC", ChannelType::Voice, None, 0).unwrap();

        handle_request(&conn, &owner, true,
            ServerRequest::SetActivityLogging { enabled: false, retention_days: 30 }, "", &state).unwrap();
        handle_request(&conn, &owner, true, ServerRequest::JoinChannelMedia { channel_id: vc }, "", &state).unwrap();

        assert!(audit::list_activity(&conn, None, 10).unwrap().is_empty());
    }

    #[test]
    fn flipping_the_switch_is_itself_a_moderation_row() {
        // Otherwise "the log was off that week" is a claim with nothing behind
        // it, and the gap in the activity log is indistinguishable from nobody
        // having used the server.
        let (conn, owner) = setup();
        let state = fake_state();
        let res = handle_request(&conn, &owner, true,
            ServerRequest::SetActivityLogging { enabled: false, retention_days: 9999 }, "", &state).unwrap();

        assert_eq!(res.events.len(), 1, "the change is broadcast to MANAGE_SERVER");
        let rows = audit::list(&conn, None, 10).unwrap();
        assert_eq!(rows[0].action, "activity_logging_changed");
        assert_eq!(rows[0].metadata["enabled"], false);
        assert_eq!(
            rows[0].metadata["retention_days"], audit::MAX_RETENTION_DAYS,
            "the recorded window is the clamped one, not what was asked for"
        );
    }

    #[test]
    fn a_plain_member_cannot_read_or_change_the_activity_log() {
        let (conn, _owner) = setup();
        let nobody = add_member(&conn, "Nobody");
        let state = fake_state();

        for req in [
            ServerRequest::ListActivityEvents { before_id: None, limit: 50 },
            ServerRequest::GetActivityLogging,
            ServerRequest::SetActivityLogging { enabled: false, retention_days: 1 },
        ] {
            let res = handle_request(&conn, &nobody, false, req, "", &state).unwrap();
            assert!(
                matches!(res.response, ServerResponse::Error { .. }),
                "MANAGE_SERVER must gate every activity-log request"
            );
        }
    }

    #[test]
    fn the_activity_log_does_not_appear_in_the_moderation_log() {
        let (conn, owner) = setup();
        let state = fake_state();
        let vc = channels::create_channel(&conn, "VC", ChannelType::Voice, None, 0).unwrap();
        let victim = add_member(&conn, "Victim");

        handle_request(&conn, &owner, true, ServerRequest::JoinChannelMedia { channel_id: vc }, "", &state).unwrap();
        handle_request(&conn, &owner, true, ServerRequest::KickMember { member_key: victim }, "", &state).unwrap();

        let moderation = handle_request(&conn, &owner, true,
            ServerRequest::ListAuditEvents { before_id: None, limit: 50 }, "", &state).unwrap();
        match moderation.response {
            ServerResponse::AuditEventsList { events } => {
                assert!(
                    events.iter().all(|e| e.action != "voice_joined"),
                    "voice joins must not reach the moderation log"
                );
                assert!(events.iter().any(|e| e.action == "kick"));
            }
            o => panic!("expected AuditEventsList, got {:?}", o),
        }
    }

    #[test]
    fn a_direct_message_is_a_call_between_its_two_people_only() {
        let (conn, owner) = setup();
        let state = fake_state();
        let (alice, mallory) = (add_member(&conn, "Alice"), add_member(&conn, "Mallory"));
        let ask = |who: &PublicKey, req| handle_request(&conn, who, who == &owner, req, "", &state).unwrap();
        let ServerResponse::DmOpened { channel, .. } = ask(&owner, ServerRequest::OpenDm { target_key: alice.clone() }).response else { panic!() };
        let channel_id = channel.id;
        let refused = |r: &HandleResult| matches!(r.response, ServerResponse::Error { .. });
        let ended = |r: &HandleResult, who: &PublicKey| r.events.iter().any(|e| matches!(&e.event, ServerEvent::StreamCallEnded { .. }) && matches!(&e.target, EventTarget::Members(m) if m == &vec![who.clone()]));
        let rings = |r: &HandleResult| r.events.iter().any(|e| matches!(&e.event, ServerEvent::StreamCallIncoming { .. }));

        // Somebody else gets nowhere near it.
        for req in [ServerRequest::JoinChannelMedia { channel_id }, ServerRequest::JoinStream { channel_id }, ServerRequest::GetMediaState { channel_id }, ServerRequest::LeaveChannelMedia { channel_id }] {
            assert!(refused(&ask(&mallory, req)));
        }
        // The first one rings, the second one answers.
        let call = ask(&owner, ServerRequest::JoinChannelMedia { channel_id });
        assert!(rings(&call) && !refused(&call));
        let letter = |size| ServerRequest::CallLetter { channel_id, sealed: vec![7; size] };
        assert!(refused(&ask(&owner, letter(9))), "not while it rings");
        let answer = ask(&alice, ServerRequest::JoinChannelMedia { channel_id });
        assert!(!rings(&answer) && !refused(&answer));
        // Sealed letters for a direct line go to the other one and nobody else.
        let sent = ask(&owner, letter(9));
        assert!(matches!(&sent.events[..], [BroadcastEvent { target: EventTarget::Members(m), event: ServerEvent::CallLetter { from, sealed, .. } }] if m == &vec![alice.clone()] && from == &owner && sealed.len() == 9));
        assert!(refused(&ask(&mallory, letter(9))) && refused(&ask(&owner, letter(5000))));
        let stream = ask(&alice, ServerRequest::JoinStream { channel_id });
        let mute = ask(&alice, ServerRequest::SetMute { muted: true });
        // Nobody but the two is told anything.
        for r in [&call, &answer, &stream, &mute] {
            assert!(!r.events.is_empty());
            for e in &r.events { assert!(matches!(&e.target, EventTarget::Members(m) if !m.contains(&mallory)), "{:?}", e); }
        }
        // Hanging up ends it for the other; so does declining a call one never joined.
        assert!(ended(&ask(&owner, ServerRequest::LeaveChannelMedia { channel_id }), &alice));
        ask(&alice, ServerRequest::LeaveChannelMedia { channel_id });
        ask(&owner, ServerRequest::JoinChannelMedia { channel_id });
        assert!(ended(&ask(&alice, ServerRequest::LeaveChannelMedia { channel_id }), &owner));
        // Blocked: no calls either way.
        ask(&alice, ServerRequest::BlockUser { target_key: owner.clone() });
        assert!(refused(&ask(&owner, ServerRequest::JoinChannelMedia { channel_id })));
        assert!(refused(&ask(&alice, ServerRequest::JoinChannelMedia { channel_id })));
    }

    #[test]
    fn a_full_group_has_room_for_a_long_line_and_nobody_else_has_more() {
        let (conn, _) = setup();
        let ch = make_channel(&conn);
        let state = fake_state();
        let p: Vec<PublicKey> = (0..farder_crypto::group_message::GROUP_MAX + 1).map(|i| add_member(&conn, &format!("P{i}"))).collect();
        for k in &p { state.client_protocol.write().unwrap().insert(*k.as_bytes(), farder_protocol::server::SERVER_PROTOCOL_VERSION); }
        let ask = |who: &PublicKey, req| handle_request(&conn, who, false, req, "", &state).unwrap().response;
        let send = |channel_id, content: String| ask(&p[0], ServerRequest::SendMessage { channel_id, content, reply_to: None, attachment_ids: vec![] });
        assert!(matches!(ask(&p[0], ServerRequest::CreateGroup { name: "Big".into(), members: p[1..].to_vec() }), ServerResponse::Error { .. }), "one too many");
        let last = p.len() - 1;
        let ServerResponse::Groups { groups } = ask(&p[0], ServerRequest::CreateGroup { name: "Big".into(), members: p[1..last].to_vec() }) else { panic!() };
        let id = groups[0].channel.id;
        let keys: Vec<[u8; 32]> = p[..last].iter().map(|k| *k.as_bytes()).collect();
        let sealed = |n: usize| farder_crypto::group_message::seal(&[7; 32], id, &keys, &"x".repeat(n)).unwrap();
        assert!(sealed(3900).len() > 8000);
        assert!(matches!(send(id, sealed(3900)), ServerResponse::MessageSent { .. }));
        assert!(matches!(send(id, sealed(4100)), ServerResponse::Error { .. }));
        assert!(matches!(send(ch, sealed(3900)), ServerResponse::Error { .. }), "not in an ordinary channel");
    }

    #[test]
    fn a_group_call_rings_everybody_goes_on_without_one_and_ends_with_the_last_but_one() {
        let (conn, _) = setup();
        let state = fake_state();
        let p: Vec<PublicKey> = ["Ann", "Ben", "Cid", "Dee", "Old"].iter().map(|n| add_member(&conn, n)).collect();
        let mallory = add_member(&conn, "Mallory");
        for who in &p[..4] { state.client_protocol.write().unwrap().insert(*who.as_bytes(), farder_protocol::server::SERVER_PROTOCOL_VERSION); }
        let ask = |who: &PublicKey, req| handle_request(&conn, who, false, req, "", &state).unwrap();
        let ServerResponse::Groups { groups } = ask(&p[0], ServerRequest::CreateGroup { name: "Film".into(), members: p[1..].to_vec() }).response else { panic!() };
        let channel_id = groups[0].channel.id;
        let refused = |r: &HandleResult| matches!(r.response, ServerResponse::Error { .. });
        assert!(refused(&ask(&p[0], ServerRequest::CallLetter { channel_id, sealed: vec![1] })), "never in a group");
        let rung = |r: &HandleResult| r.events.iter().find_map(|e| match (&e.event, &e.target) { (ServerEvent::StreamCallIncoming { .. }, EventTarget::Members(m)) => Some(m.iter().map(|k| p.iter().position(|x| x == k).unwrap()).collect::<std::collections::BTreeSet<_>>()), _ => None });
        let ended = |r: &HandleResult| r.events.iter().filter(|e| matches!(e.event, ServerEvent::StreamCallEnded { .. })).count();
        let (join, leave) = (|who: &PublicKey| ask(who, ServerRequest::JoinChannelMedia { channel_id }), |who: &PublicKey| ask(who, ServerRequest::LeaveChannelMedia { channel_id }));

        for req in [ServerRequest::JoinChannelMedia { channel_id }, ServerRequest::JoinStream { channel_id }, ServerRequest::GetMediaState { channel_id }, ServerRequest::LeaveChannelMedia { channel_id }] {
            assert!(refused(&ask(&mallory, req)));
        }
        // Dee blocked Ann: Ann's call does not ring there. The app from before groups is not rung either. Dee can still join.
        ask(&p[3], ServerRequest::BlockUser { target_key: p[0].clone() });
        let call = join(&p[0]);
        assert_eq!(rung(&call).unwrap(), [1, 2].into());
        // One declines: nobody hears of it, it goes on ringing for the others.
        assert_eq!(ended(&leave(&p[1])), 0);
        for who in [&p[2], &p[3], &p[1]] {
            let r = join(who);
            assert!(!refused(&r) && rung(&r).is_none());
            for e in &r.events { assert!(matches!(&e.target, EventTarget::Members(m) if !m.contains(&mallory)), "{:?}", e); }
        }
        for who in &p[..4] { assert!(matches!(ask(who, ServerRequest::JoinStream { channel_id }).response, ServerResponse::StreamSessionStarted { .. })); }
        // Hanging up: the others go on.
        assert_eq!(ended(&leave(&p[3])), 0);
        // Taken out of the group: out of the call too, sound and all.
        let out = ask(&p[0], ServerRequest::ChangeGroup { channel_id, change: farder_protocol::server::GroupChange::Remove(p[2].clone()) });
        assert!(out.events.iter().any(|e| matches!(&e.event, ServerEvent::MediaLeft { public_key, .. } if public_key == &p[2])));
        assert!(!state.media.channels.read().unwrap()[&channel_id].sessions.values().any(|s| s.public_key == p[2]));
        assert_eq!(ended(&out), 0, "Ann and Ben are still talking");
        assert!(refused(&join(&p[2])));
        // The last but one: over for everybody, and the next call rings again.
        assert_eq!(ended(&leave(&p[1])), 3);
        leave(&p[0]);
        assert_eq!(rung(&join(&p[1])).unwrap(), [0, 3].into());
        // The one who calls gives up before anybody came: it stops ringing.
        assert_eq!(ended(&leave(&p[1])), 3);
        // Leaving the group during the call ends it for the one who is left alone in it; so does a kick or a ban.
        let mut rest: Vec<_> = vec![p[0].clone(), p[1].clone(), p[3].clone(), p[4].clone()];
        for how in 0..3 {
            for who in &rest[..2] {
                join(who);
                assert!(matches!(ask(who, ServerRequest::JoinStream { channel_id }).response, ServerResponse::StreamSessionStarted { .. }));
            }
            let who = rest.remove(0);
            let r = match how {
                0 => ask(&who, ServerRequest::ChangeGroup { channel_id, change: farder_protocol::server::GroupChange::Remove(who.clone()) }),
                1 => handle_request(&conn, &mallory, true, ServerRequest::KickMember { member_key: who.clone() }, "", &state).unwrap(),
                _ => handle_request(&conn, &mallory, true, ServerRequest::BanMember { member_key: who.clone(), reason: None }, "", &state).unwrap(),
            };
            assert!(!refused(&r), "{:?}", r.response);
            assert_eq!(ended(&r), rest.len(), "{how}");
            assert!(r.events.iter().any(|e| matches!((&e.event, &e.target), (ServerEvent::MediaLeft { public_key, .. }, EventTarget::Members(m)) if *public_key == who && m.len() == rest.len())), "{how}");
            assert!(!state.media.channels.read().unwrap()[&channel_id].sessions.values().any(|s| s.public_key == who), "{how}");
            leave(&rest[0]);
        }
    }

    #[test]
    fn talking_and_sharing_need_their_permission_also_when_it_goes_during_the_call() {
        let (conn, owner) = setup();
        let state = fake_state();
        let (alice, boss) = (add_member(&conn, "Alice"), add_member(&conn, "Boss"));
        let everyone: u64 = conn.query_row("SELECT id FROM roles WHERE builtin = 1", [], |r| r.get::<_, i64>(0)).unwrap() as u64;
        let admin = members::create_role(&conn, "Admin", permissions::ADMIN, None, 5, false, false).unwrap();
        members::assign_role(&conn, &boss, admin).unwrap();
        let ask = |who: &PublicKey, req| handle_request(&conn, who, who == &owner, req, "", &state).unwrap();
        let category = channels::create_category(&conn, "Rooms", 0).unwrap();
        let channel_id = channels::create_channel(&conn, "Lounge", ChannelType::Voice, Some(category), 0).unwrap();
        for who in [&owner, &alice, &boss] {
            assert!(matches!(ask(who, ServerRequest::JoinStream { channel_id }).response, ServerResponse::StreamSessionStarted { .. }));
        }
        let enable = |who: &PublicKey, kind| match ask(who, ServerRequest::EnableTrack { kind }) {
            HandleResult { response: ServerResponse::Ok, events, .. } => { assert_eq!(events.len(), 1); None }
            HandleResult { response: ServerResponse::Error { reason }, events, .. } => { assert!(events.is_empty()); Some(reason) }
            o => panic!("{:?}", o.response),
        };
        let open = |who: &PublicKey| state.media.channels.read().unwrap()[&channel_id].sessions.values().find(|s| &s.public_key == who).unwrap().active_tracks.len();
        let allow = |bits: u64| {
            let r = ask(&owner, ServerRequest::UpdateRole { role_id: everyone, name: None, permissions: Some(bits), color: None, position: None, hoist: None });
            assert!(r.events.iter().any(|e| changes_voice_powers(&e.event)));
            close_refused_tracks(&conn, &state, Some(&owner)).unwrap()
        };
        const ALL: [TrackKind; 4] = [TrackKind::Audio, TrackKind::Video, TrackKind::ScreenAudio, TrackKind::Camera];

        assert!(allow(permissions::DEFAULT_EVERYONE).is_empty());
        for who in [&owner, &alice, &boss] { for kind in ALL { assert_eq!(enable(who, kind), None); } }

        // Sharing goes: her camera and the two tracks of her screen close, her voice stays; the owner and an admin keep everything.
        let closed = allow(permissions::DEFAULT_EVERYONE & !permissions::STREAM);
        assert_eq!(closed.len(), 3);
        assert!(closed.iter().all(|e| matches!(e.event, ServerEvent::TrackDisabled { kind: TrackKind::Video | TrackKind::ScreenAudio | TrackKind::Camera, .. })));
        assert_eq!((open(&owner), open(&alice), open(&boss)), (4, 1, 4));
        assert_eq!(enable(&alice, TrackKind::Camera).as_deref(), Some(farder_protocol::server::MAY_NOT_SHOW_CAMERA));
        assert_eq!(enable(&alice, TrackKind::Video).as_deref(), Some(farder_protocol::server::MAY_NOT_SHARE));

        // Talking goes too, and comes back.
        assert_eq!(allow(permissions::DEFAULT_EVERYONE & !permissions::SPEAK & !permissions::STREAM).len(), 1);
        assert_eq!(enable(&alice, TrackKind::Audio).as_deref(), Some(farder_protocol::server::MAY_NOT_SPEAK));
        assert_eq!(open(&alice), 0);
        allow(permissions::DEFAULT_EVERYONE);
        assert_eq!(enable(&alice, TrackKind::Audio), None);

        // One category can forbid it; the rest of her powers there stay.
        let r = ask(&owner, ServerRequest::SetCategoryOverride { category_id: category, role_id: everyone, allow: 0, deny: permissions::SPEAK });
        assert!(r.events.iter().any(|e| changes_voice_powers(&e.event)));
        assert_eq!(close_refused_tracks(&conn, &state, Some(&owner)).unwrap().len(), 1);
        assert_eq!(enable(&alice, TrackKind::Video), None);
        ask(&owner, ServerRequest::SetCategoryOverride { category_id: category, role_id: everyone, allow: 0, deny: 0 });
        assert_eq!(enable(&alice, TrackKind::Audio), None);

        // A timeout silences too.
        let r = ask(&owner, ServerRequest::TimeoutMember { member_key: alice.clone(), until_ms: current_unix_ms() + 60_000, reason: None });
        assert!(r.events.iter().any(|e| changes_voice_powers(&e.event)));
        assert_eq!(close_refused_tracks(&conn, &state, Some(&owner)).unwrap().len(), 2);
        assert!(enable(&alice, TrackKind::Audio).is_some());
    }

    #[test]
    fn whoever_may_not_be_in_a_voice_channel_any_more_is_taken_out_at_once() {
        let (conn, owner) = setup();
        let state = fake_state();
        let (alice, bob) = (add_member(&conn, "Alice"), add_member(&conn, "Bob"));
        let channel_id = channels::create_channel(&conn, "Voice", ChannelType::Voice, None, 0).unwrap();
        let staff = members::create_role(&conn, "Staff", permissions::CONNECT, None, 1, false, false).unwrap();
        members::assign_role(&conn, &bob, staff).unwrap();
        let everyone: u64 = conn.query_row("SELECT id FROM roles WHERE builtin = 1 AND name = '@everyone'", [], |r| r.get::<_, i64>(0)).unwrap() as u64;
        let ask = |who: &PublicKey, req| handle_request(&conn, who, who == &owner, req, "", &state).unwrap();
        let refused = |r: &HandleResult| matches!(r.response, ServerResponse::Error { .. });
        let join = |who: &PublicKey| !refused(&ask(who, ServerRequest::JoinChannelMedia { channel_id })) && !refused(&ask(who, ServerRequest::JoinStream { channel_id }));
        let there = || channels::get_voice_participants(&conn, channel_id).unwrap().into_iter().map(|(p, _)| p).collect::<Vec<_>>();
        let set = |role_id, allow, deny| assert!(!refused(&ask(&owner, ServerRequest::SetChannelOverride { channel_id, role_id, allow, deny })));
        for who in [&owner, &alice, &bob] { assert!(join(who)); }
        assert!(put_out_refused(&conn, &state, Some(&owner)).unwrap().is_empty());

        // Everybody loses it but Staff and the owner.
        set(staff, permissions::CONNECT, 0);
        for lost in [permissions::CONNECT, permissions::VIEW_CHANNEL] {
            assert!(there().contains(&alice));
            set(everyone, 0, lost);
            set(staff, permissions::CONNECT | permissions::VIEW_CHANNEL, 0);
            let events = put_out_refused(&conn, &state, Some(&owner)).unwrap();
            assert!(events.iter().any(|e| matches!(&e.event, ServerEvent::MediaLeft { public_key, .. } if public_key == &alice)));
            assert_eq!(events.iter().filter(|e| matches!(e.event, ServerEvent::StreamLeft { .. })).count(), 1);
            assert!(there().contains(&owner) && there().contains(&bob) && !there().contains(&alice));
            assert!(!state.media.channels.read().unwrap()[&channel_id].sessions.values().any(|s| s.public_key == alice));
            assert!(!join(&alice) && refused(&ask(&alice, ServerRequest::JoinStream { channel_id })), "and stays out");
            set(everyone, 0, 0);
            assert!(join(&alice));
        }
    }

    #[test]
    fn what_a_role_may_do_in_a_channel_is_shown_and_is_about_that_channel_only() {
        let (conn, owner) = setup();
        let state = fake_state();
        let (alice, bob) = (add_member(&conn, "Alice"), add_member(&conn, "Bob"));
        let channel_id = make_channel(&conn);
        let keeper = members::create_role(&conn, "Keeper", permissions::MANAGE_CHANNEL, None, 1, false, false).unwrap();
        members::assign_role(&conn, &alice, keeper).unwrap();
        let ask = |who: &PublicKey, req| handle_request(&conn, who, who == &owner, req, "", &state).unwrap().response;
        let set = |allow, deny| ServerRequest::SetChannelOverride { channel_id, role_id: keeper, allow, deny };
        for too_much in [permissions::ADMIN, permissions::MANAGE_SERVER, permissions::BAN_MEMBERS, permissions::MANAGE_MESSAGES] {
            assert!(matches!(ask(&alice, set(too_much, 0)), ServerResponse::Error { .. }));
        }
        assert!(matches!(ask(&alice, set(permissions::SEND_MESSAGES, permissions::SPEAK)), ServerResponse::Ok));
        assert!(matches!(ask(&bob, ServerRequest::GetChannelOverrides { channel_id }), ServerResponse::Error { .. }));
        let ServerResponse::ChannelOverrides { overrides } = ask(&alice, ServerRequest::GetChannelOverrides { channel_id }) else { panic!() };
        assert_eq!(overrides, vec![farder_protocol::server::OverrideInfo { role_id: keeper, allow: permissions::SEND_MESSAGES, deny: permissions::SPEAK }]);
        // One stored by an older version counts for nothing beyond the channel either.
        channels::set_channel_override(&conn, channel_id, keeper, permissions::ADMIN, 0).unwrap();
        assert!(!permissions::has(resolve_member_perms(&conn, &alice, channel_id, false).unwrap(), permissions::MANAGE_MESSAGES));
    }

    #[test]
    fn a_private_call_needs_no_role_to_talk_or_share() {
        let (conn, owner) = setup();
        let state = fake_state();
        let alice = add_member(&conn, "Alice");
        conn.execute("UPDATE roles SET permissions = 0 WHERE builtin = 1", []).unwrap();
        let ask = |who: &PublicKey, req| handle_request(&conn, who, who == &owner, req, "", &state).unwrap();
        let ServerResponse::DmOpened { channel, .. } = ask(&owner, ServerRequest::OpenDm { target_key: alice.clone() }).response else { panic!() };
        ask(&alice, ServerRequest::JoinStream { channel_id: channel.id });
        for kind in [TrackKind::Audio, TrackKind::Video] {
            assert_eq!(ask(&alice, ServerRequest::EnableTrack { kind }).events.len(), 1);
        }
        assert!(close_refused_tracks(&conn, &state, Some(&owner)).unwrap().is_empty());
    }

    #[test]
    fn test_set_mute_broadcasts_stream_state_changed() {
        let (conn, owner) = setup();
        let state = fake_state();
        handle_request(&conn, &owner, true,
            ServerRequest::JoinStream { channel_id: 7 }, "", &state).unwrap();

        let result = handle_request(&conn, &owner, true,
            ServerRequest::SetMute { muted: true }, "", &state).unwrap();

        match result.response { ServerResponse::Ok => {} o => panic!("expected Ok, got {:?}", o) }
        assert_eq!(result.events.len(), 1, "SetMute should broadcast one event");
        match &result.events[0].event {
            ServerEvent::StreamStateChanged { session_id: _, muted, deafened, channel_id } => {
                assert_eq!(*channel_id, 7);
                assert!(*muted, "muted flag should be true");
                assert!(!*deafened, "deafened should remain false");
            }
            o => panic!("expected StreamStateChanged, got {:?}", o),
        }
    }

    #[test]
    fn test_set_deafen_broadcasts_stream_state_changed() {
        let (conn, owner) = setup();
        let state = fake_state();
        handle_request(&conn, &owner, true,
            ServerRequest::JoinStream { channel_id: 7 }, "", &state).unwrap();

        let result = handle_request(&conn, &owner, true,
            ServerRequest::SetDeafen { deafened: true }, "", &state).unwrap();

        assert_eq!(result.events.len(), 1, "SetDeafen should broadcast one event");
        match &result.events[0].event {
            ServerEvent::StreamStateChanged { deafened, .. } => assert!(*deafened),
            o => panic!("expected StreamStateChanged, got {:?}", o),
        }
    }

    #[test]
    fn test_set_mute_preserves_existing_deafen_flag() {
        let (conn, owner) = setup();
        let state = fake_state();
        handle_request(&conn, &owner, true,
            ServerRequest::JoinStream { channel_id: 7 }, "", &state).unwrap();
        handle_request(&conn, &owner, true,
            ServerRequest::SetDeafen { deafened: true }, "", &state).unwrap();

        // Muting while already deafened must broadcast BOTH flags set, not clobber deafen.
        let result = handle_request(&conn, &owner, true,
            ServerRequest::SetMute { muted: true }, "", &state).unwrap();

        assert_eq!(result.events.len(), 1, "SetMute should broadcast one event");
        match &result.events[0].event {
            ServerEvent::StreamStateChanged { muted, deafened, .. } => {
                assert!(*muted, "muted flag should be true");
                assert!(*deafened, "deafened flag must be preserved");
            }
            o => panic!("expected StreamStateChanged, got {:?}", o),
        }
    }

    fn make_profile(kp: &farder_crypto::identity::Keypair, status: Option<&str>) -> Vec<u8> {
        farder_crypto::profile::SignedProfile::create(
            kp, "Tester".to_string(), None, status.map(|s| s.to_string()),
        ).to_bytes()
    }

    #[test]
    fn test_update_profile_stores_and_broadcasts() {
        let (conn, _owner_pk) = setup();
        let kp = farder_crypto::identity::Keypair::generate();
        members::register_member(&conn, &kp.public_key(), "Tester").unwrap();

        let blob = make_profile(&kp, Some("hello"));
        let expected_hash = farder_crypto::profile::profile_hash_hex(&blob);

        let result = handle_request(
            &conn, &kp.public_key(), false,
            ServerRequest::UpdateProfile { profile: blob.clone() },
            "", &fake_state(),
        ).unwrap();

        assert!(matches!(result.response, ServerResponse::Ok));
        assert_eq!(result.events.len(), 1);
        match &result.events[0].event {
            ServerEvent::MemberProfileUpdated { public_key, profile_hash } => {
                assert_eq!(public_key, &kp.public_key());
                assert_eq!(profile_hash.as_deref(), Some(expected_hash.as_str()));
            }
            other => panic!("expected MemberProfileUpdated, got {:?}", other),
        }
        assert_eq!(members::get_member_profile(&conn, &kp.public_key()).unwrap().as_deref(), Some(&blob[..]));
    }

    #[test]
    fn an_account_can_say_that_a_program_runs_it_and_stays_marked() {
        let (conn, owner) = setup();
        let bot = add_member(&conn, "Radio");
        let state = fake_state();
        let marked = |who: &PublicKey| {
            let ServerResponse::Members { members } = handle_request(&conn, &owner, true, ServerRequest::GetMembers, "", &state).unwrap().response else { panic!() };
            members.iter().find(|m| &m.public_key == who).unwrap().program
        };
        assert!(!marked(&bot));
        let r = handle_request(&conn, &bot, false, ServerRequest::SayProgram, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert!(matches!(&r.events[..], [BroadcastEvent { event: ServerEvent::MemberProfileUpdated { public_key, .. }, .. }] if public_key == &bot));
        assert!(marked(&bot) && !marked(&owner));
        // Again, and by the owner.
        assert!(matches!(handle_request(&conn, &bot, false, ServerRequest::SayProgram, "", &state).unwrap().response, ServerResponse::Ok));
        assert!(matches!(handle_request(&conn, &owner, true, ServerRequest::SayProgram, "", &state).unwrap().response, ServerResponse::Error { .. }));
        assert!(marked(&bot) && !marked(&owner));
    }

    #[test]
    fn dice_and_games_are_commands_that_can_be_switched_off() {
        use farder_protocol::server::HelperChange;
        let (conn, owner) = setup();
        let bob = add_member(&conn, "Bob");
        let state = fake_state();
        let hall = channels::create_channel(&conn, "hall", ChannelType::Text, None, 0).unwrap();
        let ask = |who: &PublicKey, r: ServerRequest| handle_request(&conn, who, who == &owner, r, "", &state).unwrap();
        let listed = || { let ServerResponse::Commands { commands } = ask(&bob, ServerRequest::ListCommands {}).response else { panic!() }; commands };
        assert!(listed().iter().any(|c| c.trigger == "roll" && c.kind == "game" && c.takes_arg));
        crate::commands::create(&conn, "Roll", "roll", "our own", "text", Some("no"), None, None, None, None).unwrap();
        assert_eq!(listed().iter().filter(|c| c.trigger == "roll").map(|c| c.kind.clone()).collect::<Vec<_>>(), ["text"], "the server's own goes first");

        let start = |what: &str, words: &str, at: u64| play(&conn, &state, &bob, false, at, what, words).unwrap();
        assert!(matches!(start("roll", "lots", hall).response, ServerResponse::Error { .. }));
        assert!(matches!(start("coin", "", hall + 1).response, ServerResponse::Error { .. }), "no such channel");
        let r = start("tictactoe", "", hall);
        let [BroadcastEvent { event: ServerEvent::NewMessage { message }, .. }] = &r.events[..] else { panic!("{:?}", r.events) };
        assert!(message.author != bob && message.content.starts_with("Tic-tac-toe with Bob"), "{message:?}");
        let card_id = serde_json::from_str::<serde_json::Value>(message.widget.as_ref().unwrap()).unwrap()["id"].as_i64().unwrap();
        for (who, button) in [(&owner, 100), (&bob, 5), (&owner, 1)] {
            let r = ask(who, ServerRequest::PressCard { card_id, button, answers: vec![] });
            assert!(matches!(&r.events[..], [BroadcastEvent { event: ServerEvent::CardUpdated { .. }, .. }]), "{:?}", r.response);
        }
        let ServerResponse::Card { card, .. } = ask(&bob, ServerRequest::GetCard { card_id }).response else { panic!() };
        assert_eq!((card.buttons[4].label.as_str(), card.buttons[0].label.as_str(), card.buttons[1].label.as_str(), card.status.as_deref()), ("X", "O", "2", Some("Bob (X) is next")));

        // In a voice channel only for who is in it, and only the newest stay.
        let talk = channels::create_channel(&conn, "talk", ChannelType::Voice, None, 0).unwrap();
        assert!(matches!(start("coin", "", talk).response, ServerResponse::Error { reason } if reason.contains("join the voice channel")));
        channels::join_voice(&conn, talk, &bob).unwrap();
        assert!(matches!(start("players", "4 Chess", talk).response, ServerResponse::Error { .. }));
        for n in 0..5 {
            let r = start("four", "", talk);
            assert!(r.events.iter().all(|e| matches!(&e.target, EventTarget::Subscribers(at) if *at == talk)), "{:?}", r.response);
            assert_eq!(r.events.iter().filter(|e| matches!(&e.event, ServerEvent::MessageDeleted { .. })).count(), usize::from(n >= 3), "what goes is told");
        }
        let card_id: i64 = conn.query_row("SELECT MAX(id) FROM cards", [], |r| r.get(0)).unwrap();
        let join = || ask(&owner, ServerRequest::PressCard { card_id, button: 100, answers: vec![] }).response;
        assert!(matches!(join(), ServerResponse::Error { reason } if reason == NOT_IN_CALL));
        channels::join_voice(&conn, talk, &owner).unwrap();
        assert!(matches!(join(), ServerResponse::Card { .. }));
        let ServerResponse::History { messages } = ask(&bob, ServerRequest::FetchHistory { channel_id: talk, before_id: None, limit: 50 }).response else { panic!() };
        assert_eq!(messages.len(), 3);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM cards WHERE channel_id = ?1", [talk as i64], |r| r.get::<_, i64>(0)).unwrap(), 3);

        // Looking for people: the server says once that everybody is there.
        let r = start("players", "2 Old maid", hall);
        let ServerEvent::NewMessage { message } = &r.events[0].event else { panic!() };
        let card_id = serde_json::from_str::<serde_json::Value>(message.widget.as_ref().unwrap()).unwrap()["id"].as_i64().unwrap();
        for all_there in [true, false, false] {
            let r = ask(&owner, ServerRequest::PressCard { card_id, button: 1, answers: vec![] });
            assert_eq!(r.events.iter().any(|e| matches!(&e.event, ServerEvent::NewMessage { message } if message.content.starts_with("Old maid: everybody is there."))), all_there, "{:?}", r.response);
        }

        // Not where a channel has a use of its own, and nothing typed can look like a result.
        let forum = channels::create_channel(&conn, "help", ChannelType::Text, None, 0).unwrap();
        crate::forums::set(&conn, forum, true).unwrap();
        assert!(matches!(start("coin", "", forum).response, ServerResponse::Error { .. }));
        let count = channels::create_channel(&conn, "count", ChannelType::Text, None, 0).unwrap();
        ask(&owner, ServerRequest::SetHelper { change: HelperChange::Counting { channel: Some(count), start_again: true } });
        for words in ["", "1"] { assert!(matches!(start("roll", words, count).response, ServerResponse::Error { .. })); }
        let r = start("pick", "tea\nPicked: tea, soup", hall);
        assert!(matches!(&r.events[0].event, ServerEvent::NewMessage { message } if message.content.matches("\nPicked:").count() == 1), "{:?}", r.events);

        // Later is always higher, whatever order things come in.
        assert_eq!(card.rev, 3, "joined and two moves");

        // The word filter and slow mode hold here too.
        ask(&owner, ServerRequest::SetWordFilter { filter: farder_protocol::server::WordFilter { words: vec!["spam".into()], ..Default::default() } });
        assert!(matches!(start("pick", "spam, soup", hall).response, ServerResponse::Error { .. }));
        assert!(matches!(start("pick", "salad, soup", hall).response, ServerResponse::Ok));

        assert!(matches!(ask(&bob, ServerRequest::SetHelper { change: HelperChange::Games { on: false } }).response, ServerResponse::Error { .. }));
        assert!(matches!(ask(&owner, ServerRequest::SetHelper { change: HelperChange::Games { on: false } }).response, ServerResponse::Helpers { helpers } if helpers.games == Some(false)));
        assert!(listed().iter().all(|c| c.kind != "game") && crate::games::command(&conn, "coin").unwrap().is_none());
    }

    #[test]
    fn somebody_new_reads_first_and_writes_after_the_right_answer() {
        use farder_protocol::server::{HelperChange, NewcomerCheck};
        let (conn, owner) = setup();
        let state = fake_state();
        let hall = channels::create_channel(&conn, "hall", ChannelType::Text, None, 0).unwrap();
        let old = add_member(&conn, "Old");
        conn.execute("UPDATE members SET joined_at = 1", []).unwrap();
        let ask = |who: &PublicKey, r: ServerRequest| handle_request(&conn, who, who == &owner, r, "", &state).unwrap().response;
        let write = |who: &PublicKey, at: u64| ask(who, ServerRequest::SendMessage { channel_id: at, content: "hello".into(), reply_to: None, attachment_ids: vec![] });
        let set = |who: &PublicKey| ask(who, ServerRequest::SetHelper { change: HelperChange::Check(NewcomerCheck { text: "Be kind.".into(), question: "Which game?".into(), answers: vec!["Chess".into()], since: 0 }) });
        assert!(matches!(set(&old), ServerResponse::Error { .. }));
        assert!(matches!(set(&owner), ServerResponse::Helpers { helpers } if helpers.check.as_ref().is_some_and(|c| c.since > 1)));
        let new = add_member(&conn, "New");
        let dm = channels::create_dm_channel(&conn, &new, &old).unwrap();
        for who in [&owner, &old] { assert!(matches!(write(who, hall), ServerResponse::MessageSent { .. })); }
        for at in [hall, dm] { assert!(matches!(write(&new, at), ServerResponse::Error { reason } if reason == crate::newcomers::FIRST)); }
        assert!(matches!(check_run_command_channel_auth(&conn, &new, false, hall), Ok(Some(_))), "nor with a command");
        // Nor in a roundabout way.
        let ServerResponse::Card { card: box_, .. } = ask(&owner, ServerRequest::PostCard { channel_id: hall, card: farder_protocol::server::NewCard::Suggestions(farder_protocol::server::SuggestionBox { title: "Ideas".into(), text: String::new(), to: None }), card_id: None }) else { panic!() };
        for r in [ServerRequest::PressCard { card_id: box_.id, button: 1, answers: vec!["buy this".into()] }, ServerRequest::CreateThread { message_id: 1, name: Some("buy this".into()) }, ServerRequest::CreateGroup { name: "buy this".into(), members: vec![old.clone()] }, ServerRequest::EditMessage { message_id: 1, new_content: "buy this".into() }] {
            assert!(matches!(ask(&new, r.clone()), ServerResponse::Error { reason } if reason == crate::newcomers::FIRST), "{r:?}");
        }
        assert!(matches!(ask(&new, ServerRequest::FetchHistory { channel_id: hall, before_id: None, limit: 10 }), ServerResponse::History { messages, .. } if messages.len() == 3), "reading is open");
        assert!(matches!(ask(&new, ServerRequest::GetCheck), ServerResponse::Check { check } if check.needed && check.question == "Which game?"));
        assert!(matches!(ask(&new, ServerRequest::PassCheck { answer: "go".into() }), ServerResponse::Error { reason } if !reason.contains("Chess")));
        assert!(matches!(ask(&new, ServerRequest::PassCheck { answer: "chess!".into() }), ServerResponse::Check { check } if !check.needed));
        for at in [hall, dm] { assert!(matches!(write(&new, at), ServerResponse::MessageSent { .. })); }
        // Trying them all out is slow.
        let other = add_member(&conn, "Other");
        for _ in 0..5 { ask(&other, ServerRequest::PassCheck { answer: "x".into() }); }
        assert!(matches!(ask(&other, ServerRequest::PassCheck { answer: "chess".into() }), ServerResponse::Error { reason } if reason.contains("too many tries")));
    }

    #[test]
    fn a_program_writes_buttons_and_alone_hears_who_presses_them() {
        use farder_protocol::server::ProgramButton;
        let (conn, owner) = setup();
        let (bot, other, bob) = (add_member(&conn, "Radio"), add_member(&conn, "Robot"), add_member(&conn, "Bob"));
        let state = fake_state();
        let hall = channels::create_channel(&conn, "hall", ChannelType::Text, None, 0).unwrap();
        let ask = |who: &PublicKey, r: ServerRequest| handle_request(&conn, who, who == &owner, r, "", &state).unwrap();
        let no = |r: HandleResult| match r.response { ServerResponse::Error { reason } => reason, o => panic!("{o:?}") };
        let button = |label: &str, question: Option<&str>| ProgramButton { label: label.into(), colour: None, ask: question.map(Into::into) };
        let write = |text: &str, buttons: Vec<ProgramButton>, card_id| ServerRequest::PostButtons { channel_id: hall, text: text.into(), buttons, card_id };
        assert!(no(ask(&bot, write("Tea?", vec![button("Yes", None)], None))).contains("only an account that a program runs"));
        for p in [&bot, &other] { ask(p, ServerRequest::SayProgram); }

        for (what, text, buttons) in [("no text", " ", vec![button("Yes", None)]), ("no label", "x", vec![button(" ", None)]), ("too many", "x", vec![button("a", None); 11]), ("long", "x", vec![button(&"a".repeat(61), None)]),
            ("colour", "x", vec![ProgramButton { colour: Some("red".into()), ..button("a", None) }]), ("two lines", "x", vec![button("a\nb", None)])] { assert!(matches!(ask(&bot, write(text, buttons, None)).response, ServerResponse::Error { .. }), "{what}"); }
        let made = ask(&bot, write("Tea?", vec![button("Yes", None), button("No", Some("Why not?"))], None));
        let ServerResponse::ButtonsPosted { card_id, message_id } = made.response else { panic!("{:?}", made.response) };
        let shown = made.events.iter().find_map(|e| match &e.event { ServerEvent::NewMessage { message } => Some(message.clone()), _ => None }).unwrap();
        assert_eq!((shown.id, &shown.author, shown.content.as_str(), shown.widget.is_some()), (message_id, &bot, "Tea?\nYes, No", true));

        // Nobody is there to hear it.
        let press = |who: &PublicKey, button: u64, answers: &[&str]| ask(who, ServerRequest::PressCard { card_id, button, answers: answers.iter().map(|a| a.to_string()).collect() });
        assert!(no(press(&bob, 1, &[])).contains("not running"));
        state.lines.write().unwrap().open(*bot.as_bytes(), [1; 32]);
        for (b, answers) in [(0, &[][..]), (3, &[]), (2, &[]), (2, &["  "])] { assert!(matches!(press(&bob, b, answers).response, ServerResponse::Error { .. }), "{b} {answers:?}"); }
        let r = press(&bob, 2, &["I like coffee"]);
        let [BroadcastEvent { target: EventTarget::Members(to), event: ServerEvent::ButtonPressed { button: 2, who, answer, label, .. } }] = &r.events[..] else { panic!("{:?}", r.events) };
        assert_eq!((&to[..], who, answer.as_deref(), label.as_str()), (&[bot.clone()][..], &bob, Some("I like coffee"), "No"));

        // Changed at the very moment somebody presses: the old "Yes" is not the new "Undo".
        let ServerResponse::ButtonsPosted { .. } = ask(&bot, write("Done.", vec![button("Undo", None)], Some(card_id))).response else { panic!() };
        assert!(no(press(&bob, 1, &[])).contains("no longer there"));
        let ServerResponse::Card { card, .. } = ask(&bob, ServerRequest::GetCard { card_id }).response else { panic!() };
        let r = press(&bob, card.buttons[0].id, &[]);
        assert!(matches!(&r.events[..], [BroadcastEvent { event: ServerEvent::ButtonPressed { button: 1, label, .. }, .. }] if label == "Undo"), "{:?}", r.events);

        // Only its own can be changed; with no buttons left there is nothing to press. What stops a message stops these words.
        assert!(matches!(ask(&other, write("Mine now", vec![], Some(card_id))).response, ServerResponse::Error { .. }));
        let r = ask(&bot, write("Coffee.", vec![], Some(card_id)));
        assert!(matches!(r.response, ServerResponse::ButtonsPosted { .. }));
        assert!(r.events.iter().any(|e| matches!(&e.event, ServerEvent::CardUpdated { card } if card.text == "Coffee." && card.buttons.is_empty())));
        assert!(matches!(press(&bob, 1, &[]).response, ServerResponse::Error { .. }));
        conn.execute("UPDATE members SET timeout_until = ?1 WHERE public_key = ?2", rusqlite::params![i64::MAX, bot.as_bytes().as_slice()]).unwrap();
        assert!(matches!(ask(&bot, write("Quiet?", vec![], None)).response, ServerResponse::Error { .. }), "it is in a time-out");
        // Taken away with its message.
        ask(&owner, ServerRequest::DeleteMessage { message_id });
        assert!(matches!(ask(&bob, ServerRequest::GetCard { card_id }).response, ServerResponse::Error { .. }));
    }

    #[test]
    fn what_people_say_about_themselves_is_theirs_and_the_newest_wins() {
        use farder_crypto::about::SignedAbout;
        let (conn, _owner) = setup();
        let (me, other) = (farder_crypto::identity::Keypair::generate(), farder_crypto::identity::Keypair::generate());
        for k in [&me, &other] { members::register_member(&conn, &k.public_key(), "Somebody").unwrap(); }
        let ask = |who: &farder_crypto::identity::Keypair, r| handle_request(&conn, &who.public_key(), false, r, "", &fake_state()).unwrap().response;
        let set = |who, about: SignedAbout| ask(who, ServerRequest::SetAbout { about: about.to_bytes() });
        let get = |who| match ask(who, ServerRequest::GetAbout { member_key: me.public_key() }) { ServerResponse::About { about, writing_since } => (about, writing_since), o => panic!("{o:?}") };
        assert_eq!(get(&other), (None, None));
        let tea = SignedAbout::new(&me, "tea".into(), "#112233".into(), 100);
        assert!(matches!(set(&me, tea.clone()), ServerResponse::Ok));
        assert!(matches!(set(&other, tea.clone()), ServerResponse::Error { .. }), "somebody else's words");
        assert!(matches!(set(&me, SignedAbout::new(&me, "older".into(), String::new(), 99)), ServerResponse::Error { reason } if reason.contains("newer")));
        assert!(matches!(set(&me, SignedAbout::new(&me, "far".into(), String::new(), crate::db::now() + 200_000)), ServerResponse::Error { reason } if reason.contains("clock")));
        let dm = channels::create_dm_channel(&conn, &me.public_key(), &other.public_key()).unwrap();
        assert_eq!(get(&other), (Some(tea.to_bytes()), None), "a chat with nothing in it is no date");
        for (said, at) in [("hi", 500), ("again", 700)] { messages::insert_message_with_ts(&conn, dm, &me.public_key(), said, None, at).unwrap(); }
        assert_eq!(get(&other).1, Some(500));
        let third = add_member(&conn, "Third");
        match handle_request(&conn, &third, false, ServerRequest::GetAbout { member_key: me.public_key() }, "", &fake_state()).unwrap().response {
            ServerResponse::About { writing_since: None, .. } => {} o => panic!("that is between the two: {o:?}"),
        }
    }

    #[test]
    fn test_update_profile_rejects_wrong_key() {
        let (conn, _owner_pk) = setup();
        let kp_signer = farder_crypto::identity::Keypair::generate();
        let mallory = add_member(&conn, "Mallory");
        let blob = make_profile(&kp_signer, None);

        let result = handle_request(
            &conn, &mallory, false,
            ServerRequest::UpdateProfile { profile: blob },
            "", &fake_state(),
        ).unwrap();
        assert!(matches!(result.response, ServerResponse::Error { .. }));
        assert!(members::get_member_profile(&conn, &mallory).unwrap().is_none());
    }

    #[test]
    fn test_update_profile_rejects_tampered_and_oversize_status() {
        let (conn, _owner_pk) = setup();
        let kp = farder_crypto::identity::Keypair::generate();
        members::register_member(&conn, &kp.public_key(), "Tester").unwrap();

        let mut blob = make_profile(&kp, Some("ok"));
        let mid = blob.len() / 2;
        blob[mid] ^= 0xFF;
        let result = handle_request(
            &conn, &kp.public_key(), false,
            ServerRequest::UpdateProfile { profile: blob },
            "", &fake_state(),
        ).unwrap();
        assert!(matches!(result.response, ServerResponse::Error { .. }));

        let long = "x".repeat(129);
        let blob = make_profile(&kp, Some(&long));
        let result = handle_request(
            &conn, &kp.public_key(), false,
            ServerRequest::UpdateProfile { profile: blob },
            "", &fake_state(),
        ).unwrap();
        assert!(matches!(result.response, ServerResponse::Error { .. }));

        // Third leg: display_name of 129 chars should be rejected.
        let long_name = "y".repeat(129);
        let blob = farder_crypto::profile::SignedProfile::create(
            &kp, long_name, None, None,
        ).to_bytes();
        let result = handle_request(
            &conn, &kp.public_key(), false,
            ServerRequest::UpdateProfile { profile: blob },
            "", &fake_state(),
        ).unwrap();
        assert!(matches!(result.response, ServerResponse::Error { .. }));
    }

    #[test]
    fn test_get_member_profile_roundtrip_and_members_hash() {
        let (conn, owner_pk) = setup();
        let kp = farder_crypto::identity::Keypair::generate();
        members::register_member(&conn, &kp.public_key(), "Tester").unwrap();
        let blob = make_profile(&kp, None);
        let hash = farder_crypto::profile::profile_hash_hex(&blob);
        handle_request(
            &conn, &kp.public_key(), false,
            ServerRequest::UpdateProfile { profile: blob.clone() },
            "", &fake_state(),
        ).unwrap();

        let result = handle_request(
            &conn, &owner_pk, true,
            ServerRequest::GetMemberProfile { member_key: kp.public_key() },
            "", &fake_state(),
        ).unwrap();
        match result.response {
            ServerResponse::MemberProfile { member_key, profile } => {
                assert_eq!(member_key, kp.public_key());
                assert_eq!(profile.as_deref(), Some(&blob[..]));
            }
            other => panic!("expected MemberProfile, got {:?}", other),
        }

        let result = handle_request(
            &conn, &owner_pk, true, ServerRequest::GetMembers, "", &fake_state(),
        ).unwrap();
        match result.response {
            ServerResponse::Members { members: infos } => {
                let me = infos.iter().find(|m| m.public_key == kp.public_key()).unwrap();
                assert_eq!(me.profile_hash.as_deref(), Some(hash.as_str()));
            }
            other => panic!("expected Members, got {:?}", other),
        }
    }

    #[test]
    fn test_update_profile_rejects_oversize_blob() {
        let (conn, _owner_pk) = setup();
        let kp = farder_crypto::identity::Keypair::generate();
        members::register_member(&conn, &kp.public_key(), "Tester").unwrap();
        // A signed profile whose avatar pushes the whole blob past 2.5 MB.
        let blob = farder_crypto::profile::SignedProfile::create(
            &kp, "Tester".to_string(), Some(vec![0u8; 2_700_000]), None,
        ).to_bytes();
        assert!(blob.len() > 2_621_440);
        let result = handle_request(
            &conn, &kp.public_key(), false,
            ServerRequest::UpdateProfile { profile: blob },
            "", &fake_state(),
        ).unwrap();
        assert!(matches!(result.response, ServerResponse::Error { .. }));
        assert!(members::get_member_profile(&conn, &kp.public_key()).unwrap().is_none());
    }

    #[test]
    fn test_update_profile_rejects_invalid_avatar_bytes() {
        let (conn, _owner_pk) = setup();
        let kp = farder_crypto::identity::Keypair::generate();
        members::register_member(&conn, &kp.public_key(), "Tester").unwrap();
        // Garbage avatar bytes (not a valid image) inside a correctly signed profile.
        let blob = farder_crypto::profile::SignedProfile::create(
            &kp, "Tester".to_string(), Some(vec![0xABu8; 1024]), None,
        ).to_bytes();
        let result = handle_request(
            &conn, &kp.public_key(), false,
            ServerRequest::UpdateProfile { profile: blob },
            "", &fake_state(),
        ).unwrap();
        assert!(matches!(result.response, ServerResponse::Error { .. }));
        assert!(members::get_member_profile(&conn, &kp.public_key()).unwrap().is_none());
    }

    #[test]
    fn test_update_profile_accepts_valid_png_avatar() {
        let (conn, _owner_pk) = setup();
        let kp = farder_crypto::identity::Keypair::generate();
        members::register_member(&conn, &kp.public_key(), "Tester").unwrap();
        // Encode a real 1x1 PNG with the image crate (already a dependency).
        let mut png_bytes: Vec<u8> = Vec::new();
        let img = image::RgbaImage::new(1, 1);
        img.write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png).unwrap();
        let blob = farder_crypto::profile::SignedProfile::create(
            &kp, "Tester".to_string(), Some(png_bytes), Some("with avatar".to_string()),
        ).to_bytes();
        let result = handle_request(
            &conn, &kp.public_key(), false,
            ServerRequest::UpdateProfile { profile: blob.clone() },
            "", &fake_state(),
        ).unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_eq!(members::get_member_profile(&conn, &kp.public_key()).unwrap().as_deref(), Some(&blob[..]));
    }

    // -----------------------------------------------------------------------
    // UpdatePresence tests
    // -----------------------------------------------------------------------

    fn make_presence() -> farder_protocol::server::Presence {
        farder_protocol::server::Presence {
            kind: farder_protocol::server::PresenceKind::Music,
            details: "Song Title".to_string(),
            state: Some("Artist Name".to_string()),
        }
    }

    #[test]
    fn test_update_presence_some_stores_and_broadcasts() {
        let (conn, owner_pk) = setup();
        let state = fake_state();
        let presence = make_presence();

        let result = handle_request(
            &conn, &owner_pk, true,
            ServerRequest::UpdatePresence { presence: Some(presence.clone()), availability: None },
            "", &state,
        ).unwrap();

        assert!(matches!(result.response, ServerResponse::Ok), "expected Ok");
        assert_eq!(result.events.len(), 1, "should have one broadcast event");

        match &result.events[0] {
            BroadcastEvent { target: EventTarget::All, event: ServerEvent::MemberPresenceUpdated { public_key, presence: p, .. } } => {
                assert_eq!(public_key, &owner_pk, "broadcast pk should be authenticated sender");
                assert_eq!(p.as_ref(), Some(&presence));
            }
            other => panic!("unexpected event: {:?}", other),
        }

        // Confirm presence is stored in the map under the sender's key.
        let stored = state.presences.read().unwrap().get(owner_pk.as_bytes()).cloned();
        assert_eq!(stored, Some(presence));
    }

    #[test]
    fn availability_is_kept_told_and_listed_and_only_two_words_exist() {
        let (conn, owner_pk) = setup();
        let state = fake_state();
        let set = |a: Option<&str>| handle_request(&conn, &owner_pk, true,
            ServerRequest::UpdatePresence { presence: None, availability: a.map(String::from) }, "", &state).unwrap();
        let listed = || match handle_request(&conn, &owner_pk, true, ServerRequest::GetMembers, "", &state).unwrap().response {
            ServerResponse::Members { members } => members.into_iter().find(|m| m.public_key == owner_pk).unwrap().availability,
            other => panic!("{other:?}"),
        };
        let r = set(Some("busy"));
        assert!(matches!(&r.events[0].event, ServerEvent::MemberPresenceUpdated { availability: Some(a), .. } if a == "busy"));
        assert_eq!(listed().as_deref(), Some("busy"));
        let r = set(Some("<b>anything</b>"));
        assert!(matches!(r.response, ServerResponse::Error { .. }) && r.events.is_empty());
        assert_eq!(listed().as_deref(), Some("busy"), "a refused one changes nothing");
        std::thread::sleep(std::time::Duration::from_millis(1100)); // two a second is the limit
        set(None);
        assert_eq!(listed(), None);
    }

    #[test]
    fn test_update_presence_none_removes_and_broadcasts() {
        let (conn, owner_pk) = setup();
        let state = fake_state();
        let presence = make_presence();

        // First set a presence.
        handle_request(
            &conn, &owner_pk, true,
            ServerRequest::UpdatePresence { presence: Some(presence), availability: None },
            "", &state,
        ).unwrap();
        assert!(state.presences.read().unwrap().contains_key(owner_pk.as_bytes()));

        // Now clear it.
        let result = handle_request(
            &conn, &owner_pk, true,
            ServerRequest::UpdatePresence { presence: None, availability: None },
            "", &state,
        ).unwrap();

        assert!(matches!(result.response, ServerResponse::Ok));
        assert_eq!(result.events.len(), 1);
        match &result.events[0] {
            BroadcastEvent { target: EventTarget::All, event: ServerEvent::MemberPresenceUpdated { public_key, presence: p, .. } } => {
                assert_eq!(public_key, &owner_pk);
                assert!(p.is_none(), "broadcast presence should be None");
            }
            other => panic!("unexpected event: {:?}", other),
        }
        // Confirm removed from map.
        assert!(state.presences.read().unwrap().get(owner_pk.as_bytes()).is_none());
    }

    #[test]
    fn test_update_presence_details_too_long_returns_error() {
        let (conn, owner_pk) = setup();
        let state = fake_state();
        let presence = farder_protocol::server::Presence {
            kind: farder_protocol::server::PresenceKind::Game,
            details: "x".repeat(129),
            state: None,
        };

        let result = handle_request(
            &conn, &owner_pk, true,
            ServerRequest::UpdatePresence { presence: Some(presence), availability: None },
            "", &state,
        ).unwrap();

        assert!(matches!(result.response, ServerResponse::Error { .. }), "expected Error for overlong details");
        // Nothing should be stored.
        assert!(state.presences.read().unwrap().get(owner_pk.as_bytes()).is_none());
    }

    #[test]
    fn test_update_presence_state_too_long_returns_error() {
        let (conn, owner_pk) = setup();
        let state = fake_state();
        let presence = farder_protocol::server::Presence {
            kind: farder_protocol::server::PresenceKind::Music,
            details: "Track".to_string(),
            state: Some("a".repeat(129)),
        };

        let result = handle_request(
            &conn, &owner_pk, true,
            ServerRequest::UpdatePresence { presence: Some(presence), availability: None },
            "", &state,
        ).unwrap();

        assert!(matches!(result.response, ServerResponse::Error { .. }), "expected Error for overlong state");
        assert!(state.presences.read().unwrap().get(owner_pk.as_bytes()).is_none());
    }

    #[test]
    fn test_get_members_includes_stored_presence() {
        let (conn, owner_pk) = setup();
        let state = fake_state();
        let presence = make_presence();

        // Store presence for owner.
        handle_request(
            &conn, &owner_pk, true,
            ServerRequest::UpdatePresence { presence: Some(presence.clone()), availability: None },
            "", &state,
        ).unwrap();

        let result = handle_request(
            &conn, &owner_pk, true,
            ServerRequest::GetMembers,
            "", &state,
        ).unwrap();

        match result.response {
            ServerResponse::Members { members: infos } => {
                let me = infos.iter().find(|m| m.public_key == owner_pk).unwrap();
                assert_eq!(me.presence.as_ref(), Some(&presence), "GetMembers should include stored presence");
            }
            other => panic!("expected Members, got {:?}", other),
        }
    }

    #[test]
    fn test_update_presence_keyed_to_authenticated_sender() {
        let (conn, owner_pk) = setup();
        let alice = add_member(&conn, "Alice");
        let bob = add_member(&conn, "Bob");
        let alice_state = fake_state();
        let presence = make_presence();

        // Alice sets her presence; it should be stored under Alice's key, NOT Bob's.
        handle_request(
            &conn, &alice, false,
            ServerRequest::UpdatePresence { presence: Some(presence.clone()), availability: None },
            "", &alice_state,
        ).unwrap();

        assert_eq!(alice_state.presences.read().unwrap().get(alice.as_bytes()).cloned(), Some(presence.clone()));
        assert!(alice_state.presences.read().unwrap().get(bob.as_bytes()).is_none(), "Bob should have no presence");
        assert!(alice_state.presences.read().unwrap().get(owner_pk.as_bytes()).is_none(), "owner should have no presence");
    }

    // -----------------------------------------------------------------------
    // SubmitEvent integration tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_submit_event_accept_and_broadcast() {
        use crate::event_ingest;
        use farder_crypto::event_log::{DeviceCert, Event, EventPayload as EP, Genesis};
        use farder_crypto::event_log_state::LogState;

        // Build the state: open in-memory db with roles + owner member.
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();

        // Set up @everyone role so members can be created.
        let everyone_id = members::create_role(
            &conn,
            "@everyone",
            permissions::DEFAULT_EVERYONE,
            None,
            0,
            true,
            false,
        )
        .unwrap();

        // Owner keypair and device keypair.
        let owner_kp = Keypair::generate();
        let dev_kp = Keypair::generate();

        // Register the owner as a server member so get_message works.
        members::register_member(&conn, &owner_kp.public_key(), "Owner").unwrap();
        members::assign_role(&conn, &owner_kp.public_key(), everyone_id).unwrap();

        // Create genesis and initialize log state.
        let g = Genesis {
            version: 1,
            name: "t".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));

        // Create a channel so MessagePosted channel_id validation succeeds.
        let channel_id = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();

        // Build event chain: owner DeviceAuthorized, then MessagePosted.
        let cert = DeviceCert::create(&owner_kp, &dev_kp.public_key(), 1);
        let da = Event::next(
            &dev_kp,
            owner_kp.public_key(),
            g.server_id(),
            None,
            0,
            1,
            EP::DeviceAuthorized { cert },
        );
        let msg = Event::next(
            &dev_kp,
            owner_kp.public_key(),
            g.server_id(),
            Some(&da),
            1,
            2,
            EP::MessagePosted {
                channel_id,
                content: "hello from event log".into(),
                reply_to: None,
                attachments: vec![],
            },
        );

        // Submit DeviceAuthorized — should be accepted.
        let da_result = handle_request(
            &conn,
            &owner_kp.public_key(),
            true,
            ServerRequest::SubmitEvent { event: da.clone() },
            "",
            &state,
        )
        .unwrap();
        match da_result.response {
            ServerResponse::EventAccepted { event_hash, .. } => {
                assert_eq!(event_hash, da.hash(), "DA event_hash should match");
            }
            other => panic!("expected EventAccepted for DeviceAuthorized, got {:?}", other),
        }
        // DA produces no NewMessage broadcast.
        assert!(da_result.events.is_empty(), "DeviceAuthorized should not produce broadcast events");

        // Submit MessagePosted — should be accepted with a NewMessage broadcast.
        let msg_result = handle_request(
            &conn,
            &owner_kp.public_key(),
            true,
            ServerRequest::SubmitEvent { event: msg.clone() },
            "",
            &state,
        )
        .unwrap();
        match &msg_result.response {
            ServerResponse::EventAccepted { event_hash, .. } => {
                assert_eq!(*event_hash, msg.hash(), "MessagePosted event_hash should match");
            }
            other => panic!("expected EventAccepted for MessagePosted, got {:?}", other),
        }
        // Should have exactly one NewMessage broadcast.
        assert_eq!(msg_result.events.len(), 1, "should have one broadcast event for MessagePosted");
        match &msg_result.events[0].event {
            ServerEvent::NewMessage { .. } => {}
            other => panic!("expected NewMessage broadcast, got {:?}", other),
        }

        // The messages table should have one row with the correct event_hash.
        let (content, eh): (String, String) = conn
            .query_row(
                "SELECT content, event_hash FROM messages WHERE event_hash = ?1",
                rusqlite::params![msg.hash()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .expect("message row should exist in messages table");
        assert_eq!(content, "hello from event log");
        assert_eq!(eh, msg.hash());
    }

    #[test]
    fn test_submit_event_no_genesis_returns_error() {
        use farder_crypto::event_log::{DeviceCert, Event, EventPayload as EP, Genesis};

        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();

        // Do NOT initialize log_state — it stays None.
        let owner_kp = Keypair::generate();
        let dev_kp = Keypair::generate();
        let g = Genesis {
            version: 1,
            name: "t".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        let cert = DeviceCert::create(&owner_kp, &dev_kp.public_key(), 1);
        let da = Event::next(
            &dev_kp,
            owner_kp.public_key(),
            g.server_id(),
            None,
            0,
            1,
            EP::DeviceAuthorized { cert },
        );

        let result = handle_request(
            &conn,
            &owner_kp.public_key(),
            true,
            ServerRequest::SubmitEvent { event: da },
            "",
            &state,
        )
        .unwrap();
        match result.response {
            ServerResponse::Error { reason } => {
                assert!(reason.contains("no genesis"), "expected 'no genesis' in error, got: {}", reason);
            }
            other => panic!("expected Error response, got {:?}", other),
        }
    }

    #[test]
    fn test_submit_event_non_member_rejected() {
        // Note: DeviceAuthorized for any identity is accepted by the log (it's the
        // device-bootstrap mechanism; anyone may register their own device). The
        // membership restriction fires for MessagePosted. This test verifies that a
        // stranger who registered their device but was never added as a member cannot
        // post a message.
        use crate::event_ingest;
        use farder_crypto::event_log::{DeviceCert, Event, EventPayload as EP, Genesis};
        use farder_crypto::event_log_state::LogState;

        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();

        members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();

        let owner_kp = Keypair::generate();
        let g = Genesis {
            version: 1,
            name: "t".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));

        let channel_id = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();

        // Stranger registers their device (DeviceAuthorized succeeds — anyone can do
        // this; it adds the device to the log but does NOT make them a member).
        let stranger_kp = Keypair::generate();
        let stranger_dev_kp = Keypair::generate();
        let stranger_cert = DeviceCert::create(&stranger_kp, &stranger_dev_kp.public_key(), 1);
        let stranger_da = Event::next(
            &stranger_dev_kp,
            stranger_kp.public_key(),
            g.server_id(),
            None,
            0,
            1,
            EP::DeviceAuthorized { cert: stranger_cert },
        );

        let da_result = handle_request(
            &conn,
            &stranger_kp.public_key(),
            false,
            ServerRequest::SubmitEvent { event: stranger_da.clone() },
            "",
            &state,
        )
        .unwrap();
        // DeviceAuthorized accepted — the stranger's device is registered.
        match da_result.response {
            ServerResponse::EventAccepted { .. } => {}
            other => panic!("expected EventAccepted for stranger's DeviceAuthorized, got {:?}", other),
        }

        // Now try a MessagePosted from the stranger's device — rejected because
        // the stranger is not a member (only their device is registered).
        let stranger_msg = Event::next(
            &stranger_dev_kp,
            stranger_kp.public_key(),
            g.server_id(),
            Some(&stranger_da),
            1,
            2,
            EP::MessagePosted {
                channel_id,
                content: "hacked".into(),
                reply_to: None,
                attachments: vec![],
            },
        );

        let msg_result = handle_request(
            &conn,
            &stranger_kp.public_key(),
            false,
            ServerRequest::SubmitEvent { event: stranger_msg },
            "",
            &state,
        )
        .unwrap();
        match msg_result.response {
            ServerResponse::Error { reason } => {
                assert!(
                    reason.contains("event rejected"),
                    "expected 'event rejected' in error, got: {}",
                    reason
                );
            }
            other => panic!("expected Error for non-member MessagePosted, got {:?}", other),
        }
    }

    #[test]
    fn non_member_is_gated_from_content_but_can_bootstrap() {
        use crate::event_ingest;
        use farder_crypto::event_log::Genesis;
        use farder_crypto::event_log_state::LogState;

        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();

        members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();

        let owner_kp = Keypair::generate();
        let everyone_id: u64 = conn
            .query_row("SELECT id FROM roles WHERE name = '@everyone'", [], |row| {
                Ok(row.get::<_, i64>(0)? as u64)
            })
            .unwrap();
        members::register_member(&conn, &owner_kp.public_key(), "Owner").unwrap();
        members::assign_role(&conn, &owner_kp.public_key(), everyone_id).unwrap();

        let g = Genesis {
            version: 1,
            name: "mesh-test".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));

        // A stranger who is NOT a log member.
        let stranger = Keypair::generate().public_key();

        // Gated request (FetchHistory) is rejected for the non-member.
        let r = handle_request(
            &conn,
            &stranger,
            false,
            ServerRequest::FetchHistory { channel_id: 1, before_id: None, limit: 50 },
            "",
            &state,
        )
        .unwrap();
        assert!(
            matches!(r.response, ServerResponse::Error { .. }),
            "non-member must be denied content"
        );

        // The owner (a log member) is allowed.
        let r2 = handle_request(
            &conn,
            &owner_kp.public_key(),
            true,
            ServerRequest::FetchHistory { channel_id: 1, before_id: None, limit: 50 },
            "",
            &state,
        )
        .unwrap();
        assert!(
            !matches!(&r2.response, ServerResponse::Error { reason } if reason.contains("member")),
            "a log member must not be gated"
        );

        // Allow-listed bootstrap request (GetServerInfo) is permitted for the non-member.
        let r3 = handle_request(
            &conn,
            &stranger,
            false,
            ServerRequest::GetServerInfo,
            "",
            &state,
        )
        .unwrap();
        assert!(
            !matches!(&r3.response, ServerResponse::Error { reason } if reason.contains("member")),
            "bootstrap requests must stay open to non-members"
        );
    }

    #[test]
    fn test_submit_event_bad_channel_rejected() {
        use crate::event_ingest;
        use farder_crypto::event_log::{DeviceCert, Event, EventPayload as EP, Genesis};
        use farder_crypto::event_log_state::LogState;

        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();

        members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();

        let owner_kp = Keypair::generate();
        let dev_kp = Keypair::generate();
        let g = Genesis {
            version: 1,
            name: "t".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));

        // Create channel (id will be 1), then we'll post to id=999 which doesn't exist.
        channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();

        // Authorize the owner's device first.
        let cert = DeviceCert::create(&owner_kp, &dev_kp.public_key(), 1);
        let da = Event::next(
            &dev_kp,
            owner_kp.public_key(),
            g.server_id(),
            None,
            0,
            1,
            EP::DeviceAuthorized { cert },
        );
        handle_request(
            &conn,
            &owner_kp.public_key(),
            true,
            ServerRequest::SubmitEvent { event: da.clone() },
            "",
            &state,
        )
        .unwrap();

        // Now post to a non-existent channel 999.
        let bad_msg = Event::next(
            &dev_kp,
            owner_kp.public_key(),
            g.server_id(),
            Some(&da),
            1,
            2,
            EP::MessagePosted {
                channel_id: 999,
                content: "bad channel".into(),
                reply_to: None,
                attachments: vec![],
            },
        );

        let result = handle_request(
            &conn,
            &owner_kp.public_key(),
            true,
            ServerRequest::SubmitEvent { event: bad_msg },
            "",
            &state,
        )
        .unwrap();
        match result.response {
            ServerResponse::Error { reason } => {
                assert_eq!(reason, "channel not found", "expected 'channel not found', got: {}", reason);
            }
            other => panic!("expected Error for bad channel, got {:?}", other),
        }
    }

    #[test]
    fn submit_event_with_valid_attachment_materializes_row() {
        use crate::event_ingest;
        use farder_crypto::event_log::{AttachmentCap, DeviceCert, Event, EventPayload as EP, Genesis};
        use farder_crypto::event_log_state::LogState;

        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();

        let everyone_id = members::create_role(
            &conn,
            "@everyone",
            permissions::DEFAULT_EVERYONE,
            None,
            0,
            true,
            false,
        )
        .unwrap();

        let owner_kp = Keypair::generate();
        let dev_kp = Keypair::generate();

        members::register_member(&conn, &owner_kp.public_key(), "Owner").unwrap();
        members::assign_role(&conn, &owner_kp.public_key(), everyone_id).unwrap();

        let g = Genesis {
            version: 1,
            name: "t".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));
        *state.genesis.lock().unwrap() = Some(g.clone());

        let channel_id = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();

        let cert = DeviceCert::create(&owner_kp, &dev_kp.public_key(), 1);
        let da = Event::next(
            &dev_kp,
            owner_kp.public_key(),
            g.server_id(),
            None,
            0,
            1,
            EP::DeviceAuthorized { cert },
        );

        // Submit DeviceAuthorized to advance log state.
        handle_request(
            &conn,
            &owner_kp.public_key(),
            true,
            ServerRequest::SubmitEvent { event: da.clone() },
            "",
            &state,
        )
        .unwrap();

        // Insert a blob owned by the owner.
        conn.execute(
            "INSERT INTO files (hash, size, mime_type, original_name, uploaded_by, uploaded_at, ref_count) \
             VALUES ('cafef00d', 5, 'image/png', 'pic.png', ?1, 1, 0)",
            rusqlite::params![owner_kp.public_key().as_bytes().as_slice()],
        )
        .unwrap();

        // Build a MessagePosted carrying a matching cap, chained after the device-auth event.
        let cap = AttachmentCap {
            content_hash: "cafef00d".into(),
            declared_type: "image/png".into(),
            size: 5,
            uploader: owner_kp.public_key(),
        };
        let msg = Event::next(
            &dev_kp,
            owner_kp.public_key(),
            g.server_id(),
            Some(&da),
            1,
            2,
            EP::MessagePosted {
                channel_id,
                content: "look".into(),
                reply_to: None,
                attachments: vec![cap],
            },
        );

        let result = handle_request(
            &conn,
            &owner_kp.public_key(),
            true,
            ServerRequest::SubmitEvent { event: msg.clone() },
            "",
            &state,
        )
        .unwrap();
        assert!(
            matches!(result.response, ServerResponse::EventAccepted { .. }),
            "expected acceptance, got {:?}",
            result.response
        );

        // The message_attachments row exists and points at the blob.
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM message_attachments ma JOIN files f ON f.id = ma.file_id WHERE f.hash = 'cafef00d'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn submit_event_attachment_redacted_takes_down_blob() {
        use crate::event_ingest;
        use farder_crypto::event_log::{AttachmentCap, DeviceCert, Event, EventPayload as EP, Genesis};
        use farder_crypto::event_log_state::LogState;

        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();

        let everyone_id = members::create_role(
            &conn,
            "@everyone",
            permissions::DEFAULT_EVERYONE,
            None,
            0,
            true,
            false,
        )
        .unwrap();

        let owner_kp = Keypair::generate();
        let dev_kp = Keypair::generate();

        members::register_member(&conn, &owner_kp.public_key(), "Owner").unwrap();
        members::assign_role(&conn, &owner_kp.public_key(), everyone_id).unwrap();

        let g = Genesis {
            version: 1,
            name: "t".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));
        *state.genesis.lock().unwrap() = Some(g.clone());

        let channel_id = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();

        let cert = DeviceCert::create(&owner_kp, &dev_kp.public_key(), 1);
        let da = Event::next(
            &dev_kp,
            owner_kp.public_key(),
            g.server_id(),
            None,
            0,
            1,
            EP::DeviceAuthorized { cert },
        );

        // Submit DeviceAuthorized to advance log state.
        handle_request(
            &conn,
            &owner_kp.public_key(),
            true,
            ServerRequest::SubmitEvent { event: da.clone() },
            "",
            &state,
        )
        .unwrap();

        // Insert a blob owned by the owner.
        conn.execute(
            "INSERT INTO files (hash, size, mime_type, original_name, uploaded_by, uploaded_at, ref_count) \
             VALUES ('cafef00d', 5, 'image/png', 'pic.png', ?1, 1, 0)",
            rusqlite::params![owner_kp.public_key().as_bytes().as_slice()],
        )
        .unwrap();

        // Build a MessagePosted carrying a matching cap, chained after the device-auth event.
        let cap = AttachmentCap {
            content_hash: "cafef00d".into(),
            declared_type: "image/png".into(),
            size: 5,
            uploader: owner_kp.public_key(),
        };
        let msg = Event::next(
            &dev_kp,
            owner_kp.public_key(),
            g.server_id(),
            Some(&da),
            1,
            2,
            EP::MessagePosted {
                channel_id,
                content: "look".into(),
                reply_to: None,
                attachments: vec![cap],
            },
        );

        handle_request(
            &conn,
            &owner_kp.public_key(),
            true,
            ServerRequest::SubmitEvent { event: msg.clone() },
            "",
            &state,
        )
        .unwrap();

        // Now submit AttachmentRedacted chained from the MessagePosted.
        let redact = Event::next(
            &dev_kp,
            owner_kp.public_key(),
            g.server_id(),
            Some(&msg),
            2,
            3,
            EP::AttachmentRedacted { content_hash: "cafef00d".into() },
        );

        let result = handle_request(
            &conn,
            &owner_kp.public_key(),
            true,
            ServerRequest::SubmitEvent { event: redact },
            "",
            &state,
        )
        .unwrap();
        assert!(
            matches!(result.response, ServerResponse::EventAccepted { .. }),
            "expected acceptance, got {:?}",
            result.response
        );

        // files.redacted_by set, message_attachments row still present.
        let redacted_by: Option<Vec<u8>> = conn
            .query_row(
                "SELECT redacted_by FROM files WHERE hash = 'cafef00d'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(redacted_by.is_some(), "redacted_by should be set");

        let att_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM message_attachments ma JOIN files f ON f.id = ma.file_id WHERE f.hash = 'cafef00d'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(att_count, 1, "message_attachments row should still exist");
    }

    /// Speech garbling end to end through the real request path: a moderator
    /// garbles a member, that member's next messages carry the mark in the row
    /// and in the broadcast, the rule ends on schedule, the moderation audit log
    /// records it, and only the people a rule concerns can see it.
    #[test]
    fn a_moderation_garble_reaches_the_row_the_broadcast_the_audit_log_and_only_the_right_eyes() {
        use crate::event_ingest;
        use farder_crypto::event_log::{DeviceCert, Event, EventPayload as EP, Genesis};
        use farder_crypto::event_log_state::LogState;

        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();
        let everyone_id = members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();

        let owner = Keypair::generate();
        let owner_dev = Keypair::generate();
        let g = Genesis { version: 1, name: "garble".into(), owner: owner.public_key(), created_at: 1, nonce: [0u8; 16] };
        event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));
        *state.genesis.lock().unwrap() = Some(g.clone());
        members::register_member(&conn, &owner.public_key(), "Owner").unwrap();
        members::assign_role(&conn, &owner.public_key(), everyone_id).unwrap();
        let channel_id = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();

        let submit = |who: &Keypair, is_owner: bool, ev: &Event| {
            handle_request(&conn, &who.public_key(), is_owner, ServerRequest::SubmitEvent { event: ev.clone() }, "", &state).unwrap()
        };
        let accepted = |r: &HandleResult| matches!(r.response, ServerResponse::EventAccepted { .. });

        // Owner: device, then an open invite.
        let cert = DeviceCert::create(&owner, &owner_dev.public_key(), 1);
        let mut owner_prev = Event::next(&owner_dev, owner.public_key(), g.server_id(), None, 0, 1, EP::DeviceAuthorized { cert });
        assert!(accepted(&submit(&owner, true, &owner_prev)));
        let inv = Event::next(&owner_dev, owner.public_key(), g.server_id(), Some(&owner_prev), 1, 2,
            EP::InviteCreated { code_hash: "h".into(), max_uses: 10, expires_at: 9_999_999_999, requires_approval: false });
        assert!(accepted(&submit(&owner, true, &inv)));
        owner_prev = inv.clone();

        // Two members join through the real path.
        let mut join = |name: &str| -> (Keypair, Keypair, Event) {
            let kp = Keypair::generate();
            let dev = Keypair::generate();
            members::register_member(&conn, &kp.public_key(), name).unwrap();
            members::assign_role(&conn, &kp.public_key(), everyone_id).unwrap();
            let cert = DeviceCert::create(&kp, &dev.public_key(), 1);
            let da = Event::next(&dev, kp.public_key(), g.server_id(), None, 0, 3, EP::DeviceAuthorized { cert });
            assert!(accepted(&submit(&kp, false, &da)));
            let j = Event::next(&dev, kp.public_key(), g.server_id(), Some(&da), 1, 4,
                EP::MemberJoined { member: kp.public_key(), invite: inv.hash() });
            assert!(accepted(&submit(&kp, false, &j)), "{name} joins");
            (kp, dev, j)
        };
        let (alice, alice_dev, mut alice_prev) = join("Alice");
        let (bob, _bob_dev, _) = join("Bob");

        // Owner garbles Alice for 2 messages.
        let garble = Event::next(&owner_dev, owner.public_key(), g.server_id(), Some(&owner_prev), 2, 5,
            EP::GarbleSet { target: alice.public_key(), mode: "bark".into(), phrase: "".into(), messages: 2, consensual: false });
        let r = submit(&owner, true, &garble);
        assert!(accepted(&r), "owner may garble: {:?}", r.response);
        assert!(
            r.events.iter().any(|e| matches!(&e.event, ServerEvent::GarbleChanged { target } if *target == alice.public_key())),
            "everyone is told a garble changed"
        );
        let audit_ev = r.events.iter().find_map(|e| match &e.event {
            ServerEvent::AuditEventCreated { event } => Some(event.clone()),
            _ => None,
        }).expect("a moderation garble is audited");
        assert_eq!(audit_ev.action, "garble_set");

        // Who may see the rule: the target, the setter (owner) -- not Bob.
        let state_for = |who: &Keypair, is_owner: bool| -> usize {
            match handle_request(&conn, &who.public_key(), is_owner, ServerRequest::GetGarbleState, "", &state).unwrap().response {
                ServerResponse::GarbleState { rules, .. } => rules.len(),
                other => panic!("expected GarbleState, got {other:?}"),
            }
        };
        assert_eq!(state_for(&alice, false), 1, "the target sees it");
        assert_eq!(state_for(&owner, true), 1, "the setter sees it");
        assert_eq!(state_for(&bob, false), 0, "a bystander does not learn it exists");
        let can_moderate = |who: &Keypair, is_owner: bool| -> bool {
            match handle_request(&conn, &who.public_key(), is_owner, ServerRequest::GetGarbleState, "", &state).unwrap().response {
                ServerResponse::GarbleState { can_moderate, .. } => can_moderate,
                other => panic!("expected GarbleState, got {other:?}"),
            }
        };
        assert!(can_moderate(&owner, true), "the owner may start a moderation garble");
        assert!(!can_moderate(&alice, false) && !can_moderate(&bob, false), "ordinary members may not");

        // Alice's first two messages are marked, the third is not.
        let mut post = |text: &str, n: u64| -> MessageInfo {
            let ev = Event::next(&alice_dev, alice.public_key(), g.server_id(), Some(&alice_prev), 10 + n, 20 + n,
                EP::MessagePosted { channel_id, content: text.into(), reply_to: None, attachments: vec![] });
            let r = submit(&alice, false, &ev);
            assert!(accepted(&r), "{:?}", r.response);
            alice_prev = ev;
            r.events.iter().find_map(|e| match &e.event {
                ServerEvent::NewMessage { message } => Some(message.clone()),
                _ => None,
            }).expect("the message is broadcast")
        };
        let m1 = post("hello", 1);
        let m2 = post("again", 2);
        let m3 = post("free", 3);
        let mark = m1.garble.as_ref().expect("first message carries the mark in the broadcast");
        assert_eq!((mark.mode.as_str(), mark.moderation), ("bark", true));
        assert!(m2.garble.is_some());
        assert!(m3.garble.is_none(), "the rule ended after two messages");
        assert_eq!(m1.content, "hello", "the words themselves are never rewritten");

        // The row persisted the mark, so history shows it too.
        let stored: Option<String> = conn
            .query_row("SELECT garble FROM messages WHERE id = ?1", [m1.id as i64], |r| r.get(0))
            .unwrap();
        assert!(stored.is_some(), "the mark is stored with the row");
        let fetched = messages::get_message(&conn, m1.id, &alice.public_key()).unwrap().unwrap();
        assert_eq!(fetched.garble, m1.garble, "history returns the same mark as the broadcast");
        assert_eq!(state_for(&alice, false), 0, "a finished rule is gone");

    }

    /// The app sends every message as a signed event, and that arm holds `log_state` while it refuses: this stood still for ever once.
    #[test]
    fn signed_messages_that_keep_being_stopped_end_in_a_timeout_and_the_server_goes_on() {
        use farder_crypto::event_log::{Event, EventPayload as EP};
        use farder_protocol::server::HelperChange;
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let ch = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();
        let (bob, dev, joined) = f.with_bob(&conn);
        let send = |e: &Event| handle_request(&conn, &bob.public_key(), false, ServerRequest::SubmitEvent { event: e.clone() }, "", &state).unwrap();
        crate::word_filter::set(&conn, farder_protocol::server::WordFilter { words: vec!["darn".into()], ..Default::default() }).unwrap().unwrap();
        crate::helpers::set(&conn, &f.owner.public_key(), true, HelperChange::Misuse { most: 3, minutes: 5, timeout_minutes: 10 }).unwrap().unwrap();
        let say = |text: &str, n: u64| send(&Event::next(&dev, bob.public_key(), f.g.server_id(), Some(&joined), 10 + n, now_ts(),
            EP::MessagePosted { channel_id: ch, content: text.into(), reply_to: None, attachments: vec![] }));
        for n in 0..2 {
            let r = say("darn", n);
            assert!(matches!(r.response, ServerResponse::Error { .. }) && r.events.is_empty(), "{:?}", r.response);
        }
        let r = say("darn", 2);
        assert!(r.events.iter().any(|e| matches!(&e.event, ServerEvent::MemberTimeoutChanged { public_key, until_ms: Some(_), .. } if *public_key == bob.public_key())));
        assert!(r.events.iter().any(|e| matches!(&e.event, ServerEvent::AuditEventCreated { event } if event.action == "auto_timeout")));
        assert!(matches!(say("hello", 3).response, ServerResponse::Error { .. }), "not while the timeout lasts");
    }

    /// Counting together with signed messages, as the app sends them.
    #[test]
    fn a_wrong_number_starts_the_counting_again_and_a_deleted_one_still_counts() {
        use farder_crypto::event_log::{Event, EventPayload as EP};
        use farder_protocol::server::HelperChange;
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let ch = channels::create_channel(&conn, "count", ChannelType::Text, None, 0).unwrap();
        let (bob, dev, mut head) = f.with_bob(&conn);
        let (owner, server) = (f.owner.public_key(), f.g.server_id());
        let said = |r: &HandleResult| r.events.iter().filter_map(|e| match &e.event { ServerEvent::NewMessage { message } if message.author_name_override.is_some() => Some(message.content.clone()), _ => None }).collect::<Vec<_>>();
        let r = handle_request(&conn, &owner, true, ServerRequest::SetHelper { change: HelperChange::Counting { channel: Some(ch), start_again: true } }, "", &state).unwrap();
        assert!(matches!(&r.response, ServerResponse::Helpers { helpers } if helpers.counting.channel == Some(ch)) && said(&r).len() == 1);
        let post = |content: &str| EP::MessagePosted { channel_id: ch, content: content.into(), reply_to: None, attachments: vec![] };
        let mut bobs = |content: &str, ts: u64| {
            let e = Event::next(&dev, bob.public_key(), server.clone(), Some(&head), 50, ts, post(content));
            let r = handle_request(&conn, &bob.public_key(), false, ServerRequest::SubmitEvent { event: e.clone() }, "", &state).unwrap();
            if matches!(r.response, ServerResponse::EventAccepted { .. }) { head = e; }
            r
        };
        let no = |r: &HandleResult| matches!(r.response, ServerResponse::Error { .. }) && r.events.is_empty();
        assert!(no(&bobs("hello", now_ts())) && no(&bobs("2", now_ts())));
        assert!(said(&bobs("1", now_ts())).is_empty());
        assert!(no(&bobs("2", now_ts())), "not twice in a row");
        let two = f.sign(now_ts(), post("2"));
        assert!(said(&f.accept(&conn, &two)).is_empty());
        assert!(no(&bobs("7", now_ts() - 600)), "written while the server was away: refused, and the game goes on");
        assert_eq!(said(&bobs("7", now_ts())), ["Bob wrote 7, but after 2 comes 3. 2 is the new record. Start again with 1!"]);

        // Deleted by a signed event, as the app does it.
        let one = f.sign(now_ts(), post("1"));
        f.accept(&conn, &one);
        let gone = f.sign(now_ts(), EP::MessageDeleted { channel_id: ch, target: one.hash(), reason: farder_crypto::event_log::DeleteReason::Author });
        assert_eq!(said(&f.accept(&conn, &gone)), ["The number 1 was deleted, but it counts. The next one is 2."]);
        let r = bobs("2", now_ts());
        let id = r.events.iter().find_map(|e| match &e.event { ServerEvent::NewMessage { message } => Some(message.id), _ => None }).unwrap();
        assert!(matches!(handle_request(&conn, &bob.public_key(), false, ServerRequest::EditMessage { message_id: id, new_content: "3".into() }, "", &state).unwrap().response, ServerResponse::Error { .. }));
        // Levels count the same messages, and nothing that was refused.
        let level = |who: &PublicKey| match handle_request(&conn, who, false, ServerRequest::GetLevels { about: None }, "", &state).unwrap().response { ServerResponse::Levels { levels } => levels.about.map(|r| r.points), r => panic!("{r:?}") };
        let on = HelperChange::Levels(farder_protocol::server::LevelSettings { on: true, ..Default::default() });
        assert!(matches!(handle_request(&conn, &owner, true, ServerRequest::SetHelper { change: on }, "", &state).unwrap().response, ServerResponse::Helpers { .. }));
        assert!(no(&bobs("4", now_ts())) && level(&bob.public_key()).is_none());
        let three = f.sign(now_ts(), post("3"));
        f.accept(&conn, &three);
        assert_eq!((level(&owner), level(&bob.public_key())), (Some(1), None));
        assert!(matches!(handle_request(&conn, &bob.public_key(), false, ServerRequest::HideMyLevel { hidden: true }, "", &state).unwrap().response, ServerResponse::Ok));
        assert!(said(&bobs("4", now_ts())).is_empty() && level(&bob.public_key()).is_none());

        // A restart brings nothing back and does not count again.
        assert_eq!(crate::event_ingest::reconcile_messages(&conn, state.log_state.lock().unwrap().as_ref()).unwrap(), 0);
        assert_eq!((crate::counting::get(&conn).unwrap().next, level(&owner)), (5, Some(1)));
    }

    /// Delegating a power end to end: the owner grants "garble", the grant is
    /// audited and announced, the grantee can then use it, who may see the list
    /// is limited, and revoking really takes it away.
    #[test]
    fn granting_and_revoking_a_capability_is_audited_visible_to_the_right_people_and_real() {
        use crate::event_ingest;
        use farder_crypto::event_log::{DeviceCert, Event, EventPayload as EP, Genesis};
        use farder_crypto::event_log_state::LogState;

        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();
        let everyone_id = members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
        let owner = Keypair::generate();
        let owner_dev = Keypair::generate();
        let g = Genesis { version: 1, name: "caps".into(), owner: owner.public_key(), created_at: 1, nonce: [0u8; 16] };
        event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));
        *state.genesis.lock().unwrap() = Some(g.clone());
        members::register_member(&conn, &owner.public_key(), "Owner").unwrap();
        members::assign_role(&conn, &owner.public_key(), everyone_id).unwrap();

        let submit = |who: &Keypair, is_owner: bool, ev: &Event| {
            handle_request(&conn, &who.public_key(), is_owner, ServerRequest::SubmitEvent { event: ev.clone() }, "", &state).unwrap()
        };
        let accepted = |r: &HandleResult| matches!(r.response, ServerResponse::EventAccepted { .. });

        let cert = DeviceCert::create(&owner, &owner_dev.public_key(), 1);
        let da = Event::next(&owner_dev, owner.public_key(), g.server_id(), None, 0, 1, EP::DeviceAuthorized { cert });
        assert!(accepted(&submit(&owner, true, &da)));
        let inv = Event::next(&owner_dev, owner.public_key(), g.server_id(), Some(&da), 1, 2,
            EP::InviteCreated { code_hash: "h".into(), max_uses: 10, expires_at: 9_999_999_999, requires_approval: false });
        assert!(accepted(&submit(&owner, true, &inv)));
        let mut owner_prev = inv.clone();

        let mut join = |name: &str| -> (Keypair, Keypair, Event) {
            let kp = Keypair::generate();
            let dev = Keypair::generate();
            members::register_member(&conn, &kp.public_key(), name).unwrap();
            members::assign_role(&conn, &kp.public_key(), everyone_id).unwrap();
            let cert = DeviceCert::create(&kp, &dev.public_key(), 1);
            let da = Event::next(&dev, kp.public_key(), g.server_id(), None, 0, 3, EP::DeviceAuthorized { cert });
            assert!(accepted(&submit(&kp, false, &da)));
            let j = Event::next(&dev, kp.public_key(), g.server_id(), Some(&da), 1, 4,
                EP::MemberJoined { member: kp.public_key(), invite: inv.hash() });
            assert!(accepted(&submit(&kp, false, &j)));
            (kp, dev, j)
        };
        let (alice, alice_dev, mut alice_prev) = join("Alice");
        let (bob, _, _) = join("Bob");

        let holders_seen_by = |who: &Keypair, is_owner: bool| -> Vec<(PublicKey, Vec<String>)> {
            match handle_request(&conn, &who.public_key(), is_owner, ServerRequest::GetCapabilities, "", &state).unwrap().response {
                ServerResponse::Capabilities { holders } => holders.into_iter().map(|h| (h.member, h.capabilities)).collect(),
                other => panic!("expected Capabilities, got {other:?}"),
            }
        };
        assert!(holders_seen_by(&owner, true).is_empty());

        // Owner grants Alice "garble": audited, announced, and listed.
        let grant = Event::next(&owner_dev, owner.public_key(), g.server_id(), Some(&owner_prev), 2, 5,
            EP::PermissionGranted { member: alice.public_key(), capability: "garble".into() });
        let r = submit(&owner, true, &grant);
        assert!(accepted(&r), "{:?}", r.response);
        owner_prev = grant;
        let audited = r.events.iter().find_map(|e| match &e.event {
            ServerEvent::AuditEventCreated { event } => Some(event.action.clone()),
            _ => None,
        });
        assert_eq!(audited.as_deref(), Some("capability_granted"));
        assert!(r.events.iter().any(|e| matches!(&e.event, ServerEvent::MembershipChanged { public_key } if *public_key == alice.public_key())),
            "clients are told to re-ask");
        assert_eq!(holders_seen_by(&owner, true), vec![(alice.public_key(), vec!["garble".to_string()])]);
        assert_eq!(holders_seen_by(&alice, false).len(), 1, "a holder sees their own powers");
        assert!(holders_seen_by(&bob, false).is_empty(), "a bystander sees nobody's");

        // The grantee can now garble Bob...
        let garble = Event::next(&alice_dev, alice.public_key(), g.server_id(), Some(&alice_prev), 10, 20,
            EP::GarbleSet { target: bob.public_key(), mode: "bark".into(), phrase: "".into(), messages: 1, consensual: false });
        let r = submit(&alice, false, &garble);
        assert!(accepted(&r), "{:?}", r.response);
        alice_prev = garble;

        // ...until the owner revokes it. The revoke is audited and really removes it.
        let revoke = Event::next(&owner_dev, owner.public_key(), g.server_id(), Some(&owner_prev), 3, 6,
            EP::PermissionRevoked { member: alice.public_key(), capability: "garble".into() });
        let r = submit(&owner, true, &revoke);
        assert!(accepted(&r), "{:?}", r.response);
        let audited = r.events.iter().find_map(|e| match &e.event {
            ServerEvent::AuditEventCreated { event } => Some(event.action.clone()),
            _ => None,
        });
        assert_eq!(audited.as_deref(), Some("capability_revoked"));
        assert!(holders_seen_by(&owner, true).is_empty());
        let again = Event::next(&alice_dev, alice.public_key(), g.server_id(), Some(&alice_prev), 11, 21,
            EP::GarbleSet { target: bob.public_key(), mode: "bark".into(), phrase: "".into(), messages: 1, consensual: false });
        let r = submit(&alice, false, &again);
        assert!(matches!(r.response, ServerResponse::Error { .. }), "a revoked power is refused: {:?}", r.response);
    }

    #[test]
    fn get_members_hides_non_log_members_on_mesh() {
        use crate::event_ingest;
        use farder_crypto::event_log::Genesis;
        use farder_crypto::event_log_state::LogState;

        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();

        members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();

        let owner_kp = Keypair::generate();
        let everyone_id: u64 = conn
            .query_row("SELECT id FROM roles WHERE name = '@everyone'", [], |row| {
                Ok(row.get::<_, i64>(0)? as u64)
            })
            .unwrap();
        members::register_member(&conn, &owner_kp.public_key(), "Owner").unwrap();
        members::assign_role(&conn, &owner_kp.public_key(), everyone_id).unwrap();

        let g = Genesis {
            version: 1,
            name: "mesh-test".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));

        // A second identity registered in the legacy members table but NOT in the log.
        let pending = farder_crypto::identity::Keypair::generate().public_key();
        members::register_member(&conn, &pending, "vk_pending").unwrap();

        // GetMembers (called by the owner, a member) must include the owner and
        // EXCLUDE the non-log member.
        let owner = owner_kp.public_key();
        let r = handle_request(&conn, &owner, true, ServerRequest::GetMembers, "", &state).unwrap();
        let listed = match r.response {
            ServerResponse::Members { members } => members,
            other => panic!("expected Members, got {:?}", other),
        };
        let keys: Vec<_> = listed.iter().map(|m| m.public_key.clone()).collect();
        assert!(keys.contains(&owner), "owner (log member) shown");
        assert!(!keys.contains(&pending), "non-log member hidden from the member list");
    }

    #[test]
    fn membership_status_reports_member_pending_none() {
        use crate::event_ingest;
        use farder_crypto::event_log::Genesis;
        use farder_crypto::event_log_state::LogState;

        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();

        members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();

        let owner_kp = Keypair::generate();
        let everyone_id: u64 = conn
            .query_row("SELECT id FROM roles WHERE name = '@everyone'", [], |row| {
                Ok(row.get::<_, i64>(0)? as u64)
            })
            .unwrap();
        members::register_member(&conn, &owner_kp.public_key(), "Owner").unwrap();
        members::assign_role(&conn, &owner_kp.public_key(), everyone_id).unwrap();

        let g = Genesis {
            version: 1,
            name: "mesh-test".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));

        let owner = owner_kp.public_key();
        let stranger = farder_crypto::identity::Keypair::generate().public_key();

        // Owner (log member) → "member"
        let r = handle_request(&conn, &owner, true, ServerRequest::GetMembershipStatus, "", &state).unwrap();
        assert!(
            matches!(r.response, ServerResponse::MembershipStatus { ref status } if status == "member"),
            "log member should get status 'member', got: {:?}",
            r.response
        );

        // Stranger (not a log member) → "none"
        let r2 = handle_request(&conn, &stranger, false, ServerRequest::GetMembershipStatus, "", &state).unwrap();
        assert!(
            matches!(r2.response, ServerResponse::MembershipStatus { ref status } if status == "none"),
            "non-member should get status 'none', got: {:?}",
            r2.response
        );
    }

    /// Suggestions and tickets, through the same door as the app.
    #[test]
    fn suggestions_are_voted_on_and_tickets_are_private_chats_with_those_who_help() {
        use farder_protocol::server::{NewCard, SuggestionBox, TicketDesk};
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();
        let everyone = members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
        let person = |name: &str| { let k = Keypair::generate().public_key(); members::register_member(&conn, &k, name).unwrap(); members::assign_role(&conn, &k, everyone).unwrap(); k };
        let (owner, ann, ben, cid, dan) = (person("Owner"), person("Ann"), person("Ben"), person("Cid"), person("Dan"));
        let helper = members::create_role(&conn, "Helper", 0, None, 1, false, false).unwrap();
        for who in [&ben, &cid] { members::assign_role(&conn, who, helper).unwrap(); }
        let (hall, ideas) = (channels::create_channel(&conn, "hall", ChannelType::Text, None, 0).unwrap(), channels::create_channel(&conn, "ideas", ChannelType::Text, None, 1).unwrap());
        let ask = |who: &PublicKey, req: ServerRequest| handle_request(&conn, who, who == &owner, req, "", &state).unwrap();
        let refused = |r: HandleResult| match r.response { ServerResponse::Error { reason } => reason, other => panic!("{other:?}") };
        let press = |who: &PublicKey, card_id: i64, button: u64, words: &[&str]| ask(who, ServerRequest::PressCard { card_id, button, answers: words.iter().map(|w| w.to_string()).collect() });
        let post = |who: &PublicKey, card: NewCard| ask(who, ServerRequest::PostCard { channel_id: hall, card, card_id: None });
        let card = |r: HandleResult| match r.response { ServerResponse::Card { card, mine, said, go_to } => (card, mine, said, go_to), other => panic!("{other:?}") };

        // ---- Suggestions ----
        let a_box = || NewCard::Suggestions(SuggestionBox { title: " Ideas ".into(), text: String::new(), to: Some(ideas) });
        assert!(refused(post(&ann, a_box())).contains("MANAGE_SERVER"));
        let the_box = card(post(&owner, a_box())).0;
        assert_eq!((the_box.title.as_str(), the_box.buttons[0].ask.len()), ("Ideas", 1));
        for none in [&[][..], &["  "]] { refused(press(&ann, the_box.id, 1, none)); }
        refused(press(&ann, the_box.id, 1, &["x".repeat(1001).as_str()]));
        let r = press(&ann, the_box.id, 1, &["A film night"]);
        let message = r.events.iter().find_map(|e| match &e.event { ServerEvent::NewMessage { message } => Some(message.clone()), _ => None }).unwrap();
        assert!(message.channel_id == ideas && message.content.contains("A film night"), "{}", message.content);
        assert!(!message.content.contains("Planned"), "what only staff can press is not in the words");
        let idea = conn.query_row("SELECT id FROM cards WHERE message_id = ?1", [message.id as i64], |r| r.get::<_, i64>(0)).unwrap();
        let counts = |c: &farder_protocol::server::CardInfo| (c.buttons[0].count.unwrap(), c.buttons[1].count.unwrap());
        assert_eq!(counts(&card(press(&ben, idea, 1, &[])).0), (1, 0));
        let (c, mine, ..) = card(press(&ann, idea, 1, &[]));
        assert_eq!((counts(&c), mine), ((2, 0), vec![1]));
        assert_eq!(counts(&card(press(&ann, idea, 2, &[])).0), (1, 1), "one vote each, and it can move");
        assert_eq!(counts(&card(press(&ann, idea, 2, &[])).0), (1, 0), "or be taken back");
        refused(press(&ann, idea, 9, &[]));
        for b in 10..13 { assert!(refused(press(&cid, idea, b, &[])).contains("manage the server")); }
        let row = crate::cards::get(&conn, idea).unwrap().unwrap();
        for b in 10..13 { assert!(crate::cards::press(&conn, &row, &ann, false, b, &[]).unwrap().unwrap_err().contains("manage the server"), "not whoever had the idea either"); }
        assert_eq!(card(press(&owner, idea, 10, &[])).0.status.as_deref(), Some("Planned"));
        assert_eq!(counts(&card(press(&dan, idea, 1, &[])).0), (2, 0), "planned: still open");
        assert_eq!(card(press(&owner, idea, 11, &[])).0.status.as_deref(), Some("Done"));
        assert!(refused(press(&cid, idea, 1, &[])).contains("decided"));
        for _ in 0..9 { press(&ann, the_box.id, 1, &["More"]); }
        // Past what one person may press in a minute by now, so asked of the card itself.
        let row = crate::cards::get(&conn, the_box.id).unwrap().unwrap();
        let made: i64 = conn.query_row("SELECT COUNT(*) FROM cards WHERE body LIKE '%\"Idea\"%'", [], |r| r.get(0)).unwrap();
        for _ in made..10 { crate::cards::press(&conn, &row, &ann, false, 1, &["More".into()]).unwrap().unwrap(); }
        assert!(crate::cards::press(&conn, &row, &ann, false, 1, &["More".into()]).unwrap().unwrap_err().contains("tomorrow"));
        crate::cards::press(&conn, &row, &ben, false, 1, &["Mine".into()]).unwrap().unwrap();

        // ---- Tickets ----
        let desk = |roles: Vec<u64>| NewCard::Tickets(TicketDesk { title: "Help".into(), text: String::new(), roles });
        for bad in [vec![], vec![everyone], vec![9999]] { refused(post(&owner, desk(bad))); }
        let the_desk = card(post(&owner, desk(vec![helper]))).0;
        let fresh = |who: &PublicKey| crate::tickets::open(&conn, the_desk.id, &TicketDesk { title: String::new(), text: String::new(), roles: vec![helper] }, who).unwrap();
        let r = press(&dan, the_desk.id, 1, &[]);
        assert!(r.events.iter().any(|e| matches!((&e.target, &e.event), (EventTarget::Members(m), ServerEvent::GroupChanged { group }) if m.len() == 3 && m.contains(&ben) && m.contains(&cid) && group.name == "Ticket 1")));
        let at = card(r).3.unwrap();
        assert_eq!(fresh(&dan).unwrap(), at, "one at a time: back to the same");
        assert_ne!(fresh(&ben).unwrap(), at, "those who help can ask too");
        let tickets = |who: &PublicKey| match ask(who, ServerRequest::ListTickets).response { ServerResponse::Tickets { tickets } => tickets, other => panic!("{other:?}") };
        assert_eq!((tickets(&dan).len(), tickets(&cid).len(), tickets(&ann).len(), tickets(&owner).len()), (1, 2, 0, 0), "nobody else, not even the owner");
        let set = |who: &PublicKey, open: bool| ask(who, ServerRequest::SetTicket { channel_id: at, open });
        assert_eq!(refused(set(&ann, false)), refused(ask(&ann, ServerRequest::SetTicket { channel_id: 9999, open: false })));
        refused(ask(&dan, ServerRequest::ChangeGroup { channel_id: at, change: farder_protocol::server::GroupChange::Name("Mine".into()) }));
        refused(ask(&dan, ServerRequest::ChangeGroup { channel_id: at, change: farder_protocol::server::GroupChange::Remove(ben.clone()) }));
        assert!(set(&cid, false).events.iter().any(|e| matches!(&e.event, ServerEvent::GroupChanged { group } if group.name == "Ticket 1 (closed)")));
        let write = || ask(&dan, ServerRequest::SendMessage { channel_id: at, content: "hello?".into(), reply_to: None, attachment_ids: vec![] });
        assert!(refused(write()).contains("closed"));
        assert_ne!(fresh(&dan).unwrap(), at, "closed: a new one");
        set(&dan, true);
        assert!(!refused_or_ok(write()).contains("closed"));
        // A week after closing it is gone, for everybody, with all that was said.
        set(&dan, false);
        let now = crate::db::now();
        assert!(crate::tickets::delete_old(&conn, now + 6 * 86_400).unwrap().is_empty());
        let gone = crate::tickets::delete_old(&conn, now + 7 * 86_400 + 1).unwrap();
        assert!(gone.len() == 1 && gone[0].1 == at && gone[0].0.len() == 3);
        assert!(channels::get_channel(&conn, at).unwrap().is_none() && !tickets(&dan).iter().any(|t| t.channel_id == at));
        // Nobody to answer.
        for who in [&ben, &cid] { members::unassign_role(&conn, who, helper).unwrap(); }
        assert!(fresh(&ann).unwrap_err().contains("nobody here"));
    }

    fn refused_or_ok(r: HandleResult) -> String { match r.response { ServerResponse::Error { reason } => reason, _ => String::new() } }

    /// Edited and deleted messages, through the same door as the app.
    #[test]
    fn what_was_edited_or_deleted_is_kept_only_when_that_is_on_and_only_for_moderators_of_that_channel() {
        use farder_protocol::server::{HelperChange, LoggedMessage};
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();
        let everyone = members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
        let person = |name: &str| { let k = Keypair::generate().public_key(); members::register_member(&conn, &k, name).unwrap(); members::assign_role(&conn, &k, everyone).unwrap(); k };
        let (owner, ann, ben, mo) = (person("Owner"), person("Ann"), person("Ben"), person("Mo"));
        let moderator = members::create_role(&conn, "Mods", permissions::MANAGE_MESSAGES, None, 1, false, false).unwrap();
        members::assign_role(&conn, &mo, moderator).unwrap();
        let (hall, secret) = (channels::create_channel(&conn, "hall", ChannelType::Text, None, 0).unwrap(), channels::create_channel(&conn, "secret", ChannelType::Text, None, 1).unwrap());
        channels::set_channel_override(&conn, secret, everyone, 0, permissions::VIEW_CHANNEL).unwrap();
        let ask = |who: &PublicKey, req: ServerRequest| handle_request(&conn, who, who == &owner, req, "", &state).unwrap().response;
        let refused = |r: ServerResponse| matches!(r, ServerResponse::Error { .. });
        let write = |who: &PublicKey, c: u64, text: &str| messages::insert_message(&conn, c, who, text, None).unwrap();
        let edit = |who: &PublicKey, id: u64, text: &str| assert!(matches!(ask(who, ServerRequest::EditMessage { message_id: id, new_content: text.into() }), ServerResponse::Ok));
        let delete = |who: &PublicKey, id: u64| assert!(matches!(ask(who, ServerRequest::DeleteMessage { message_id: id }), ServerResponse::Ok));
        let log = |who: &PublicKey| -> Vec<LoggedMessage> { match ask(who, ServerRequest::GetMessageLog { before: None }) { ServerResponse::MessageLog { entries, .. } => entries, other => panic!("{other:?}") } };
        let set = |who: &PublicKey, days: u32| ask(who, ServerRequest::SetHelper { change: HelperChange::MessageLog { days } });
        let kept = |who: &PublicKey| match ask(who, ServerRequest::GetKept) { ServerResponse::Kept { message_log_days } => message_log_days, other => panic!("{other:?}") };

        // Off, as it is on every server until somebody turns it on.
        let old = write(&ann, hall, "before it was on");
        let gone = write(&ann, hall, "nobody keeps this");
        delete(&ann, gone);
        assert_eq!((kept(&ann), log(&owner).len()), (0, 0));
        assert!(refused(set(&mo, 7)) && refused(set(&owner, 31)));
        assert!(!refused(set(&owner, 7)));
        assert_eq!(kept(&ann), 7, "every member can see it");
        conn.execute("UPDATE messages SET timestamp = timestamp - 100 WHERE id = ?1", [old as i64]).unwrap();
        delete(&ann, old);
        assert_eq!(log(&owner).len(), 0, "written when nothing was kept");

        let a = write(&ann, hall, "first words");
        edit(&ann, a, "second words"); edit(&ann, a, "second words"); delete(&mo, a);
        let b = write(&owner, secret, "for the owner"); delete(&owner, b);
        let all = log(&owner);
        assert_eq!(all.iter().map(|e| (e.text.as_str(), e.deleted)).collect::<Vec<_>>(), [("for the owner", true), ("second words", true), ("first words", false)]);
        assert!(all[1].author == ann && all[1].by == mo && all[2].by == ann);
        assert_eq!(log(&mo).len(), 2, "nothing from a channel they cannot read");
        assert!(refused(ask(&ann, ServerRequest::GetMessageLog { before: None })));
        assert!(matches!(ask(&owner, ServerRequest::GetMessageLog { before: Some(all[1].id) }), ServerResponse::MessageLog { entries, .. } if entries.len() == 1));

        // Never private ones, nor what the server wrote.
        let dm = match ask(&ann, ServerRequest::OpenDm { target_key: ben.clone() }) { ServerResponse::DmOpened { channel, .. } => channel.id, other => panic!("{other:?}") };
        let d = write(&ann, dm, "between us"); delete(&ann, d);
        let sealed = write(&owner, secret, "sealed");
        conn.execute("UPDATE channels SET content_class = 'e2ee' WHERE id = ?1", [secret as i64]).unwrap();
        crate::message_log::note(&conn, sealed, &owner, true).unwrap();
        let w = write(&ann, hall, "a poll"); messages::set_widget(&conn, w, r#"{"type":"poll","id":999}"#).unwrap(); delete(&ann, w);
        assert_eq!(log(&owner).len(), 3);

        // Away with what it was about, with whoever wrote it, after the days, and at once when it is switched off.
        crate::message_log::forget_author(&conn, &ann).unwrap();
        assert_eq!(log(&owner).len(), 1);
        let c = write(&ben, hall, "short lived"); delete(&ben, c);
        crate::message_log::forget_before(&conn, hall, crate::db::now() + 1).unwrap();
        assert_eq!(log(&owner).len(), 1);
        crate::message_log::forget_old(&conn, 7, crate::db::now() + 6 * 86_400).unwrap();
        assert_eq!(log(&owner).len(), 1);
        crate::message_log::forget_old(&conn, 7, crate::db::now() + 7 * 86_400).unwrap();
        assert_eq!(log(&owner).len(), 0);
        let c = write(&ben, hall, "once more"); delete(&ben, c);
        assert_eq!(log(&owner).len(), 1);
        set(&owner, 0);
        assert_eq!((log(&owner).len(), kept(&ben)), (0, 0));
    }

    /// What repeats, through the same door as the app; the time that passes is given to the sweeper's part of it.
    #[test]
    fn plans_come_back_each_time_once_and_end_with_who_may_not_any_more() {
        use farder_protocol::server::{Every, PlanInfo, PlanWhat};
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();
        let everyone = members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
        let person = |name: &str| { let k = Keypair::generate().public_key(); members::register_member(&conn, &k, name).unwrap(); members::assign_role(&conn, &k, everyone).unwrap(); k };
        let (owner, ann, ben) = (person("Owner"), person("Ann"), person("Ben"));
        let hall = channels::create_channel(&conn, "hall", ChannelType::Text, None, 0).unwrap();
        const DAY: u64 = 86_400;
        let now = crate::db::now();
        let days = |n: u64| (1..=n).map(|d| now + d * DAY).collect::<Vec<u64>>();
        // Straight to the door: the limit on presses is tested elsewhere.
        let ask = |who: &PublicKey, req: ServerRequest| { let fresh = Arc::new(ServerState::new_for_test().unwrap()); handle_request(&conn, who, who == &owner, req, "", &fresh).unwrap() };
        let make = |who: &PublicKey, what: PlanWhat, times: Vec<u64>| ask(who, ServerRequest::MakePlan { channel_id: hall, what, every: Every::Day, times });
        let plans = |r: HandleResult| -> Vec<PlanInfo> { match r.response { ServerResponse::Plans { plans } => plans, other => panic!("{other:?}") } };
        let refused = |r: HandleResult| match r.response { ServerResponse::Error { reason } => reason, other => panic!("{other:?}") };
        let list = |who: &PublicKey| plans(ask(who, ServerRequest::ListPlans));
        let run = |at: u64| crate::plans::run_due(&conn, Some(&owner), at).unwrap();
        let remind = || PlanWhat::Reminder { text: " water the plants ".into() };
        let post = || PlanWhat::Post { text: "Good morning".into() };
        let event = |title: &str| PlanWhat::Event { title: title.into(), description: None, location: Some(" ".into()), remind_lead: None };

        for bad in [vec![], vec![now + DAY], vec![now + DAY, now + DAY + 60], vec![now + 2 * DAY, now + DAY], vec![now, now + DAY], vec![now + DAY, now + 400 * DAY], vec![now + DAY, u64::MAX]] { refused(make(&ann, remind(), bad)); }
        refused(make(&ann, PlanWhat::Reminder { text: " ".into() }, days(3)));

        // ---- A private reminder ----
        let mine = plans(make(&ann, remind(), days(3)));
        assert_eq!((mine.len(), mine[0].next, mine[0].last), (1, now + DAY, now + 3 * DAY));
        assert!(list(&owner).is_empty(), "nobody else knows, not even the owner");
        refused(ask(&owner, ServerRequest::StopPlan { id: mine[0].id }));
        assert!(run(now + DAY - 1).is_empty());
        let done = run(now + DAY);
        assert!(done.len() == 1 && done[0].events.is_empty() && matches!(&done[0].dm, Some((who, text)) if who == &ann && text.contains("water the plants")));
        assert!(run(now + DAY + 15).is_empty(), "once");
        // Off for two days: once, not twice; and that was the last one.
        assert_eq!(run(now + 3 * DAY + 5).len(), 1);
        assert!(list(&ann).is_empty());

        // ---- A message in a channel ----
        assert!(refused(make(&ann, post(), days(3))).contains("MANAGE_SERVER"));
        make(&owner, post(), days(9));
        let said = || conn.query_row("SELECT COUNT(*) FROM messages WHERE content = 'Good morning'", [], |r| r.get::<_, i64>(0)).unwrap();
        let done = run(now + DAY + 10);
        assert!(done.iter().any(|d| d.events.iter().any(|e| matches!(&e.event, ServerEvent::NewMessage { message } if message.channel_id == hall))) && said() == 1);
        run(now + 2 * DAY + 5 * 3600);
        assert_eq!(said(), 1, "not hours late");
        assert_eq!(list(&owner)[0].next, now + 3 * DAY);
        let id = list(&owner)[0].id;
        refused(ask(&ann, ServerRequest::StopPlan { id }));
        assert!(plans(ask(&owner, ServerRequest::StopPlan { id })).is_empty());

        // ---- An event ----
        assert!(refused(make(&ann, event("Film night"), days(3))).contains("no command for events"));
        conn.execute("INSERT INTO commands (trigger, name, description, kind, public_key, created_at) VALUES ('event', 'e', '', 'event', x'00', 0)", []).unwrap();
        let r = make(&ann, event("Film night"), days(3));
        assert!(r.events.iter().any(|e| matches!(&e.event, ServerEvent::NewMessage { message } if message.author == ann)));
        let first = plans(r)[0].event_id.unwrap();
        assert_eq!(list(&owner)[0].event_id, Some(first), "who manages the server sees it too");
        assert!(list(&ben).is_empty());
        run(now + DAY + 5);
        let second = list(&ann)[0].event_id.unwrap();
        let start = |id: i64| crate::channel_events::get(&conn, id).unwrap().unwrap().starts_at as u64;
        assert!(second != first && start(second) == now + 2 * DAY);
        // Calling one off is about that one; deleting its card ends all.
        ask(&ann, ServerRequest::CancelEvent { event_id: second });
        run(now + 2 * DAY + 5);
        let third = list(&ann)[0].event_id.unwrap();
        assert_eq!(start(third), now + 3 * DAY);
        let card = crate::channel_events::get(&conn, third).unwrap().unwrap().message_id as u64;
        ask(&ann, ServerRequest::DeleteMessage { message_id: card });
        assert!(list(&ann).is_empty());

        // Whoever may not write there any more, or is gone, has nothing posted for them.
        make(&ann, event("Quiz"), days(3)); make(&ben, event("Chess"), days(3)); make(&ben, remind(), days(3));
        channels::set_channel_override(&conn, hall, everyone, 0, permissions::SEND_MESSAGES).unwrap();
        members::remove_member(&conn, &ben).unwrap();
        assert!(run(now + DAY + 5).iter().all(|d| d.events.is_empty() && d.dm.is_none()));
        assert!(list(&ann).is_empty() && list(&owner).is_empty());
        assert!(conn.query_row("SELECT COUNT(*) = 0 FROM plans", [], |r| r.get::<_, bool>(0)).unwrap());

        for _ in 0..20 { make(&ann, remind(), days(2)); }
        assert!(refused(make(&ann, remind(), days(2))).contains("stop one first"));
        crate::plans::forget_owner(&conn, &ann).unwrap();
        assert!(list(&ann).is_empty());
    }

    #[test]
    fn get_pending_members_lists_pending_and_requires_kick() {
        use crate::event_ingest;
        use farder_crypto::event_log::{DeviceCert, Event, EventPayload as EP, Genesis};
        use farder_crypto::event_log_state::LogState;

        // ---- Build mesh state: owner + @everyone role ----
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();

        let everyone_id = members::create_role(
            &conn,
            "@everyone",
            permissions::DEFAULT_EVERYONE,
            None,
            0,
            true,
            false,
        )
        .unwrap();

        // Owner keypair + device.
        let owner_kp = Keypair::generate();
        let owner_dev = Keypair::generate();
        members::register_member(&conn, &owner_kp.public_key(), "Owner").unwrap();
        members::assign_role(&conn, &owner_kp.public_key(), everyone_id).unwrap();

        let g = Genesis {
            version: 1,
            name: "mesh-pending-test".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        event_ingest::save_genesis(&conn, &g).unwrap();
        let mut ls = LogState::from_genesis(&g);

        // ---- Drive an approval join through the LogState ----
        // Owner DeviceAuthorized.
        let owner_cert = DeviceCert::create(&owner_kp, &owner_dev.public_key(), 1);
        let owner_da = Event::next(
            &owner_dev,
            owner_kp.public_key(),
            g.server_id(),
            None,
            0,
            1,
            EP::DeviceAuthorized { cert: owner_cert },
        );
        ls.apply(&owner_da).unwrap();

        // Owner creates an approval-required invite.
        let inv = Event::next(
            &owner_dev,
            owner_kp.public_key(),
            g.server_id(),
            Some(&owner_da),
            1,
            2,
            EP::InviteCreated {
                code_hash: "testhash".into(),
                max_uses: 10,
                expires_at: 9999999999,
                requires_approval: true,
            },
        );
        ls.apply(&inv).unwrap();

        // Alice joins via that invite → pending.
        let alice_kp = Keypair::generate();
        let alice_dev = Keypair::generate();
        let alice_cert = DeviceCert::create(&alice_kp, &alice_dev.public_key(), 1);
        let alice_da = Event::next(
            &alice_dev,
            alice_kp.public_key(),
            g.server_id(),
            None,
            0,
            3,
            EP::DeviceAuthorized { cert: alice_cert },
        );
        ls.apply(&alice_da).unwrap();
        let alice_join = Event::next(
            &alice_dev,
            alice_kp.public_key(),
            g.server_id(),
            Some(&alice_da),
            1,
            4,
            EP::MemberJoined { member: alice_kp.public_key(), invite: inv.hash() },
        );
        ls.apply(&alice_join).unwrap();
        assert!(ls.is_pending(&alice_kp.public_key()), "alice must be pending after approval join");

        // Register alice in the legacy members table so get_member can resolve her.
        members::register_member(&conn, &alice_kp.public_key(), "Alice").unwrap();

        // Seed the live log_state.
        *state.log_state.lock().unwrap() = Some(ls);

        let owner_pk = owner_kp.public_key();
        let alice_pk = alice_kp.public_key();

        // ---- Owner (holds kick via is_owner) sees the pending list ----
        let r = handle_request(
            &conn,
            &owner_pk,
            true, // is_owner
            ServerRequest::GetPendingMembers,
            "",
            &state,
        )
        .unwrap();
        let pending = match r.response {
            ServerResponse::PendingMembers { members } => members,
            other => panic!("expected PendingMembers, got {:?}", other),
        };
        assert_eq!(pending.len(), 1, "exactly one pending member");
        assert_eq!(pending[0].public_key, alice_pk, "pending member is Alice");
        assert_eq!(pending[0].display_name, "Alice");
        assert!(pending[0].role_ids.is_empty(), "role_ids must be empty for pending members");
        assert!(pending[0].timeout_until.is_none());
        assert!(pending[0].presence.is_none());

        // ---- A member WITHOUT kick permission is denied ----
        // Build a plain member: registered in legacy table, IS a log member,
        // but @everyone has no KICK_MEMBERS bit.
        let plain_kp = Keypair::generate();
        members::register_member(&conn, &plain_kp.public_key(), "Plain").unwrap();
        members::assign_role(&conn, &plain_kp.public_key(), everyone_id).unwrap();
        // Add plain to the log_state as a real member so the content gate passes.
        let inv2 = {
            let mut guard = state.log_state.lock().unwrap();
            let ls = guard.as_mut().unwrap();
            // Manually insert via a second approval-free invite + join chain.
            let inv2 = Event::next(
                &owner_dev,
                owner_kp.public_key(),
                g.server_id(),
                Some(&inv),
                2,
                5,
                EP::InviteCreated {
                    code_hash: "testhash2".into(),
                    max_uses: 10,
                    expires_at: 9999999999,
                    requires_approval: false,
                },
            );
            ls.apply(&inv2).unwrap();
            let plain_dev = Keypair::generate();
            let plain_cert = DeviceCert::create(&plain_kp, &plain_dev.public_key(), 1);
            let plain_da = Event::next(
                &plain_dev,
                plain_kp.public_key(),
                g.server_id(),
                None,
                0,
                6,
                EP::DeviceAuthorized { cert: plain_cert },
            );
            ls.apply(&plain_da).unwrap();
            let plain_join = Event::next(
                &plain_dev,
                plain_kp.public_key(),
                g.server_id(),
                Some(&plain_da),
                1,
                7,
                EP::MemberJoined { member: plain_kp.public_key(), invite: inv2.hash() },
            );
            ls.apply(&plain_join).unwrap();
            inv2
        };
        assert!(
            state.log_state.lock().unwrap().as_ref().unwrap().is_member(&plain_kp.public_key()),
            "plain member must be a log member for the content gate to pass"
        );

        let r2 = handle_request(
            &conn,
            &plain_kp.public_key(),
            false, // not owner
            ServerRequest::GetPendingMembers,
            "",
            &state,
        )
        .unwrap();
        match r2.response {
            ServerResponse::Error { reason } => {
                assert!(
                    reason.contains("KICK_MEMBERS"),
                    "expected KICK_MEMBERS error, got: {}",
                    reason
                );
            }
            other => panic!("expected Error for non-kick member, got {:?}", other),
        }

        // ---- The questions for people who wait ----
        let plain_pk = plain_kp.public_key();
        let ask = |who: &PublicKey, owner: bool, req: ServerRequest| handle_request(&conn, who, owner, req, "", &state).unwrap();
        let questions = farder_protocol::server::JoinQuestions { text: "Hi".into(), questions: vec!["Who sent you?".into()] };
        assert!(matches!(ask(&owner_pk, true, ServerRequest::SetHelper { change: farder_protocol::server::HelperChange::Questions(questions.clone()) }).response, ServerResponse::Helpers { .. }));
        match ask(&alice_pk, false, ServerRequest::GetJoinQuestions).response {
            ServerResponse::JoinQuestions { ask, answered } => assert!(ask == questions && answered.is_empty()),
            other => panic!("{other:?}"),
        }
        let answer = || ServerRequest::AnswerJoinQuestions { answers: vec!["Ben".into()] };
        let r = ask(&alice_pk, false, answer());
        assert!(matches!(r.response, ServerResponse::Ok));
        let only_to_who_decides = |events: &[BroadcastEvent]| events.len() == 1 && matches!(events[0].target, EventTarget::PermissionHolders(permissions::KICK_MEMBERS));
        assert!(only_to_who_decides(&r.events));
        // Who they are may be said while waiting, and nobody but those who decide hears of it.
        let profile = farder_crypto::profile::SignedProfile::create(&alice_kp, "Alice B".into(), None, None).to_bytes();
        let r = ask(&alice_pk, false, ServerRequest::UpdateProfile { profile: profile.clone() });
        assert!(matches!(r.response, ServerResponse::Ok) && only_to_who_decides(&r.events), "{:?}", r.response);
        let row = members::get_member(&conn, &alice_pk).unwrap().unwrap();
        assert!(row.display_name == "Alice B" && row.profile_hash.is_none(), "the name, and nothing more of a stranger");
        assert!(ask(&alice_pk, false, ServerRequest::UpdateProfile { profile: profile.clone() }).events.is_empty(), "the same again: nobody is told");
        // Everything else stays shut, and so do the questions for somebody who is nobody here.
        let refused = |r: HandleResult| matches!(r.response, ServerResponse::Error { .. });
        for shut in [ServerRequest::GetMembers, ServerRequest::GetJoinAnswers, ServerRequest::GetHelpers, ServerRequest::GetLevels { about: None }, ServerRequest::HideMyLevel { hidden: true }, ServerRequest::GetStatistics { days: 7, ahead: 0 }, ServerRequest::GetCard { card_id: 1 }] { assert!(refused(ask(&alice_pk, false, shut.clone())), "{shut:?}"); }
        let stranger = Keypair::generate().public_key();
        for shut in [ServerRequest::GetJoinQuestions, answer(), ServerRequest::UpdateProfile { profile }] { assert!(refused(ask(&stranger, false, shut))); }
        assert!(refused(ask(&plain_pk, false, answer())), "a member does not wait");
        assert!(refused(ask(&plain_pk, false, ServerRequest::GetJoinAnswers)), "needs the power to remove people");
        match ask(&owner_pk, true, ServerRequest::GetJoinAnswers).response {
            ServerResponse::JoinAnswers { people } => assert!(people.len() == 1 && people[0].public_key == alice_pk && people[0].answers == [("Who sent you?".to_string(), "Ben".to_string())]),
            other => panic!("{other:?}"),
        }

        // Refused: nothing of what she wrote stays. The event is stored and signed as any other.
        let no = Event::next(&owner_dev, owner_pk.clone(), g.server_id(), Some(&inv2), 3, 8, EP::MemberRemoved { member: alice_pk.clone() });
        let r = ask(&owner_pk, true, ServerRequest::SubmitEvent { event: no });
        assert!(matches!(r.response, ServerResponse::EventAccepted { .. }), "{:?}", r.response);
        assert!(crate::helpers::answers_of(&conn, &alice_pk).unwrap().is_none());
        crate::helpers::answer(&conn, &alice_pk, vec!["Ben".into()]).unwrap().unwrap();

        // ---- Leaving ----
        assert!(refused(ask(&owner_pk, true, ServerRequest::LeaveServer)), "the owner stays");
        assert!(refused(ask(&plain_pk, false, ServerRequest::LeaveServer)), "the signed history still has them");
        // As if both had signed it.
        let mut g2 = LogState::from_genesis(&g);
        g2.apply(&owner_da).unwrap();
        *state.log_state.lock().unwrap() = Some(g2);
        let r = ask(&plain_pk, false, ServerRequest::LeaveServer);
        assert!(matches!(r.response, ServerResponse::Ok));
        assert!(r.events.iter().any(|e| matches!(&e.event, ServerEvent::MemberLeft { public_key } if *public_key == plain_pk)));
        assert!(members::get_member(&conn, &plain_pk).unwrap().is_none());
        assert!(matches!(ask(&alice_pk, false, ServerRequest::LeaveServer).response, ServerResponse::Ok));
        assert!(crate::helpers::answers_of(&conn, &alice_pk).unwrap().is_none(), "nothing of what they wrote stays");
        // Somebody in a timeout keeps it when they come back.
        let late = Keypair::generate().public_key();
        members::register_member(&conn, &late, "Late").unwrap();
        members::set_timeout(&conn, &late, u64::MAX / 4, None).unwrap();
        assert!(refused(ask(&late, false, ServerRequest::LeaveServer)));
        assert!(members::get_member(&conn, &late).unwrap().is_some());
    }

    #[test]
    fn submit_event_broadcasts_membership_changed_on_member_event() {
        use crate::event_ingest;
        use farder_crypto::event_log::{DeviceCert, Event, EventPayload as EP, Genesis};
        use farder_crypto::event_log_state::LogState;

        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();

        let everyone_id = members::create_role(
            &conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false,
        ).unwrap();

        let owner_kp = Keypair::generate();
        let owner_dev = Keypair::generate();
        members::register_member(&conn, &owner_kp.public_key(), "Owner").unwrap();
        members::assign_role(&conn, &owner_kp.public_key(), everyone_id).unwrap();

        let g = Genesis {
            version: 1,
            name: "membership-broadcast-test".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        event_ingest::save_genesis(&conn, &g).unwrap();
        let mut ls = LogState::from_genesis(&g);

        // Owner DeviceAuthorized — apply directly to build log state.
        let owner_cert = DeviceCert::create(&owner_kp, &owner_dev.public_key(), 1);
        let owner_da = Event::next(
            &owner_dev,
            owner_kp.public_key(),
            g.server_id(),
            None,
            0,
            1,
            EP::DeviceAuthorized { cert: owner_cert },
        );
        ls.apply(&owner_da).unwrap();

        // Owner creates an instant-join invite (requires_approval: false).
        let inv = Event::next(
            &owner_dev,
            owner_kp.public_key(),
            g.server_id(),
            Some(&owner_da),
            1,
            2,
            EP::InviteCreated {
                code_hash: "joinhash".into(),
                max_uses: 10,
                expires_at: 9999999999,
                requires_approval: false,
            },
        );
        ls.apply(&inv).unwrap();

        // Alice registers her device.
        let alice_kp = Keypair::generate();
        let alice_dev = Keypair::generate();
        let alice_cert = DeviceCert::create(&alice_kp, &alice_dev.public_key(), 1);
        let alice_da = Event::next(
            &alice_dev,
            alice_kp.public_key(),
            g.server_id(),
            None,
            0,
            3,
            EP::DeviceAuthorized { cert: alice_cert },
        );
        ls.apply(&alice_da).unwrap();

        // Build Alice's MemberJoined event (not yet applied to ls — SubmitEvent will do it).
        let alice_join = Event::next(
            &alice_dev,
            alice_kp.public_key(),
            g.server_id(),
            Some(&alice_da),
            1,
            4,
            EP::MemberJoined { member: alice_kp.public_key(), invite: inv.hash() },
        );

        // Register alice in the legacy members table (needed for internal lookups).
        members::register_member(&conn, &alice_kp.public_key(), "Alice").unwrap();

        // Seed the live log_state with ls (before alice's join).
        *state.log_state.lock().unwrap() = Some(ls);

        // Submit the MemberJoined event through the real handler.
        let result = handle_request(
            &conn,
            &alice_kp.public_key(),
            false,
            ServerRequest::SubmitEvent { event: alice_join },
            "",
            &state,
        ).unwrap();

        assert!(
            matches!(result.response, ServerResponse::EventAccepted { .. }),
            "MemberJoined should be accepted, got {:?}",
            result.response,
        );
        assert!(
            result.events.iter().any(|b| matches!(&b.event, ServerEvent::MembershipChanged { .. })),
            "an accepted membership event must broadcast MembershipChanged",
        );
    }

    #[test]
    fn get_server_info_hides_structure_from_non_members() {
        use crate::event_ingest;
        use farder_crypto::event_log::Genesis;
        use farder_crypto::event_log_state::LogState;

        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();

        members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();

        let owner_kp = Keypair::generate();
        let everyone_id: u64 = conn
            .query_row("SELECT id FROM roles WHERE name = '@everyone'", [], |row| {
                Ok(row.get::<_, i64>(0)? as u64)
            })
            .unwrap();
        members::register_member(&conn, &owner_kp.public_key(), "Owner").unwrap();
        members::assign_role(&conn, &owner_kp.public_key(), everyone_id).unwrap();

        let g = Genesis {
            version: 1,
            name: "mesh-test".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));
        *state.genesis.lock().unwrap() = Some(g);

        let owner = owner_kp.public_key();
        let stranger = farder_crypto::identity::Keypair::generate().public_key();

        // Non-member gets empty channels/categories/roles but still gets server_id.
        let r = handle_request(&conn, &stranger, false, ServerRequest::GetServerInfo, "", &state).unwrap();
        match r.response {
            ServerResponse::ServerInfo { channels, categories, roles, server_id, .. } => {
                assert!(channels.is_empty() && categories.is_empty() && roles.is_empty(),
                    "non-member gets no channel/role structure");
                assert!(server_id.is_some(), "but still learns server_id to join");
            }
            o => panic!("got {:?}", o),
        }

        // Owner (log member) still gets full ServerInfo response (not an Error).
        let r2 = handle_request(&conn, &owner, true, ServerRequest::GetServerInfo, "", &state).unwrap();
        match r2.response {
            ServerResponse::ServerInfo { .. } => {}
            o => panic!("owner should get ServerInfo, got {:?}", o),
        }
    }

    #[test]
    fn content_block_reason_helper_correctness() {
        use crate::event_ingest;
        use farder_crypto::event_log::Genesis;
        use farder_crypto::event_log_state::LogState;

        // --- Mesh server ---
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();

        members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();

        let owner_kp = Keypair::generate();
        let g = Genesis {
            version: 1,
            name: "mesh-test".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));
        drop(conn);

        let owner_pk = owner_kp.public_key();
        let stranger_pk = Keypair::generate().public_key();

        // Owner is a log member — must not be blocked.
        assert!(
            content_block_reason(&state, &owner_pk).is_none(),
            "log member must not be blocked"
        );

        // Stranger is not a log member — must be blocked.
        let reason = content_block_reason(&state, &stranger_pk);
        assert!(reason.is_some(), "non-member must be blocked on a mesh server");
        assert!(
            reason.unwrap().contains("not a member"),
            "reason should indicate non-member"
        );

        // --- Legacy server (no log_state) ---
        let legacy_state = Arc::new(ServerState::new_for_test().unwrap());
        // log_state stays None
        assert!(
            content_block_reason(&legacy_state, &stranger_pk).is_none(),
            "legacy server (no log) must never block"
        );
    }

    #[test]
    fn add_bot_creates_member_and_remove_deletes_it() {
        let (conn, owner) = setup();
        let state = fake_state();

        // Owner can add a bot.
        let res = handle_request(
            &conn, &owner, true,
            ServerRequest::AddBot { coin_id: "bitcoin".into(), label: "BTC".into() },
            "", &state,
        ).unwrap();
        assert!(matches!(res.response, ServerResponse::Ok), "AddBot should return Ok");
        assert_eq!(res.events.len(), 1, "AddBot should broadcast MemberJoined");
        assert!(
            matches!(&res.events[0].event, ServerEvent::MemberJoined { display_name, .. } if display_name == "BTC"),
            "broadcast should be MemberJoined with bot label"
        );

        // Bots table and members table are both populated.
        let bots = crate::bots::list_bots(&conn).unwrap();
        assert_eq!(bots.len(), 1, "one bot should exist in bots table");
        let bot_pk = bots[0].public_key.clone();
        let all_members = members::list_members(&conn).unwrap();
        assert!(
            all_members.iter().any(|m| m.public_key == bot_pk && m.is_bot),
            "bot should appear in members with is_bot=true"
        );

        // Non-owner cannot add a bot.
        let stranger = farder_crypto::identity::Keypair::generate().public_key();
        let denied = handle_request(
            &conn, &stranger, false,
            ServerRequest::AddBot { coin_id: "ethereum".into(), label: "ETH".into() },
            "", &state,
        ).unwrap();
        assert!(
            !matches!(denied.response, ServerResponse::Ok),
            "non-owner AddBot must be denied"
        );

        // Owner can remove the bot.
        let res2 = handle_request(
            &conn, &owner, true,
            ServerRequest::RemoveBot { bot_public_key: bot_pk.clone() },
            "", &state,
        ).unwrap();
        assert!(matches!(res2.response, ServerResponse::Ok), "RemoveBot should return Ok");
        assert_eq!(res2.events.len(), 1, "RemoveBot should broadcast MemberLeft");
        assert!(
            matches!(&res2.events[0].event, ServerEvent::MemberLeft { public_key } if *public_key == bot_pk),
            "broadcast should be MemberLeft for the bot's key"
        );

        // Both tables cleaned up.
        assert!(crate::bots::list_bots(&conn).unwrap().is_empty(), "bots table should be empty");
        assert!(
            !members::list_members(&conn).unwrap().iter().any(|m| m.public_key == bot_pk),
            "bot should be gone from members table"
        );
    }

    #[test]
    fn alert_subscription_handler_roundtrip() {
        let (conn, owner) = setup();
        let state = fake_state();
        let non_owner = add_member(&conn, "User");

        // Add a bot first.
        handle_request(
            &conn, &owner, true,
            ServerRequest::AddBot { coin_id: "bitcoin".into(), label: "BTC".into() },
            "", &state,
        ).unwrap();
        let bots = crate::bots::list_bots(&conn).unwrap();
        let bot_pk = bots[0].public_key.clone();

        // Non-owner cannot add an alert.
        let denied = handle_request(
            &conn, &non_owner, false,
            ServerRequest::AddBotAlert { bot_public_key: bot_pk.clone(), metric: "price_usd".into(), comparator: "above".into(), threshold: 70000.0 },
            "", &state,
        ).unwrap();
        assert!(
            matches!(denied.response, ServerResponse::Error { .. }),
            "non-owner AddBotAlert must be denied"
        );

        // Invalid metric is rejected.
        let bad = handle_request(
            &conn, &owner, true,
            ServerRequest::AddBotAlert { bot_public_key: bot_pk.clone(), metric: "bogus".into(), comparator: "above".into(), threshold: 1.0 },
            "", &state,
        ).unwrap();
        assert!(matches!(bad.response, ServerResponse::Error { .. }), "invalid metric must be rejected");

        // Invalid comparator is rejected.
        let bad2 = handle_request(
            &conn, &owner, true,
            ServerRequest::AddBotAlert { bot_public_key: bot_pk.clone(), metric: "price_usd".into(), comparator: "nope".into(), threshold: 1.0 },
            "", &state,
        ).unwrap();
        assert!(matches!(bad2.response, ServerResponse::Error { .. }), "invalid comparator must be rejected");

        // Owner can add alerts.
        let r1 = handle_request(
            &conn, &owner, true,
            ServerRequest::AddBotAlert { bot_public_key: bot_pk.clone(), metric: "price_usd".into(), comparator: "above".into(), threshold: 70000.0 },
            "", &state,
        ).unwrap();
        assert!(matches!(r1.response, ServerResponse::Ok), "AddBotAlert should return Ok");

        handle_request(
            &conn, &owner, true,
            ServerRequest::AddBotAlert { bot_public_key: bot_pk.clone(), metric: "change_24h".into(), comparator: "below".into(), threshold: -5.0 },
            "", &state,
        ).unwrap();

        // ListBotAlerts returns both alerts.
        let list_res = handle_request(
            &conn, &owner, true,
            ServerRequest::ListBotAlerts { bot_public_key: bot_pk.clone() },
            "", &state,
        ).unwrap();
        match &list_res.response {
            ServerResponse::BotAlerts { alerts } => assert_eq!(alerts.len(), 2, "should list 2 alerts"),
            other => panic!("expected BotAlerts, got {:?}", other),
        }

        // Non-owner cannot list alerts.
        let denied_list = handle_request(
            &conn, &non_owner, false,
            ServerRequest::ListBotAlerts { bot_public_key: bot_pk.clone() },
            "", &state,
        ).unwrap();
        assert!(matches!(denied_list.response, ServerResponse::Error { .. }), "non-owner ListBotAlerts must be denied");

        // Any member can subscribe (subscriber is always the authenticated caller).
        let sub_res = handle_request(
            &conn, &non_owner, false,
            ServerRequest::SubscribeBot { bot_public_key: bot_pk.clone() },
            "", &state,
        ).unwrap();
        assert!(matches!(sub_res.response, ServerResponse::Ok), "SubscribeBot should return Ok");

        // ListMySubscriptions returns the bot.
        let subs_res = handle_request(
            &conn, &non_owner, false,
            ServerRequest::ListMySubscriptions,
            "", &state,
        ).unwrap();
        match &subs_res.response {
            ServerResponse::MySubscriptions { bot_public_keys } => {
                assert_eq!(bot_public_keys.len(), 1);
                assert_eq!(bot_public_keys[0], bot_pk);
            }
            other => panic!("expected MySubscriptions, got {:?}", other),
        }

        // Any member can unsubscribe.
        let unsub_res = handle_request(
            &conn, &non_owner, false,
            ServerRequest::UnsubscribeBot { bot_public_key: bot_pk.clone() },
            "", &state,
        ).unwrap();
        assert!(matches!(unsub_res.response, ServerResponse::Ok), "UnsubscribeBot should return Ok");
        let subs_after = handle_request(
            &conn, &non_owner, false,
            ServerRequest::ListMySubscriptions,
            "", &state,
        ).unwrap();
        match &subs_after.response {
            ServerResponse::MySubscriptions { bot_public_keys } => assert!(bot_public_keys.is_empty()),
            other => panic!("expected MySubscriptions, got {:?}", other),
        }

        // RemoveBotAlert (owner-gated): remove first alert.
        let alerts_before = crate::bots::list_alerts_for_bot(&conn, &bot_pk).unwrap();
        assert_eq!(alerts_before.len(), 2);
        let first_id = alerts_before[0].id;
        handle_request(
            &conn, &owner, true,
            ServerRequest::RemoveBotAlert { alert_id: first_id },
            "", &state,
        ).unwrap();
        let alerts_after = crate::bots::list_alerts_for_bot(&conn, &bot_pk).unwrap();
        assert_eq!(alerts_after.len(), 1, "should have 1 alert after RemoveBotAlert");

        // RemoveBot cascades: re-subscribe so we can verify cascade.
        handle_request(&conn, &non_owner, false, ServerRequest::SubscribeBot { bot_public_key: bot_pk.clone() }, "", &state).unwrap();
        handle_request(
            &conn, &owner, true,
            ServerRequest::RemoveBot { bot_public_key: bot_pk.clone() },
            "", &state,
        ).unwrap();
        assert!(crate::bots::list_alerts_for_bot(&conn, &bot_pk).unwrap().is_empty(), "alerts must be gone after RemoveBot");
        assert!(crate::bots::list_subscribers_for_bot(&conn, &bot_pk).unwrap().is_empty(), "subscriptions must be gone after RemoveBot");
    }

    #[test]
    fn webhook_crud_handler_arms() {
        let (conn, owner) = setup();
        let state = fake_state();
        let channel_id = make_channel(&conn);
        let non_owner = add_member(&conn, "NonOwner");

        // Non-owner must be denied.
        let denied = handle_request(
            &conn, &non_owner, false,
            ServerRequest::CreateWebhook { channel_id, name: "CI".into() },
            "", &state,
        ).unwrap();
        assert!(
            matches!(&denied.response, ServerResponse::Error { reason } if reason.contains("MANAGE_SERVER")),
            "non-owner CreateWebhook must be denied"
        );

        // Owner creates a webhook.
        let res = handle_request(
            &conn, &owner, true,
            ServerRequest::CreateWebhook { channel_id, name: "CI".into() },
            "", &state,
        ).unwrap();
        let (wh_id, _token) = match res.response {
            ServerResponse::WebhookToken { id, token, .. } => (id, token),
            other => panic!("expected WebhookToken, got {:?}", other),
        };

        // ListWebhooks returns it (no token).
        let list_res = handle_request(
            &conn, &owner, true,
            ServerRequest::ListWebhooks { channel_id },
            "", &state,
        ).unwrap();
        match list_res.response {
            ServerResponse::Webhooks { webhooks } => {
                assert_eq!(webhooks.len(), 1);
                assert_eq!(webhooks[0].id, wh_id);
                assert_eq!(webhooks[0].name, "CI");
            }
            other => panic!("expected Webhooks, got {:?}", other),
        }

        // RegenerateWebhookToken rotates the token.
        let regen_res = handle_request(
            &conn, &owner, true,
            ServerRequest::RegenerateWebhookToken { id: wh_id },
            "", &state,
        ).unwrap();
        assert!(
            matches!(regen_res.response, ServerResponse::WebhookToken { .. }),
            "RegenerateWebhookToken must return WebhookToken"
        );

        // Non-existent webhook returns an error.
        let bad_res = handle_request(
            &conn, &owner, true,
            ServerRequest::RegenerateWebhookToken { id: 9999 },
            "", &state,
        ).unwrap();
        assert!(
            matches!(&bad_res.response, ServerResponse::Error { reason } if reason.contains("not found")),
            "missing webhook must return error"
        );

        // DeleteWebhook removes it.
        let del_res = handle_request(
            &conn, &owner, true,
            ServerRequest::DeleteWebhook { id: wh_id },
            "", &state,
        ).unwrap();
        assert!(matches!(del_res.response, ServerResponse::Ok), "DeleteWebhook must return Ok");

        // ListWebhooks now empty.
        let list2 = handle_request(
            &conn, &owner, true,
            ServerRequest::ListWebhooks { channel_id },
            "", &state,
        ).unwrap();
        match list2.response {
            ServerResponse::Webhooks { webhooks } => assert!(webhooks.is_empty(), "list must be empty after delete"),
            other => panic!("expected Webhooks, got {:?}", other),
        }
    }

    // -----------------------------------------------------------------------
    // RunCommand channel-authorization tests
    // Tests for check_run_command_channel_auth — the function called by the
    // RunCommand dispatch arm in connection.rs before any outbound work.
    // -----------------------------------------------------------------------

    /// A member who lacks SEND_MESSAGES on the target channel must be refused.
    /// Also verifies that no message is inserted (the check happens before insert).
    #[test]
    fn test_run_command_auth_no_send_messages() {
        let (conn, _owner_pk) = setup();
        let channel_id = make_channel(&conn);

        // Strip SEND_MESSAGES from @everyone.
        conn.execute(
            "UPDATE roles SET permissions = ?1 WHERE name = '@everyone' AND builtin = 1",
            rusqlite::params![permissions::VIEW_CHANNEL as i64 | permissions::READ_MESSAGES as i64],
        )
        .unwrap();

        let restricted = add_member(&conn, "ReadOnly");

        let result = check_run_command_channel_auth(&conn, &restricted, false, channel_id).unwrap();
        match result {
            Some(reason) => assert!(
                reason.contains("SEND_MESSAGES"),
                "expected SEND_MESSAGES denial, got: {reason}"
            ),
            None => panic!("expected auth denial, got Ok(None)"),
        }

        // Confirm nothing was inserted (auth check fires before any insert).
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages WHERE channel_id = ?1", [channel_id as i64], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "no message must be inserted when auth fails");
    }

    /// A timed-out member must be refused regardless of their channel permissions.
    #[test]
    fn test_run_command_auth_timed_out() {
        let (conn, _owner_pk) = setup();
        let channel_id = make_channel(&conn);

        let actor = add_member(&conn, "SpammerActual");
        // Apply a 60-second timeout.
        members::set_timeout(&conn, &actor, current_unix_ms() + 60_000, Some("testing")).unwrap();

        let result = check_run_command_channel_auth(&conn, &actor, false, channel_id).unwrap();
        match result {
            Some(reason) => assert!(
                reason.contains("timed out"),
                "expected timed-out denial, got: {reason}"
            ),
            None => panic!("expected timed-out denial, got Ok(None)"),
        }
    }

    /// Owner is never blocked by the permission check (owners get ALL_PERMISSIONS).
    #[test]
    fn test_run_command_auth_owner_allowed() {
        let (conn, owner_pk) = setup();
        let channel_id = make_channel(&conn);

        let result = check_run_command_channel_auth(&conn, &owner_pk, true, channel_id).unwrap();
        assert!(result.is_none(), "owner must pass auth, got: {result:?}");
    }

    // -----------------------------------------------------------------------
    // Polls
    // -----------------------------------------------------------------------

    fn make_poll(conn: &Connection, channel_id: u64, creator: &PublicKey, closes_at: Option<i64>) -> i64 {
        crate::polls::create(
            conn,
            channel_id as i64,
            1,
            creator,
            "Q?",
            &["a".to_string(), "b".to_string()],
            closes_at,
        )
        .unwrap()
    }

    fn expect_err(result: &HandleResult, needle: &str) {
        match &result.response {
            ServerResponse::Error { reason } => {
                assert!(reason.contains(needle), "expected '{needle}' error, got: {reason}")
            }
            other => panic!("expected Error containing '{needle}', got {other:?}"),
        }
    }

    #[test]
    fn test_vote_poll_happy_emits_poll_updated_to_subscribers() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let voter = add_member(&conn, "Voter");
        let poll_id = make_poll(&conn, channel_id, &creator, None);

        let result = handle_request(
            &conn, &voter, false,
            ServerRequest::VotePoll { poll_id, option_index: 1 },
            "", &fake_state(),
        ).unwrap();
        assert!(matches!(result.response, ServerResponse::Ok));
        assert_eq!(result.events.len(), 1);
        match &result.events[0] {
            BroadcastEvent { target: EventTarget::Subscribers(cid), event: ServerEvent::PollUpdated { poll } } => {
                assert_eq!(*cid, channel_id);
                assert_eq!(poll.counts, vec![0, 1]);
                assert_eq!(poll.total_votes, 1);
                assert!(!poll.closed);
            }
            other => panic!("expected PollUpdated to Subscribers, got {other:?}"),
        }
    }

    #[test]
    fn picking_several_answers_and_a_poll_with_names() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let voter = add_member(&conn, "Voter");
        let poll_id = make_poll(&conn, channel_id, &voter, None);
        let ask = |r| handle_request(&conn, &voter, false, r, "", &fake_state()).unwrap();
        // A plain poll: one answer, by the new way too, and nothing about it that an older app cannot read.
        expect_err(&ask(ServerRequest::VotePollFor { poll_id, options: vec![0, 1] }), "you can pick 1 at most");
        let r = ask(ServerRequest::VotePollFor { poll_id, options: vec![1] });
        assert!(matches!(&r.events[..], [BroadcastEvent { event: ServerEvent::PollUpdated { .. }, .. }]), "{:?}", r.events);

        conn.execute("INSERT INTO poll_kinds (poll_id, choices, named) VALUES (?1, 2, 1)", [poll_id]).unwrap();
        // An app that does not say names are shown must not give one away.
        assert!(matches!(ask(ServerRequest::VotePoll { poll_id, option_index: 0 }).response, ServerResponse::Error { reason } if reason.contains("everybody sees")));
        let r = ask(ServerRequest::VotePollFor { poll_id, options: vec![1, 0, 1] });
        assert!(matches!(&r.events[1].event, ServerEvent::PollMoreUpdated { more } if more.voters == 1 && more.who == vec![vec![voter.clone()]; 2]), "{:?}", r.events);
        assert!(ask(ServerRequest::VotePollFor { poll_id, options: vec![0, 1] }).events.is_empty(), "nothing changed");
        expect_err(&ask(ServerRequest::VotePollFor { poll_id, options: vec![2] }), "invalid option");
        match ask(ServerRequest::GetPollMore { poll_id }).response {
            ServerResponse::PollMore { more, mine } => assert_eq!((more.choices, more.named, mine), (2, true, vec![0, 1])),
            other => panic!("{other:?}"),
        }
        assert!(matches!(ask(ServerRequest::RetractVote { poll_id }).response, ServerResponse::Ok));
        assert!(crate::polls::picked(&conn, poll_id, &voter).unwrap().is_empty());
    }

    #[test]
    fn test_vote_poll_closed_and_bad_index_errors() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let voter = add_member(&conn, "Voter");
        let state = fake_state();

        // Manually-closed poll → err.
        let closed = make_poll(&conn, channel_id, &creator, None);
        crate::polls::close(&conn, closed, 1_000).unwrap();
        let r = handle_request(&conn, &voter, false,
            ServerRequest::VotePoll { poll_id: closed, option_index: 0 }, "", &state).unwrap();
        expect_err(&r, "poll is closed");

        // Past-closes_at but not yet swept → still err (closed check is exact).
        let unswept = make_poll(&conn, channel_id, &creator, Some(1)); // long past
        let r = handle_request(&conn, &voter, false,
            ServerRequest::VotePoll { poll_id: unswept, option_index: 0 }, "", &state).unwrap();
        expect_err(&r, "poll is closed");

        // Bad option index → err, no vote row.
        let open = make_poll(&conn, channel_id, &creator, None);
        let r = handle_request(&conn, &voter, false,
            ServerRequest::VotePoll { poll_id: open, option_index: 2 }, "", &state).unwrap();
        expect_err(&r, "invalid option");
        assert_eq!(crate::polls::my_vote(&conn, open, &voter).unwrap(), None);
    }

    #[test]
    fn test_poll_hidden_without_view_channel_is_opaque_not_found() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let poll_id = make_poll(&conn, channel_id, &creator, None);
        // Strip VIEW_CHANNEL from @everyone.
        conn.execute(
            "UPDATE roles SET permissions = ?1 WHERE name = '@everyone' AND builtin = 1",
            rusqlite::params![(permissions::READ_MESSAGES | permissions::SEND_MESSAGES) as i64],
        )
        .unwrap();
        let outsider = add_member(&conn, "Outsider");
        let state = fake_state();

        for req in [
            ServerRequest::GetPoll { poll_id },
            ServerRequest::VotePoll { poll_id, option_index: 0 },
            ServerRequest::RetractVote { poll_id },
            ServerRequest::GetPollMore { poll_id },
            ServerRequest::VotePollFor { poll_id, options: vec![0] },
            ServerRequest::ClosePoll { poll_id },
        ] {
            let r = handle_request(&conn, &outsider, false, req, "", &state).unwrap();
            expect_err(&r, "poll not found"); // opaque — no existence oracle
        }
    }

    #[test]
    fn test_vote_and_retract_denied_while_timed_out_but_get_allowed() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let muted = add_member(&conn, "Muted");
        let poll_id = make_poll(&conn, channel_id, &creator, None);
        members::set_timeout(&conn, &muted, current_unix_ms() + 60_000, None).unwrap();
        let state = fake_state();

        let r = handle_request(&conn, &muted, false,
            ServerRequest::VotePoll { poll_id, option_index: 0 }, "", &state).unwrap();
        expect_err(&r, "timed out");
        let r = handle_request(&conn, &muted, false,
            ServerRequest::RetractVote { poll_id }, "", &state).unwrap();
        expect_err(&r, "timed out");
        // Reads stay allowed while timed out.
        let r = handle_request(&conn, &muted, false,
            ServerRequest::GetPoll { poll_id }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Poll { .. }));
    }

    #[test]
    fn test_retract_vote_idempotent_no_event_without_vote() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let voter = add_member(&conn, "Voter");
        let poll_id = make_poll(&conn, channel_id, &creator, None);
        let state = fake_state();

        // No vote yet → plain Ok, NO event.
        let r = handle_request(&conn, &voter, false,
            ServerRequest::RetractVote { poll_id }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert!(r.events.is_empty(), "idempotent retract must not broadcast");

        // With a vote → Ok + PollUpdated with the vote gone.
        crate::polls::vote(&conn, poll_id, &voter, 0).unwrap();
        let r = handle_request(&conn, &voter, false,
            ServerRequest::RetractVote { poll_id }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert_eq!(r.events.len(), 1);
        match &r.events[0].event {
            ServerEvent::PollUpdated { poll } => assert_eq!(poll.total_votes, 0),
            other => panic!("expected PollUpdated, got {other:?}"),
        }
    }

    #[test]
    fn test_close_poll_authz_matrix() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let rando = add_member(&conn, "Rando");
        let moderator = add_member(&conn, "Mod");
        let mod_role = members::create_role(&conn, "Mods", permissions::MANAGE_SERVER, None, 1, false, false).unwrap();
        members::assign_role(&conn, &moderator, mod_role).unwrap();
        let state = fake_state();

        // Non-creator non-mod → denied.
        let p1 = make_poll(&conn, channel_id, &creator, None);
        let r = handle_request(&conn, &rando, false,
            ServerRequest::ClosePoll { poll_id: p1 }, "", &state).unwrap();
        expect_err(&r, "MANAGE_SERVER");
        assert!(crate::polls::get(&conn, p1).unwrap().unwrap().closed_at.is_none());

        // Creator closes their own poll; event carries closed: true.
        let r = handle_request(&conn, &creator, false,
            ServerRequest::ClosePoll { poll_id: p1 }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        match &r.events[0].event {
            ServerEvent::PollUpdated { poll } => assert!(poll.closed),
            other => panic!("expected PollUpdated, got {other:?}"),
        }

        // Double-close → err.
        let r = handle_request(&conn, &creator, false,
            ServerRequest::ClosePoll { poll_id: p1 }, "", &state).unwrap();
        expect_err(&r, "poll already closed");

        // MANAGE_SERVER holder closes someone else's poll.
        let p2 = make_poll(&conn, channel_id, &creator, None);
        let r = handle_request(&conn, &moderator, false,
            ServerRequest::ClosePoll { poll_id: p2 }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert!(crate::polls::get(&conn, p2).unwrap().unwrap().closed_at.is_some());
    }

    #[test]
    fn test_get_poll_my_vote_per_requester() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let alice = add_member(&conn, "Alice");
        let bob = add_member(&conn, "Bob");
        let poll_id = make_poll(&conn, channel_id, &creator, None);
        crate::polls::vote(&conn, poll_id, &alice, 0).unwrap();
        crate::polls::vote(&conn, poll_id, &bob, 1).unwrap();
        let state = fake_state();

        for (who, expected) in [(&alice, Some(0u32)), (&bob, Some(1u32)), (&creator, None)] {
            let r = handle_request(&conn, who, false,
                ServerRequest::GetPoll { poll_id }, "", &state).unwrap();
            match r.response {
                ServerResponse::Poll { poll, my_vote } => {
                    assert_eq!(my_vote, expected, "my_vote is requester-specific");
                    assert_eq!(poll.total_votes, 2);
                }
                other => panic!("expected Poll, got {other:?}"),
            }
        }
    }

    #[test]
    fn test_delete_message_closes_open_poll() {
        let (mut conn, owner_pk) = setup();
        let channel_id = make_channel(&conn);
        let parsed = crate::polls::parse_poll_args("Q? | a | b").unwrap();
        let (msg, info) =
            crate::polls::create_poll_card(&mut conn, channel_id, &owner_pk, &parsed, crate::db::now()).unwrap();

        let r = handle_request(&conn, &owner_pk, true,
            ServerRequest::DeleteMessage { message_id: msg.id }, "", &fake_state()).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert!(r.events.iter().any(|e| matches!(e.event, ServerEvent::MessageDeleted { .. })));
        let closed_event = r.events.iter().find_map(|e| match &e.event {
            ServerEvent::PollUpdated { poll } => Some(poll),
            _ => None,
        });
        assert!(closed_event.expect("PollUpdated alongside MessageDeleted").closed);
        // Poll + vote rows retained, but closed.
        assert!(crate::polls::get(&conn, info.id).unwrap().unwrap().closed_at.is_some());
    }

    #[test]
    fn test_vote_poll_rate_limited_by_widget_limiter() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let voter = add_member(&conn, "Voter");
        let poll_id = make_poll(&conn, channel_id, &creator, None);
        let state = fake_state(); // one state → limiter persists across calls

        // 10 interactions in the window pass; the 11th is rate limited.
        for i in 0..10 {
            let r = handle_request(&conn, &voter, false,
                ServerRequest::VotePoll { poll_id, option_index: i % 2 }, "", &state).unwrap();
            assert!(matches!(r.response, ServerResponse::Ok), "vote {i} should pass");
        }
        let r = handle_request(&conn, &voter, false,
            ServerRequest::VotePoll { poll_id, option_index: 0 }, "", &state).unwrap();
        expect_err(&r, "slow down");
        // GetPoll is unlimited (read).
        let r = handle_request(&conn, &voter, false,
            ServerRequest::GetPoll { poll_id }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Poll { .. }));
    }

    #[test]
    fn test_add_command_poll_kind_no_extra_fields_and_takes_arg() {
        let (conn, owner_pk) = setup();
        let r = handle_request(&conn, &owner_pk, true,
            ServerRequest::AddCommand {
                name: "Poll".into(),
                trigger: "poll".into(),
                description: "start a poll".into(),
                kind: "poll".into(),
                body_text: None,
                url_template: None,
                value_path: None,
                response_template: None,
                unit: None,
            },
            "", &fake_state()).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok), "poll kind needs no extra fields: {:?}", r.response);
        let infos = crate::commands::list_infos(&conn).unwrap();
        let cmd = infos.iter().find(|c| c.trigger == "poll").unwrap();
        assert!(cmd.takes_arg, "poll commands take an arg (autocomplete trailing space)");

        // Unknown kind → widened error text.
        let r = handle_request(&conn, &owner_pk, true,
            ServerRequest::AddCommand {
                name: "X".into(), trigger: "x".into(), description: "d".into(), kind: "bogus".into(),
                body_text: None, url_template: None, value_path: None, response_template: None, unit: None,
            },
            "", &fake_state()).unwrap();
        expect_err(&r, "kind must be 'text', 'api', 'poll', 'giveaway', 'event' or 'reminder'");
    }

    // -----------------------------------------------------------------------
    // Giveaways
    // -----------------------------------------------------------------------

    fn make_giveaway(conn: &Connection, channel_id: u64, creator: &PublicKey, ends_at: i64) -> i64 {
        crate::giveaways::create(conn, channel_id as i64, 1, creator, "prize", ends_at).unwrap()
    }

    fn far_future() -> i64 {
        crate::db::now() as i64 + 10_000
    }

    #[test]
    fn test_enter_giveaway_happy_and_idempotent() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let entrant = add_member(&conn, "Entrant");
        let gid = make_giveaway(&conn, channel_id, &creator, far_future());
        let state = fake_state();

        let r = handle_request(&conn, &entrant, false,
            ServerRequest::EnterGiveaway { giveaway_id: gid }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert_eq!(r.events.len(), 1);
        match &r.events[0] {
            BroadcastEvent { target: EventTarget::Subscribers(cid), event: ServerEvent::GiveawayUpdated { giveaway } } => {
                assert_eq!(*cid, channel_id);
                assert_eq!(giveaway.entry_count, 1);
                assert_eq!(giveaway.status, "open");
            }
            other => panic!("expected GiveawayUpdated to Subscribers, got {other:?}"),
        }
        // Double-enter: Ok, NO event, still one row.
        let r = handle_request(&conn, &entrant, false,
            ServerRequest::EnterGiveaway { giveaway_id: gid }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert!(r.events.is_empty(), "idempotent enter must not broadcast");
        assert!(crate::giveaways::my_entered(&conn, gid, &entrant).unwrap());
    }

    #[test]
    fn test_leave_giveaway_idempotent() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let entrant = add_member(&conn, "Entrant");
        let gid = make_giveaway(&conn, channel_id, &creator, far_future());
        let state = fake_state();

        // No entry yet → plain Ok, NO event.
        let r = handle_request(&conn, &entrant, false,
            ServerRequest::LeaveGiveaway { giveaway_id: gid }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert!(r.events.is_empty(), "idempotent leave must not broadcast");

        // With an entry → Ok + GiveawayUpdated with the count back at 0.
        crate::giveaways::enter(&conn, gid, &entrant, 1).unwrap();
        let r = handle_request(&conn, &entrant, false,
            ServerRequest::LeaveGiveaway { giveaway_id: gid }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert_eq!(r.events.len(), 1);
        match &r.events[0].event {
            ServerEvent::GiveawayUpdated { giveaway } => assert_eq!(giveaway.entry_count, 0),
            other => panic!("expected GiveawayUpdated, got {other:?}"),
        }
    }

    #[test]
    fn test_enter_leave_denied_while_timed_out_but_get_allowed() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let muted = add_member(&conn, "Muted");
        let gid = make_giveaway(&conn, channel_id, &creator, far_future());
        members::set_timeout(&conn, &muted, current_unix_ms() + 60_000, None).unwrap();
        let state = fake_state();

        let r = handle_request(&conn, &muted, false,
            ServerRequest::EnterGiveaway { giveaway_id: gid }, "", &state).unwrap();
        expect_err(&r, "timed out");
        let r = handle_request(&conn, &muted, false,
            ServerRequest::LeaveGiveaway { giveaway_id: gid }, "", &state).unwrap();
        expect_err(&r, "timed out");
        // Reads stay allowed while timed out.
        let r = handle_request(&conn, &muted, false,
            ServerRequest::GetGiveaway { giveaway_id: gid }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Giveaway { .. }));
    }

    #[test]
    fn test_enter_after_ends_at_and_on_cancelled_errors() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let entrant = add_member(&conn, "Entrant");
        let state = fake_state();

        // Past ends_at but not yet swept → err (belt-and-braces, no late entries).
        let past = make_giveaway(&conn, channel_id, &creator, 1);
        let r = handle_request(&conn, &entrant, false,
            ServerRequest::EnterGiveaway { giveaway_id: past }, "", &state).unwrap();
        expect_err(&r, "this giveaway has ended");
        assert!(!crate::giveaways::my_entered(&conn, past, &entrant).unwrap());

        // Cancelled → its own error.
        let cancelled = make_giveaway(&conn, channel_id, &creator, far_future());
        crate::giveaways::cancel(&conn, cancelled).unwrap();
        let r = handle_request(&conn, &entrant, false,
            ServerRequest::EnterGiveaway { giveaway_id: cancelled }, "", &state).unwrap();
        expect_err(&r, "this giveaway was cancelled");
        // Leave on cancelled also errs.
        let r = handle_request(&conn, &entrant, false,
            ServerRequest::LeaveGiveaway { giveaway_id: cancelled }, "", &state).unwrap();
        expect_err(&r, "this giveaway was cancelled");
    }

    #[test]
    fn test_giveaway_hidden_without_view_channel_is_opaque_not_found() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let gid = make_giveaway(&conn, channel_id, &creator, far_future());
        // Strip VIEW_CHANNEL from @everyone.
        conn.execute(
            "UPDATE roles SET permissions = ?1 WHERE name = '@everyone' AND builtin = 1",
            rusqlite::params![(permissions::READ_MESSAGES | permissions::SEND_MESSAGES) as i64],
        )
        .unwrap();
        let outsider = add_member(&conn, "Outsider");
        let state = fake_state();

        for req in [
            ServerRequest::GetGiveaway { giveaway_id: gid },
            ServerRequest::EnterGiveaway { giveaway_id: gid },
            ServerRequest::LeaveGiveaway { giveaway_id: gid },
            ServerRequest::CancelGiveaway { giveaway_id: gid },
            ServerRequest::RerollGiveaway { giveaway_id: gid },
            ServerRequest::GetGiveawayMore { giveaway_id: gid },
            ServerRequest::RerollGiveawayFor { giveaway_id: gid, winner: outsider.clone() },
        ] {
            let r = handle_request(&conn, &outsider, false, req, "", &state).unwrap();
            expect_err(&r, "giveaway not found"); // opaque — no existence oracle
        }
    }

    #[test]
    fn test_cancel_giveaway_authz_matrix() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let rando = add_member(&conn, "Rando");
        let moderator = add_member(&conn, "Mod");
        let mod_role = members::create_role(&conn, "Mods", permissions::MANAGE_SERVER, None, 1, false, false).unwrap();
        members::assign_role(&conn, &moderator, mod_role).unwrap();
        let state = fake_state();

        // Non-creator non-mod → denied, still open.
        let g1 = make_giveaway(&conn, channel_id, &creator, far_future());
        let r = handle_request(&conn, &rando, false,
            ServerRequest::CancelGiveaway { giveaway_id: g1 }, "", &state).unwrap();
        expect_err(&r, "only the creator or a moderator can cancel");
        assert_eq!(crate::giveaways::get(&conn, g1).unwrap().unwrap().status, "open");

        // Creator cancels their own; event carries status cancelled; no announcement.
        let msgs_before: i64 = conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0)).unwrap();
        let r = handle_request(&conn, &creator, false,
            ServerRequest::CancelGiveaway { giveaway_id: g1 }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert_eq!(r.events.len(), 1);
        match &r.events[0].event {
            ServerEvent::GiveawayUpdated { giveaway } => assert_eq!(giveaway.status, "cancelled"),
            other => panic!("expected GiveawayUpdated, got {other:?}"),
        }
        let msgs_after: i64 = conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0)).unwrap();
        assert_eq!(msgs_before, msgs_after, "cancel posts no announcement");

        // Double-cancel → err.
        let r = handle_request(&conn, &creator, false,
            ServerRequest::CancelGiveaway { giveaway_id: g1 }, "", &state).unwrap();
        expect_err(&r, "giveaway already ended");

        // MANAGE_SERVER holder cancels someone else's.
        let g2 = make_giveaway(&conn, channel_id, &creator, far_future());
        let r = handle_request(&conn, &moderator, false,
            ServerRequest::CancelGiveaway { giveaway_id: g2 }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert_eq!(crate::giveaways::get(&conn, g2).unwrap().unwrap().status, "cancelled");
    }

    #[test]
    fn test_reroll_giveaway_gates_and_happy_path() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let rando = add_member(&conn, "Rando");
        let entrant = add_member(&conn, "Entrant");
        let state = fake_state();

        // On an OPEN giveaway → err.
        let open = make_giveaway(&conn, channel_id, &creator, far_future());
        let r = handle_request(&conn, &creator, false,
            ServerRequest::RerollGiveaway { giveaway_id: open }, "", &state).unwrap();
        expect_err(&r, "can only reroll a finished giveaway with a winner");

        // Ended with NO winner (no entries) → err.
        let empty = make_giveaway(&conn, channel_id, &creator, 1);
        let row = crate::giveaways::get(&conn, empty).unwrap().unwrap();
        crate::giveaways::close_and_draw(&conn, &row).unwrap();
        let r = handle_request(&conn, &creator, false,
            ServerRequest::RerollGiveaway { giveaway_id: empty }, "", &state).unwrap();
        expect_err(&r, "can only reroll a finished giveaway with a winner");

        // Ended with a winner: non-creator non-mod denied.
        let g = make_giveaway(&conn, channel_id, &creator, 1);
        crate::giveaways::enter(&conn, g, &entrant, 1).unwrap();
        let row = crate::giveaways::get(&conn, g).unwrap().unwrap();
        crate::giveaways::close_and_draw(&conn, &row).unwrap();
        let r = handle_request(&conn, &rando, false,
            ServerRequest::RerollGiveaway { giveaway_id: g }, "", &state).unwrap();
        expect_err(&r, "only the creator or a moderator can reroll");

        // Creator rerolls → Ok + [GiveawayUpdated, NewMessage announcement].
        let r = handle_request(&conn, &creator, false,
            ServerRequest::RerollGiveaway { giveaway_id: g }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert_eq!(r.events.len(), 2);
        match (&r.events[0].event, &r.events[1].event) {
            (ServerEvent::GiveawayUpdated { giveaway }, ServerEvent::NewMessage { message }) => {
                assert_eq!(giveaway.winner.as_ref(), Some(&entrant));
                assert!(message.content.contains("Reroll"));
            }
            other => panic!("expected [GiveawayUpdated, NewMessage], got {other:?}"),
        }

        // All entrants ineligible → err, previous winner stands.
        members::ban_member(&conn, &entrant, None).unwrap();
        let r = handle_request(&conn, &creator, false,
            ServerRequest::RerollGiveaway { giveaway_id: g }, "", &state).unwrap();
        expect_err(&r, "no eligible entries to reroll");
        assert_eq!(
            crate::giveaways::get(&conn, g).unwrap().unwrap().winner,
            Some(entrant),
            "previous winner stands when the eligible set is empty"
        );
    }

    #[test]
    fn test_get_giveaway_my_entered_per_requester() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let alice = add_member(&conn, "Alice");
        let bob = add_member(&conn, "Bob");
        let gid = make_giveaway(&conn, channel_id, &creator, far_future());
        crate::giveaways::enter(&conn, gid, &alice, 1).unwrap();
        let state = fake_state();

        for (who, expected) in [(&alice, true), (&bob, false), (&creator, false)] {
            let r = handle_request(&conn, who, false,
                ServerRequest::GetGiveaway { giveaway_id: gid }, "", &state).unwrap();
            match r.response {
                ServerResponse::Giveaway { giveaway, my_entered } => {
                    assert_eq!(my_entered, expected, "my_entered is requester-specific");
                    assert_eq!(giveaway.entry_count, 1);
                    assert_eq!(giveaway.status, "open");
                }
                other => panic!("expected Giveaway, got {other:?}"),
            }
        }
    }

    #[test]
    fn test_delete_message_cancels_open_giveaway() {
        let (mut conn, owner_pk) = setup();
        let channel_id = make_channel(&conn);
        let (msg, info) = crate::giveaways::create_giveaway_card(
            &mut conn, channel_id, &owner_pk, "prize", 3_600, &Default::default(), crate::db::now(),
        )
        .unwrap().unwrap();
        let entrant = add_member(&conn, "Entrant");
        crate::giveaways::enter(&conn, info.id, &entrant, 1).unwrap();

        let r = handle_request(&conn, &owner_pk, true,
            ServerRequest::DeleteMessage { message_id: msg.id }, "", &fake_state()).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert!(r.events.iter().any(|e| matches!(e.event, ServerEvent::MessageDeleted { .. })));
        let cancelled_event = r.events.iter().find_map(|e| match &e.event {
            ServerEvent::GiveawayUpdated { giveaway } => Some(giveaway),
            _ => None,
        });
        assert_eq!(
            cancelled_event.expect("GiveawayUpdated alongside MessageDeleted").status,
            "cancelled"
        );
        // Rows retained but cancelled; the sweeper will never draw it.
        assert_eq!(crate::giveaways::get(&conn, info.id).unwrap().unwrap().status, "cancelled");
        let due = crate::giveaways::list_due(&conn, i64::MAX).unwrap();
        assert!(due.iter().all(|g| g.id != info.id), "cancelled giveaway never due");
    }

    #[test]
    fn test_delete_message_on_ended_giveaway_changes_nothing() {
        let (mut conn, owner_pk) = setup();
        let channel_id = make_channel(&conn);
        let (msg, info) = crate::giveaways::create_giveaway_card(
            &mut conn, channel_id, &owner_pk, "prize", 3_600, &Default::default(), crate::db::now(),
        )
        .unwrap().unwrap();
        let entrant = add_member(&conn, "Entrant");
        crate::giveaways::enter(&conn, info.id, &entrant, 1).unwrap();
        let row = crate::giveaways::get(&conn, info.id).unwrap().unwrap();
        crate::giveaways::close_and_draw(&conn, &row).unwrap();

        let r = handle_request(&conn, &owner_pk, true,
            ServerRequest::DeleteMessage { message_id: msg.id }, "", &fake_state()).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert!(
            !r.events.iter().any(|e| matches!(e.event, ServerEvent::GiveawayUpdated { .. })),
            "ended giveaway card delete emits no GiveawayUpdated"
        );
        let after = crate::giveaways::get(&conn, info.id).unwrap().unwrap();
        assert_eq!(after.status, "ended", "winner stands");
        assert_eq!(after.winner, Some(entrant));
    }

    #[test]
    fn test_enter_giveaway_rate_limited_by_widget_limiter() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let entrant = add_member(&conn, "Entrant");
        let gid = make_giveaway(&conn, channel_id, &creator, far_future());
        let state = fake_state(); // one state → limiter persists across calls

        // 10 interactions in the window pass; the 11th is rate limited.
        for i in 0..5 {
            let r = handle_request(&conn, &entrant, false,
                ServerRequest::EnterGiveaway { giveaway_id: gid }, "", &state).unwrap();
            assert!(matches!(r.response, ServerResponse::Ok), "enter {i} should pass");
            let r = handle_request(&conn, &entrant, false,
                ServerRequest::LeaveGiveaway { giveaway_id: gid }, "", &state).unwrap();
            assert!(matches!(r.response, ServerResponse::Ok), "leave {i} should pass");
        }
        let r = handle_request(&conn, &entrant, false,
            ServerRequest::EnterGiveaway { giveaway_id: gid }, "", &state).unwrap();
        expect_err(&r, "slow down");
        // GetGiveaway is unlimited (read).
        let r = handle_request(&conn, &entrant, false,
            ServerRequest::GetGiveaway { giveaway_id: gid }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Giveaway { .. }));
    }

    #[test]
    fn test_add_command_giveaway_kind_no_extra_fields_and_takes_arg() {
        let (conn, owner_pk) = setup();
        let r = handle_request(&conn, &owner_pk, true,
            ServerRequest::AddCommand {
                name: "Giveaway".into(),
                trigger: "giveaway".into(),
                description: "start a giveaway".into(),
                kind: "giveaway".into(),
                body_text: None,
                url_template: None,
                value_path: None,
                response_template: None,
                unit: None,
            },
            "", &fake_state()).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok), "giveaway kind needs no extra fields: {:?}", r.response);
        let infos = crate::commands::list_infos(&conn).unwrap();
        let cmd = infos.iter().find(|c| c.trigger == "giveaway").unwrap();
        assert!(cmd.takes_arg, "giveaway commands take an arg (autocomplete trailing space)");
    }

    // -----------------------------------------------------------------------
    // ListActiveWidgets
    // -----------------------------------------------------------------------

    fn err_reason(r: &HandleResult) -> String {
        match &r.response {
            ServerResponse::Error { reason } => reason.clone(),
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[allow(clippy::type_complexity)]
    fn active_widgets(
        r: HandleResult,
    ) -> (
        Vec<farder_protocol::server::PollInfo>,
        Vec<farder_protocol::server::GiveawayInfo>,
        Vec<farder_protocol::server::EventInfo>,
    ) {
        match r.response {
            ServerResponse::ActiveWidgets { polls, giveaways, events } => (polls, giveaways, events),
            other => panic!("expected ActiveWidgets, got {other:?}"),
        }
    }

    fn set_poll_created_at(conn: &Connection, id: i64, t: i64) {
        conn.execute("UPDATE polls SET created_at = ?2 WHERE id = ?1", rusqlite::params![id, t]).unwrap();
    }

    fn set_giveaway_created_at(conn: &Connection, id: i64, t: i64) {
        conn.execute("UPDATE giveaways SET created_at = ?2 WHERE id = ?1", rusqlite::params![id, t]).unwrap();
    }

    #[test]
    fn test_list_active_widgets_happy_open_only_and_no_per_viewer_fields() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let voter = add_member(&conn, "Voter");
        let other = add_member(&conn, "Other");
        let state = fake_state();

        let p1 = make_poll(&conn, channel_id, &creator, None);
        let g1 = make_giveaway(&conn, channel_id, &creator, far_future());
        let p2 = make_poll(&conn, channel_id, &creator, Some(far_future()));
        // Excluded: closed poll, past-closes_at unswept poll, cancelled giveaway.
        let closed = make_poll(&conn, channel_id, &creator, None);
        crate::polls::close(&conn, closed, 1_000).unwrap();
        let _unswept = make_poll(&conn, channel_id, &creator, Some(1));
        let cancelled = make_giveaway(&conn, channel_id, &creator, far_future());
        crate::giveaways::cancel(&conn, cancelled).unwrap();
        crate::polls::vote(&conn, p1, &voter, 0).unwrap();

        let r = handle_request(&conn, &voter, false,
            ServerRequest::ListActiveWidgets { channel_id }, "", &state).unwrap();
        assert!(r.events.is_empty(), "reads never broadcast");
        let (polls, giveaways, _events) = active_widgets(r);
        assert_eq!(polls.iter().map(|p| p.id).collect::<Vec<_>>(), vec![p1, p2],
            "open polls only, oldest-first");
        assert_eq!(giveaways.iter().map(|g| g.id).collect::<Vec<_>>(), vec![g1],
            "open giveaways only");
        assert_eq!(polls[0].counts, vec![1, 0]);

        // No per-viewer fields: a voter and a non-voter get byte-equal lists.
        let r2 = handle_request(&conn, &other, false,
            ServerRequest::ListActiveWidgets { channel_id }, "", &state).unwrap();
        let (polls2, giveaways2, _events2) = active_widgets(r2);
        assert_eq!(polls, polls2, "response is requester-independent (no my_vote)");
        assert_eq!(giveaways, giveaways2, "response is requester-independent (no my_entered)");

        // A widget-free channel answers with empty lists, not an error.
        let empty_channel = channels::create_channel(&conn, "empty", ChannelType::Text, None, 1).unwrap();
        let r = handle_request(&conn, &voter, false,
            ServerRequest::ListActiveWidgets { channel_id: empty_channel }, "", &state).unwrap();
        let (polls, giveaways, _events) = active_widgets(r);
        assert!(polls.is_empty() && giveaways.is_empty());
    }

    #[test]
    fn test_list_active_widgets_combined_cap_20_by_created_at() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let state = fake_state();

        // 15 polls at t=1000,1010,…,1140 and 10 giveaways at t=1005,1015,…,1095
        // (created_at ascending within each kind, matching production order).
        // The 20 oldest combined are the first 10 polls + all 10 giveaways;
        // the 5 newest polls fall past the cap.
        let mut poll_ids = Vec::new();
        for i in 0..15i64 {
            let id = make_poll(&conn, channel_id, &creator, None);
            set_poll_created_at(&conn, id, 1_000 + i * 10);
            poll_ids.push(id);
        }
        let mut giveaway_ids = Vec::new();
        for j in 0..10i64 {
            let id = make_giveaway(&conn, channel_id, &creator, far_future());
            set_giveaway_created_at(&conn, id, 1_005 + j * 10);
            giveaway_ids.push(id);
        }

        let r = handle_request(&conn, &creator, false,
            ServerRequest::ListActiveWidgets { channel_id }, "", &state).unwrap();
        let (polls, giveaways, _events) = active_widgets(r);
        assert_eq!(polls.len() + giveaways.len(), 20, "combined cap");
        assert_eq!(
            polls.iter().map(|p| p.id).collect::<Vec<_>>(),
            poll_ids[..10].to_vec(),
            "the 10 oldest polls survive the merge by created_at"
        );
        assert_eq!(
            giveaways.iter().map(|g| g.id).collect::<Vec<_>>(),
            giveaway_ids,
            "all 10 giveaways are within the 20 oldest"
        );
    }

    #[test]
    fn test_list_active_widgets_hidden_and_missing_channel_identical_opaque_error() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let _ = make_poll(&conn, channel_id, &creator, None);
        // Strip VIEW_CHANNEL from @everyone.
        conn.execute(
            "UPDATE roles SET permissions = ?1 WHERE name = '@everyone' AND builtin = 1",
            rusqlite::params![(permissions::READ_MESSAGES | permissions::SEND_MESSAGES) as i64],
        )
        .unwrap();
        let outsider = add_member(&conn, "Outsider");
        let state = fake_state();

        let r = handle_request(&conn, &outsider, false,
            ServerRequest::ListActiveWidgets { channel_id }, "", &state).unwrap();
        let hidden_reason = err_reason(&r);
        assert_eq!(hidden_reason, "channel not found", "opaque — no existence oracle");

        // Nonexistent channel: the byte-identical error string.
        let r = handle_request(&conn, &outsider, false,
            ServerRequest::ListActiveWidgets { channel_id: 999_999 }, "", &state).unwrap();
        assert_eq!(err_reason(&r), hidden_reason, "missing and invisible are indistinguishable");
    }

    #[test]
    fn test_list_active_widgets_dm_participant_only() {
        let (conn, _owner) = setup();
        let alice = add_member(&conn, "Alice");
        let bob = add_member(&conn, "Bob");
        let charlie = add_member(&conn, "Charlie");
        let dm = channels::create_dm_channel(&conn, &alice, &bob).unwrap();
        let poll_id = make_poll(&conn, dm, &alice, None);
        let state = fake_state();

        // Participant sees the DM's widgets.
        let r = handle_request(&conn, &bob, false,
            ServerRequest::ListActiveWidgets { channel_id: dm }, "", &state).unwrap();
        let (polls, giveaways, _events) = active_widgets(r);
        assert_eq!(polls.iter().map(|p| p.id).collect::<Vec<_>>(), vec![poll_id]);
        assert!(giveaways.is_empty());

        // Non-participant gets the same opaque "channel not found".
        let r = handle_request(&conn, &charlie, false,
            ServerRequest::ListActiveWidgets { channel_id: dm }, "", &state).unwrap();
        assert_eq!(err_reason(&r), "channel not found");
    }

    // -----------------------------------------------------------------------
    // System identity + personal reminders
    // -----------------------------------------------------------------------

    fn member_keys(r: &HandleResult) -> Vec<PublicKey> {
        match &r.response {
            ServerResponse::Members { members } => {
                members.iter().map(|m| m.public_key.clone()).collect()
            }
            other => panic!("expected Members, got {other:?}"),
        }
    }

    #[test]
    fn test_get_members_hides_system_identity_legacy_and_mesh() {
        use farder_crypto::event_log::Genesis;
        use farder_crypto::event_log_state::LogState;

        let state = fake_state();
        let conn = state.db.lock().unwrap();
        let everyone_id = members::create_role(
            &conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false,
        )
        .unwrap();
        let owner_kp = Keypair::generate();
        members::register_member(&conn, &owner_kp.public_key(), "Owner").unwrap();
        members::assign_role(&conn, &owner_kp.public_key(), everyone_id).unwrap();
        let owner_pk = owner_kp.public_key();
        let system = crate::bots::get_or_create_system_identity(&conn).unwrap();

        // Legacy server (no event log): hidden.
        let r = handle_request(&conn, &owner_pk, true, ServerRequest::GetMembers, "", &state)
            .unwrap();
        let keys = member_keys(&r);
        assert!(keys.contains(&owner_pk), "humans still listed");
        assert!(!keys.contains(&system), "system identity hidden on a legacy server");

        // Mesh server: the `is_bot ||` whitelist must NOT re-admit it.
        let g = Genesis {
            version: 1,
            name: "t".into(),
            owner: owner_pk.clone(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));
        let r = handle_request(&conn, &owner_pk, true, ServerRequest::GetMembers, "", &state)
            .unwrap();
        let keys = member_keys(&r);
        assert!(!keys.contains(&system), "system identity hidden on a mesh server too");
    }

    #[test]
    fn test_remove_bot_refuses_system_identity() {
        let (conn, owner_pk) = setup();
        let system = crate::bots::get_or_create_system_identity(&conn).unwrap();
        let state = fake_state();

        let r = handle_request(&conn, &owner_pk, true,
            ServerRequest::RemoveBot { bot_public_key: system.clone() }, "", &state).unwrap();
        expect_err(&r, "that identity can't be removed");

        // Both rows survive.
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM bots WHERE kind = 'system'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        assert!(members::get_member(&conn, &system).unwrap().is_some());

        // A real bot is still removable (the guard is not a blanket refusal).
        let kp = Keypair::generate();
        members::register_bot_member(&conn, &kp.public_key(), "BTC").unwrap();
        crate::bots::register_bot(
            &conn, &kp.public_key(), kp.signing_key_bytes().as_slice(), "bitcoin", "BTC",
        )
        .unwrap();
        let r = handle_request(&conn, &owner_pk, true,
            ServerRequest::RemoveBot { bot_public_key: kp.public_key() }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok), "{:?}", r.response);
    }

    #[test]
    fn test_list_my_reminders_returns_only_callers_rows() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let alice = add_member(&conn, "Alice");
        let bob = add_member(&conn, "Bob");
        let state = fake_state();
        crate::reminders::create(&conn, &alice, channel_id as i64, "mine-late", 900, 0).unwrap();
        let soon =
            crate::reminders::create(&conn, &alice, channel_id as i64, "mine-soon", 100, 0).unwrap();
        crate::reminders::create(&conn, &bob, channel_id as i64, "theirs", 50, 0).unwrap();

        let r = handle_request(&conn, &alice, false, ServerRequest::ListMyReminders, "", &state)
            .unwrap();
        match r.response {
            ServerResponse::MyReminders { reminders } => {
                assert_eq!(reminders.len(), 2, "only Alice's rows");
                assert_eq!(reminders[0].id, soon, "soonest first");
                assert!(!reminders.iter().any(|x| x.text == "theirs"));
                assert_eq!(reminders[0].channel_id, channel_id);
            }
            other => panic!("expected MyReminders, got {other:?}"),
        }
        assert!(r.events.is_empty(), "a read broadcasts nothing");
    }

    #[test]
    fn test_cancel_reminder_foreign_id_is_opaque_not_found() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let alice = add_member(&conn, "Alice");
        let bob = add_member(&conn, "Bob");
        let state = fake_state();
        let hers = crate::reminders::create(&conn, &alice, channel_id as i64, "hers", 100, 0)
            .unwrap();

        // Bob cancelling Alice's reminder and Bob cancelling a nonexistent id
        // produce the BYTE-IDENTICAL error — no existence oracle.
        let foreign = handle_request(&conn, &bob, false,
            ServerRequest::CancelReminder { reminder_id: hers }, "", &state).unwrap();
        let missing = handle_request(&conn, &bob, false,
            ServerRequest::CancelReminder { reminder_id: 999_999 }, "", &state).unwrap();
        assert_eq!(err_reason(&foreign), "reminder not found");
        assert_eq!(err_reason(&foreign), err_reason(&missing));

        // Alice's row is untouched, and she can still cancel it herself.
        let status: String = conn
            .query_row("SELECT status FROM reminders WHERE id = ?1", rusqlite::params![hers], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(status, "pending");
        let r = handle_request(&conn, &alice, false,
            ServerRequest::CancelReminder { reminder_id: hers }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok), "{:?}", r.response);
        // Cancelling twice is the same opaque error (already-fired class).
        let r = handle_request(&conn, &alice, false,
            ServerRequest::CancelReminder { reminder_id: hers }, "", &state).unwrap();
        assert_eq!(err_reason(&r), "reminder not found");
    }

    #[test]
    fn test_reminder_requests_are_membership_gated_by_default_deny() {
        use farder_crypto::event_log::Genesis;
        use farder_crypto::event_log_state::LogState;

        let state = fake_state();
        let conn = state.db.lock().unwrap();
        let owner_kp = Keypair::generate();
        members::register_member(&conn, &owner_kp.public_key(), "Owner").unwrap();
        let outsider = Keypair::generate().public_key();
        members::register_member(&conn, &outsider, "Outsider").unwrap();
        // Mesh server: the event log is authoritative for membership.
        let g = Genesis {
            version: 1,
            name: "t".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));

        // Neither variant is in request_requires_membership's allow-list, so a
        // non-log member is refused before the arm ever runs.
        for req in [
            ServerRequest::ListMyReminders,
            ServerRequest::CancelReminder { reminder_id: 1 },
        ] {
            let r = handle_request(&conn, &outsider, false, req, "", &state).unwrap();
            expect_err(&r, "not a member of this server");
        }
        // The log member is not blocked by the gate.
        let r = handle_request(&conn, &owner_kp.public_key(), true,
            ServerRequest::ListMyReminders, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::MyReminders { .. }));
    }

    #[test]
    fn test_add_command_accepts_reminder_kind_and_takes_arg() {
        let (conn, owner_pk) = setup();
        let r = handle_request(&conn, &owner_pk, true,
            ServerRequest::AddCommand {
                name: "Remind".into(),
                trigger: "remind".into(),
                description: "set a reminder".into(),
                kind: "reminder".into(),
                body_text: None,
                url_template: None,
                value_path: None,
                response_template: None,
                unit: None,
            },
            "", &fake_state()).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok), "{:?}", r.response);
        let infos = crate::commands::list_infos(&conn).unwrap();
        let cmd = infos.iter().find(|c| c.trigger == "remind").unwrap();
        assert!(cmd.takes_arg, "reminder commands take an arg");
        assert_eq!(cmd.kind, "reminder");
    }

    // -----------------------------------------------------------------------
    // Events (RSVP cards)
    // -----------------------------------------------------------------------

    fn parsed_event() -> crate::channel_events::ParsedEvent {
        crate::channel_events::parse_event_args("Party | 3d | my place | snacks").unwrap()
    }

    /// An event row with an explicit `starts_at` (card message id 1 — the tests
    /// that need a real card use `create_event_card`).
    fn make_event(conn: &Connection, channel_id: u64, creator: &PublicKey, starts_at: i64) -> i64 {
        crate::channel_events::create(
            conn, channel_id as i64, 1, creator, &parsed_event(), starts_at, 0,
        )
        .unwrap()
    }

    fn event_of(r: &HandleResult) -> &farder_protocol::server::EventInfo {
        match &r.events[0] {
            BroadcastEvent { event: ServerEvent::EventUpdated { event }, .. } => event,
            other => panic!("expected EventUpdated, got {other:?}"),
        }
    }

    #[test]
    fn test_rsvp_event_happy_emits_event_updated_to_subscribers() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let goer = add_member(&conn, "Goer");
        let event_id = make_event(&conn, channel_id, &creator, far_future());

        let r = handle_request(&conn, &goer, false,
            ServerRequest::RsvpEvent { event_id, response: "going".into() }, "", &fake_state())
            .unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert_eq!(r.events.len(), 1);
        match &r.events[0] {
            BroadcastEvent {
                target: EventTarget::Subscribers(cid),
                event: ServerEvent::EventUpdated { event },
            } => {
                assert_eq!(*cid, channel_id);
                assert_eq!(event.id, event_id);
                assert_eq!((event.going_count, event.maybe_count, event.no_count), (1, 0, 0));
                assert_eq!(event.going_names, vec!["Goer".to_string()]);
                assert_eq!(event.status, "upcoming");
            }
            other => panic!("expected EventUpdated to Subscribers, got {other:?}"),
        }
        // Changing your mind moves the name, not the total.
        let r = handle_request(&conn, &goer, false,
            ServerRequest::RsvpEvent { event_id, response: "maybe".into() }, "", &fake_state())
            .unwrap();
        let info = event_of(&r);
        assert_eq!((info.going_count, info.maybe_count), (0, 1));
        assert_eq!(info.maybe_names, vec!["Goer".to_string()]);
    }

    #[test]
    fn test_rsvp_event_bogus_response_errors() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let event_id = make_event(&conn, channel_id, &creator, far_future());

        for bad in ["yes", "GOING", "", "going "] {
            let r = handle_request(&conn, &creator, false,
                ServerRequest::RsvpEvent { event_id, response: bad.into() }, "", &fake_state())
                .unwrap();
            expect_err(&r, "invalid RSVP");
        }
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM channel_event_rsvps", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "a rejected response writes nothing");
    }

    #[test]
    fn test_rsvp_event_after_starts_at_unswept_errors() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        // Still 'upcoming' in the DB (the sweeper has not ticked) but past its
        // start: the cutoff is exact anyway.
        let event_id = make_event(&conn, channel_id, &creator, crate::db::now() as i64 - 1);
        let state = fake_state();

        let r = handle_request(&conn, &creator, false,
            ServerRequest::RsvpEvent { event_id, response: "going".into() }, "", &state).unwrap();
        expect_err(&r, "already started");
        let r = handle_request(&conn, &creator, false,
            ServerRequest::ClearRsvp { event_id }, "", &state).unwrap();
        expect_err(&r, "already started");
    }

    #[test]
    fn test_rsvp_event_on_cancelled_errors() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let event_id = make_event(&conn, channel_id, &creator, far_future());
        assert!(crate::channel_events::cancel(&conn, event_id, 1).unwrap());

        let r = handle_request(&conn, &creator, false,
            ServerRequest::RsvpEvent { event_id, response: "going".into() }, "", &fake_state())
            .unwrap();
        expect_err(&r, "this event was cancelled");
    }

    #[test]
    fn test_rsvp_event_without_view_channel_is_opaque_not_found() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let event_id = make_event(&conn, channel_id, &creator, far_future());
        // Strip VIEW_CHANNEL from @everyone.
        conn.execute(
            "UPDATE roles SET permissions = ?1 WHERE name = '@everyone' AND builtin = 1",
            rusqlite::params![(permissions::READ_MESSAGES | permissions::SEND_MESSAGES) as i64],
        )
        .unwrap();
        let outsider = add_member(&conn, "Outsider");
        let state = fake_state();

        // The reason for an INVISIBLE event is byte-identical to the reason for a
        // nonexistent id — an event id is never an existence oracle.
        let missing = handle_request(&conn, &outsider, false,
            ServerRequest::GetEvent { event_id: 999_999 }, "", &state).unwrap();
        let baseline = err_reason(&missing);
        assert_eq!(baseline, "event not found");
        for req in [
            ServerRequest::GetEvent { event_id },
            ServerRequest::RsvpEvent { event_id, response: "going".into() },
            ServerRequest::ClearRsvp { event_id },
            ServerRequest::CancelEvent { event_id },
            ServerRequest::EditEvent {
                event_id,
                title: "T".into(),
                description: None,
                location: None,
                starts_at: far_future() as u64,
                remind_lead: None,
            },
        ] {
            let r = handle_request(&conn, &outsider, false, req, "", &state).unwrap();
            assert_eq!(err_reason(&r), baseline, "invisible must look exactly like missing");
        }
        assert_eq!(crate::channel_events::my_rsvp(&conn, event_id, &outsider).unwrap(), None);
    }

    #[test]
    fn test_event_timeout_gating() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let event_id = make_event(&conn, channel_id, &creator, far_future());
        members::set_timeout(&conn, &creator, current_unix_ms() + 60_000, None).unwrap();
        let state = fake_state();

        for req in [
            ServerRequest::RsvpEvent { event_id, response: "going".into() },
            ServerRequest::ClearRsvp { event_id },
            ServerRequest::CancelEvent { event_id },
            ServerRequest::EditEvent {
                event_id,
                title: "T".into(),
                description: None,
                location: None,
                starts_at: far_future() as u64,
                remind_lead: None,
            },
        ] {
            let r = handle_request(&conn, &creator, false, req, "", &state).unwrap();
            expect_err(&r, "timed out");
        }
        // Reads stay allowed while timed out (the GetPoll rule).
        let r = handle_request(&conn, &creator, false,
            ServerRequest::GetEvent { event_id }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Event { .. }));
    }

    #[test]
    fn test_clear_rsvp_with_no_rsvp_is_ok_with_no_event() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let goer = add_member(&conn, "Goer");
        let event_id = make_event(&conn, channel_id, &creator, far_future());
        let state = fake_state();

        // Nothing to clear → plain Ok, NO broadcast noise (the RetractVote rule).
        let r = handle_request(&conn, &goer, false,
            ServerRequest::ClearRsvp { event_id }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert!(r.events.is_empty(), "idempotent clear broadcasts nothing");

        handle_request(&conn, &goer, false,
            ServerRequest::RsvpEvent { event_id, response: "going".into() }, "", &state).unwrap();
        let r = handle_request(&conn, &goer, false,
            ServerRequest::ClearRsvp { event_id }, "", &state).unwrap();
        assert_eq!(r.events.len(), 1, "a real clear does broadcast");
        assert_eq!(event_of(&r).going_count, 0);
        assert_eq!(crate::channel_events::my_rsvp(&conn, event_id, &goer).unwrap(), None);
    }

    #[test]
    fn test_cancel_event_authz_matrix() {
        let (conn, owner_pk) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let rando = add_member(&conn, "Rando");
        let state = fake_state();
        let e1 = make_event(&conn, channel_id, &creator, far_future());
        let e2 = make_event(&conn, channel_id, &creator, far_future());

        // A rando with neither creatorship nor MANAGE_SERVER is refused.
        let r = handle_request(&conn, &rando, false,
            ServerRequest::CancelEvent { event_id: e1 }, "", &state).unwrap();
        expect_err(&r, "MANAGE_SERVER");
        assert_eq!(crate::channel_events::get(&conn, e1).unwrap().unwrap().status, "upcoming");

        // The creator can cancel.
        let r = handle_request(&conn, &creator, false,
            ServerRequest::CancelEvent { event_id: e1 }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert_eq!(event_of(&r).status, "cancelled");
        // No channel message is posted — the card flip is the record.
        assert_eq!(r.events.len(), 1);
        // Cancelling twice errors.
        let r = handle_request(&conn, &creator, false,
            ServerRequest::CancelEvent { event_id: e1 }, "", &state).unwrap();
        expect_err(&r, "event already ended or cancelled");

        // A MANAGE_SERVER holder (owner) can cancel someone else's event.
        let r = handle_request(&conn, &owner_pk, true,
            ServerRequest::CancelEvent { event_id: e2 }, "", &state).unwrap();
        assert_eq!(event_of(&r).status, "cancelled");
        // Still pending notification: the sweeper's cancel pass DMs the Going list.
        let ids: Vec<i64> = crate::channel_events::list_cancel_unnotified(&conn)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, vec![e1, e2]);
    }

    #[test]
    fn test_edit_event_validation_and_reminder_rearm() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let rando = add_member(&conn, "Rando");
        let state = fake_state();
        let starts_at = far_future();
        let event_id = make_event(&conn, channel_id, &creator, starts_at);
        conn.execute(
            "UPDATE channel_events SET remind_lead = 900, reminded_at = 5 WHERE id = ?1",
            rusqlite::params![event_id],
        )
        .unwrap();
        let edit = |title: &str, at: u64, lead: Option<u64>| ServerRequest::EditEvent {
            event_id,
            title: title.into(),
            description: None,
            location: None,
            starts_at: at,
            remind_lead: lead,
        };

        // Authz: creator or MANAGE_SERVER only.
        let r = handle_request(&conn, &rando, false, edit("Nope", starts_at as u64, None), "", &state).unwrap();
        expect_err(&r, "MANAGE_SERVER");

        // The SAME validation as creation.
        let r = handle_request(&conn, &creator, false,
            edit(&"x".repeat(121), starts_at as u64, None), "", &state).unwrap();
        expect_err(&r, "title must be 1-120 characters");
        let r = handle_request(&conn, &creator, false, edit("", starts_at as u64, None), "", &state).unwrap();
        expect_err(&r, "title must be 1-120 characters");
        let r = handle_request(&conn, &creator, false,
            edit("T", crate::db::now() - 10, None), "", &state).unwrap();
        expect_err(&r, "at least a minute from now");
        let r = handle_request(&conn, &creator, false,
            edit("T", crate::db::now() + 400 * 86_400, None), "", &state).unwrap();
        expect_err(&r, "at most a year out");
        let r = handle_request(&conn, &creator, false,
            edit("T", starts_at as u64, Some(1_234)), "", &state).unwrap();
        expect_err(&r, "invalid reminder lead");
        // Nothing above touched the row.
        let row = crate::channel_events::get(&conn, event_id).unwrap().unwrap();
        assert_eq!(row.title, "Party");
        assert_eq!(row.reminded_at, Some(5));

        // Same start time → edited, reminder guard NOT re-armed.
        let r = handle_request(&conn, &creator, false,
            edit("Renamed", starts_at as u64, Some(900)), "", &state).unwrap();
        assert_eq!(event_of(&r).title, "Renamed");
        let row = crate::channel_events::get(&conn, event_id).unwrap().unwrap();
        assert_eq!(row.reminded_at, Some(5), "unchanged start keeps the guard");

        // Moved start time → re-armed so the lead DM fires against the new time.
        let moved = starts_at as u64 + 3_600;
        let r = handle_request(&conn, &creator, false, edit("Renamed", moved, Some(3_600)), "", &state)
            .unwrap();
        assert_eq!(event_of(&r).starts_at, moved);
        let row = crate::channel_events::get(&conn, event_id).unwrap().unwrap();
        assert_eq!(row.reminded_at, None, "moved start re-arms the reminder");
        assert_eq!(row.remind_lead, Some(3_600));

        // A cancelled event is not editable.
        assert!(crate::channel_events::cancel(&conn, event_id, 1).unwrap());
        let r = handle_request(&conn, &creator, false, edit("Later", moved, None), "", &state).unwrap();
        expect_err(&r, "only an upcoming event can be edited");
    }

    #[test]
    fn test_get_event_my_rsvp_is_per_requester() {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let alice = add_member(&conn, "Alice");
        let bob = add_member(&conn, "Bob");
        let event_id = make_event(&conn, channel_id, &alice, far_future());
        let state = fake_state();
        handle_request(&conn, &alice, false,
            ServerRequest::RsvpEvent { event_id, response: "going".into() }, "", &state).unwrap();

        let my = |who: &PublicKey| -> (farder_protocol::server::EventInfo, Option<String>) {
            let r = handle_request(&conn, who, false, ServerRequest::GetEvent { event_id }, "", &state)
                .unwrap();
            assert!(r.events.is_empty(), "a read broadcasts nothing");
            match r.response {
                ServerResponse::Event { event, my_rsvp } => (event, my_rsvp),
                other => panic!("expected Event, got {other:?}"),
            }
        };
        let (a_event, a_mine) = my(&alice);
        let (b_event, b_mine) = my(&bob);
        assert_eq!(a_mine.as_deref(), Some("going"));
        assert_eq!(b_mine, None, "my_rsvp is per requester");
        assert_eq!(a_event, b_event, "the roster itself is requester-independent");
        assert_eq!(a_event.going_names, vec!["Alice".to_string()]);
    }

    #[test]
    fn test_delete_message_on_event_card_cancels_and_emits_both() {
        let (mut conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let now = crate::db::now();
        let parsed = parsed_event();
        let (msg, info) =
            crate::channel_events::create_event_card(&mut conn, channel_id, &creator, &parsed, now)
                .unwrap();
        let state = fake_state();
        handle_request(&conn, &creator, false,
            ServerRequest::RsvpEvent { event_id: info.id, response: "going".into() }, "", &state)
            .unwrap();

        let r = handle_request(&conn, &creator, false,
            ServerRequest::DeleteMessage { message_id: msg.id }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok));
        assert_eq!(r.events.len(), 2, "MessageDeleted + EventUpdated");
        assert!(matches!(&r.events[0].event, ServerEvent::MessageDeleted { .. }));
        match &r.events[1] {
            BroadcastEvent {
                target: EventTarget::Subscribers(cid),
                event: ServerEvent::EventUpdated { event },
            } => {
                assert_eq!(*cid, channel_id);
                assert_eq!(event.id, info.id);
                assert_eq!(event.status, "cancelled", "deleting the card cancels the event");
            }
            other => panic!("expected EventUpdated, got {other:?}"),
        }
        // Row retained for audit, and queued for the cancellation DMs.
        let row = crate::channel_events::get(&conn, info.id).unwrap().unwrap();
        assert!(row.cancelled_at.is_some() && row.cancel_notified_at.is_none());
        // No announcement can ever post now (the start guard fails).
        let system = crate::bots::get_or_create_system_identity(&conn).unwrap();
        assert!(crate::channel_events::start_and_announce(&mut conn, &row, &system, far_future())
            .unwrap()
            .is_none());
    }

    #[test]
    fn test_list_active_widgets_includes_upcoming_events_excludes_started_cancelled_and_caps_at_20_combined()
    {
        let (conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let creator = add_member(&conn, "Creator");
        let state = fake_state();
        let upcoming = make_event(&conn, channel_id, &creator, far_future());
        let cancelled = make_event(&conn, channel_id, &creator, far_future());
        crate::channel_events::cancel(&conn, cancelled, 1).unwrap();
        let started = make_event(&conn, channel_id, &creator, far_future());
        conn.execute(
            "UPDATE channel_events SET status = 'started' WHERE id = ?1",
            rusqlite::params![started],
        )
        .unwrap();
        // Due but unswept: excluded (the cutoff is exact).
        let _past = make_event(&conn, channel_id, &creator, crate::db::now() as i64 - 1);

        let r = handle_request(&conn, &creator, false,
            ServerRequest::ListActiveWidgets { channel_id }, "", &state).unwrap();
        let (_polls, _giveaways, events) = active_widgets(r);
        assert_eq!(events.iter().map(|e| e.id).collect::<Vec<_>>(), vec![upcoming]);

        // Combined cap across all THREE kinds, merged by created_at.
        let other = channels::create_channel(&conn, "cap", ChannelType::Text, None, 1).unwrap();
        let mut poll_ids = Vec::new();
        for i in 0..12i64 {
            let id = make_poll(&conn, other, &creator, None);
            set_poll_created_at(&conn, id, 1_000 + i * 10);
            poll_ids.push(id);
        }
        let mut event_ids = Vec::new();
        for j in 0..12i64 {
            let id = make_event(&conn, other, &creator, far_future());
            conn.execute(
                "UPDATE channel_events SET created_at = ?2 WHERE id = ?1",
                rusqlite::params![id, 1_005 + j * 10],
            )
            .unwrap();
            event_ids.push(id);
        }
        let r = handle_request(&conn, &creator, false,
            ServerRequest::ListActiveWidgets { channel_id: other }, "", &state).unwrap();
        let (polls, giveaways, events) = active_widgets(r);
        assert_eq!(polls.len() + giveaways.len() + events.len(), 20, "combined cap");
        assert_eq!(polls.iter().map(|p| p.id).collect::<Vec<_>>(), poll_ids[..10].to_vec());
        assert_eq!(events.iter().map(|e| e.id).collect::<Vec<_>>(), event_ids[..10].to_vec());
    }

    #[test]
    fn test_event_requests_are_membership_gated_by_default_deny() {
        use farder_crypto::event_log::Genesis;
        use farder_crypto::event_log_state::LogState;

        let state = fake_state();
        let conn = state.db.lock().unwrap();
        let owner_kp = Keypair::generate();
        members::register_member(&conn, &owner_kp.public_key(), "Owner").unwrap();
        let outsider = Keypair::generate().public_key();
        members::register_member(&conn, &outsider, "Outsider").unwrap();
        let g = Genesis {
            version: 1,
            name: "t".into(),
            owner: owner_kp.public_key(),
            created_at: 1,
            nonce: [0u8; 16],
        };
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));

        // None of the five is in request_requires_membership's allow-list, so a
        // non-log member is refused before the arm ever runs.
        for req in [
            ServerRequest::GetEvent { event_id: 1 },
            ServerRequest::RsvpEvent { event_id: 1, response: "going".into() },
            ServerRequest::ClearRsvp { event_id: 1 },
            ServerRequest::CancelEvent { event_id: 1 },
            ServerRequest::EditEvent {
                event_id: 1,
                title: "T".into(),
                description: None,
                location: None,
                starts_at: far_future() as u64,
                remind_lead: None,
            },
        ] {
            let r = handle_request(&conn, &outsider, false, req, "", &state).unwrap();
            expect_err(&r, "not a member of this server");
        }
    }

    #[test]
    fn test_add_command_accepts_event_kind_and_takes_arg() {
        let (conn, owner_pk) = setup();
        let r = handle_request(&conn, &owner_pk, true,
            ServerRequest::AddCommand {
                name: "Event".into(),
                trigger: "event".into(),
                description: "plan an event".into(),
                kind: "event".into(),
                body_text: None,
                url_template: None,
                value_path: None,
                response_template: None,
                unit: None,
            },
            "", &fake_state()).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok), "{:?}", r.response);
        let infos = crate::commands::list_infos(&conn).unwrap();
        let cmd = infos.iter().find(|c| c.trigger == "event").unwrap();
        assert!(cmd.takes_arg, "event commands take an arg");
        assert_eq!(cmd.kind, "event");
    }

    /// The RunCommand `event` body (connection.rs) is: parse → resolve_start →
    /// create_event_card. This drives that exact sequence and asserts the card is
    /// authored by the INVOKER with no override and no badge.
    #[test]
    fn test_run_command_event_kind_creates_card_with_invoker_authorship() {
        let (mut conn, _owner) = setup();
        let channel_id = make_channel(&conn);
        let invoker = add_member(&conn, "Invoker");
        let now = crate::db::now();

        // Bounds violations never reach the DB (an absolute stamp in the past).
        let parsed = crate::channel_events::parse_event_args("Too soon | @1000000000").unwrap();
        assert!(crate::channel_events::resolve_start(&parsed.when, now).is_err());

        let parsed =
            crate::channel_events::parse_event_args("Party | 3d | my place | snacks | remind 1h")
                .unwrap();
        crate::channel_events::resolve_start(&parsed.when, now).unwrap();
        let (msg, info) =
            crate::channel_events::create_event_card(&mut conn, channel_id, &invoker, &parsed, now)
                .unwrap();
        assert_eq!(msg.author, invoker, "the card is authored by the invoker");
        assert_eq!(msg.author_name_override, None);
        assert_eq!(msg.author_badge, None, "no BOT badge on a member-created card");
        assert_eq!(
            msg.widget.as_deref(),
            Some(format!(r#"{{"type":"event","id":{}}}"#, info.id).as_str())
        );
        assert_eq!(info.channel_id, channel_id);
        assert_eq!(info.remind_lead, Some(3_600));
        assert_eq!(info.status, "upcoming");
        // It is immediately visible in the active-widgets bar.
        let r = handle_request(&conn, &invoker, false,
            ServerRequest::ListActiveWidgets { channel_id }, "", &fake_state()).unwrap();
        let (_p, _g, events) = active_widgets(r);
        assert_eq!(events.iter().map(|e| e.id).collect::<Vec<_>>(), vec![info.id]);
    }

    // -----------------------------------------------------------------------
    // Rung 2 — request-layer class refusals (spec rev 2, C8/F1 requirement 2)
    //
    // Every test here drives the REAL request path and asserts BOTH that the
    // request is refused AND that the channel still holds zero message rows.
    // "It returned an error" is not the claim; "no server-readable content
    // landed" is.
    // -----------------------------------------------------------------------

    use crate::channel_class::{ChannelWriteClass, E2EE_REFUSED};
    use farder_crypto::event_log::ChannelClass;

    /// A channel whose mirrored class is `e2ee`, exactly as `ChannelCreated`
    /// ingest will leave it (Task 3).
    fn make_e2ee_channel(conn: &Connection) -> u64 {
        let id = channels::create_channel(conn, "sealed", ChannelType::Text, None, 0).unwrap();
        crate::channel_class::set_class(conn, id, ChannelClass::E2ee).unwrap();
        assert_eq!(crate::channel_class::resolve(conn, id), ChannelWriteClass::E2ee);
        id
    }

    fn message_count(conn: &Connection, channel_id: u64) -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE channel_id = ?1",
            rusqlite::params![channel_id as i64],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn send_message_is_refused_in_an_e2ee_channel() {
        let (conn, owner) = setup();
        let sealed = make_e2ee_channel(&conn);

        let r = handle_request(
            &conn,
            &owner,
            true,
            ServerRequest::SendMessage {
                channel_id: sealed,
                content: "plaintext the host could read".to_string(),
                reply_to: None,
                attachment_ids: vec![],
            },
            "",
            &fake_state_v2(&owner),
        )
        .unwrap();
        assert_eq!(err_reason(&r), E2EE_REFUSED);
        assert!(r.events.is_empty(), "a refused send broadcasts nothing");
        assert_eq!(message_count(&conn, sealed), 0);

        // Control: the SAME request in a plaintext channel still works, so the
        // gate is class-driven and not a blanket break.
        let plain = make_channel(&conn);
        let r = handle_request(
            &conn,
            &owner,
            true,
            ServerRequest::SendMessage {
                channel_id: plain,
                content: "fine here".to_string(),
                reply_to: None,
                attachment_ids: vec![],
            },
            "",
            &fake_state_v2(&owner),
        )
        .unwrap();
        assert!(matches!(r.response, ServerResponse::MessageSent { .. }));
        assert_eq!(message_count(&conn, plain), 1);
    }

    /// A channel that flips to E2EE with a legacy row already in it: the edit is
    /// refused and the STORED CONTENT IS UNCHANGED (the observation that matters
    /// — an accepted edit would have rewritten `messages.content` in place).
    #[test]
    fn edit_message_is_refused_in_an_e2ee_channel() {
        let (conn, owner) = setup();
        let channel_id = make_channel(&conn);
        let id = messages::insert_message(&conn, channel_id, &owner, "original", None).unwrap();
        crate::channel_class::set_class(&conn, channel_id, ChannelClass::E2ee).unwrap();

        let r = handle_request(
            &conn,
            &owner,
            true,
            ServerRequest::EditMessage {
                message_id: id,
                new_content: "rewritten in the clear".to_string(),
            },
            "",
            &fake_state_v2(&owner),
        )
        .unwrap();
        assert_eq!(err_reason(&r), E2EE_REFUSED);
        assert!(r.events.is_empty());

        let stored: String = conn
            .query_row(
                "SELECT content FROM messages WHERE id = ?1",
                rusqlite::params![id as i64],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, "original", "a refused edit must not touch the row");
        let edited: Option<i64> = conn
            .query_row(
                "SELECT edited_at FROM messages WHERE id = ?1",
                rusqlite::params![id as i64],
                |row| row.get(0),
            )
            .unwrap();
        assert!(edited.is_none(), "no edit stamp for a refused edit");
    }

    /// `ReactionAdded { message_id, emoji, public_key }` tells the host who
    /// reacted with what to which sealed message. Both arms refuse, and no
    /// reaction row is stored.
    #[test]
    fn add_and_remove_reaction_are_refused_in_an_e2ee_channel() {
        let (conn, owner) = setup();
        let channel_id = make_channel(&conn);
        let id = messages::insert_message(&conn, channel_id, &owner, "hi", None).unwrap();
        crate::channel_class::set_class(&conn, channel_id, ChannelClass::E2ee).unwrap();

        for req in [
            ServerRequest::AddReaction {
                message_id: id,
                emoji: "🔥".to_string(),
                file_id: None,
            },
            ServerRequest::RemoveReaction {
                message_id: id,
                emoji: "🔥".to_string(),
                file_id: None,
            },
        ] {
            let r = handle_request(&conn, &owner, true, req, "", &fake_state_v2(&owner)).unwrap();
            assert_eq!(err_reason(&r), E2EE_REFUSED);
            assert!(r.events.is_empty(), "a refused reaction broadcasts nothing");
        }
        let reactions: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM reactions WHERE message_id = ?1",
                rusqlite::params![id as i64],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(reactions, 0, "no reactor is recorded against a sealed message");
    }

    /// A thread under a sealed parent would be a PLAINTEXT channel hanging off a
    /// sealed message. Refused, and no child channel row is created.
    #[test]
    fn thread_create_is_refused_under_an_e2ee_parent() {
        let (conn, owner) = setup();
        let channel_id = make_channel(&conn);
        let id = messages::insert_message(&conn, channel_id, &owner, "parent", None).unwrap();
        crate::channel_class::set_class(&conn, channel_id, ChannelClass::E2ee).unwrap();

        let before: i64 = conn
            .query_row("SELECT COUNT(*) FROM channels", [], |r| r.get(0))
            .unwrap();
        let r = handle_request(
            &conn,
            &owner,
            true,
            ServerRequest::CreateThread {
                message_id: id,
                name: Some("leaky thread".to_string()),
            },
            "",
            &fake_state_v2(&owner),
        )
        .unwrap();
        assert_eq!(err_reason(&r), E2EE_REFUSED);
        assert!(r.events.is_empty());
        let after: i64 = conn
            .query_row("SELECT COUNT(*) FROM channels", [], |r| r.get(0))
            .unwrap();
        assert_eq!(before, after, "no thread channel is created");
        assert!(crate::channels::get_thread_for_message(&conn, id).unwrap().is_none());
    }

    /// All SIX `RunCommand` kinds, refused by the one gate
    /// (`check_run_command_channel_auth`) that `connection.rs` calls before it
    /// even looks the command up — so the refusal cannot depend on the kind.
    ///
    /// `reminder` is the case the spec's C8 enumeration has no idea exists: it
    /// posts NOTHING, so the choke point would never see it, yet `reminders.text`
    /// is stored server-side in plaintext.
    #[test]
    fn every_run_command_kind_is_refused_in_an_e2ee_channel() {
        let (conn, owner) = setup();
        let sealed = make_e2ee_channel(&conn);
        let plain = make_channel(&conn);

        for kind in ["text", "api", "poll", "giveaway", "event", "reminder"] {
            // Register a REAL command of this kind so the case is not hypothetical.
            let r = handle_request(
                &conn,
                &owner,
                true,
                ServerRequest::AddCommand {
                    name: format!("cmd {kind}"),
                    trigger: kind.to_string(),
                    description: String::new(),
                    kind: kind.to_string(),
                    body_text: Some("body".to_string()),
                    url_template: Some("https://example.com/x".to_string()),
                    value_path: Some("a.b".to_string()),
                    response_template: None,
                    unit: None,
                },
                "",
                &fake_state_v2(&owner),
            )
            .unwrap();
            assert!(matches!(r.response, ServerResponse::Ok), "AddCommand {kind}");
            assert!(crate::commands::find_by_trigger(&conn, kind).unwrap().is_some());

            // The gate is kind-agnostic BY CONSTRUCTION: it runs before the
            // trigger lookup, so every kind gets the same answer.
            assert_eq!(
                check_run_command_channel_auth(&conn, &owner, true, sealed).unwrap(),
                Some(E2EE_REFUSED.to_string()),
                "/{kind} must be refused in an E2EE channel"
            );
            assert_eq!(
                check_run_command_channel_auth(&conn, &owner, true, plain).unwrap(),
                None,
                "/{kind} must still work in a plaintext channel"
            );
        }

        assert_eq!(message_count(&conn, sealed), 0);
        let reminders: i64 = conn
            .query_row("SELECT COUNT(*) FROM reminders", [], |r| r.get(0))
            .unwrap();
        assert_eq!(reminders, 0, "no plaintext reminder text is stored");
    }

    #[test]
    fn webhook_create_is_refused_for_an_e2ee_channel() {
        let (conn, owner) = setup();
        let sealed = make_e2ee_channel(&conn);

        let r = handle_request(
            &conn,
            &owner,
            true,
            ServerRequest::CreateWebhook {
                channel_id: sealed,
                name: "CI".to_string(),
            },
            "",
            &fake_state_v2(&owner),
        )
        .unwrap();
        assert_eq!(err_reason(&r), E2EE_REFUSED);
        let hooks: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM webhooks WHERE channel_id = ?1",
                rusqlite::params![sealed as i64],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hooks, 0, "no token is ever minted for a sealed channel");
    }

    /// Every widget request refuses in an E2EE channel using its EXISTING opaque
    /// not-found string. A distinguishable "encrypted channel" answer would turn
    /// a widget id into a channel classifier, so the refusal must be
    /// byte-identical to the answer for a widget that does not exist at all.
    #[test]
    fn widget_interactions_in_an_e2ee_channel_refuse_without_an_existence_oracle() {
        let (mut conn, owner) = setup();
        let channel_id = make_channel(&conn);
        let now = crate::db::now();

        // Build one of each widget kind while the channel is still plaintext,
        // then flip the class — the strictly harder case than "create refused".
        let poll_id = crate::polls::create(
            &conn,
            channel_id as i64,
            1,
            &owner,
            "q?",
            &["a".to_string(), "b".to_string()],
            None,
        )
        .unwrap();
        let giveaway_id = crate::giveaways::create(
            &conn,
            channel_id as i64,
            1,
            &owner,
            "prize",
            now as i64 + 10_000,
        )
        .unwrap();
        let parsed = crate::channel_events::parse_event_args("Party | 3d").unwrap();
        let (_m, event_info) =
            crate::channel_events::create_event_card(&mut conn, channel_id, &owner, &parsed, now)
                .unwrap();
        let event_id = event_info.id;

        crate::channel_class::set_class(&conn, channel_id, ChannelClass::E2ee).unwrap();

        // (request, the opaque string it must return) — each is the SAME string
        // the arm returns for a nonexistent id.
        let cases: Vec<(ServerRequest, &str)> = vec![
            (ServerRequest::GetPoll { poll_id }, "poll not found"),
            (
                ServerRequest::VotePoll { poll_id, option_index: 0 },
                "poll not found",
            ),
            (ServerRequest::RetractVote { poll_id }, "poll not found"),
            (ServerRequest::GetPollMore { poll_id }, "poll not found"),
            (ServerRequest::VotePollFor { poll_id, options: vec![0] }, "poll not found"),
            (ServerRequest::ClosePoll { poll_id }, "poll not found"),
            (ServerRequest::GetGiveaway { giveaway_id }, "giveaway not found"),
            (ServerRequest::EnterGiveaway { giveaway_id }, "giveaway not found"),
            (ServerRequest::LeaveGiveaway { giveaway_id }, "giveaway not found"),
            (ServerRequest::CancelGiveaway { giveaway_id }, "giveaway not found"),
            (ServerRequest::RerollGiveaway { giveaway_id }, "giveaway not found"),
            (ServerRequest::GetGiveawayMore { giveaway_id }, "giveaway not found"),
            (ServerRequest::RerollGiveawayFor { giveaway_id, winner: Keypair::generate().public_key() }, "giveaway not found"),
            (ServerRequest::GetEvent { event_id }, EVENT_NOT_FOUND),
            (
                ServerRequest::RsvpEvent { event_id, response: "going".to_string() },
                EVENT_NOT_FOUND,
            ),
            (ServerRequest::ClearRsvp { event_id }, EVENT_NOT_FOUND),
            (ServerRequest::CancelEvent { event_id }, EVENT_NOT_FOUND),
            (
                ServerRequest::EditEvent {
                    event_id,
                    title: "New".to_string(),
                    description: None,
                    location: None,
                    starts_at: now + 100_000,
                    remind_lead: None,
                },
                EVENT_NOT_FOUND,
            ),
            (ServerRequest::ListActiveWidgets { channel_id }, "channel not found"),
        ];

        for (req, opaque) in cases {
            let label = format!("{req:?}");
            let r = handle_request(&conn, &owner, true, req, "", &fake_state()).unwrap();
            let reason = err_reason(&r);
            assert_eq!(reason, opaque, "{label} must return its EXISTING opaque error");
            assert!(
                !reason.contains(E2EE_REFUSED),
                "{label} leaked the channel class: {reason}"
            );
            assert!(r.events.is_empty(), "{label} must broadcast nothing");
        }

        // Nothing was mutated: no vote, no entry, no RSVP, nothing closed.
        assert!(crate::polls::my_vote(&conn, poll_id, &owner).unwrap().is_none());
        assert!(crate::polls::get(&conn, poll_id).unwrap().unwrap().closed_at.is_none());
        assert_eq!(
            crate::giveaways::get(&conn, giveaway_id).unwrap().unwrap().status,
            "open"
        );
        let row = crate::channel_events::get(&conn, event_id).unwrap().unwrap();
        assert_eq!(row.status, "upcoming");
        assert_eq!(row.title, "Party", "a refused EditEvent rewrote nothing");
    }

    /// The V1 read surface never lists a sealed channel — for ANY caller.
    ///
    /// `ChannelInfo` has no class field, so a client handed a sealed channel here
    /// could not tell it was sealed and would render a working composer over it.
    /// Filtering unconditionally (not merely for un-negotiated connections) means
    /// a v2 client that forgets to use `GetServerInfoV2` is still safe.
    #[test]
    fn the_v1_server_info_surface_never_lists_an_e2ee_channel() {
        let (conn, owner) = setup();
        let plain = make_channel(&conn);
        let sealed = make_e2ee_channel(&conn);

        for (label, state) in [
            ("un-negotiated (v1)", fake_state()),
            ("negotiated v2", fake_state_v2(&owner)),
        ] {
            let r =
                handle_request(&conn, &owner, true, ServerRequest::GetServerInfo, "", &state)
                    .unwrap();
            let ServerResponse::ServerInfo { channels, .. } = r.response else {
                panic!("{label}: expected ServerInfo");
            };
            let ids: Vec<u64> = channels.iter().map(|c| c.id).collect();
            assert!(ids.contains(&plain), "{label}: the plaintext channel vanished");
            assert!(
                !ids.contains(&sealed),
                "{label}: the V1 surface leaked a sealed channel: {ids:?}"
            );
        }
    }

    /// `GetServerInfoV2` is the surface that CAN carry a class — and it needs a
    /// negotiated v2 connection to reach.
    #[test]
    fn the_v2_server_info_surface_carries_classes_and_needs_negotiation() {
        let (conn, owner) = setup();
        let plain = make_channel(&conn);
        let sealed = make_e2ee_channel(&conn);

        // v1 cannot reach it at all.
        let r =
            handle_request(&conn, &owner, true, ServerRequest::GetServerInfoV2, "", &fake_state())
                .unwrap();
        assert_eq!(err_reason(&r), UPGRADE_REQUIRED);

        let r = handle_request(
            &conn,
            &owner,
            true,
            ServerRequest::GetServerInfoV2,
            "",
            &fake_state_v2(&owner),
        )
        .unwrap();
        let ServerResponse::ServerInfoV2 { channels, .. } = r.response else {
            panic!("expected ServerInfoV2");
        };
        let class_of = |id: u64| {
            channels.iter().find(|c| c.base.id == id).map(|c| c.class).unwrap_or_else(|| {
                panic!("channel {id} missing from ServerInfoV2")
            })
        };
        assert_eq!(class_of(plain), farder_crypto::event_log::ChannelClass::Plaintext);
        assert_eq!(class_of(sealed), farder_crypto::event_log::ChannelClass::E2ee);
    }

    /// A v1 connection naming a sealed channel is told to upgrade rather than
    /// handed the bare class refusal.
    ///
    /// **This does not reopen the existence oracle.** The assertion that matters
    /// is the second one: a channel that does NOT EXIST answers identically, so a
    /// v1 client learns "not for you", never "this id exists and is sealed".
    #[test]
    fn a_v1_request_naming_an_e2ee_channel_gets_the_upgrade_error() {
        let (conn, owner) = setup();
        let sealed = make_e2ee_channel(&conn);
        let nonexistent = 999_999_u64;

        let send = |channel_id: u64, state: &Arc<ServerState>| {
            let r = handle_request(
                &conn,
                &owner,
                true,
                ServerRequest::SendMessage {
                    channel_id,
                    content: "x".to_string(),
                    reply_to: None,
                    attachment_ids: vec![],
                },
                "",
                state,
            )
            .unwrap();
            err_reason(&r)
        };

        let v1 = fake_state();
        assert_eq!(send(sealed, &v1), UPGRADE_REQUIRED);
        assert_eq!(
            send(nonexistent, &v1),
            UPGRADE_REQUIRED,
            "a sealed channel and a nonexistent one must answer IDENTICALLY"
        );

        // A v2 client gets the class refusal, and the same non-oracle holds there.
        let v2 = fake_state_v2(&owner);
        assert_eq!(send(sealed, &v2), E2EE_REFUSED);
        assert_eq!(send(nonexistent, &v2), E2EE_REFUSED);
    }

    /// The new fetch surfaces are membership-gated, need v2, and — for Welcomes —
    /// serve the AUTHENTICATED connection key's own events and nobody else's.
    #[test]
    fn new_fetch_surfaces_are_membership_gated_and_actor_is_the_connection_key() {
        let (conn, owner) = setup();
        let stranger = Keypair::generate().public_key();

        let reqs = || {
            vec![
                ServerRequest::FetchWelcomes { channel_id: None, since_accept_seq: 0 },
                ServerRequest::FetchKeyPackages {
                    member: owner.clone(),
                    device: "dev".to_string(),
                },
                ServerRequest::GetServerInfoV2,
                ServerRequest::FetchHistoryV2 { channel_id: 1, before_id: None, limit: 10 },
                ServerRequest::FetchMlsControl { channel_id: 1, since_accept_seq: 0 },
                ServerRequest::FetchDeviceCerts { identity: owner.clone() },
            ]
        };

        // 1. None of them is in the bootstrap allow-list.
        for req in reqs() {
            assert!(
                request_requires_membership(&req),
                "{req:?} must be membership-gated"
            );
        }

        // 2. All of them refuse an un-negotiated (v1) connection.
        for req in reqs() {
            let label = format!("{req:?}");
            let r = handle_request(&conn, &owner, true, req, "", &fake_state()).unwrap();
            assert_eq!(err_reason(&r), UPGRADE_REQUIRED, "{label}");
        }

        // 3. `FetchWelcomes` has no recipient field AT ALL — the only way to name
        //    a recipient is to BE one. With no Welcomes stored, both the owner and
        //    a stranger get an empty list; neither can ask for the other's.
        let state = fake_state_v2(&owner);
        let r = handle_request(
            &conn,
            &owner,
            true,
            ServerRequest::FetchWelcomes { channel_id: None, since_accept_seq: 0 },
            "",
            &state,
        )
        .unwrap();
        let ServerResponse::Welcomes { events, next_accept_seq, more } = r.response else {
            panic!("expected Welcomes");
        };
        assert!(events.is_empty());
        // The cursor is what makes paging possible at all: `accept_seq` appears
        // nowhere in the returned event bytes, so without it a client could only
        // ever ask from 0 and could never reach its newest Welcome.
        assert_eq!(next_accept_seq, 0, "no rows scanned, so the cursor stands still");
        assert!(!more);

        // The stranger has not negotiated, so it is refused before it reads
        // anything — the version gate and the membership gate stack.
        let r = handle_request(
            &conn,
            &stranger,
            false,
            ServerRequest::FetchWelcomes { channel_id: None, since_accept_seq: 0 },
            "",
            &state,
        )
        .unwrap();
        assert_eq!(err_reason(&r), UPGRADE_REQUIRED);
    }

    /// `FetchMlsControl` is a channel-scoped read, so it gets the SAME gate as
    /// `FetchHistory`/`FetchHistoryV2` (READ_MESSAGES) rather than the class
    /// gate — the MLS control plane is what a member needs to decrypt the
    /// channel's messages, not widget content. The refusal string is the same
    /// for a readable channel the caller is denied and for a channel that does
    /// not exist, so the id is never an existence oracle.
    #[test]
    fn fetch_mls_control_is_read_gated_and_not_an_existence_oracle() {
        use farder_crypto::event_log::Event;

        let (conn, owner) = setup();
        let channel = make_channel(&conn);

        // One control event for the channel, so a READ-capable member has
        // something to fetch (the positive half).
        let dev = Keypair::generate();
        crate::event_ingest::store_event(
            &conn,
            &Event::next(
                &dev,
                owner.clone(),
                "test-server".to_string(),
                None,
                0,
                1,
                EventPayload::MlsLeafConfirmed {
                    channel_id: channel,
                    generation: 1,
                    epoch: 1,
                    tree_hash: [1u8; 32],
                    store_instance_hash: [0u8; 32],
                },
            ),
        )
        .unwrap();

        // A member with the default @everyone (READ_MESSAGES included) can read it.
        let member = add_member(&conn, "reader");
        let state = fake_state_v2(&member);
        let r = handle_request(
            &conn,
            &member,
            false,
            ServerRequest::FetchMlsControl { channel_id: channel, since_accept_seq: 0 },
            "",
            &state,
        )
        .unwrap();
        let ServerResponse::MlsControl { events, next_accept_seq, more } = r.response else {
            panic!("expected MlsControl");
        };
        assert_eq!(events.len(), 1);
        assert_eq!(next_accept_seq, 1);
        assert!(!more);

        // Strip READ_MESSAGES from @everyone: the same member can no longer read
        // the channel's control plane.
        conn.execute(
            "UPDATE roles SET permissions = ?1 WHERE name = '@everyone' AND builtin = 1",
            rusqlite::params![permissions::VIEW_CHANNEL as i64],
        )
        .unwrap();
        let r = handle_request(
            &conn,
            &member,
            false,
            ServerRequest::FetchMlsControl { channel_id: channel, since_accept_seq: 0 },
            "",
            &state,
        )
        .unwrap();
        assert_eq!(err_reason(&r), "missing READ_MESSAGES permission");

        // Non-oracle: once READ is denied, a channel id that does not exist
        // answers IDENTICALLY, so the id is never an existence oracle.
        let r = handle_request(
            &conn,
            &member,
            false,
            ServerRequest::FetchMlsControl { channel_id: 999_999, since_accept_seq: 0 },
            "",
            &state,
        )
        .unwrap();
        assert_eq!(err_reason(&r), "missing READ_MESSAGES permission");
    }

    /// `FetchDeviceCerts` is the production source of the receive-side leaf-
    /// binding gate's trust anchor: it serves one identity's OWN
    /// `DeviceAuthorized` events (and nobody else's), needs v2, and is
    /// membership-gated (asserted in `new_fetch_surfaces_are_membership_gated_...`
    /// and `no_new_request_variant_escapes_default_deny...`).
    #[test]
    fn fetch_device_certs_serves_only_the_requested_identity_and_is_v2_gated() {
        use farder_crypto::event_log::{DeviceCert, Event};

        let (conn, owner) = setup();
        let state = fake_state_v2(&owner);

        // Publish a DeviceAuthorized for a fresh identity (the author is the
        // identity; the device subkey signs the event).
        let target = Keypair::generate();
        let target_dev = Keypair::generate();
        let da = Event::next(
            &target_dev,
            target.public_key(),
            "test-server".to_string(),
            None,
            0,
            1,
            EventPayload::DeviceAuthorized {
                cert: DeviceCert::create(&target, &target_dev.public_key(), 1),
            },
        );
        crate::event_ingest::store_event(&conn, &da).unwrap();

        // A v1 connection cannot reach the surface at all.
        let r = handle_request(
            &conn,
            &owner,
            true,
            ServerRequest::FetchDeviceCerts { identity: target.public_key() },
            "",
            &fake_state(),
        )
        .unwrap();
        assert_eq!(err_reason(&r), UPGRADE_REQUIRED);

        // The requested identity's cert is returned, as raw signed event bytes.
        let r = handle_request(
            &conn,
            &owner,
            true,
            ServerRequest::FetchDeviceCerts { identity: target.public_key() },
            "",
            &state,
        )
        .unwrap();
        let ServerResponse::DeviceCerts { events } = r.response else {
            panic!("expected DeviceCerts");
        };
        assert_eq!(events.len(), 1);
        let event = Event::from_bytes(&events[0]).unwrap();
        let EventPayload::DeviceAuthorized { cert } = &event.core.payload else {
            panic!("expected DeviceAuthorized");
        };
        assert_eq!(cert.core.identity, target.public_key());

        // A different identity has no certs in the log, so it returns nothing.
        let r = handle_request(
            &conn,
            &owner,
            true,
            ServerRequest::FetchDeviceCerts { identity: owner.clone() },
            "",
            &state,
        )
        .unwrap();
        let ServerResponse::DeviceCerts { events } = r.response else {
            panic!("expected DeviceCerts");
        };
        assert!(events.is_empty());
    }

    /// `NegotiateProtocol` records ONLY the caller's own slot, keyed by the
    /// authenticated connection key.
    #[test]
    fn negotiate_protocol_records_only_the_callers_own_version() {
        let (conn, owner) = setup();
        let other = Keypair::generate().public_key();
        let state = fake_state();

        let r = handle_request(
            &conn,
            &owner,
            true,
            ServerRequest::NegotiateProtocol { client_version: 2 },
            "",
            &state,
        )
        .unwrap();
        let ServerResponse::ProtocolVersion { server_version, min_client_version_for_e2ee } =
            r.response
        else {
            panic!("expected ProtocolVersion");
        };
        assert_eq!(server_version, farder_protocol::server::SERVER_PROTOCOL_VERSION);
        assert_eq!(
            min_client_version_for_e2ee,
            farder_protocol::server::MIN_CLIENT_VERSION_FOR_E2EE
        );

        assert!(connection_speaks_v2(&state, &owner));
        assert!(
            !connection_speaks_v2(&state, &other),
            "negotiating on one connection must not upgrade another"
        );

        // A client may also downgrade itself; the server believes the claim in
        // the safe direction without argument.
        handle_request(
            &conn,
            &owner,
            true,
            ServerRequest::NegotiateProtocol { client_version: 1 },
            "",
            &state,
        )
        .unwrap();
        assert!(!connection_speaks_v2(&state, &owner));
    }

    /// Default-deny, stated exhaustively. The `match` below is EXHAUSTIVE over
    /// `ServerRequest`, so a newly added variant fails to COMPILE until someone
    /// classifies it — which is the point: the bootstrap allow-list must never
    /// grow by accident.
    #[test]
    fn no_new_request_variant_escapes_default_deny_request_requires_membership() {
        fn expected(req: &ServerRequest) -> bool {
            match req {
                // THE BOOTSTRAP ALLOW-LIST — exactly six, and growing it is a
                // deliberate, reviewed act. `NegotiateProtocol` is the ONLY
                // variant Task 5 added to it: a joiner must be able to declare
                // its version before it is a member, and it reads nothing.
                ServerRequest::SubmitEvent { .. }
                | ServerRequest::ResolveInvite { .. }
                | ServerRequest::GetServerInfo
                | ServerRequest::GetMembershipStatus
                | ServerRequest::LeaveServer
                | ServerRequest::NegotiateProtocol { .. } => false,
                // The other v2 surfaces are GATED like everything else.
                ServerRequest::FetchWelcomes { .. }
                | ServerRequest::FetchKeyPackages { .. }
                | ServerRequest::GetServerInfoV2
                | ServerRequest::FetchHistoryV2 { .. }
                | ServerRequest::FetchMlsControl { .. }
                | ServerRequest::FetchDeviceCerts { .. } => true,
                // Everything else is gated. Enumerated, not `_`-defaulted.
                ServerRequest::AddBot { .. }
                | ServerRequest::AddBotAlert { .. }
                | ServerRequest::AddCommand { .. }
                | ServerRequest::AddCustomBot { .. }
                | ServerRequest::AddReaction { .. }
                | ServerRequest::AssignRole { .. }
                | ServerRequest::BanMember { .. }
                | ServerRequest::BlockUser { .. }
                | ServerRequest::ListBlocked
                | ServerRequest::GetGarbleState
                | ServerRequest::GetCapabilities
                | ServerRequest::GetRecoveryStatus
                | ServerRequest::SetAccountBackup { .. }
                | ServerRequest::GetAccountBackup
                | ServerRequest::RemoveAccountBackup { .. }
                | ServerRequest::CreateGuestInvite { .. }
                | ServerRequest::SetGuestLinks { .. }
                | ServerRequest::GetGuestLinks
                | ServerRequest::FetchLog { .. }
                | ServerRequest::SetReplica { .. }
                | ServerRequest::ListReplicas
                | ServerRequest::SnapshotBegin
                | ServerRequest::SnapshotChunk { .. }
                | ServerRequest::GetOwnChainHead { .. }
                | ServerRequest::GetHostTerm
                | ServerRequest::PromoteToHost { .. }
                | ServerRequest::GetPromotionInfo
                | ServerRequest::NotifyHostTerm { .. }
                | ServerRequest::AnnounceCopy { .. }
                | ServerRequest::AskForCopy { .. }
                | ServerRequest::GetCopyStatus
                | ServerRequest::OfferCopy { .. }
                | ServerRequest::FetchHeld { .. }
                | ServerRequest::GetChannelOverrides { .. }
                | ServerRequest::GetWordFilter
                | ServerRequest::SetWordFilter { .. }
                | ServerRequest::SetMessageHidden { .. }
                | ServerRequest::ListHiddenMessages
                | ServerRequest::SayProgram
                | ServerRequest::CallLetter { .. }
                | ServerRequest::OwnLetter { .. }
                | ServerRequest::CreateSession { .. }
                | ServerRequest::EndSession { .. }
                | ServerRequest::ListSessions
                | ServerRequest::KeepSessionMember { .. }
                | ServerRequest::ExtendSession { .. }
                | ServerRequest::ReportMessage { .. }
                | ServerRequest::ListReports { .. }
                | ServerRequest::ResolveReport { .. }
                | ServerRequest::CancelDeletion
                | ServerRequest::CancelEvent { .. }
                | ServerRequest::CancelGiveaway { .. }
                | ServerRequest::CancelReminder { .. }
                | ServerRequest::ClearRsvp { .. }
                | ServerRequest::ClosePoll { .. }
                | ServerRequest::CreateCategory { .. }
                | ServerRequest::CreateChannel { .. }
                | ServerRequest::CreateInvite { .. }
                | ServerRequest::CreateRole { .. }
                | ServerRequest::CopyRole { .. }
                | ServerRequest::CreateThread { .. }
                | ServerRequest::CreateWebhook { .. }
                | ServerRequest::DeleteCategory { .. }
                | ServerRequest::DeleteChannel { .. }
                | ServerRequest::RestoreChannel { .. }
                | ServerRequest::EraseChannel { .. }
                | ServerRequest::DeleteCommand { .. }
                | ServerRequest::DeleteMessage { .. }
                | ServerRequest::DeleteRole { .. }
                | ServerRequest::DeleteWebhook { .. }
                | ServerRequest::DisableTrack { .. }
                | ServerRequest::EditEvent { .. }
                | ServerRequest::EditMessage { .. }
                | ServerRequest::EnableTrack { .. }
                | ServerRequest::EnterGiveaway { .. }
                | ServerRequest::FetchHistory { .. }
                | ServerRequest::FetchUrl { .. }
                | ServerRequest::GetActivityLogging
                | ServerRequest::GetBotPollInterval
                | ServerRequest::GetDeletionStatus
                | ServerRequest::GetEvent { .. }
                | ServerRequest::GetGiveaway { .. }
                | ServerRequest::GetMediaState { .. }
                | ServerRequest::GetMemberProfile { .. }
                | ServerRequest::GetAbout { .. }
                | ServerRequest::GetDeletedChannels
                | ServerRequest::GetMembers
                | ServerRequest::GetPendingMembers
                | ServerRequest::GetPoll { .. }
                | ServerRequest::JoinChannelMedia { .. }
                | ServerRequest::JoinStream { .. }
                | ServerRequest::KickMember { .. }
                | ServerRequest::LeaveChannelMedia { .. }
                | ServerRequest::LeaveGiveaway { .. }
                | ServerRequest::LeaveStream
                | ServerRequest::ListActiveWidgets { .. }
                | ServerRequest::ListActivityEvents { .. }
                | ServerRequest::ListAuditEvents { .. }
                | ServerRequest::ListBanned
                | ServerRequest::ListBotAlerts { .. }
                | ServerRequest::ListCommands {}
                | ServerRequest::ListDms
                | ServerRequest::ListGroups
                | ServerRequest::CreateGroup { .. }
                | ServerRequest::ChangeGroup { .. }
                | ServerRequest::ListMyReminders
                | ServerRequest::ListMySubscriptions
                | ServerRequest::ListWebhooks { .. }
                | ServerRequest::OfferStreamKey { .. }
                | ServerRequest::OpenDm { .. }
                | ServerRequest::PinMessage { .. }
                | ServerRequest::RegenerateWebhookToken { .. }
                | ServerRequest::RemoveBot { .. }
                | ServerRequest::RemoveBotAlert { .. }
                | ServerRequest::RemoveReaction { .. }
                | ServerRequest::RemoveRole { .. }
                | ServerRequest::RemoveTimeout { .. }
                | ServerRequest::RequestDeletion
                | ServerRequest::RerollGiveaway { .. }
                | ServerRequest::RerollGiveawayFor { .. }
                | ServerRequest::GetGiveawayMore { .. }
                | ServerRequest::RetractVote { .. }
                | ServerRequest::RsvpEvent { .. }
                | ServerRequest::RunCommand { .. }
                | ServerRequest::Search { .. }
                | ServerRequest::SearchFor { .. }
                | ServerRequest::GetHelpers
                | ServerRequest::GetLevels { .. }
                | ServerRequest::HideMyLevel { .. }
                | ServerRequest::GetStatistics { .. }
                | ServerRequest::GetJoinQuestions
                | ServerRequest::GetCheck
                | ServerRequest::PassCheck { .. }
                | ServerRequest::AnswerJoinQuestions { .. }
                | ServerRequest::GetJoinAnswers
                | ServerRequest::SetHelper { .. }
                | ServerRequest::GetCard { .. }
                | ServerRequest::PressCard { .. }
                | ServerRequest::PostCard { .. }
                | ServerRequest::PostButtons { .. }
                | ServerRequest::ListTickets
                | ServerRequest::SetTicket { .. }
                | ServerRequest::MakePlan { .. }
                | ServerRequest::ListPlans
                | ServerRequest::StopPlan { .. }
                | ServerRequest::GetMessageLog { .. }
                | ServerRequest::GetKept
                | ServerRequest::ListRules
                | ServerRequest::SaveRule { .. }
                | ServerRequest::SwitchRule { .. }
                | ServerRequest::RemoveRule { .. }
                | ServerRequest::ListFollows
                | ServerRequest::AddFollow { .. }
                | ServerRequest::RemoveFollow { .. }
                | ServerRequest::SetTwitchKey { .. }
                | ServerRequest::ListForums
                | ServerRequest::CreateForum { .. }
                | ServerRequest::SetForum { .. }
                | ServerRequest::ListPosts { .. }
                | ServerRequest::SetPostClosed { .. }
                | ServerRequest::GetForum { .. }
                | ServerRequest::GetPost { .. }
                | ServerRequest::ChangeForum { .. }
                | ServerRequest::LabelPost { .. }
                | ServerRequest::FollowPost { .. }
                | ServerRequest::GetSetup
                | ServerRequest::AddSetup { .. }
                | ServerRequest::SendMessage { .. }
                | ServerRequest::SetActivityLogging { .. }
                | ServerRequest::SetBotPollInterval { .. }
                | ServerRequest::SetCategoryOverride { .. }
                | ServerRequest::SetChannelOverride { .. }
                | ServerRequest::SetDeafen { .. }
                | ServerRequest::SetMute { .. }
                | ServerRequest::Subscribe { .. }
                | ServerRequest::SubscribeBot { .. }
                | ServerRequest::TimeoutMember { .. }
                | ServerRequest::Typing { .. }
                | ServerRequest::UnbanMember { .. }
                | ServerRequest::UnblockUser { .. }
                | ServerRequest::UnpinMessage { .. }
                | ServerRequest::UnsubscribeBot { .. }
                | ServerRequest::UpdateCategory { .. }
                | ServerRequest::UpdateChannel { .. }
                | ServerRequest::UpdatePresence { .. }
                | ServerRequest::UpdateProfile { .. }
                | ServerRequest::SetAbout { .. }
                | ServerRequest::UpdateRole { .. }
                | ServerRequest::GetPollMore { .. }
                | ServerRequest::VotePollFor { .. }
                | ServerRequest::VotePoll { .. } => true,
            }
        }

        let pk = Keypair::generate().public_key();
        // Every request this sub-project gates, plus all four bootstrap
        // variants, checked against the classifier above.
        let samples: Vec<ServerRequest> = vec![
            ServerRequest::GetServerInfo,
            ServerRequest::GetMembershipStatus,
            ServerRequest::ResolveInvite { code: "x".into() },
            ServerRequest::SendMessage {
                channel_id: 1,
                content: String::new(),
                reply_to: None,
                attachment_ids: vec![],
            },
            ServerRequest::EditMessage { message_id: 1, new_content: String::new() },
            ServerRequest::AddReaction { message_id: 1, emoji: "x".into(), file_id: None },
            ServerRequest::RemoveReaction { message_id: 1, emoji: "x".into(), file_id: None },
            ServerRequest::CreateThread { message_id: 1, name: None },
            ServerRequest::CreateWebhook { channel_id: 1, name: "w".into() },
            ServerRequest::FetchUrl { url: "https://e".into(), channel_id: 1 },
            ServerRequest::RunCommand {
                trigger: "t".into(),
                channel_id: 1,
                args: String::new(),
            },
            ServerRequest::GetPoll { poll_id: 1 },
            ServerRequest::VotePoll { poll_id: 1, option_index: 0 },
            ServerRequest::RetractVote { poll_id: 1 },
            ServerRequest::GetPollMore { poll_id: 1 },
            ServerRequest::VotePollFor { poll_id: 1, options: vec![0] },
            ServerRequest::ClosePoll { poll_id: 1 },
            ServerRequest::GetGiveaway { giveaway_id: 1 },
            ServerRequest::EnterGiveaway { giveaway_id: 1 },
            ServerRequest::LeaveGiveaway { giveaway_id: 1 },
            ServerRequest::CancelGiveaway { giveaway_id: 1 },
            ServerRequest::RerollGiveaway { giveaway_id: 1 },
            ServerRequest::GetGiveawayMore { giveaway_id: 1 },
            ServerRequest::RerollGiveawayFor { giveaway_id: 1, winner: pk.clone() },
            ServerRequest::GetEvent { event_id: 1 },
            ServerRequest::RsvpEvent { event_id: 1, response: "going".into() },
            ServerRequest::ClearRsvp { event_id: 1 },
            ServerRequest::CancelEvent { event_id: 1 },
            ServerRequest::ListActiveWidgets { channel_id: 1 },
            ServerRequest::ListMyReminders,
            ServerRequest::CancelReminder { reminder_id: 1 },
            ServerRequest::GetMembers,
            ServerRequest::AssignRole { member_key: pk.clone(), role_id: 1 },
        ];
        for req in &samples {
            assert_eq!(
                request_requires_membership(req),
                expected(req),
                "default-deny drift for {req:?}"
            );
        }
        // The allow-list is exactly four, stated positively.
        assert_eq!(
            samples.iter().filter(|r| !request_requires_membership(r)).count(),
            3,
            "only the three bootstrap variants in this sample may be ungated \
             (SubmitEvent is the fourth and is not sampled here)"
        );
    }

    // -----------------------------------------------------------------------
    // Rung 2 — INGEST: caps, stale-epoch, timestamp bound, and the atomic
    // `ChannelCreated` -> `channels` row materialization (spec "Server changes"
    // + "Size caps" M4/F8 + Ordering + `crypto.md`'s sub-3 residual).
    //
    // Every test here drives the REAL `SubmitEvent` arm. A refusal is only half
    // the claim; each also asserts what did NOT happen — no stored event, no
    // channel row, no in-memory log advance.
    // -----------------------------------------------------------------------

    use farder_crypto::event_log::{
        DeviceCert, Event, EventPayload as EP, Genesis, E2EE_CHANNEL_ID_FLOOR,
        MAX_E2EE_CIPHERTEXT_BYTES, MAX_EVENT_FUTURE_SKEW_SECS,
    };
    use farder_crypto::event_log_state::LogState;
    use rusqlite::OptionalExtension as _;

    /// A log-mode server with the owner registered, its device authorized, and a
    /// live `LogState` — i.e. the only shape on which Rung-2 ingest is reachable
    /// at all (Q8: fresh servers only).
    struct LogFixture {
        state: Arc<ServerState>,
        owner: Keypair,
        dev: Keypair,
        g: Genesis,
        head: Event,
    }

    impl LogFixture {
        fn new() -> Self {
            let state = fake_state();
            let owner = Keypair::generate();
            let dev = Keypair::generate();
            let g = Genesis {
                version: 1,
                name: "t".into(),
                owner: owner.public_key(),
                created_at: 1,
                nonce: [0u8; 16],
            };
            {
                let conn = state.db.lock().unwrap();
                let everyone = members::create_role(
                    &conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false,
                )
                .unwrap();
                members::register_member(&conn, &owner.public_key(), "Owner").unwrap();
                members::assign_role(&conn, &owner.public_key(), everyone).unwrap();
                crate::event_ingest::save_genesis(&conn, &g).unwrap();
            }
            *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));
            *state.genesis.lock().unwrap() = Some(g.clone());

            let head = Event::next(
                &dev,
                owner.public_key(),
                g.server_id(),
                None,
                0,
                1,
                EP::DeviceAuthorized { cert: DeviceCert::create(&owner, &dev.public_key(), 1) },
            );
            let mut f = Self { state, owner, dev, g, head: head.clone() };
            let state = f.state.clone();
            let conn = state.db.lock().unwrap();
            f.accept(&conn, &head);
            drop(conn);
            f
        }

        /// Sign the next event on the owner-device chain. A refused event does
        /// not consume the chain, so `head` only advances on acceptance.
        fn sign(&self, ts: u64, payload: EP) -> Event {
            Event::next(
                &self.dev,
                self.owner.public_key(),
                self.g.server_id(),
                Some(&self.head),
                self.head.core.lamport,
                ts,
                payload,
            )
        }

        fn submit(&self, conn: &Connection, event: &Event) -> HandleResult {
            handle_request(
                conn,
                &self.owner.public_key(),
                true,
                ServerRequest::SubmitEvent { event: event.clone() },
                "",
                &self.state,
            )
            .unwrap()
        }

        /// Submit and require acceptance, advancing the chain head.
        fn accept(&mut self, conn: &Connection, event: &Event) -> HandleResult {
            let r = self.submit(conn, event);
            match &r.response {
                ServerResponse::EventAccepted { .. } => {}
                other => panic!("expected EventAccepted, got {other:?}"),
            }
            self.head = event.clone();
            r
        }

        /// Somebody who has joined: their key, their device, and the head of its chain.
        fn with_bob(&mut self, conn: &Connection) -> (Keypair, Keypair, Event) {
            let invite = self.sign(2, EP::InviteCreated { code_hash: "h".into(), max_uses: 10, expires_at: 9_999_999_999, requires_approval: false });
            self.accept(conn, &invite);
            let (bob, dev) = (Keypair::generate(), Keypair::generate());
            let everyone: i64 = conn.query_row("SELECT id FROM roles WHERE name = '@everyone'", [], |r| r.get(0)).unwrap();
            members::register_member(conn, &bob.public_key(), "Bob").unwrap();
            members::assign_role(conn, &bob.public_key(), everyone as u64).unwrap();
            let send = |e: &Event| handle_request(conn, &bob.public_key(), false, ServerRequest::SubmitEvent { event: e.clone() }, "", &self.state).unwrap();
            let first = Event::next(&dev, bob.public_key(), self.g.server_id(), None, 0, 3, EP::DeviceAuthorized { cert: DeviceCert::create(&bob, &dev.public_key(), 1) });
            assert!(matches!(send(&first).response, ServerResponse::EventAccepted { .. }));
            let joined = Event::next(&dev, bob.public_key(), self.g.server_id(), Some(&first), 1, 4, EP::MemberJoined { member: bob.public_key(), invite: invite.hash() });
            assert!(matches!(send(&joined).response, ServerResponse::EventAccepted { .. }));
            (bob, dev, joined)
        }

        fn log_pos(&self) -> u64 {
            self.state.log_state.lock().unwrap().as_ref().unwrap().log_pos()
        }

        fn class_in_log(&self, channel_id: u64) -> Option<ChannelClass> {
            self.state
                .log_state
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .channel_class(channel_id)
        }

        /// A `ChannelCreated` the fold will authorize (owner-authored, fresh id).
        fn channel_created(&self, channel_id: u64, class: ChannelClass) -> Event {
            self.sign(
                now_ts(),
                EP::ChannelCreated {
                    channel_id,
                    name: "sealed".into(),
                    kind: "text".into(),
                    class,
                    parent: None,
                },
            )
        }
    }

    fn now_ts() -> u64 {
        crate::db::now()
    }

    /// The whole way: a copy that is behind takes messages, is started again, and the host gets them from two sides.
    #[test]
    fn a_stand_in_takes_messages_and_the_host_ends_up_with_each_of_them_once() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let host = state.db.lock().unwrap();
        let invite = f.sign(2, EP::InviteCreated { code_hash: "h".into(), max_uses: 9, expires_at: 9_999_999_999, requires_approval: false });
        f.accept(&host, &invite);
        let everyone: u64 = host.query_row("SELECT id FROM roles WHERE builtin = 1", [], |r| r.get::<_, i64>(0)).unwrap() as u64;
        let (alice, dev) = (Keypair::generate(), Keypair::generate());
        members::register_member(&host, &alice.public_key(), "Alice").unwrap();
        members::assign_role(&host, &alice.public_key(), everyone).unwrap();
        let open = channels::create_channel(&host, "open", ChannelType::Text, None, 0).unwrap();
        let closed = channels::create_channel(&host, "news", ChannelType::Text, None, 1).unwrap();
        channels::set_channel_override(&host, closed, everyone, 0, permissions::SEND_MESSAGES).unwrap();
        let sid = f.g.server_id();
        let next = |after: Option<&Event>, payload: EP| Event::next(&dev, alice.public_key(), sid.clone(), after, 5, 5, payload);
        let say = |after: &Event, channel_id: u64, text: &str| next(Some(after), EP::MessagePosted { channel_id, content: text.into(), reply_to: None, attachments: vec![] });
        let give = |conn: &Connection, state: &Arc<ServerState>, who: &PublicKey, e: &Event| match handle_request(conn, who, false, ServerRequest::SubmitEvent { event: e.clone() }, "", state).unwrap().response {
            ServerResponse::EventAccepted { event_hash, .. } => { assert_eq!(event_hash, e.hash()); Ok(()) }
            ServerResponse::Error { reason } => Err(reason),
            other => panic!("{other:?}"),
        };
        let texts = |conn: &Connection| -> Vec<(String, bool)> {
            let mut s = conn.prepare("SELECT content, id > ?1 FROM messages WHERE channel_id = ?2 ORDER BY id").unwrap();
            let r = s.query_map(rusqlite::params![crate::stand_in::HELD_IDS as i64, open as i64], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            r.map(|x| x.unwrap()).collect()
        };
        let is = |v: &[(&str, bool)]| v.iter().map(|(t, held)| (t.to_string(), *held)).collect::<Vec<_>>();
        let a = alice.public_key();
        let cert = next(None, EP::DeviceAuthorized { cert: DeviceCert::create(&alice, &dev.public_key(), 1) });
        let joined = next(Some(&cert), EP::MemberJoined { member: a.clone(), invite: invite.hash() });
        let one = say(&joined, open, "one");
        for e in [&cert, &joined, &one] { give(&host, &state, &a, e).unwrap(); }

        // The copy is made here, and Alice says one more thing the copy never hears of.
        let dir = std::env::temp_dir().join(format!("farder-standin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (latest, kept) = (dir.join("latest.db"), dir.join("messages.held"));
        host.execute("VACUUM INTO ?1", [latest.to_str().unwrap()]).unwrap();
        let before = std::fs::read(&latest).unwrap();
        let two = say(&one, open, "two");
        give(&host, &state, &a, &two).unwrap();

        let start = || {
            let conn = db::open_file(crate::stand_in::prepare(&latest).unwrap().to_str().unwrap()).unwrap();
            let st = fake_state();
            *st.log_state.lock().unwrap() = crate::event_ingest::build_log_state(&conn).unwrap();
            st.read_only.store(true, std::sync::atomic::Ordering::SeqCst);
            assert!(st.stand_in.set(crate::stand_in::StandIn::open(&conn, &st, &kept).unwrap()).is_ok());
            (conn, st)
        };
        let (conn, st) = start();
        let (three, four) = (say(&two, open, "three"), say(&say(&two, open, "three"), open, "four"));
        give(&conn, &st, &a, &three).unwrap();
        give(&conn, &st, &a, &four).unwrap();
        give(&conn, &st, &a, &three).unwrap(); // its answer got lost
        assert_eq!(texts(&conn), is(&[("one", false), ("three", true), ("four", true)]));
        let refused = |e: &Event| { let r = give(&conn, &st, &a, e).unwrap_err(); assert!(r.starts_with(HOST_OFF), "{r}"); r };
        assert!(refused(&say(&three, open, "a second number four")).contains("non-contiguous seq"), "words the app knows as a broken chain");
        assert!(refused(&say(&say(&four, open, "x"), open, "a hole")).contains("non-contiguous seq"));
        assert!(refused(&say(&four, closed, "not allowed")).contains("SEND_MESSAGES"));
        refused(&next(Some(&four), EP::MemberRemoved { member: a.clone() }));
        let mut forged = say(&four, open, "x");
        forged.core.payload = say(&four, open, "y").core.payload;
        refused(&forged);
        assert!(give(&conn, &st, &f.owner.public_key(), &say(&four, open, "x")).is_err(), "only for oneself");
        assert!(matches!(handle_request(&conn, &a, false, ServerRequest::SendMessage { channel_id: open, content: "x".into(), reply_to: None, attachment_ids: vec![] }, "", &st).unwrap().response, ServerResponse::Error { .. }));
        let ServerResponse::OwnChainHead { event: Some(head) } = handle_request(&conn, &a, false, ServerRequest::GetOwnChainHead { device: four.core.device.clone() }, "", &st).unwrap().response else { panic!() };
        assert_eq!(head.hash(), four.hash());

        // The limits hold here too; a refused message is not kept.
        crate::word_filter::set(&conn, farder_protocol::server::WordFilter { words: vec!["darn".into()], ..Default::default() }).unwrap().unwrap();
        assert!(refused(&say(&four, open, "darn")).contains("not allowed"));

        // Another copy asks for them: only who may keep one, and only as they were signed.
        let fetch = |who: &PublicKey, from: u64| match handle_request(&conn, who, false, ServerRequest::FetchHeld { from }, "", &st).unwrap().response {
            ServerResponse::HeldEvents { events, next } => Some((events, next)),
            ServerResponse::Error { reason } => { eprintln!("{reason}"); None }
            other => panic!("{other:?}"),
        };
        let bob = f.owner.public_key(); // in the signed history, and an ordinary member as far as these calls say
        assert!(fetch(&bob, 0).is_none() && fetch(&a, 0).is_none(), "an ordinary member");
        members::set_replica(&conn, &bob, true).unwrap();
        let (got, next) = fetch(&bob, 0).unwrap();
        assert_eq!(got.iter().map(|e| e.hash()).collect::<Vec<_>>(), [three.hash(), four.hash()]);
        assert!(fetch(&bob, next).unwrap().0.is_empty());
        let mut made_up = say(&four, open, "words she never wrote");
        assert!(give(&conn, &st, &bob, &forged).is_err());
        made_up = Event::sign(made_up.core, &Keypair::generate());
        assert!(give(&conn, &st, &bob, &made_up).is_err(), "signed by somebody else's device");
        // A second copy, whose holder brings what Alice wrote here. She is not there herself.
        {
            let kept2 = dir.join("other.held");
            let conn2 = db::open_file({ let d = dir.join("two"); std::fs::create_dir_all(&d).unwrap(); let l = d.join("latest.db"); std::fs::copy(&latest, &l).unwrap(); crate::stand_in::prepare(&l).unwrap() }.to_str().unwrap()).unwrap();
            let st2 = fake_state();
            *st2.log_state.lock().unwrap() = crate::event_ingest::build_log_state(&conn2).unwrap();
            st2.read_only.store(true, std::sync::atomic::Ordering::SeqCst);
            assert!(st2.stand_in.set(crate::stand_in::StandIn::open(&conn2, &st2, &kept2).unwrap()).is_ok());
            assert!(give(&conn2, &st2, &bob, &three).is_err(), "Bob may not keep a copy as far as this one knows");
            conn2.execute("INSERT INTO replicas (public_key) VALUES (?1)", [bob.as_bytes().as_slice()]).unwrap();
            for e in &got { give(&conn2, &st2, &bob, e).unwrap(); give(&conn2, &st2, &bob, e).unwrap(); }
            assert_eq!(texts(&conn2), is(&[("one", false), ("three", true), ("four", true)]));
            assert_eq!(farder_crypto::held::read(&kept2).unwrap().len(), 2);
            // Slow mode holds here too: the times these carry are too close, so the clock counts.
            conn2.execute("UPDATE channels SET slow_mode_secs = 30 WHERE id = ?1", [open as i64]).unwrap();
            let e5 = say(&four, open, "5");
            let e6 = say(&e5, open, "6");
            let r = [&e5, &e6].into_iter().chain([&say(&e6, open, "7")]).find_map(|e| give(&conn2, &st2, &a, e).err()).unwrap();
            assert!(r.contains(farder_protocol::server::SLOW_MODE), "{r}");
        }

        // The app that keeps the copy is closed and opened again.
        drop(conn);
        let (conn, st) = start();
        let five = say(&four, open, "five");
        give(&conn, &st, &a, &five).unwrap();
        assert_eq!(texts(&conn), is(&[("one", false), ("three", true), ("four", true), ("five", true)]));
        assert!(std::fs::read(&latest).unwrap() == before, "the copy itself never changes");

        // The host is back. The keeper hands over what it has, Alice hands over hers, and she goes on.
        let keeper = f.owner.public_key();
        for e in farder_crypto::held::read(&kept).unwrap() { give(&host, &state, &keeper, &e).unwrap(); }
        for e in [&three, &four, &five] { give(&host, &state, &a, e).unwrap(); }
        assert!(give(&host, &state, &a, &say(&three, open, "a second number four")).is_err());
        give(&host, &state, &a, &say(&five, open, "six")).unwrap();
        assert_eq!(texts(&host), is(&[("one", false), ("two", false), ("three", false), ("four", false), ("five", false), ("six", false)]));

        // A newer copy holds them already: nothing is shown twice.
        drop(conn);
        std::fs::remove_file(&latest).unwrap();
        host.execute("VACUUM INTO ?1", [latest.to_str().unwrap()]).unwrap();
        assert_eq!(texts(&start().0), texts(&host));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_signed_message_needs_the_same_leave_to_write_as_any_other() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let invite = f.sign(2, EP::InviteCreated { code_hash: "h".into(), max_uses: 9, expires_at: 9_999_999_999, requires_approval: false });
        f.accept(&conn, &invite);
        let everyone: u64 = conn.query_row("SELECT id FROM roles WHERE builtin = 1", [], |r| r.get::<_, i64>(0)).unwrap() as u64;
        let (alice, dev) = (Keypair::generate(), Keypair::generate());
        members::register_member(&conn, &alice.public_key(), "Alice").unwrap();
        members::assign_role(&conn, &alice.public_key(), everyone).unwrap();
        let mut head: Option<Event> = None;
        let mut say = |payload: EP| -> std::result::Result<(), String> {
            let e = Event::next(&dev, alice.public_key(), f.g.server_id(), head.as_ref(), 5, 5, payload);
            match handle_request(&conn, &alice.public_key(), false, ServerRequest::SubmitEvent { event: e.clone() }, "", &state).unwrap().response {
                ServerResponse::EventAccepted { .. } => { head = Some(e); Ok(()) }
                ServerResponse::Error { reason } => Err(reason),
                other => panic!("{other:?}"),
            }
        };
        say(EP::DeviceAuthorized { cert: DeviceCert::create(&alice, &dev.public_key(), 1) }).unwrap();
        say(EP::MemberJoined { member: alice.public_key(), invite: invite.hash() }).unwrap();
        let text = |channel_id| EP::MessagePosted { channel_id, content: "hi".into(), reply_to: None, attachments: vec![] };
        let open = channels::create_channel(&conn, "open", ChannelType::Text, None, 0).unwrap();
        let closed = channels::create_channel(&conn, "news", ChannelType::Text, None, 1).unwrap();
        channels::set_channel_override(&conn, closed, everyone, 0, permissions::SEND_MESSAGES).unwrap();
        say(text(open)).unwrap();
        assert!(say(text(closed)).is_err(), "a channel she may only read");
        // A conversation of two others.
        let (bob, carol) = (add_member(&conn, "Bob"), add_member(&conn, "Carol"));
        let ServerResponse::DmOpened { channel, .. } = handle_request(&conn, &bob, false, ServerRequest::OpenDm { target_key: carol }, "", &fake_state()).unwrap().response else { panic!() };
        assert!(say(text(channel.id)).is_err(), "somebody else's private conversation");
        members::set_timeout(&conn, &alice.public_key(), current_unix_ms() + 60_000, None).unwrap();
        assert!(say(text(open)).is_err(), "while timed out");
        members::clear_timeout(&conn, &alice.public_key()).unwrap();
        say(text(open)).unwrap();
    }

    /// Slow mode, the limit on floods and the word filter, through both ways in, and what comes in late from a copy.
    #[test]
    fn rules_listen_to_signed_messages_too() {
        use farder_protocol::server::{Rule, RulePart};
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let owner = f.owner.public_key();
        let invite = f.sign(2, EP::InviteCreated { code_hash: "h".into(), max_uses: 9, expires_at: 9_999_999_999, requires_approval: false });
        f.accept(&conn, &invite);
        let everyone: u64 = conn.query_row("SELECT id FROM roles WHERE builtin = 1", [], |r| r.get::<_, i64>(0)).unwrap() as u64;
        let (alice, dev) = (Keypair::generate(), Keypair::generate());
        let a = alice.public_key();
        for (k, name) in [(&a, "Alice"), (&owner, "Owner")] { let _ = members::register_member(&conn, k, name); members::assign_role(&conn, k, everyone).unwrap(); }
        let open = channels::create_channel(&conn, "open", ChannelType::Text, None, 0).unwrap();
        let ask = |who: &PublicKey, request| handle_request(&conn, who, *who == owner, request, "", &state).unwrap();
        let said = |r: &HandleResult| r.events.iter().filter_map(|e| match &e.event { ServerEvent::NewMessage { message } => Some(message.content.clone()), _ => None }).collect::<Vec<_>>();
        let part = |kind: &str, text: &str, word: &str| RulePart { kind: kind.into(), text: text.into(), words: if word.is_empty() { vec![] } else { vec![word.into()] }, ..Default::default() };
        for (word, steps) in [("hours", vec![part("say", "nine to five", "")]), ("spam", vec![part("stop_message", "", ""), part("say", "not here", "")])] {
            let r = ask(&owner, ServerRequest::SaveRule { id: None, rule: Rule { name: "R".into(), when: part("says", "", word), steps } });
            assert!(matches!(r.response, ServerResponse::Rules { .. }), "{:?}", r.response);
        }
        let head: std::cell::RefCell<Option<Event>> = Default::default();
        let (sid, now) = (f.g.server_id(), now_ts());
        let sign = |payload: EP| {
            let e = Event::next(&dev, a.clone(), sid.clone(), head.borrow().as_ref(), 5, now, payload);
            let r = ask(&a, ServerRequest::SubmitEvent { event: e.clone() });
            if matches!(r.response, ServerResponse::EventAccepted { .. }) { *head.borrow_mut() = Some(e); }
            r
        };
        let say = |text: &str| sign(EP::MessagePosted { channel_id: open, content: text.into(), reply_to: None, attachments: vec![] });
        sign(EP::DeviceAuthorized { cert: DeviceCert::create(&alice, &dev.public_key(), 1) });
        sign(EP::MemberJoined { member: a.clone(), invite: invite.hash() });
        assert_eq!(said(&say("which hours?")), ["which hours?", "nine to five"]);
        let r = say("spam");
        assert!(matches!(&r.response, ServerResponse::Error { reason } if reason.contains("does not let this through")));
        assert_eq!(said(&r), ["not here"]);
        assert_eq!(said(&say("the next one still fits on")), ["the next one still fits on"]);
    }

    #[test]
    fn a_message_has_to_keep_to_the_pace_and_the_word_filter_on_every_way_in() {
        use farder_protocol::server::{wait_before_writing, WordFilter, SLOW_MODE, TOO_MANY};
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let owner = f.owner.public_key();
        let invite = f.sign(2, EP::InviteCreated { code_hash: "h".into(), max_uses: 9, expires_at: 9_999_999_999, requires_approval: false });
        f.accept(&conn, &invite);
        let everyone: u64 = conn.query_row("SELECT id FROM roles WHERE builtin = 1", [], |r| r.get::<_, i64>(0)).unwrap() as u64;
        let (alice, dev) = (Keypair::generate(), Keypair::generate());
        let a = alice.public_key();
        members::register_member(&conn, &a, "Alice").unwrap();
        members::assign_role(&conn, &a, everyone).unwrap();
        let open = channels::create_channel(&conn, "open", ChannelType::Text, None, 0).unwrap();
        let slow = channels::create_channel(&conn, "slow", ChannelType::Text, None, 1).unwrap();
        let ask = |who: &PublicKey, request| handle_request(&conn, who, *who == owner, request, "", &state).unwrap().response;
        let head: std::cell::RefCell<Option<Event>> = Default::default();
        let sid = f.g.server_id();
        let sign = |t: u64, payload: EP| -> std::result::Result<(), String> {
            let e = Event::next(&dev, a.clone(), sid.clone(), head.borrow().as_ref(), 5, t, payload);
            match ask(&a, ServerRequest::SubmitEvent { event: e.clone() }) {
                ServerResponse::EventAccepted { .. } => { *head.borrow_mut() = Some(e); Ok(()) }
                ServerResponse::Error { reason } => Err(reason),
                other => panic!("{other:?}"),
            }
        };
        let say = |t: u64, channel_id: u64, text: &str| sign(t, EP::MessagePosted { channel_id, content: text.into(), reply_to: None, attachments: vec![] });
        let plain = |who: &PublicKey, channel_id: u64, text: &str| match ask(who, ServerRequest::SendMessage { channel_id, content: text.into(), reply_to: None, attachment_ids: vec![] }) {
            ServerResponse::MessageSent { id, .. } => Ok(id),
            ServerResponse::Error { reason } => Err(reason),
            other => panic!("{other:?}"),
        };
        let now = now_ts();
        sign(now - 5000, EP::DeviceAuthorized { cert: DeviceCert::create(&alice, &dev.public_key(), 1) }).unwrap();
        sign(now - 5000, EP::MemberJoined { member: a.clone(), invite: invite.hash() }).unwrap();
        let set_slow = |secs| ask(&owner, ServerRequest::UpdateChannel { channel_id: slow, name: None, topic: None, nsfw: None, slow_mode_secs: Some(secs), retention_secs: None, category_id: None, position: None });
        assert!(matches!(set_slow(u32::MAX), ServerResponse::Ok));
        assert_eq!(channels::get_channel(&conn, slow).unwrap().unwrap().slow_mode_secs, crate::pace::MAX_SLOW);
        set_slow(30);

        // Back from a copy: all at once, written at a pace that was fine then.
        for i in 0..15 { say(now - 4000 + i, open, "while the host was off").unwrap_or_else(|e| assert!(wait_before_writing(&e).is_some_and(|s| s <= 10), "{e}")); }
        for i in 0..3 { say(now - 3900 + i * 30, slow, "slowly").unwrap(); }
        // Now, by the clock, signed and plain counted together; a refusal does not break the chain.
        say(now, slow, "first").unwrap();
        for r in [say(now, slow, "second"), plain(&a, slow, "second").map(|_| ())] { assert!(r.unwrap_err().starts_with(SLOW_MODE)); }
        say(now, open, "elsewhere").unwrap();
        for _ in 0..2 { plain(&owner, slow, "the owner").unwrap(); }
        let r = (0..20).find_map(|_| plain(&a, open, "flood").err()).unwrap();
        assert!(r.starts_with(TOO_MANY) && say(now, open, "flood").unwrap_err().starts_with(TOO_MANY), "{r}");

        // Somebody else carrying it does not help.
        let carried = Event::next(&dev, a.clone(), sid.clone(), head.borrow().as_ref(), 5, now, EP::MessagePosted { channel_id: open, content: "carried".into(), reply_to: None, attachments: vec![] });
        let friend = add_member(&conn, "Friend");
        assert!(!matches!(ask(&friend, ServerRequest::SubmitEvent { event: carried.clone() }), ServerResponse::EventAccepted { .. }));
        // What a copy brings does come in.
        members::set_replica(&conn, &friend, true).unwrap();
        assert!(matches!(ask(&friend, ServerRequest::SubmitEvent { event: carried.clone() }), ServerResponse::EventAccepted { .. }));
        *head.borrow_mut() = Some(carried);

        // The filter. Somebody new, who has not written yet.
        let (bob, bobs) = (Keypair::generate(), Keypair::generate());
        members::register_member(&conn, &bob.public_key(), "Bob").unwrap();
        members::assign_role(&conn, &bob.public_key(), everyone).unwrap();
        let cert = Event::next(&bobs, bob.public_key(), sid.clone(), None, 5, now, EP::DeviceAuthorized { cert: DeviceCert::create(&bob, &bobs.public_key(), 1) });
        let joined = Event::next(&bobs, bob.public_key(), sid.clone(), Some(&cert), 5, now, EP::MemberJoined { member: bob.public_key(), invite: invite.hash() });
        let bob = bob.public_key();
        for event in [cert, joined] { assert!(matches!(ask(&bob, ServerRequest::SubmitEvent { event }), ServerResponse::EventAccepted { .. })); }
        let mine = plain(&bob, open, "fine").unwrap();
        let filter = WordFilter { words: vec![" Darn ".into(), "darn".into(), "...".into()], links: true, invites: false };
        assert!(matches!(ask(&bob, ServerRequest::SetWordFilter { filter: filter.clone() }), ServerResponse::Error { .. }));
        assert!(matches!(ask(&bob, ServerRequest::GetWordFilter), ServerResponse::Error { .. }), "nobody else may read the list");
        let ServerResponse::WordFilter { filter } = ask(&owner, ServerRequest::SetWordFilter { filter }) else { panic!() };
        assert_eq!(filter.words, ["darn"]);
        for text in ["oh DARN it", "https://example.com"] {
            assert!(!plain(&bob, open, text).unwrap_err().to_lowercase().contains("darn"));
            assert!(matches!(ask(&bob, ServerRequest::EditMessage { message_id: mine, new_content: text.into() }), ServerResponse::Error { .. }), "nor by changing it afterwards");
            assert!(say(now - 2000, open, text).unwrap_err().contains("not allowed"), "nor signed");
            plain(&owner, open, text).unwrap();
        }
        assert!(matches!(ask(&bob, ServerRequest::CreateThread { message_id: mine, name: Some("darn".into()) }), ServerResponse::Error { .. }));
        let ServerResponse::DmOpened { channel, .. } = ask(&bob, ServerRequest::OpenDm { target_key: owner.clone() }) else { panic!() };
        plain(&bob, channel.id, "darn, in private").unwrap();
        assert_eq!(audit::list(&conn, None, 20).unwrap().iter().filter(|e| e.action == "word_filter_changed").count(), 1);
    }

    fn event_is_stored(conn: &Connection, event: &Event) -> bool {
        conn.query_row(
            "SELECT 1 FROM events WHERE event_hash = ?1",
            rusqlite::params![event.hash()],
            |_| Ok(true),
        )
        .optional()
        .unwrap()
        .unwrap_or(false)
    }

    fn channel_row_class(conn: &Connection, channel_id: u64) -> Option<String> {
        conn.query_row(
            "SELECT content_class FROM channels WHERE id = ?1",
            rusqlite::params![channel_id as i64],
            |r| r.get(0),
        )
        .optional()
        .unwrap()
    }

    /// Assert an event changed NOTHING: not stored, no log advance, and (if it
    /// named a channel) no channel row. This is the atomicity claim, made once.
    fn assert_ingest_left_no_trace(f: &LogFixture, conn: &Connection, event: &Event, before: u64) {
        assert!(!event_is_stored(conn, event), "a refused event must not be stored");
        assert_eq!(f.log_pos(), before, "a refused event must not advance the fold");
        if let EP::ChannelCreated { channel_id, .. } = &event.core.payload {
            assert_eq!(channel_row_class(conn, *channel_id), None);
            assert_eq!(f.class_in_log(*channel_id), None);
        }
    }

    #[test]
    fn oversized_sealed_ciphertext_is_refused_before_the_fold_runs() {
        let f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let before = f.log_pos();

        let over = f.sign(
            now_ts(),
            EP::MessagePostedE2ee {
                channel_id: E2EE_CHANNEL_ID_FLOOR + 1,
                generation: 0,
                epoch: 0,
                ciphertext: vec![9u8; MAX_E2EE_CIPHERTEXT_BYTES + 1],
                reply_to: None,
                attachments: vec![],
                authz_head: f.head.hash(),
            },
        );
        let r = f.submit(&conn, &over);
        let reason = err_reason(&r);
        assert!(reason.contains("MessagePostedE2ee.ciphertext"), "{reason}");
        assert!(reason.contains("cap"), "{reason}");
        assert_ingest_left_no_trace(&f, &conn, &over, before);

        // The boundary is exact: at the cap the event gets PAST ingest and is
        // refused by the FOLD instead (there is no such channel). If the cap were
        // off by one in the other direction this would still say "over the cap".
        let at_cap = f.sign(
            now_ts(),
            EP::MessagePostedE2ee {
                channel_id: E2EE_CHANNEL_ID_FLOOR + 1,
                generation: 0,
                epoch: 0,
                ciphertext: vec![9u8; MAX_E2EE_CIPHERTEXT_BYTES],
                reply_to: None,
                attachments: vec![],
                authz_head: f.head.hash(),
            },
        );
        let reason = err_reason(&f.submit(&conn, &at_cap));
        assert!(!reason.contains("over the"), "a legal maximum message must clear the cap: {reason}");
        assert_eq!(f.log_pos(), before, "the fold still refused it, so still no advance");

        // ORDERING, observed rather than asserted: the same oversized payload
        // signed by a device the log has NEVER authorized still comes back as the
        // cap error. The fold would have rejected that event on the device cert
        // long before it looked at the payload — so if caps ran after `apply`
        // (i.e. after the `LogState` clone, the allocation-heavy step a cap
        // breach must not be able to buy) the fold's message is what we would see.
        let stranger = Keypair::generate();
        let rogue = Event::next(
            &stranger,
            stranger.public_key(),
            f.g.server_id(),
            None,
            0,
            now_ts(),
            EP::MessagePostedE2ee {
                channel_id: E2EE_CHANNEL_ID_FLOOR + 1,
                generation: 0,
                epoch: 0,
                ciphertext: vec![9u8; MAX_E2EE_CIPHERTEXT_BYTES + 1],
                reply_to: None,
                attachments: vec![],
                authz_head: "h".into(),
            },
        );
        let reason = err_reason(&f.submit(&conn, &rogue));
        assert!(
            reason.contains("MessagePostedE2ee.ciphertext"),
            "caps must run before the fold, for an unauthenticated author too: {reason}"
        );
        // ...and the same event WITHIN the cap is the control: now the fold speaks.
        let rogue_ok = Event::next(
            &stranger,
            stranger.public_key(),
            f.g.server_id(),
            None,
            0,
            now_ts(),
            EP::MessagePostedE2ee {
                channel_id: E2EE_CHANNEL_ID_FLOOR + 1,
                generation: 0,
                epoch: 0,
                ciphertext: vec![9u8; 32],
                reply_to: None,
                attachments: vec![],
                authz_head: "h".into(),
            },
        );
        assert!(err_reason(&f.submit(&conn, &rogue_ok)).starts_with("event rejected:"));
        assert_eq!(f.log_pos(), before);
    }

    #[test]
    fn oversized_commit_welcome_and_key_package_are_refused() {
        use farder_crypto::event_log::{
            DeclaredAdd, DeclaredRemove, MAX_DECLARED_LEAVES_PER_COMMIT, MAX_KEY_PACKAGE_BYTES,
            MAX_MLS_MESSAGE_BYTES, MAX_MLS_WELCOME_BYTES, MAX_RESET_WELCOMES,
        };
        let f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let before = f.log_pos();
        let pk = f.owner.public_key();
        let ch = E2EE_CHANNEL_ID_FLOOR + 1;

        let big_commit = |mls: usize, adds: usize, removes: usize| EP::MlsCommit {
            channel_id: ch,
            generation: 0,
            epoch: 0,
            mls_message: vec![1u8; mls],
            adds: (0..adds)
                .map(|_| DeclaredAdd {
                    identity: pk.clone(),
                    device: "d".into(),
                    key_package: "k".into(),
                })
                .collect(),
            removes: (0..removes)
                .map(|_| DeclaredRemove { identity: pk.clone(), device: "d".into() })
                .collect(),
            prev_epoch_authenticator: [0u8; 32],
            post_epoch_authenticator: [0u8; 32],
            post_tree_hash: [0u8; 32],
            authz_head: "h".into(),
            store_instance_hash: [0u8; 32],
        };

        let cases: Vec<(&str, EP)> = vec![
            ("MlsCommit.mls_message", big_commit(MAX_MLS_MESSAGE_BYTES + 1, 0, 0)),
            ("MlsCommit.adds", big_commit(0, MAX_DECLARED_LEAVES_PER_COMMIT + 1, 0)),
            ("MlsCommit.removes", big_commit(0, 0, MAX_DECLARED_LEAVES_PER_COMMIT + 1)),
            (
                "MlsWelcome.welcome",
                EP::MlsWelcome {
                    channel_id: ch,
                    generation: 0,
                    commit: "c".into(),
                    for_member: pk.clone(),
                    for_device: "d".into(),
                    welcome: vec![2u8; MAX_MLS_WELCOME_BYTES + 1],
                },
            ),
            (
                "MlsKeyPackagePublished.key_package",
                EP::MlsKeyPackagePublished {
                    key_package: vec![3u8; MAX_KEY_PACKAGE_BYTES + 1],
                    store_instance_hash: [0u8; 32],
                    expires_at_log_pos: 1_000,
                },
            ),
            (
                "MlsGroupReset.welcomes",
                EP::MlsGroupReset {
                    channel_id: ch,
                    new_generation: 1,
                    welcomes: vec!["w".to_string(); MAX_RESET_WELCOMES + 1],
                    post_tree_hash: [0u8; 32],
                },
            ),
        ];

        for (label, payload) in cases {
            let e = f.sign(now_ts(), payload);
            let reason = err_reason(&f.submit(&conn, &e));
            assert!(reason.contains(label), "{label}: got {reason:?}");
            assert_ingest_left_no_trace(&f, &conn, &e, before);
        }
    }

    #[test]
    fn a_stale_epoch_commit_is_bounced_with_the_stale_epoch_code() {
        use farder_crypto::event_log::{DeclaredAdd, DeclaredRemove};
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let ch = E2EE_CHANNEL_ID_FLOOR + 7;
        let created = f.channel_created(ch, ChannelClass::E2ee);
        f.accept(&conn, &created);

        let before = f.log_pos();
        let authz_head = f.head.hash();
        let commit = |generation: u64, epoch: u64| EP::MlsCommit {
            channel_id: ch,
            generation,
            epoch,
            mls_message: vec![1, 2, 3],
            adds: Vec::<DeclaredAdd>::new(),
            removes: Vec::<DeclaredRemove>::new(),
            prev_epoch_authenticator: [0u8; 32],
            post_epoch_authenticator: [0u8; 32],
            post_tree_hash: [0u8; 32],
            authz_head: authz_head.clone(),
            store_instance_hash: [0u8; 32],
        };

        // A fresh E2ee channel's group sits at generation 0 / epoch 0.
        for (generation, epoch) in [(0u64, 7u64), (3, 0), (3, 7)] {
            let e = f.sign(now_ts(), commit(generation, epoch));
            let r = f.submit(&conn, &e);
            assert_eq!(
                err_reason(&r),
                "stale-epoch",
                "the bounce must be the exact machine-readable code the client's \
                 resync loop keys on, for gen {generation} / epoch {epoch}"
            );
            assert!(r.events.is_empty(), "a bounced commit broadcasts nothing");
            // Never stored: the fold's accept-as-no-op path is unreachable
            // through ingest, so a loser can never be replayed as accepted.
            assert_ingest_left_no_trace(&f, &conn, &e, before);
        }

        // Control: the CURRENT (generation, epoch) clears the pre-check and is
        // judged by the fold, which accepts it (the bootstrap commit of a fresh
        // generation, authored by the channel's creator). So this is a staleness
        // gate, not a blanket "commits are refused" — and it moves the group on,
        // which is what makes the NEXT epoch-0 commit stale.
        let current = f.sign(now_ts(), commit(0, 0));
        f.accept(&conn, &current);
        assert_eq!(
            state.log_state.lock().unwrap().as_ref().unwrap().mls_current_epoch(ch),
            Some((0, 1)),
            "the accepted commit advanced the group"
        );
        let now_stale = f.sign(now_ts(), commit(0, 0));
        assert_eq!(
            err_reason(&f.submit(&conn, &now_stale)),
            "stale-epoch",
            "the epoch that was current one event ago is now the stale one"
        );
    }

    #[test]
    fn a_stale_sealed_send_is_bounced_with_the_stale_epoch_code() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let ch = E2EE_CHANNEL_ID_FLOOR + 8;
        let created = f.channel_created(ch, ChannelClass::E2ee);
        f.accept(&conn, &created);

        let before = f.log_pos();
        let authz_head = f.head.hash();

        let posted = |generation: u64, epoch: u64| EP::MessagePostedE2ee {
            channel_id: ch,
            generation,
            epoch,
            ciphertext: vec![1, 2, 3],
            reply_to: None,
            attachments: vec![],
            authz_head: authz_head.clone(),
        };
        let edited = |generation: u64, epoch: u64| EP::MessageEditedE2ee {
            channel_id: ch,
            target: "0f".repeat(32),
            generation,
            epoch,
            ciphertext: vec![4, 5, 6],
            authz_head: authz_head.clone(),
        };

        // A fresh E2ee channel's group sits at generation 0 / epoch 0. Both
        // sealed payloads that cite a stale (generation, epoch) bounce with the
        // SAME bare code as a stale commit — the resync loop has one signal for
        // every payload that can lose an epoch race.
        for (label, payload) in [
            ("MessagePostedE2ee", posted(0, 7)),
            ("MessagePostedE2ee", posted(3, 0)),
            ("MessageEditedE2ee", edited(0, 7)),
        ] {
            let e = f.sign(now_ts(), payload);
            let r = f.submit(&conn, &e);
            assert_eq!(
                err_reason(&r),
                "stale-epoch",
                "{label}: the bounce must be the exact machine-readable code the client's \
                 resync loop keys on"
            );
            assert!(r.events.is_empty(), "a bounced sealed send broadcasts nothing");
            assert_ingest_left_no_trace(&f, &conn, &e, before);
        }

        // Control: the CURRENT (generation, epoch) clears the pre-check and is
        // judged by the FOLD instead, which refuses it for the real reason (no
        // confirmed leaf on a fresh channel) — NOT as "stale-epoch". So this is
        // a staleness gate, not a blanket "sealed sends are refused".
        let current = f.sign(now_ts(), posted(0, 0));
        let reason = err_reason(&f.submit(&conn, &current));
        assert_ne!(reason, "stale-epoch");
        assert!(reason.contains("event rejected:"), "the fold judged it: {reason}");
        assert_ingest_left_no_trace(&f, &conn, &current, before);
    }

    #[test]
    fn an_event_dated_far_in_the_future_is_refused_at_ingest() {
        let mut f = LogFixture::new();

        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let before = f.log_pos();

        let ch = E2EE_CHANNEL_ID_FLOOR + 11;
        let future = f.sign(
            now_ts() + MAX_EVENT_FUTURE_SKEW_SECS + 60,
            EP::ChannelCreated {
                channel_id: ch,
                name: "sealed".into(),
                kind: "text".into(),
                class: ChannelClass::E2ee,
                parent: None,
            },
        );
        let reason = err_reason(&f.submit(&conn, &future));
        assert!(reason.contains("ahead of server time"), "{reason}");
        assert_ingest_left_no_trace(&f, &conn, &future, before);

        // Inside the skew window the same event is accepted, so this bounds
        // clock drift rather than banning any timestamp in the future.
        let near = f.sign(
            now_ts() + MAX_EVENT_FUTURE_SKEW_SECS - 60,
            EP::ChannelCreated {
                channel_id: ch,
                name: "sealed".into(),
                kind: "text".into(),
                class: ChannelClass::E2ee,
                parent: None,
            },
        );
        f.accept(&conn, &near);
        assert_eq!(channel_row_class(&conn, ch).as_deref(), Some("e2ee"));
    }

    #[test]
    fn channel_created_materializes_the_channel_row_atomically_with_its_class() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();

        // --- E2ee ---
        let sealed = E2EE_CHANNEL_ID_FLOOR + 21;
        let e = f.channel_created(sealed, ChannelClass::E2ee);
        let r = f.accept(&conn, &e);
        assert_eq!(channel_row_class(&conn, sealed).as_deref(), Some("e2ee"));
        assert_eq!(f.class_in_log(sealed), Some(ChannelClass::E2ee));
        assert_eq!(
            crate::channel_class::resolve(&conn, sealed),
            ChannelWriteClass::E2ee,
            "the mirror and the log must agree the instant the event is accepted"
        );
        // A sealed channel is NOT announced over the v1 `ChannelInfo` event —
        // `ChannelInfo` has no class field, so a v1 client would get a
        // normal-looking channel with a working composer. It IS announced over
        // `ChannelCreatedV2`, which `may_receive` withholds from v1 clients.
        assert!(
            !r.events.iter().any(|b| matches!(b.event, ServerEvent::ChannelCreated { .. })),
            "an E2EE channel must not be announced over the v1 `ChannelInfo` event"
        );
        let v2_announced = r.events.iter().any(|b| match &b.event {
            ServerEvent::ChannelCreatedV2 { channel } => {
                channel.base.id == sealed && channel.class == ChannelClass::E2ee
            }
            _ => false,
        });
        assert!(v2_announced, "an E2EE channel is announced over ChannelCreatedV2");
        // The observation that matters: the choke point is now closed for it.
        assert!(
            messages::insert_message(&conn, sealed, &f.owner.public_key(), "host text", None)
                .is_err(),
            "materialization must actually gate the message choke point"
        );
        assert_eq!(message_count(&conn, sealed), 0);

        // --- Plaintext: same path, opposite class, and it IS announced ---
        let plain = E2EE_CHANNEL_ID_FLOOR + 22;
        let e = f.channel_created(plain, ChannelClass::Plaintext);
        let r = f.accept(&conn, &e);
        assert_eq!(channel_row_class(&conn, plain).as_deref(), Some("plaintext"));
        assert_eq!(f.class_in_log(plain), Some(ChannelClass::Plaintext));
        assert_eq!(crate::channel_class::resolve(&conn, plain), ChannelWriteClass::Plaintext);
        let announced = r.events.iter().any(|b| match &b.event {
            ServerEvent::ChannelCreated { channel } => channel.id == plain,
            _ => false,
        });
        assert!(announced, "a plaintext log channel is announced normally");
        messages::insert_message(&conn, plain, &f.owner.public_key(), "fine here", None).unwrap();
        assert_eq!(message_count(&conn, plain), 1);
    }

    #[test]
    fn channel_created_is_refused_for_a_channel_that_already_has_messages() {
        let f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let ch = E2EE_CHANNEL_ID_FLOOR + 31;

        // A channel the LOG never saw that already carries plaintext, then loses
        // its `channels` row (a delete, a restore, a hand-edited DB). The fold's
        // `plaintext_history_channels` cannot see it — this is the belt-and-braces
        // that stops a lock icon landing on messages the host already read.
        conn.execute(
            "INSERT INTO channels (id, name, channel_type, position) VALUES (?1, 'old', 'text', 0)",
            rusqlite::params![ch as i64],
        )
        .unwrap();
        messages::insert_message(&conn, ch, &f.owner.public_key(), "already read by the host", None)
            .unwrap();
        conn.execute("DELETE FROM channels WHERE id = ?1", rusqlite::params![ch as i64]).unwrap();

        let before = f.log_pos();
        let e = f.channel_created(ch, ChannelClass::E2ee);
        let reason = err_reason(&f.submit(&conn, &e));
        assert!(reason.contains("message history"), "{reason}");
        assert_ingest_left_no_trace(&f, &conn, &e, before);
        // The pre-existing plaintext is untouched and still plainly readable —
        // it was never retroactively relabelled as sealed.
        let content: String = conn
            .query_row(
                "SELECT content FROM messages WHERE channel_id = ?1",
                rusqlite::params![ch as i64],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(content, "already read by the host");
    }

    #[test]
    fn channel_created_is_refused_below_the_reserved_id_floor_or_on_a_collision() {
        let f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();

        // Below the floor: a client-chosen id must not be able to land on the
        // `channels` AUTOINCREMENT space and adopt a legacy channel.
        for id in [1u64, E2EE_CHANNEL_ID_FLOOR - 1] {
            let before = f.log_pos();
            let e = f.channel_created(id, ChannelClass::E2ee);
            let reason = err_reason(&f.submit(&conn, &e));
            assert!(reason.contains("reserved floor"), "id {id}: {reason}");
            assert_ingest_left_no_trace(&f, &conn, &e, before);
        }

        // Collision above the floor with a row the LOG does not know about (the
        // fold's own immutability rule cannot see legacy DB state).
        let ch = E2EE_CHANNEL_ID_FLOOR + 41;
        conn.execute(
            "INSERT INTO channels (id, name, channel_type, position) VALUES (?1, 'squatter', 'text', 0)",
            rusqlite::params![ch as i64],
        )
        .unwrap();
        let before = f.log_pos();
        let e = f.channel_created(ch, ChannelClass::E2ee);
        let reason = err_reason(&f.submit(&conn, &e));
        assert!(reason.contains("already exists"), "{reason}");
        assert!(!event_is_stored(&conn, &e));
        assert_eq!(f.log_pos(), before);
        assert_eq!(
            channel_row_class(&conn, ch).as_deref(),
            Some("plaintext"),
            "the squatting row keeps its own class; the refused event never touched it"
        );
    }

    #[test]
    fn channel_created_is_refused_for_an_unsupported_shape() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();

        // kind != "text": categories and voice channels are legacy DB state with
        // no log representation this rung.
        let before = f.log_pos();
        let ch = E2EE_CHANNEL_ID_FLOOR + 51;
        let e = f.sign(
            now_ts(),
            EP::ChannelCreated {
                channel_id: ch,
                name: "loud".into(),
                kind: "voice".into(),
                class: ChannelClass::E2ee,
                parent: None,
            },
        );
        let reason = err_reason(&f.submit(&conn, &e));
        assert!(reason.contains("unsupported ChannelCreated shape"), "{reason}");
        assert_ingest_left_no_trace(&f, &conn, &e, before);

        // parent: Some(_) — the FOLD accepts this (its class-inheritance rule is
        // live for a later rung), so the refusal is genuinely ingest's, and the
        // spec's row 12 "threads under a sealed parent are refused" holds.
        let parent = E2EE_CHANNEL_ID_FLOOR + 52;
        let created = f.channel_created(parent, ChannelClass::E2ee);
        f.accept(&conn, &created);
        let before = f.log_pos();
        let child = E2EE_CHANNEL_ID_FLOOR + 53;
        let e = f.sign(
            now_ts(),
            EP::ChannelCreated {
                channel_id: child,
                name: "thread".into(),
                kind: "text".into(),
                class: ChannelClass::E2ee,
                parent: Some(parent),
            },
        );
        // Prove the fold really did authorize it, so the refusal below is ingest's.
        let mut trial = state.log_state.lock().unwrap().as_ref().unwrap().clone();
        trial.apply(&e).expect("the fold authorizes an inheriting thread child");
        let reason = err_reason(&f.submit(&conn, &e));
        assert!(reason.contains("unsupported ChannelCreated shape"), "{reason}");
        assert_ingest_left_no_trace(&f, &conn, &e, before);
    }

    #[test]
    fn a_failed_ingest_transaction_leaves_no_channel_row_and_no_log_advance() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();

        // The hardest atomicity case: the fold ACCEPTS the event (so `store_event`
        // has already run inside the transaction) and ingest then refuses it. The
        // derived write and the in-memory fold advance must stand or fall together.
        let parent = E2EE_CHANNEL_ID_FLOOR + 61;
        let created = f.channel_created(parent, ChannelClass::E2ee);
        f.accept(&conn, &created);
        let before_pos = f.log_pos();
        let before_events: i64 =
            conn.query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0)).unwrap();
        let before_channels: i64 =
            conn.query_row("SELECT COUNT(*) FROM channels", [], |r| r.get(0)).unwrap();

        let child = E2EE_CHANNEL_ID_FLOOR + 62;
        let e = f.sign(
            now_ts(),
            EP::ChannelCreated {
                channel_id: child,
                name: "thread".into(),
                kind: "text".into(),
                class: ChannelClass::E2ee,
                parent: Some(parent),
            },
        );
        let mut trial = state.log_state.lock().unwrap().as_ref().unwrap().clone();
        trial.apply(&e).expect("the fold accepted it; only ingest refuses");

        let r = f.submit(&conn, &e);
        assert!(matches!(r.response, ServerResponse::Error { .. }));
        assert!(r.events.is_empty());
        assert_eq!(
            conn.query_row::<i64, _, _>("SELECT COUNT(*) FROM events", [], |r| r.get(0)).unwrap(),
            before_events,
            "store_event ran inside the transaction and must have rolled back"
        );
        assert_eq!(
            conn.query_row::<i64, _, _>("SELECT COUNT(*) FROM channels", [], |r| r.get(0)).unwrap(),
            before_channels
        );
        assert_eq!(f.log_pos(), before_pos, "the in-memory fold must not have advanced");
        assert_eq!(f.class_in_log(child), None);
        assert_eq!(crate::channel_class::resolve(&conn, child), ChannelWriteClass::Unresolvable);

        // And the server is still usable afterwards: the same chain slot accepts a
        // well-shaped event, so a rolled-back ingest wedges nothing.
        let ok = f.channel_created(E2EE_CHANNEL_ID_FLOOR + 63, ChannelClass::E2ee);
        f.accept(&conn, &ok);
        assert!(f.log_pos() > before_pos);
    }

    // -----------------------------------------------------------------------
    // Rung 2 — DERIVATION on the REAL `SubmitEvent` path (spec "Derivation" +
    // F2). The unit-level rules are pinned in `event_ingest`'s tests; these
    // three drive the shipped handler and assert the BYTES that were persisted
    // and the events that were broadcast, per CLAUDE.md's verify-by-observation
    // rule for security features.
    // -----------------------------------------------------------------------

    impl LogFixture {
        /// An E2EE channel whose MLS group has been bootstrapped by its creator
        /// (epoch-0 commit ⇒ the creator's own leaf is confirmed), which is the
        /// minimum state in which the fold authorizes sealed content at all.
        fn sealed_channel(&mut self, conn: &Connection, id: u64) -> u64 {
            let ch = self.channel_created(id, ChannelClass::E2ee);
            self.accept(conn, &ch);
            let boot = self.sign(
                now_ts(),
                EP::MlsCommit {
                    channel_id: id,
                    generation: 0,
                    epoch: 0,
                    mls_message: vec![0xC0],
                    adds: vec![],
                    removes: vec![],
                    prev_epoch_authenticator: [0u8; 32],
                    post_epoch_authenticator: [11u8; 32],
                    post_tree_hash: [21u8; 32],
                    authz_head: "a".repeat(64),
                    store_instance_hash: [3u8; 32],
                },
            );
            self.accept(conn, &boot);
            id
        }

        fn sealed_epoch(&self, channel_id: u64) -> u64 {
            self.state
                .log_state
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .mls_current_epoch(channel_id)
                .expect("the group exists")
                .1
        }

        fn sealed_post(
            &mut self,
            conn: &Connection,
            channel_id: u64,
            ciphertext: &[u8],
        ) -> (Event, HandleResult) {
            let epoch = self.sealed_epoch(channel_id);
            let e = self.sign(
                now_ts(),
                EP::MessagePostedE2ee {
                    channel_id,
                    generation: 0,
                    epoch,
                    ciphertext: ciphertext.to_vec(),
                    reply_to: None,
                    attachments: vec![],
                    authz_head: "a".repeat(64),
                },
            );
            let r = self.accept(conn, &e);
            (e, r)
        }
    }

    #[test]
    fn a_sealed_post_ingests_as_ciphertext_and_broadcasts_no_plaintext() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let ch = f.sealed_channel(&conn, E2EE_CHANNEL_ID_FLOOR + 71);

        // The payload carries a readable needle: every assertion below is on the
        // bytes that actually landed, not on which function got called.
        let needle = "SECRETNEEDLE";
        let ciphertext = format!("{needle} pretending to be a PrivateMessage").into_bytes();
        let (posted, accepted) = f.sealed_post(&conn, ch, &ciphertext);

        let (id, content, sealed, is_e2ee): (i64, String, Option<Vec<u8>>, i64) = conn
            .query_row(
                "SELECT id, content, sealed, is_e2ee FROM messages WHERE event_hash = ?1",
                rusqlite::params![posted.hash()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(content, "", "no plaintext column for a sealed row");
        assert_eq!(sealed.as_deref(), Some(ciphertext.as_slice()), "ciphertext stored verbatim");
        assert_eq!(is_e2ee, 1);

        // Not in the plaintext index, and not reachable through search.
        let indexed: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH ?1",
                rusqlite::params![needle],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(indexed, 0, "a sealed row must never enter messages_fts");
        assert!(
            messages::search_messages(&conn, needle, None, 50, &f.owner.public_key())
                .unwrap()
                .is_empty()
        );

        // Nothing plaintext goes out on the wire: `NewMessage` carries a
        // `String` body, so broadcasting a sealed post through it would ship
        // garbage (or worse) to every v1 client. The sealed post is announced
        // over `SealedMessage`, which `may_receive` withholds from v1 clients.
        assert!(matches!(accepted.response, ServerResponse::EventAccepted { .. }));
        assert!(
            accepted.events.iter().all(|b| !matches!(b.event, ServerEvent::NewMessage { .. })),
            "a sealed post must never broadcast `NewMessage`: {:?}",
            accepted.events
        );
        let sealed_events: Vec<&ServerEvent> = accepted
            .events
            .iter()
            .filter(|b| matches!(b.event, ServerEvent::SealedMessage { .. }))
            .map(|b| &b.event)
            .collect();
        assert_eq!(sealed_events.len(), 1, "a sealed post broadcasts one SealedMessage: {:?}", accepted.events);
        let broadcast = accepted.events.iter().find(|b| matches!(b.event, ServerEvent::SealedMessage { .. })).unwrap();
        match (&broadcast.target, &broadcast.event) {
            (EventTarget::Subscribers(c), ServerEvent::SealedMessage { channel_id, message }) => {
                assert_eq!(*c, ch);
                assert_eq!(*channel_id, ch);
                assert!(message.is_e2ee, "the announced message must be marked e2ee");
                assert_eq!(message.sealed.as_deref(), Some(ciphertext.as_slice()), "ciphertext rides the v2 event verbatim");
                assert_eq!(message.base.content, "", "no plaintext body on a sealed announcement");
            }
            other => panic!("expected a SealedMessage broadcast, got {other:?}"),
        }
        assert!(accepted.orphaned_file_ids.is_empty());
        let _ = id;
    }

    #[test]
    fn a_sealed_edit_broadcasts_sealed_message_edited() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let ch = f.sealed_channel(&conn, E2EE_CHANNEL_ID_FLOOR + 74);
        let (post, _) = f.sealed_post(&conn, ch, b"v1");
        let new_cipher = b"v2-ciphertext".to_vec();

        let edit = f.sign(
            now_ts(),
            EP::MessageEditedE2ee {
                channel_id: ch,
                target: post.hash(),
                generation: 0,
                epoch: f.sealed_epoch(ch),
                ciphertext: new_cipher.clone(),
                authz_head: "a".repeat(64),
            },
        );
        let r = f.accept(&conn, &edit);

        // The row was rewritten in place...
        let sealed: Option<Vec<u8>> = conn
            .query_row(
                "SELECT sealed FROM messages WHERE event_hash = ?1",
                rusqlite::params![post.hash()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(sealed.as_deref(), Some(new_cipher.as_slice()));
        // ...and subscribers are told through the v2-only whole-row event.
        let evt = r
            .events
            .iter()
            .find(|b| matches!(&b.event, ServerEvent::SealedMessageEdited { .. }))
            .expect("a sealed edit broadcasts SealedMessageEdited");
        match (&evt.target, &evt.event) {
            (EventTarget::Subscribers(c), ServerEvent::SealedMessageEdited { channel_id, message }) => {
                assert_eq!(*c, ch);
                assert_eq!(*channel_id, ch);
                assert!(message.is_e2ee, "the announced row must be marked e2ee");
                assert_eq!(message.sealed.as_deref(), Some(new_cipher.as_slice()), "the edited ciphertext rides the v2 event");
                assert_eq!(message.base.content, "", "no plaintext body on a sealed edit announcement");
            }
            other => panic!("expected a SealedMessageEdited broadcast, got {other:?}"),
        }
    }

    #[test]
    fn an_mls_commit_broadcasts_an_mls_control_event_to_subscribers() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let ch = E2EE_CHANNEL_ID_FLOOR + 75;
        let created = f.channel_created(ch, ChannelClass::E2ee);
        f.accept(&conn, &created);

        let boot = f.sign(
            now_ts(),
            EP::MlsCommit {
                channel_id: ch,
                generation: 0,
                epoch: 0,
                mls_message: vec![0xC0],
                adds: vec![],
                removes: vec![],
                prev_epoch_authenticator: [0u8; 32],
                post_epoch_authenticator: [11u8; 32],
                post_tree_hash: [21u8; 32],
                authz_head: "a".repeat(64),
                store_instance_hash: [3u8; 32],
            },
        );
        let r = f.accept(&conn, &boot);

        let ctl = r
            .events
            .iter()
            .find(|b| matches!(&b.event, ServerEvent::MlsControlEvent { .. }))
            .expect("a commit broadcasts MlsControlEvent");
        match (&ctl.target, &ctl.event) {
            (EventTarget::Subscribers(c), ServerEvent::MlsControlEvent { channel_id, event_hash, payload_type }) => {
                assert_eq!(*c, ch, "an epoch change is announced to the channel's subscribers");
                assert_eq!(*channel_id, Some(ch));
                assert_eq!(event_hash, &boot.hash(), "the event is a pointer, not a summary");
                assert_eq!(payload_type, "MlsCommit");
            }
            other => panic!("expected MlsControlEvent to Subscribers, got {other:?}"),
        }
    }

    #[test]
    fn an_mls_key_package_published_broadcasts_an_mls_control_event_to_all() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();

        // No channel: KeyPackages are server-scoped. A fresh LogFixture's owner
        // device is unpinned, so any store-instance hash passes.
        let kp = f.sign(
            now_ts(),
            EP::MlsKeyPackagePublished {
                key_package: vec![0xAB],
                store_instance_hash: [7u8; 32],
                expires_at_log_pos: f.log_pos() + 100,
            },
        );
        let r = f.accept(&conn, &kp);

        let ctl = r
            .events
            .iter()
            .find(|b| matches!(&b.event, ServerEvent::MlsControlEvent { .. }))
            .expect("a key package publication broadcasts MlsControlEvent");
        match (&ctl.target, &ctl.event) {
            (EventTarget::All, ServerEvent::MlsControlEvent { channel_id, event_hash, payload_type }) => {
                assert_eq!(*channel_id, None, "a KeyPackage publication has no channel to scope to");
                assert_eq!(event_hash, &kp.hash());
                assert_eq!(payload_type, "MlsKeyPackagePublished");
            }
            other => panic!("expected MlsControlEvent to All, got {other:?}"),
        }
    }

    #[test]
    fn a_device_revoked_broadcasts_an_mls_control_event_to_all() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();

        // Self-revoke: the owner kills its own (already-authorized) device.
        let revoked_device = farder_crypto::event_log::device_id(&f.dev.public_key());
        let revoke = f.sign(now_ts(), EP::DeviceRevoked { device: revoked_device });
        let r = f.accept(&conn, &revoke);

        let ctl = r
            .events
            .iter()
            .find(|b| matches!(&b.event, ServerEvent::MlsControlEvent { .. }))
            .expect("a device revocation broadcasts MlsControlEvent");
        match (&ctl.target, &ctl.event) {
            (EventTarget::All, ServerEvent::MlsControlEvent { channel_id, event_hash, payload_type }) => {
                assert_eq!(*channel_id, None, "revocation is server-scoped, not channel-scoped");
                assert_eq!(event_hash, &revoke.hash(), "the event is a pointer, not a summary");
                assert_eq!(payload_type, "DeviceRevoked");
            }
            other => panic!("expected MlsControlEvent to All, got {other:?}"),
        }
    }

    #[test]
    fn a_log_tombstone_deletes_the_derived_row_and_survives_a_restart() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let ch = f.sealed_channel(&conn, E2EE_CHANNEL_ID_FLOOR + 72);
        let (keep, _) = f.sealed_post(&conn, ch, b"survivor");
        let (doomed, _) = f.sealed_post(&conn, ch, b"doomed");
        let doomed_id: i64 = conn
            .query_row(
                "SELECT id FROM messages WHERE event_hash = ?1",
                rusqlite::params![doomed.hash()],
                |r| r.get(0),
            )
            .unwrap();

        let del = f.sign(
            now_ts(),
            EP::MessageDeleted {
                channel_id: ch,
                target: doomed.hash(),
                reason: farder_crypto::event_log::DeleteReason::Author,
            },
        );
        let r = f.accept(&conn, &del);

        // The row is gone...
        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE event_hash = ?1",
                rusqlite::params![doomed.hash()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0, "a tombstone hard-deletes the derived row");
        // ...clients are told through the SHIPPED event (id + channel only — no
        // content, so it is as content-blind in a sealed channel as anywhere)
        // AND, because the target is sealed, through `MessageTombstoned`, which a
        // v2 client uses to tell the durable log-delete apart from a legacy
        // `DeleteMessage`. Both carry the same id, so removal is idempotent.
        assert_eq!(r.events.len(), 2, "MessageDeleted + MessageTombstoned for a sealed tombstone");
        let deleted = r
            .events
            .iter()
            .find(|b| matches!(b.event, ServerEvent::MessageDeleted { .. }))
            .unwrap();
        match (&deleted.target, &deleted.event) {
            (EventTarget::Subscribers(c), ServerEvent::MessageDeleted { message_id, channel_id }) => {
                assert_eq!(*c, ch);
                assert_eq!(*channel_id, ch);
                assert_eq!(*message_id as i64, doomed_id);
            }
            other => panic!("expected a MessageDeleted broadcast, got {other:?}"),
        }
        let tombstone_evt = r
            .events
            .iter()
            .find(|b| matches!(b.event, ServerEvent::MessageTombstoned { .. }))
            .unwrap();
        match (&tombstone_evt.target, &tombstone_evt.event) {
            (EventTarget::Subscribers(c), ServerEvent::MessageTombstoned { message_id, channel_id }) => {
                assert_eq!(*c, ch);
                assert_eq!(*channel_id, ch);
                assert_eq!(*message_id as i64, doomed_id);
            }
            other => panic!("expected a MessageTombstoned broadcast, got {other:?}"),
        }

        // ...and THE F2 INVARIANT: the next startup's reconcile must not
        // resurrect it from the still-stored event.
        let ls = state.log_state.lock().unwrap();
        assert_eq!(
            crate::event_ingest::reconcile_messages(&conn, ls.as_ref()).unwrap(),
            0
        );
        drop(ls);
        let remaining: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT event_hash FROM messages WHERE channel_id = ?1")
                .unwrap();
            let rows = stmt.query_map(rusqlite::params![ch as i64], |r| r.get(0)).unwrap();
            rows.map(|r| r.unwrap()).collect()
        };
        assert_eq!(remaining, vec![keep.hash()], "only the survivor is left");
    }

    #[test]
    fn a_signed_message_deleted_with_the_plain_request_does_not_come_back_with_a_restart() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let ch = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();
        let mut ids = vec![];
        for text in ["stays", "goes"] {
            let e = f.sign(now_ts(), EP::MessagePosted { channel_id: ch, content: text.into(), reply_to: None, attachments: vec![] });
            let r = f.accept(&conn, &e);
            let ServerEvent::NewMessage { message } = &r.events[0].event else { panic!("{:?}", r.events) };
            ids.push(message.id);
        }
        let owner = f.owner.public_key();
        let r = handle_request(&conn, &owner, true, ServerRequest::DeleteMessage { message_id: ids[1] }, "", &state).unwrap();
        assert!(matches!(r.response, ServerResponse::Ok), "{:?}", r.response);
        let ls = state.log_state.lock().unwrap();
        assert_eq!(crate::event_ingest::reconcile_messages(&conn, ls.as_ref()).unwrap(), 0);
        assert_eq!(conn.query_row("SELECT group_concat(content) FROM messages", [], |r| r.get::<_, String>(0)).unwrap(), "stays");
    }

    #[test]
    fn a_signed_post_gets_its_thread_and_a_restart_does_not_bring_deleted_answers_back() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let forum = channels::create_channel(&conn, "help", ChannelType::Text, None, 0).unwrap();
        crate::forums::set(&conn, forum, true).unwrap();
        let say = |f: &LogFixture, channel_id: u64, text: &str| f.sign(now_ts(), EP::MessagePosted { channel_id, content: text.into(), reply_to: None, attachments: vec![] });
        let post = say(&f, forum, "How do I\nstart?");
        let r = f.accept(&conn, &post);
        let ServerEvent::NewMessage { message } = &r.events[0].event else { panic!("{:?}", r.events) };
        let thread = message.thread_id.expect("the event itself says where the answers are");
        let answer = say(&f, thread, "press the button");
        f.accept(&conn, &answer);
        let del = f.sign(now_ts(), EP::MessageDeleted { channel_id: forum, target: post.hash(), reason: farder_crypto::event_log::DeleteReason::Author });
        f.accept(&conn, &del);
        let left = || conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(left(), 0);
        let ls = state.log_state.lock().unwrap();
        assert_eq!(crate::event_ingest::reconcile_messages(&conn, ls.as_ref()).unwrap(), 0);
        assert_eq!(left(), 0);
    }

    #[test]
    fn a_sealed_edit_or_tombstone_with_an_unknown_target_leaves_no_trace() {
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let ch = f.sealed_channel(&conn, E2EE_CHANNEL_ID_FLOOR + 73);
        let (post, _) = f.sealed_post(&conn, ch, b"v1");

        // Both refusals are INGEST's: the fold has no per-message index, so it
        // authorizes an edit/delete citing a target that does not exist. That
        // refusal is what bounds the fold's tombstone set.
        let before = f.log_pos();
        let ghost_edit = f.sign(
            now_ts(),
            EP::MessageEditedE2ee {
                channel_id: ch,
                target: "f".repeat(64),
                generation: 0,
                epoch: f.sealed_epoch(ch),
                ciphertext: b"nowhere".to_vec(),
                authz_head: "a".repeat(64),
            },
        );
        let mut trial = state.log_state.lock().unwrap().as_ref().unwrap().clone();
        trial.apply(&ghost_edit).expect("the FOLD accepts it; only ingest refuses");
        let reason = err_reason(&f.submit(&conn, &ghost_edit));
        assert!(reason.contains("has not derived"), "{reason}");
        assert_ingest_left_no_trace(&f, &conn, &ghost_edit, before);

        let ghost_del = f.sign(
            now_ts(),
            EP::MessageDeleted {
                channel_id: ch,
                target: "e".repeat(64),
                reason: farder_crypto::event_log::DeleteReason::Moderation,
            },
        );
        let mut trial = state.log_state.lock().unwrap().as_ref().unwrap().clone();
        trial.apply(&ghost_del).expect("the FOLD accepts it; only ingest refuses");
        let reason = err_reason(&f.submit(&conn, &ghost_del));
        assert!(reason.contains("has not derived"), "{reason}");
        assert_ingest_left_no_trace(&f, &conn, &ghost_del, before);

        // The real message is untouched by either attempt, byte for byte.
        let sealed: Option<Vec<u8>> = conn
            .query_row(
                "SELECT sealed FROM messages WHERE event_hash = ?1",
                rusqlite::params![post.hash()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sealed.as_deref(), Some(&b"v1"[..]));
        assert!(
            !state.log_state.lock().unwrap().as_ref().unwrap().is_tombstoned(&"e".repeat(64))
        );
    }

    // -----------------------------------------------------------------------
    // Recovery owner: the server's side (waiting period, who the owner is)
    // -----------------------------------------------------------------------

    #[test]
    fn a_recovery_takeover_is_refused_early_then_accepted_after_the_wait_and_moves_the_owner() {
        use crate::event_ingest;
        use farder_crypto::event_log::{DeviceCert, Event, EventPayload as EP, Genesis};
        use farder_crypto::event_log_state::LogState;

        let mut st = ServerState::new_for_test().unwrap();
        st.recovery_wait_secs = 3600;
        let state = Arc::new(st);
        let conn = state.db.lock().unwrap();
        let everyone = members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
        let (owner, owner_dev) = (Keypair::generate(), Keypair::generate());
        let (rec, rec_dev) = (Keypair::generate(), Keypair::generate());
        let (newo, newo_dev) = (Keypair::generate(), Keypair::generate());
        for (kp, name) in [(&owner, "Owner"), (&newo, "NewOwner")] {
            members::register_member(&conn, &kp.public_key(), name).unwrap();
            members::assign_role(&conn, &kp.public_key(), everyone).unwrap();
        }
        let g = Genesis { version: 1, name: "t".into(), owner: owner.public_key(), created_at: 1, nonce: [0u8; 16] };
        event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));
        let sid = g.server_id();

        // One person's chain of events, submitted through the real request handler.
        struct Chain { dev: Keypair, id: Keypair, last: Option<Event>, n: u64 }
        impl Chain {
            fn new(id: &Keypair, dev: &Keypair) -> Self { Chain { dev: Keypair::from_signing_key_bytes(&dev.signing_key_bytes()), id: Keypair::from_signing_key_bytes(&id.signing_key_bytes()), last: None, n: 0 } }
            fn submit(&mut self, conn: &Connection, state: &Arc<ServerState>, sid: &str, is_owner: bool, p: EP) -> std::result::Result<HandleResult, String> {
                self.n += 1;
                let ev = Event::next(&self.dev, self.id.public_key(), sid.to_string(), self.last.as_ref(), self.n, 10 + self.n, p);
                let r = handle_request(conn, &self.id.public_key(), is_owner, ServerRequest::SubmitEvent { event: ev.clone() }, "", state).unwrap();
                match &r.response {
                    ServerResponse::Error { reason } => Err(reason.clone()),
                    _ => { self.last = Some(ev); Ok(r) }
                }
            }
        }
        let (mut o, mut r, mut n) = (Chain::new(&owner, &owner_dev), Chain::new(&rec, &rec_dev), Chain::new(&newo, &newo_dev));
        for (c, id, dev) in [(&mut o, &owner, &owner_dev), (&mut r, &rec, &rec_dev), (&mut n, &newo, &newo_dev)] {
            c.submit(&conn, &state, &sid, false, EP::DeviceAuthorized { cert: DeviceCert::create(id, &dev.public_key(), 1) }).unwrap();
        }
        // The new account joins by an ordinary invite, then the owner names the recovery key.
        let inv = o.submit(&conn, &state, &sid, true, EP::InviteCreated { code_hash: "h".into(), max_uses: 5, expires_at: u64::MAX, requires_approval: false }).unwrap();
        let _ = inv;
        let invite_hash = o.last.as_ref().unwrap().hash();
        n.submit(&conn, &state, &sid, false, EP::MemberJoined { member: newo.public_key(), invite: invite_hash }).unwrap();
        let status = |conn: &Connection| match handle_request(conn, &newo.public_key(), false, ServerRequest::GetRecoveryStatus, "", &state).unwrap().response {
            ServerResponse::RecoveryStatus { key_set, recovery_key, wait_secs, pending } => (key_set, recovery_key, wait_secs, pending),
            other => panic!("unexpected answer: {other:?}"),
        };
        let (set0, ..) = status(&conn);
        assert!(!set0, "no recovery key yet");
        o.submit(&conn, &state, &sid, true, EP::RecoveryKeySet { recovery: rec.public_key() }).unwrap();
        let (set1, key1, wait1, pending1) = status(&conn);
        assert!(set1 && key1 == Some(rec.public_key()) && wait1 == 3600 && pending1.is_none());

        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        assert!(rt.block_on(state.is_current_owner(&owner.public_key())));

        // The claim is accepted and announced; finishing it NOW is refused by the waiting period.
        let claim = r.submit(&conn, &state, &sid, false, EP::RecoveryClaim { new_owner: newo.public_key() }).unwrap();
        assert!(claim.events.iter().any(|b| matches!(&b.event, ServerEvent::MembershipChanged { .. })), "everyone is told");
        let claim_hash = r.last.as_ref().unwrap().hash();
        // Every member can see the takeover and when it can finish: the countdown.
        let (_, _, _, pend) = status(&conn);
        let pend = pend.expect("the takeover is visible");
        assert_eq!(pend.claim, claim_hash);
        assert_eq!(pend.new_owner, newo.public_key());
        assert_eq!(pend.ready_at, pend.accepted_at + 3600);
        let early = r.submit(&conn, &state, &sid, false, EP::RecoveryFinalize { claim: claim_hash.clone() }).err().expect("an early finish must be refused");
        assert!(early.contains("waiting period"), "{early}");
        assert!(rt.block_on(state.is_current_owner(&owner.public_key())), "nothing changed");

        // Backdating the event's own timestamp does not help (the server uses its own clock):
        // simulate the passage of time by ageing the STORED acceptance time of the claim.
        conn.execute("UPDATE events SET created_at = created_at - 4000 WHERE event_hash = ?1", rusqlite::params![claim_hash]).unwrap();
        r.submit(&conn, &state, &sid, false, EP::RecoveryFinalize { claim: claim_hash }).unwrap();

        // The server now treats the new account as the owner, and the old one as an ordinary member,
        // from the very next request (no reconnect needed), and the answer survives a rebuild
        // from the stored history.
        assert!(rt.block_on(state.is_current_owner(&newo.public_key())));
        assert!(!rt.block_on(state.is_current_owner(&owner.public_key())));
        let (set2, _, _, pend2) = status(&conn);
        assert!(!set2 && pend2.is_none(), "the recovery key is spent and nothing is pending");
        let rebuilt = event_ingest::build_log_state(&conn).unwrap().expect("history rebuilds");
        assert_eq!(rebuilt.owner(), &newo.public_key());
        // Every recovery step was written to the permanent audit log.
        let actions: Vec<String> = conn.prepare("SELECT action FROM audit_events WHERE action LIKE 'recovery_%' ORDER BY id").unwrap()
            .query_map([], |row| row.get(0)).unwrap().flatten().collect();
        assert_eq!(actions, vec!["recovery_key_set", "recovery_claim", "recovery_finalize"]);
    }

    // -----------------------------------------------------------------------
    // Guest links (docs/web-guest-join-design.md, step 1)
    // -----------------------------------------------------------------------

    fn guest_join(conn: &Connection, code: &str) -> (Keypair, Result<Result<bool, String>>) {
        let kp = Keypair::generate();
        let r = crate::auth::authenticate_new_member(conn, &kp.public_key(), "Guest", Some(code), None, None);
        (kp, r)
    }

    #[test]
    fn guest_links_are_off_until_the_owner_turns_them_on_and_only_the_owner_can() {
        let (conn, owner) = setup();
        let st = fake_state();
        let make = |c: &Connection| handle_request(c, &owner, true, ServerRequest::CreateGuestInvite { max_uses: None, expires_in_secs: None }, "", &st).unwrap().response;
        assert!(matches!(make(&conn), ServerResponse::Error { .. }), "off by default");
        let other = Keypair::generate().public_key();
        members::register_member(&conn, &other, "Friend").unwrap();
        let r = handle_request(&conn, &other, false, ServerRequest::SetGuestLinks { enabled: true }, "", &st).unwrap().response;
        assert!(matches!(r, ServerResponse::Error { .. }), "a non-owner cannot turn them on");
        let r = handle_request(&conn, &owner, true, ServerRequest::SetGuestLinks { enabled: true }, "", &st).unwrap().response;
        assert!(matches!(r, ServerResponse::GuestLinks { enabled: true }));
        match make(&conn) {
            ServerResponse::InviteCreated { code } => {
                let info = invites::validate_invite(&conn, &code).unwrap().unwrap();
                assert!(info.guest);
                let left = info.expires_at.unwrap() - db::now();
                assert!(left <= invites::GUEST_DEFAULT_SECS && left > invites::GUEST_DEFAULT_SECS - 10, "defaults to a day");
            }
            other => panic!("expected an invite, got {other:?}"),
        }
        // An absurdly long request is clamped to a week.
        let r = handle_request(&conn, &owner, true, ServerRequest::CreateGuestInvite { max_uses: Some(3), expires_in_secs: Some(10_000_000_000) }, "", &st).unwrap().response;
        let ServerResponse::InviteCreated { code } = r else { panic!("no invite") };
        assert!(invites::validate_invite(&conn, &code).unwrap().unwrap().expires_at.unwrap() <= db::now() + invites::GUEST_MAX_SECS);
    }

    #[test]
    fn a_guest_joins_with_the_link_is_limited_and_expires_but_a_normal_invite_makes_a_normal_member() {
        let (conn, owner) = setup();
        let st = fake_state();
        let code = invites::create_guest_invite(&conn, &owner, None, Some(3600)).unwrap();
        // Links turned off: the join is refused, and the use is not consumed as a member.
        let (_, r) = guest_join(&conn, &code);
        assert!(r.unwrap().unwrap_err().contains("turned off"));
        crate::db::set_setting(&conn, "guest_links", "1").unwrap();
        let (g, r) = guest_join(&conn, &code);
        assert!(r.unwrap().is_ok());
        let gpk = g.public_key();
        let end = members::guest_expiry(&conn, &gpk).expect("marked as a guest");
        assert!(end > db::now() && end <= db::now() + 3600);
        // Whatever roles a guest is given, they never hold more than read and send.
        let admin = members::create_role(&conn, "Admin", permissions::ALL_PERMISSIONS, None, 5, false, false).unwrap();
        members::assign_role(&conn, &gpk, admin).unwrap();
        let perms = resolve_member_server_perms(&conn, &gpk, false).unwrap();
        assert_eq!(perms & !permissions::GUEST_ALLOWED, 0, "a guest holds nothing beyond read and send: {perms:b}");
        assert!(permissions::has(perms, permissions::SEND_MESSAGES));
        let r = handle_request(&conn, &gpk, false, ServerRequest::CreateInvite { max_uses: None, expires_in_secs: None, target_channel: None }, "", &st).unwrap().response;
        assert!(matches!(r, ServerResponse::Error { .. }), "a guest cannot make invites");
        let r = handle_request(&conn, &gpk, false, ServerRequest::CreateGuestInvite { max_uses: None, expires_in_secs: None }, "", &st).unwrap().response;
        assert!(matches!(r, ServerResponse::Error { .. }), "a guest cannot make guest links either");
        // A normal invite makes a normal member (no expiry, no cap).
        let normal = invites::create_invite(&conn, &owner, None, None, None).unwrap();
        let (n, r) = guest_join(&conn, &normal);
        assert!(r.unwrap().is_ok());
        assert!(members::guest_expiry(&conn, &n.public_key()).is_none());
        assert!(permissions::has(resolve_member_server_perms(&conn, &n.public_key(), false).unwrap(), permissions::CREATE_INVITES));
        // The guest's session ends with the link.
        assert!(crate::auth::authenticate_existing_member(&conn, &gpk).unwrap().is_ok());
        members::set_guest_expiry(&conn, &gpk, db::now() - 1).unwrap();
        assert!(crate::auth::authenticate_existing_member(&conn, &gpk).unwrap().unwrap_err().contains("expired"));
        // ...including on a connection that is already open.
        let r = handle_request(&conn, &gpk, false, ServerRequest::GetGuestLinks, "", &st).unwrap().response;
        assert!(matches!(r, ServerResponse::Error { ref reason } if reason.contains("expired")), "{r:?}");
    }


    #[test]
    fn a_guest_can_join_and_post_through_the_signed_history_but_nothing_else() {
        use farder_crypto::event_log::{DeviceCert, Event, EventPayload as EP, Genesis};
        use farder_crypto::event_log_state::LogState;
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();
        let everyone = members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
        let (owner, guest, gdev) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
        members::register_member(&conn, &owner.public_key(), "Owner").unwrap();
        members::register_member(&conn, &guest.public_key(), "Guest").unwrap();
        members::assign_role(&conn, &guest.public_key(), everyone).unwrap();
        members::set_guest_expiry(&conn, &guest.public_key(), db::now() + 600).unwrap();
        let g = Genesis { version: 1, name: "t".into(), owner: owner.public_key(), created_at: 1, nonce: [0u8; 16] };
        crate::event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));
        let sid = g.server_id();
        let submit = |prev: Option<&Event>, n: u64, p: EP| {
            let ev = Event::next(&gdev, guest.public_key(), sid.clone(), prev, n, 10 + n, p);
            let r = handle_request(&conn, &guest.public_key(), false, ServerRequest::SubmitEvent { event: ev.clone() }, "", &state).unwrap();
            (ev, r.response)
        };
        // Joining machinery is NOT refused by the guest guard.
        let (da, r) = submit(None, 1, EP::DeviceAuthorized { cert: DeviceCert::create(&guest, &gdev.public_key(), 1) });
        assert!(!matches!(&r, ServerResponse::Error { reason } if reason.contains("guests can only")), "{r:?}");
        // Anything else is, whatever the fold would have said: a normal invite, a ban, a grant.
        for p in [
            EP::InviteCreated { code_hash: "x".into(), max_uses: 1, expires_at: db::now() + 60, requires_approval: false },
            EP::MemberBanned { member: owner.public_key() },
        ] {
            let (_, r) = submit(Some(&da), 2, p);
            assert!(matches!(&r, ServerResponse::Error { reason } if reason.contains("guests can only join and post")), "{r:?}");
        }
    }

    #[test]
    fn a_ban_in_the_signed_history_deletes_the_members_account_backup() {
        use farder_crypto::event_log::{DeviceCert, Event, EventPayload as EP, Genesis};
        use farder_crypto::event_log_state::LogState;
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();
        let (owner, dev, bob) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
        for (k, n) in [(&owner, "Owner"), (&bob, "Bob")] { members::register_member(&conn, &k.public_key(), n).unwrap(); }
        let g = Genesis { version: 1, name: "t".into(), owner: owner.public_key(), created_at: 1, nonce: [0u8; 16] };
        crate::event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));
        for k in [&owner, &bob] {
            conn.execute("INSERT INTO account_backups (member, recovery_id, secret, blob, last_step, created_at) VALUES (?1,?2,x'00',x'00',1,1)",
                rusqlite::params![k.public_key().as_bytes().as_slice(), k.public_key().to_string()]).unwrap();
        }
        members::set_replica(&conn, &bob.public_key(), true).unwrap();
        let mut prev: Option<Event> = None;
        for (n, p) in [EP::DeviceAuthorized { cert: DeviceCert::create(&owner, &dev.public_key(), 1) }, EP::MemberBanned { member: bob.public_key() }].into_iter().enumerate() {
            let ev = Event::next(&dev, owner.public_key(), g.server_id(), prev.as_ref(), n as u64 + 1, 10 + n as u64, p);
            let r = handle_request(&conn, &owner.public_key(), true, ServerRequest::SubmitEvent { event: ev.clone() }, "", &state).unwrap();
            assert!(!matches!(r.response, ServerResponse::Error { .. }), "{:?}", r.response);
            prev = Some(ev);
        }
        assert!(crate::account_backup::status(&conn, &bob.public_key()).unwrap().is_none());
        assert!(!members::is_replica(&conn, &bob.public_key()), "nor may he keep a copy any more");
        assert!(crate::account_backup::status(&conn, &owner.public_key()).unwrap().is_some());
    }

    #[test]
    fn a_part_of_a_power_is_enough_the_whole_has_its_parts_and_nobody_gives_more_than_they_have() {
        use permissions as p;
        let (conn, owner) = setup();
        let st = fake_state();
        let room = channels::create_channel(&conn, "room", ChannelType::Text, None, 0).unwrap();
        let ask = |who: &PublicKey, r: ServerRequest| !matches!(handle_request(&conn, who, who == &owner, r, "", &st).unwrap().response, ServerResponse::Error { .. });
        let with = |bits: u64, at: u32| {
            let k = Keypair::generate().public_key();
            members::register_member(&conn, &k, "x").unwrap();
            let r = members::create_role(&conn, "r", bits | p::VIEW_CHANNEL | p::READ_MESSAGES, None, at, false, false).unwrap();
            members::assign_role(&conn, &k, r).unwrap();
            (k, r)
        };
        let post = || messages::insert_message_with_ts(&conn, room, &owner, "x", None, 1).unwrap();
        // Create, edit, delete, pin, delete a message, set who may what there: who may which?
        let may = |who: &PublicKey| {
            let spare = channels::create_channel(&conn, "spare", ChannelType::Text, None, 0).unwrap();
            let edit = ServerRequest::UpdateChannel { channel_id: room, name: Some("room".into()), topic: None, nsfw: None, slow_mode_secs: None, retention_secs: None, category_id: None, position: None };
            [ask(who, ServerRequest::CreateChannel { name: "new".into(), channel_type: ChannelType::Text, category_id: None, position: None }), ask(who, edit),
             ask(who, ServerRequest::DeleteChannel { channel_id: spare }) && ask(who, ServerRequest::RestoreChannel { channel_id: spare }), ask(who, ServerRequest::PinMessage { message_id: post() }),
             ask(who, ServerRequest::DeleteMessage { message_id: post() }), ask(who, ServerRequest::GetChannelOverrides { channel_id: room })]
        };
        let (t, f) = (true, false);
        for (bits, expected) in [(0, [f; 6]), (p::CREATE_CHANNELS, [t, f, f, f, f, f]), (p::EDIT_CHANNELS, [f, t, f, f, f, f]), (p::DELETE_CHANNELS, [f, f, t, f, f, f]), (p::PIN_MESSAGES, [f, f, f, t, f, f]),
            (p::MANAGE_CHANNEL, [t, t, t, f, f, t]), (p::MANAGE_MESSAGES, [f, f, f, t, t, f]), (p::ADMIN, [t; 6])] {
            assert_eq!(may(&with(bits, 1).0), expected, "{bits:#x}");
        }

        let (boss, _) = with(p::MANAGE_ROLES | p::PIN_MESSAGES, 9);
        let (_, low) = with(p::KICK_MEMBERS, 2);
        let set = |bits: u64| ServerRequest::UpdateRole { role_id: low, name: None, permissions: Some(bits), color: None, position: None, hoist: None };
        let make = |bits: u64| ServerRequest::CreateRole { name: "n".into(), permissions: bits, color: None, position: Some(1), hoist: None };
        for bits in [p::ADMIN, p::MANAGE_SERVER, p::MANAGE_MESSAGES] { assert!(!ask(&boss, set(bits)) && !ask(&boss, make(bits)), "{bits:#x}"); }
        assert!(!ask(&boss, ServerRequest::CopyRole { role_id: low }), "a copy is a new role with that power");
        assert!(ask(&boss, set(p::KICK_MEMBERS | p::PIN_MESSAGES)), "what it has may stay");
        assert!(ask(&boss, set(p::PIN_MESSAGES)) && ask(&boss, make(p::PIN_MESSAGES)) && ask(&owner, set(p::ADMIN)));
    }

    #[test]
    fn the_bulk_damage_brake_stops_a_sixth_destructive_change_and_says_so_in_the_audit_log() {
        let (conn, owner) = setup();
        let st = fake_state();
        let ids: Vec<u64> = (0..8).map(|i| channels::create_channel(&conn, &format!("c{i}"), ChannelType::Text, None, i).unwrap()).collect();
        let del = |id: u64| handle_request(&conn, &owner, true, ServerRequest::DeleteChannel { channel_id: id }, "", &st).unwrap();
        // A refused request costs nothing: someone with no power over channels is refused again and
        // again, and their budget is still whole.
        let bob = add_member(&conn, "Bob");
        for id in &ids[6..] {
            let r = handle_request(&conn, &bob, false, ServerRequest::DeleteChannel { channel_id: *id }, "", &st).unwrap();
            assert!(matches!(r.response, ServerResponse::Error { .. }));
        }
        assert!(st.brake.check(bob.as_bytes(), crate::db::now()).is_ok());
        for id in &ids[..5] {
            assert!(!matches!(del(*id).response, ServerResponse::Error { .. }), "the first five are allowed");
        }
        let r = del(ids[5]);
        assert!(matches!(&r.response, ServerResponse::Error { reason } if reason.contains("slow down")), "{:?}", r.response);
        assert!(!r.events.is_empty(), "managers are told through the audit log");
        assert!(channels::get_channel(&conn, ids[5]).unwrap().is_some(), "the sixth channel is still there");
        let actions: Vec<String> = audit::list(&conn, None, 50).unwrap().into_iter().map(|e| e.action).collect();
        assert!(actions.iter().any(|a| a == "destructive_brake"), "{actions:?}");
        // Ordinary, non-destructive work is untouched.
        let r = handle_request(&conn, &owner, true, ServerRequest::CreateChannel { name: "after".into(), channel_type: ChannelType::Text, category_id: None, position: None }, "", &st).unwrap();
        assert!(!matches!(r.response, ServerResponse::Error { .. }));
        // Turned off by the host (budget 0): no limit.
        let mut off = ServerState::new_for_test().unwrap();
        off.brake = crate::brake::Brake::new(0, 600);
        let off = Arc::new(off);
        for id in &ids[5..] {
            let r = handle_request(&conn, &owner, true, ServerRequest::DeleteChannel { channel_id: *id }, "", &off).unwrap();
            assert!(!matches!(r.response, ServerResponse::Error { .. }));
        }
    }

    #[test]
    fn deleting_a_missing_channel_is_refused() {
        let (conn, owner) = setup();
        let st = fake_state();
        let r = handle_request(&conn, &owner, true, ServerRequest::DeleteChannel { channel_id: 987_654 }, "", &st).unwrap();
        assert!(matches!(&r.response, ServerResponse::Error { reason } if reason.contains("no longer exists")), "{:?}", r.response);
    }

    #[test]
    fn refused_deletes_of_missing_channels_do_not_use_brake_budget() {
        let (conn, owner) = setup();
        let st = fake_state();
        for i in 0..5u64 {
            let r = handle_request(&conn, &owner, true, ServerRequest::DeleteChannel { channel_id: 900_000 + i }, "", &st).unwrap();
            assert!(matches!(r.response, ServerResponse::Error { .. }));
        }
        let ids: Vec<u64> = (0..6).map(|i| channels::create_channel(&conn, &format!("c{i}"), ChannelType::Text, None, i).unwrap()).collect();
        for id in &ids[..5] {
            let r = handle_request(&conn, &owner, true, ServerRequest::DeleteChannel { channel_id: *id }, "", &st).unwrap();
            assert!(!matches!(r.response, ServerResponse::Error { .. }), "{:?}", r.response);
        }
        let r = handle_request(&conn, &owner, true, ServerRequest::DeleteChannel { channel_id: ids[5] }, "", &st).unwrap();
        assert!(matches!(&r.response, ServerResponse::Error { reason } if reason.contains("slow down")), "{:?}", r.response);
    }

    #[test]
    fn after_a_host_reset_old_members_are_told_to_rejoin_not_just_that_they_are_not_members() {
        use farder_crypto::event_log::Genesis;
        use farder_crypto::event_log_state::LogState;
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();
        let everyone = members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
        let (owner, old) = (Keypair::generate(), Keypair::generate());
        for (k, n) in [(&owner, "Owner"), (&old, "Old")] {
            members::register_member(&conn, &k.public_key(), n).unwrap();
            members::assign_role(&conn, &k.public_key(), everyone).unwrap();
        }
        let g = Genesis { version: 1, name: "t".into(), owner: owner.public_key(), created_at: 1, nonce: [0u8; 16] };
        crate::event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));
        let ask = || handle_request(&conn, &old.public_key(), false, ServerRequest::GetMembers, "", &state).unwrap().response;
        // No reset yet: the plain answer.
        assert!(matches!(ask(), ServerResponse::Error { reason } if reason == "not a member of this server"));
        crate::db::set_setting(&conn, "owner_reset_at", "123").unwrap();
        assert!(matches!(ask(), ServerResponse::Error { reason } if reason == RESET_BY_HOST));
        // A stranger who was never a member still gets the plain answer, even after a reset.
        let stranger = Keypair::generate().public_key();
        let r = handle_request(&conn, &stranger, false, ServerRequest::GetMembers, "", &state).unwrap().response;
        assert!(matches!(r, ServerResponse::Error { reason } if reason == "not a member of this server"));
    }

    #[test]
    fn the_owner_can_page_through_the_whole_signed_history_and_nobody_else_can() {
        use farder_crypto::event_log::{DeviceCert, Event, EventPayload as EP, Genesis};
        use farder_crypto::event_log_state::LogState;
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();
        let everyone = members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
        let (owner, dev) = (Keypair::generate(), Keypair::generate());
        members::register_member(&conn, &owner.public_key(), "Owner").unwrap();
        members::assign_role(&conn, &owner.public_key(), everyone).unwrap();
        let friend = add_member(&conn, "Friend");
        let g = Genesis { version: 1, name: "t".into(), owner: owner.public_key(), created_at: 1, nonce: [0u8; 16] };
        crate::event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));
        let sid = g.server_id();
        // An owner chain of 7 events: a device, then six invites.
        let mut last: Option<Event> = None;
        for n in 0..7u64 {
            let p = if n == 0 { EP::DeviceAuthorized { cert: DeviceCert::create(&owner, &dev.public_key(), 1) } }
                    else { EP::InviteCreated { code_hash: format!("h{n}"), max_uses: 1, expires_at: db::now() + 600, requires_approval: false } };
            let ev = Event::next(&dev, owner.public_key(), sid.clone(), last.as_ref(), n, 10 + n, p);
            let r = handle_request(&conn, &owner.public_key(), true, ServerRequest::SubmitEvent { event: ev.clone() }, "", &state).unwrap();
            assert!(!matches!(r.response, ServerResponse::Error { .. }), "{:?}", r.response);
            last = Some(ev);
        }
        // Page through it, 3 at a time: 3 + 3 + 1, done only at the end.
        let (mut after, mut got, mut pages) = (0u64, Vec::new(), 0);
        loop {
            let r = handle_request(&conn, &owner.public_key(), true, ServerRequest::FetchLog { after, limit: 3 }, "", &state).unwrap().response;
            let ServerResponse::LogPage { genesis, events, done } = r else { panic!("{r:?}") };
            assert_eq!(genesis.server_id(), sid, "the copy can check the server's id");
            pages += 1;
            assert!(events.len() <= 3);
            for e in &events { assert!(e.accept_seq > after); }
            after = events.last().map(|e| e.accept_seq).unwrap_or(after);
            got.extend(events);
            if done { break; }
            assert!(pages < 10, "paging must end");
        }
        assert_eq!((got.len(), pages), (7, 3));
        // Same order they were accepted, and every one still verifies against its own device.
        for (i, e) in got.iter().enumerate() { assert_eq!(e.event.core.seq, i as u64); }
        // Nobody but the owner: a friend, and (the same rule) a guest.
        let r = handle_request(&conn, &friend, false, ServerRequest::FetchLog { after: 0, limit: 10 }, "", &state).unwrap().response;
        assert!(matches!(&r, ServerResponse::Error { .. }), "{r:?}");   // not even a log member here, so the membership gate answers first
    }

    #[test]
    fn fetching_the_log_is_the_owners_alone_even_for_someone_the_membership_gate_lets_through() {
        // No signed history here, so the membership gate does not answer first: the owner-only rule does.
        let (conn, _owner) = setup();
        let st = fake_state();
        let friend = add_member(&conn, "Friend");
        let r = handle_request(&conn, &friend, false, ServerRequest::FetchLog { after: 0, limit: 10 }, "", &st).unwrap().response;
        assert!(matches!(&r, ServerResponse::Error { reason } if reason.contains("only the owner")), "{r:?}");
    }

    #[test]
    fn a_member_asks_to_keep_a_copy_and_only_the_owners_yes_counts() {
        let (conn, owner) = setup();
        let st = fake_state();
        *st.owner.try_write().unwrap() = Some(owner.clone());
        let friend = add_member(&conn, "Friend");
        let run = |who: &PublicKey, is_owner: bool, r: ServerRequest| handle_request(&conn, who, is_owner, r, "", &st).unwrap();
        let status = |r: &ServerResponse| match r { ServerResponse::CopyStatus { allowed, asked, .. } => (*allowed, *asked), o => panic!("{o:?}") };
        let asked_owner = |r: &HandleResult| r.events.iter().any(|e| matches!(e, BroadcastEvent { target: EventTarget::Members(m), event: ServerEvent::CopyAsked { member } } if *m == vec![owner.clone()] && *member == friend));
        assert_eq!(status(&run(&friend, false, ServerRequest::GetCopyStatus).response), (false, false));
        assert_eq!(status(&run(&owner, true, ServerRequest::AskForCopy { wanted: true }).response), (true, false), "the owner never has to ask");
        let r = run(&friend, false, ServerRequest::AskForCopy { wanted: true });
        assert_eq!(status(&r.response), (false, true));
        assert!(asked_owner(&r));
        assert!(!asked_owner(&run(&friend, false, ServerRequest::AskForCopy { wanted: true })), "asking again does not ring again");
        assert!(matches!(run(&friend, false, ServerRequest::SnapshotBegin).response, ServerResponse::Error { .. }), "asking is not being allowed");
        assert!(matches!(run(&owner, true, ServerRequest::ListReplicas).response, ServerResponse::Replicas { members, asking } if members.is_empty() && asking == vec![friend.clone()]));
        // Yes.
        let r = run(&owner, true, ServerRequest::SetReplica { member: friend.clone(), enabled: true });
        assert!(r.events.iter().any(|e| matches!(e, BroadcastEvent { target: EventTarget::Members(m), event: ServerEvent::CopyAnswered { allowed: true } } if *m == vec![friend.clone()])));
        assert!(matches!(&r.response, ServerResponse::Replicas { members, asking } if *members == vec![friend.clone()] && asking.is_empty()));
        assert_eq!(status(&run(&friend, false, ServerRequest::GetCopyStatus).response), (true, false));
        // They let the others read it. Everybody hears of it; nobody can offer without leave.
        let doors = |r: &HandleResult| r.events.iter().find_map(|e| match e { BroadcastEvent { target: EventTarget::All, event: ServerEvent::CopyDoors { doors } } => Some(doors.len()), _ => None });
        let stranger = add_member(&conn, "Stranger");
        assert!(matches!(run(&stranger, false, ServerRequest::OfferCopy { door: Some([1; 32]) }).response, ServerResponse::Error { .. }));
        assert_eq!(doors(&run(&friend, false, ServerRequest::OfferCopy { door: Some([7; 32]) })), Some(1));
        assert_eq!(doors(&run(&friend, false, ServerRequest::OfferCopy { door: Some([7; 32]) })), None, "nothing new");
        assert_eq!(doors(&run(&owner, true, ServerRequest::OfferCopy { door: Some([8; 32]) })), Some(2));
        assert!(matches!(run(&stranger, false, ServerRequest::GetCopyStatus).response, ServerResponse::CopyStatus { doors, .. } if doors.iter().map(|d| d.id[0]).collect::<Vec<_>>() == [7, 8]));
        assert_eq!(doors(&run(&owner, true, ServerRequest::OfferCopy { door: None })), Some(1));
        // Taking it back gives the permission up, and closes the door.
        let r = run(&friend, false, ServerRequest::AskForCopy { wanted: false });
        assert_eq!((status(&r.response), doors(&r)), ((false, false), Some(0)));
        assert!(matches!(run(&friend, false, ServerRequest::SnapshotBegin).response, ServerResponse::Error { .. }));
        // Somebody taken out of the server and let in again starts from nothing.
        run(&owner, true, ServerRequest::SetReplica { member: friend.clone(), enabled: true });
        members::remove_member(&conn, &friend).unwrap();
        members::register_member(&conn, &friend, "Friend").unwrap();
        assert!(!members::is_replica(&conn, &friend));
    }

    #[test]
    fn only_the_owner_and_a_replica_the_owner_allowed_can_take_a_snapshot_and_a_replica_cannot_make_more_replicas() {
        let (conn, owner) = setup();
        let st = fake_state();
        let replica = add_member(&conn, "Anchor");
        let friend = add_member(&conn, "Friend");
        let ask = |who: &PublicKey, is_owner: bool, r: ServerRequest| handle_request(&conn, who, is_owner, r, "", &st).unwrap().response;
        // Before the owner allows it, nobody but the owner can.
        assert!(matches!(ask(&replica, false, ServerRequest::SnapshotBegin), ServerResponse::Error { .. }));
        // The owner allows one account; only the owner can, and it must be a member.
        assert!(matches!(ask(&friend, false, ServerRequest::SetReplica { member: replica.clone(), enabled: true }), ServerResponse::Error { .. }));
        let stranger = Keypair::generate().public_key();
        assert!(matches!(ask(&owner, true, ServerRequest::SetReplica { member: stranger, enabled: true }), ServerResponse::Error { .. }));
        assert!(matches!(ask(&owner, true, ServerRequest::SetReplica { member: replica.clone(), enabled: true }), ServerResponse::Replicas { members, .. } if members == vec![replica.clone()]));
        // The replica can snapshot and read it in pieces; the friend still cannot.
        let ServerResponse::SnapshotInfo { id, size, sha256 } = ask(&replica, false, ServerRequest::SnapshotBegin) else { panic!("snapshot") };
        assert!(size > 0);
        let mut all = Vec::new();
        while (all.len() as u64) < size {
            let ServerResponse::SnapshotData { data } = ask(&replica, false, ServerRequest::SnapshotChunk { id, offset: all.len() as u64, len: 4096 }) else { panic!("chunk") };
            assert!(!data.is_empty());
            all.extend(data);
        }
        use sha2::{Digest, Sha256};
        assert_eq!(hex::encode(Sha256::digest(&all)), sha256, "the copy matches the hash the server gave");
        assert!(matches!(ask(&friend, false, ServerRequest::SnapshotBegin), ServerResponse::Error { .. }));
        assert!(matches!(ask(&friend, false, ServerRequest::SnapshotChunk { id, offset: 0, len: 10 }), ServerResponse::Error { .. }));
        // A replica cannot make more replicas, and the owner can take the permission away again.
        assert!(matches!(ask(&replica, false, ServerRequest::SetReplica { member: friend.clone(), enabled: true }), ServerResponse::Error { .. }));
        assert!(matches!(ask(&owner, true, ServerRequest::SetReplica { member: replica.clone(), enabled: false }), ServerResponse::Replicas { members, .. } if members.is_empty()));
        assert!(matches!(ask(&replica, false, ServerRequest::SnapshotBegin), ServerResponse::Error { .. }));
    }

    #[test]
    fn announcing_a_copy_is_for_the_owner_and_replicas_only_and_the_list_is_newest_first_deduplicated_and_capped_at_eight() {
        let (conn, owner) = setup();
        let st = fake_state();
        let replica = add_member(&conn, "Anchor");
        let friend = add_member(&conn, "Friend");
        let ask = |who: &PublicKey, is_owner: bool, a: &str| handle_request(&conn, who, is_owner, ServerRequest::AnnounceCopy { address: a.into() }, "", &st).unwrap().response;
        assert!(matches!(ask(&replica, false, "10.0.0.1:1"), ServerResponse::Error { .. }), "not allowed as a replica yet");
        assert!(matches!(handle_request(&conn, &owner, true, ServerRequest::SetReplica { member: replica.clone(), enabled: true }, "", &st).unwrap().response, ServerResponse::Replicas { .. }));
        assert!(matches!(ask(&replica, false, "10.0.0.1:1"), ServerResponse::Ok));
        assert!(matches!(ask(&friend, false, "10.0.0.9:9"), ServerResponse::Error { .. }), "an ordinary member cannot");
        assert!(matches!(ask(&owner, true, "10.0.0.2:2"), ServerResponse::Ok));
        assert!(matches!(ask(&replica, false, "10.0.0.1:1"), ServerResponse::Ok));
        assert_eq!(crate::promotion::known_copies(&conn).unwrap(), vec!["10.0.0.1:1", "10.0.0.2:2"], "newest first, no duplicate");
        for a in ["", "nonsense", "host:", ":80", "host:99999", "a b:80"] {
            assert!(matches!(ask(&owner, true, a), ServerResponse::Error { .. }), "{a:?} must be refused");
        }
        for i in 0..12 { assert!(matches!(ask(&owner, true, &format!("10.1.0.{i}:7")), ServerResponse::Ok)); }
        let list = crate::promotion::known_copies(&conn).unwrap();
        assert_eq!(list.len(), 8);
        assert_eq!(list[0], "10.1.0.11:7");
        // It writes, so a read-only copy refuses it.
        assert!(!ServerRequest::AnnounceCopy { address: String::new() }.is_read_only());
    }

    // -----------------------------------------------------------------------
    // Refusal logging: one info line per refused SubmitEvent, never content.
    // -----------------------------------------------------------------------

    #[derive(Clone, Default)]
    struct LogBuf(Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for LogBuf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    impl LogBuf {
        fn text(&self) -> String { String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned() }
        fn capture() -> (Self, tracing::subscriber::DefaultGuard) {
            let buf = LogBuf::default();
            let w = buf.clone();
            let sub = tracing_subscriber::fmt()
                .with_writer(move || w.clone())
                .with_ansi(false)
                .with_max_level(tracing::Level::INFO)
                .finish();
            // Something listens from now on until all tests are done. Without it, a line first reached by another test at the wrong
            // moment was remembered as "nobody wants this", and this test then saw nothing.
            static ALWAYS: std::sync::Once = std::sync::Once::new();
            ALWAYS.call_once(|| { let _ = tracing_subscriber::fmt().with_writer(std::io::sink).try_init(); });
            (buf, tracing::subscriber::set_default(sub))
        }
    }

    #[test]
    fn refused_stale_epoch_and_permission_each_log_one_line() {
        let (log, _g) = LogBuf::capture();
        let mut f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let ch = E2EE_CHANNEL_ID_FLOOR + 7;
        let created = f.channel_created(ch, ChannelClass::E2ee);
        f.accept(&conn, &created);
        // Accepted events so far logged nothing.
        assert_eq!(log.text(), "", "accepted events must not log");

        let stale = f.sign(now_ts(), EP::MessagePostedE2ee {
            channel_id: ch, generation: 3, epoch: 9, ciphertext: vec![1, 2, 3],
            reply_to: None, attachments: vec![], authz_head: f.head.hash(),
        });
        assert_eq!(err_reason(&f.submit(&conn, &stale)), "stale-epoch");
        let text = log.text();
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains("MessagePostedE2ee") && text.contains("stale-epoch"), "{text}");
        assert!(text.contains(&format!("channel={ch}")), "{text}");
        let author = hex::encode(&f.owner.public_key().as_bytes()[..4]);
        assert!(text.contains(&format!("author={author}")), "{text}");
        assert!(!text.contains(&hex::encode(f.owner.public_key().as_bytes())), "full key leaked: {text}");

        // Permission refusal: a stranger (device registered, not a member) grants themselves a power.
        let stranger = Keypair::generate();
        let sdev = Keypair::generate();
        let sda = Event::next(&sdev, stranger.public_key(), f.g.server_id(), None, 0, 1,
            EP::DeviceAuthorized { cert: DeviceCert::create(&stranger, &sdev.public_key(), 1) });
        let submit_as_stranger = |e: &Event| handle_request(
            &conn, &stranger.public_key(), false,
            ServerRequest::SubmitEvent { event: e.clone() }, "", &state).unwrap();
        assert!(matches!(submit_as_stranger(&sda).response, ServerResponse::EventAccepted { .. }));
        assert_eq!(log.text().lines().count(), 1, "accepted stranger device must not log");
        let grant = Event::next(&sdev, stranger.public_key(), f.g.server_id(), Some(&sda), 1, 2,
            EP::PermissionGranted { member: stranger.public_key(), capability: "ManageServer".into() });
        let reason = err_reason(&submit_as_stranger(&grant));
        let text = log.text();
        assert_eq!(text.lines().count(), 2, "{text}");
        let last = text.lines().last().unwrap();
        assert!(last.contains("PermissionGranted") && last.contains(&reason), "{last}");
    }

    #[test]
    fn refused_events_never_log_content() {
        let (log, _g) = LogBuf::capture();
        let f = LogFixture::new();
        let state = f.state.clone();
        let conn = state.db.lock().unwrap();
        let ch = E2EE_CHANNEL_ID_FLOOR + 9;

        let mut sealed = b"SEALED-MARKER-XYZ".to_vec();
        sealed.extend_from_slice(&[7u8; 32]);
        let e2ee = f.sign(now_ts(), EP::MessagePostedE2ee {
            channel_id: ch, generation: 0, epoch: 0, ciphertext: sealed,
            reply_to: None, attachments: vec![], authz_head: f.head.hash(),
        });
        let reason_e = err_reason(&f.submit(&conn, &e2ee));

        let plain = f.sign(now_ts(), EP::MessagePosted {
            channel_id: 424242, content: "PLAIN-MARKER-XYZ".into(), reply_to: None, attachments: vec![],
        });
        let reason_p = err_reason(&f.submit(&conn, &plain));

        let text = log.text();
        assert_eq!(text.lines().count(), 2, "{text}");
        // Control: capture works and the reasons ARE there.
        assert!(text.contains(&reason_e) && text.contains(&reason_p), "{text}");
        assert!(!text.contains("SEALED-MARKER") && !text.contains("PLAIN-MARKER"), "content leaked: {text}");
        assert!(!text.contains(&hex::encode(b"SEALED-MARKER-XYZ")), "{text}");
        assert!(!text.contains("53454c4544") && !text.to_lowercase().contains("sealed-marker"), "{text}");
    }

    // -----------------------------------------------------------------------
    // GetOwnChainHead
    // -----------------------------------------------------------------------

    /// A server in log mode with an owner and a second member, each with one authorized device
    /// (a `DeviceAuthorized` accepted for each).
    fn own_head_setup() -> (Arc<ServerState>, Keypair, Keypair, farder_crypto::event_log::Event, Keypair, Keypair, String) {
        use farder_crypto::event_log::{DeviceCert, Event, EventPayload as EP, Genesis};
        use farder_crypto::event_log_state::LogState;
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let conn = state.db.lock().unwrap();
        let everyone = members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
        let owner = Keypair::generate();
        let owner_dev = Keypair::generate();
        let other = Keypair::generate();
        let other_dev = Keypair::generate();
        for (kp, name) in [(&owner, "Owner"), (&other, "Other")] {
            members::register_member(&conn, &kp.public_key(), name).unwrap();
            members::assign_role(&conn, &kp.public_key(), everyone).unwrap();
        }
        let g = Genesis { version: 1, name: "t".into(), owner: owner.public_key(), created_at: 1, nonce: [0u8; 16] };
        crate::event_ingest::save_genesis(&conn, &g).unwrap();
        *state.log_state.lock().unwrap() = Some(LogState::from_genesis(&g));
        let mut owner_da = None;
        for (id, dev, is_owner) in [(&owner, &owner_dev, true), (&other, &other_dev, false)] {
            let cert = DeviceCert::create(id, &dev.public_key(), 1);
            let da = Event::next(dev, id.public_key(), g.server_id(), None, 0, 1, EP::DeviceAuthorized { cert });
            match handle_request(&conn, &id.public_key(), is_owner, ServerRequest::SubmitEvent { event: da.clone() }, "", &state).unwrap().response {
                ServerResponse::EventAccepted { .. } => {}
                o => panic!("DeviceAuthorized refused: {o:?}"),
            }
            if is_owner { owner_da = Some(da); }
        }
        drop(conn);
        (state, owner, owner_dev, owner_da.unwrap(), other, other_dev, g.server_id())
    }

    #[test]
    fn test_get_own_chain_head_returns_the_callers_own_device_head() {
        let (state, owner, owner_dev, owner_da, _other, _od, _sid) = own_head_setup();
        let conn = state.db.lock().unwrap();
        let dev = farder_crypto::event_log::device_id(&owner_dev.public_key());
        match handle_request(&conn, &owner.public_key(), true, ServerRequest::GetOwnChainHead { device: dev }, "", &state).unwrap().response {
            ServerResponse::OwnChainHead { event: Some(e) } => assert_eq!(e.hash(), owner_da.hash()),
            o => panic!("expected the owner's head, got {o:?}"),
        }
    }

    #[test]
    fn test_get_own_chain_head_refuses_someone_elses_device() {
        let (state, owner, _od, _da, _other, other_dev, _sid) = own_head_setup();
        let conn = state.db.lock().unwrap();
        let dev = farder_crypto::event_log::device_id(&other_dev.public_key());
        match handle_request(&conn, &owner.public_key(), true, ServerRequest::GetOwnChainHead { device: dev }, "", &state).unwrap().response {
            ServerResponse::Error { .. } => {}
            o => panic!("another identity's device must be refused, got {o:?}"),
        }
    }

    #[test]
    fn test_get_own_chain_head_for_a_device_with_no_events_is_none() {
        let (state, owner, _od, _da, _other, _odev, _sid) = own_head_setup();
        let conn = state.db.lock().unwrap();
        let fresh = farder_crypto::event_log::device_id(&Keypair::generate().public_key());
        match handle_request(&conn, &owner.public_key(), true, ServerRequest::GetOwnChainHead { device: fresh }, "", &state).unwrap().response {
            ServerResponse::OwnChainHead { event: None } => {}
            o => panic!("expected None, got {o:?}"),
        }
    }

    #[test]
    fn test_get_own_chain_head_is_answered_by_a_read_only_copy() {
        assert!(is_read_only_request(&ServerRequest::GetOwnChainHead { device: String::new() }));
    }
}

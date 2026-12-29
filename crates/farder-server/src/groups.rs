//! Group chats: a private conversation of up to 25 people who are all on this server (docs/modules/group-chats.md).
//!
//! It is a direct message (`channel_type = 'dm'`, people in `dm_participants`) with a row in `group_chats`. So only its people see it,
//! read it and write in it, by the same checks as for a direct message, and no role or server owner gets in. The text arrives locked
//! (`farder_crypto::group_message`).

use anyhow::Result;
use farder_crypto::group_message::GROUP_MAX;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{GroupChange, GroupEntry, ServerEvent};
use rusqlite::{params, Connection, OptionalExtension};

use crate::events::{BroadcastEvent, EventTarget};
use crate::{channels, handlers, members, messages};

const NAME_MAX: usize = 60;
const NOT_YOURS: &str = "not a participant in this DM";

/// What was asked, or why not, in words for the person.
type Answer<T> = Result<std::result::Result<T, String>>;

/// The most letters of one message in this channel. In a group the keys for its people come on top of the words.
pub fn longest(conn: &Connection, channel_id: u64) -> Result<usize> {
    Ok(8000 + if owner_of(conn, channel_id)?.is_some() { farder_crypto::group_message::KEYS_MAX } else { 0 })
}

fn owner_of(conn: &Connection, channel_id: u64) -> Result<Option<PublicKey>> {
    let key: Option<Vec<u8>> = conn.query_row("SELECT owner_key FROM group_chats WHERE channel_id = ?1", params![channel_id as i64], |r| r.get(0)).optional()?;
    key.map(|k| Ok(PublicKey::from_bytes(k.try_into().map_err(|_| anyhow::anyhow!("owner_key blob wrong length"))?))).transpose()
}

pub fn is_group(conn: &Connection, channel_id: u64) -> Result<bool> {
    Ok(owner_of(conn, channel_id)?.is_some())
}

/// The groups somebody is in.
pub fn of(conn: &Connection, member: &PublicKey) -> Result<Vec<u64>> {
    let mut stmt = conn.prepare("SELECT g.channel_id FROM group_chats g JOIN dm_participants p ON p.channel_id = g.channel_id WHERE p.user_key = ?1 ORDER BY g.channel_id")?;
    let ids = stmt.query_map(params![member.as_bytes().as_slice()], |r| r.get::<_, i64>(0))?.map(|r| r.map(|id| id as u64)).collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// In the order they came.
pub(crate) fn people(conn: &Connection, channel_id: u64) -> Result<Vec<PublicKey>> {
    let mut stmt = conn.prepare("SELECT user_key FROM dm_participants WHERE channel_id = ?1 ORDER BY rowid")?;
    let rows = stmt.query_map(params![channel_id as i64], |r| r.get::<_, Vec<u8>>(0))?;
    rows.map(|r| Ok(PublicKey::from_bytes(r?.try_into().map_err(|_| anyhow::anyhow!("user_key blob wrong length"))?))).collect()
}

/// Why `by` may not bring this person into a group, or None.
fn not_welcome(conn: &Connection, by: &PublicKey, pk: &PublicKey) -> Result<Option<String>> {
    let Some(m) = members::get_member(conn, pk)?.filter(|m| !m.banned && !m.revoked) else {
        return Ok(Some("That person is not on this server.".into()));
    };
    if m.is_bot {
        return Ok(Some("Bots cannot be in a group chat.".into()));
    }
    if crate::sessions::member_session(conn, pk).is_some() {
        return Ok(Some(format!("{} is only here for a temporary session.", m.display_name)));
    }
    // The same words for both directions: nobody learns here who blocked them.
    Ok(members::is_blocked(conn, by, pk)?.then(|| format!("{} cannot be added.", m.display_name)))
}

fn name_of(name: &str) -> std::result::Result<&str, String> {
    let name = name.trim();
    if name.chars().count() > NAME_MAX { Err(format!("The name is too long (at most {NAME_MAX} letters).")) } else { Ok(name) }
}

fn put_in(conn: &Connection, channel_id: u64, pk: &PublicKey) -> Result<()> {
    conn.execute("INSERT INTO dm_participants (channel_id, user_key) VALUES (?1, ?2)", params![channel_id as i64, pk.as_bytes().as_slice()])?;
    Ok(())
}

pub fn create(conn: &Connection, by: &PublicKey, name: &str, others: &[PublicKey]) -> Answer<u64> {
    let name = match name_of(name) { Ok(n) => n, Err(e) => return Ok(Err(e)) };
    let mut all = vec![by.clone()];
    for pk in others {
        if !all.contains(pk) { all.push(pk.clone()); }
        if all.len() > GROUP_MAX { return Ok(Err(format!("A group has at most {GROUP_MAX} people."))); }
    }
    if all.len() < 2 { return Ok(Err("Choose somebody for the group.".into())); }
    for pk in &all[1..] {
        if let Some(why) = not_welcome(conn, by, pk)? { return Ok(Err(why)); }
    }
    let tx = conn.unchecked_transaction()?;
    let id = found(&tx, by, name, &all)?;
    tx.commit()?;
    Ok(Ok(id))
}

/// A new group with these people in it. Inside a transaction.
pub(crate) fn found(conn: &Connection, owner: &PublicKey, name: &str, people: &[PublicKey]) -> Result<u64> {
    conn.execute("INSERT INTO channels (name, channel_type, position) VALUES ('', 'dm', 0)", [])?;
    let id = conn.last_insert_rowid() as u64;
    conn.execute("INSERT INTO group_chats (channel_id, name, owner_key) VALUES (?1, ?2, ?3)", params![id as i64, name, owner.as_bytes().as_slice()])?;
    for pk in people { put_in(conn, id, pk)?; }
    Ok(id)
}

pub fn change(conn: &Connection, by: &PublicKey, channel_id: u64, change: GroupChange) -> Answer<()> {
    let owner = owner_of(conn, channel_id)?;
    let now = people(conn, channel_id)?;
    // The same answer whether it does not exist or is somebody else's.
    let Some(owner) = owner.filter(|_| now.contains(by)) else { return Ok(Err(NOT_YOURS.into())) };
    match change {
        GroupChange::Name(name) => {
            if crate::tickets::is_one(conn, channel_id)? { return Ok(Err("A ticket keeps its name.".into())); }
            let name = match name_of(&name) { Ok(n) => n, Err(e) => return Ok(Err(e)) };
            conn.execute("UPDATE group_chats SET name = ?2 WHERE channel_id = ?1", params![channel_id as i64, name])?;
        }
        GroupChange::Add(pk) => {
            if now.contains(&pk) { return Ok(Ok(())); }
            if now.len() >= GROUP_MAX { return Ok(Err(format!("A group has at most {GROUP_MAX} people."))); }
            if let Some(why) = not_welcome(conn, by, &pk)? { return Ok(Err(why)); }
            put_in(conn, channel_id, &pk)?;
        }
        GroupChange::Remove(pk) => {
            if pk != *by && owner != *by { return Ok(Err("Only the one who made the group can take people out.".into())); }
            take_out(conn, channel_id, &pk)?;
        }
    }
    Ok(Ok(()))
}

pub(crate) fn take_out(conn: &Connection, channel_id: u64, pk: &PublicKey) -> Result<()> {
    channels::leave_voice(conn, channel_id, pk)?;
    conn.execute("DELETE FROM dm_participants WHERE channel_id = ?1 AND user_key = ?2", params![channel_id as i64, pk.as_bytes().as_slice()])?;
    match people(conn, channel_id)?.first() {
        Some(next) if owner_of(conn, channel_id)?.as_ref() == Some(pk) => {
            conn.execute("UPDATE group_chats SET owner_key = ?2 WHERE channel_id = ?1", params![channel_id as i64, next.as_bytes().as_slice()])?;
        }
        Some(_) => {}
        // Nobody can ever read it again.
        None => {
            conn.execute("DELETE FROM group_chats WHERE channel_id = ?1", params![channel_id as i64])?;
            conn.execute("DELETE FROM tickets WHERE channel_id = ?1", params![channel_id as i64])?;
            channels::hard_delete_channel(conn, channel_id)?;
        }
    }
    Ok(())
}

/// Somebody leaves the server: out of every group.
pub fn leave_all(conn: &Connection, pk: &PublicKey) -> Result<()> {
    for id in of(conn, pk)? { take_out(conn, id, pk)?; }
    Ok(())
}

pub fn entry(conn: &Connection, state: &crate::state::ServerState, channel_id: u64, reader: &PublicKey) -> Result<GroupEntry> {
    let missing = || anyhow::anyhow!("group not found");
    let name = conn.query_row("SELECT name FROM group_chats WHERE channel_id = ?1", params![channel_id as i64], |r| r.get(0))?;
    let mut all = Vec::new();
    for pk in people(conn, channel_id)? {
        if members::get_member(conn, &pk)?.is_some_and(|m| !m.banned && !m.revoked) { all.push(handlers::build_member_info(conn, state, &pk)?); }
    }
    Ok(GroupEntry {
        channel: channels::get_channel(conn, channel_id)?.ok_or_else(missing)?,
        name,
        owner: owner_of(conn, channel_id)?.ok_or_else(missing)?,
        members: all,
        last_message: messages::fetch_history(conn, channel_id, None, 1, reader)?.into_iter().next(),
    })
}

/// Start of the answer to a message that is not locked for exactly the people who are in the group now. The app looks who is in it and
/// locks it again (`privateChat.ts`, `GROUP_CHANGED`); without this, somebody who was just added could never read it.
pub const CHANGED: &str = "the people in this group have changed";

/// `None`: fine, or not a group.
pub fn not_for_all(conn: &Connection, channel_id: u64, content: &str) -> Result<Option<String>> {
    if !is_group(conn, channel_id)? { return Ok(None); }
    if crate::tickets::is_closed(conn, channel_id)? { return Ok(Some("This ticket is closed. Open it again to write in it.".into())); }
    let Some(mut locked_for) = farder_crypto::group_message::readers(content) else { return Ok(None) };
    let mut now = Vec::new();
    for pk in people(conn, channel_id)? {
        if members::get_member(conn, &pk)?.is_some_and(|m| !m.banned && !m.revoked) { now.push(<[u8; 8]>::try_from(&pk.as_bytes()[..8])?); }
    }
    locked_for.sort_unstable(); locked_for.dedup(); now.sort_unstable(); now.dedup();
    Ok((locked_for != now).then(|| format!("{CHANGED}. Send it again.")))
}

/// Tells everybody in it how it is now. Nothing when nobody is left.
pub fn announce(conn: &Connection, state: &crate::state::ServerState, channel_id: u64) -> Result<Vec<BroadcastEvent>> {
    let all = people(conn, channel_id)?;
    let Some(first) = all.first() else { return Ok(Vec::new()) };
    let mut group = entry(conn, state, channel_id, first)?;
    // It would be one reader's view of it; the app has the messages already.
    group.last_message = None;
    Ok(vec![BroadcastEvent { target: EventTarget::Members(all), event: ServerEvent::GroupChanged { group } }])
}

//! Tickets: a member asks for help, and gets a private group chat with everybody who has one of the desk's roles (docs/modules/helpers.md).
//! It IS a group chat (`groups.rs`), so what is said in it is locked, also for this server; here is only who opened it and whether it is closed.
use anyhow::Result;
use farder_crypto::{group_message::GROUP_MAX, identity::PublicKey};
use farder_protocol::server::{TicketDesk, TicketInfo};
use rusqlite::{params, Connection, OptionalExtension};

use crate::{cards::Answer, db, groups, members};

/// How long a closed ticket can still be read and opened again.
const KEPT: u64 = 7 * 86_400;
/// Tickets one person can open in a day.
const A_DAY: i64 = 5;

/// Those who answer: everybody with one of the roles, whoever has been here longest first.
fn helpers(conn: &Connection, desk: &TicketDesk, who: &PublicKey) -> Result<Vec<PublicKey>> {
    let mut found = Vec::new();
    for m in members::list_members(conn)? {
        if m.public_key == *who || m.is_bot || m.banned || m.revoked || members::is_program(conn, &m.public_key) || crate::sessions::member_session(conn, &m.public_key).is_some() { continue; }
        if !members::get_member_role_ids(conn, &m.public_key)?.iter().any(|r| desk.roles.contains(r)) { continue; }
        // They would not see each other's words anyway.
        if members::is_blocked(conn, who, &m.public_key)? { continue; }
        found.push((m.joined_at, m.public_key));
    }
    found.sort_by_key(|(at, _)| *at);
    Ok(found.into_iter().map(|(_, pk)| pk).take(GROUP_MAX - 1).collect())
}

/// The chat to go to: a new one, or the one this person still has open at this desk.
pub fn open(conn: &Connection, card_id: i64, desk: &TicketDesk, who: &PublicKey) -> Answer<u64> {
    let me = who.as_bytes().as_slice();
    let has: Option<i64> = conn.query_row(
        "SELECT t.channel_id FROM tickets t JOIN dm_participants p ON p.channel_id = t.channel_id AND p.user_key = t.opener WHERE t.card_id = ?1 AND t.opener = ?2 AND t.closed_at IS NULL",
        params![card_id, me], |r| r.get(0)).optional()?;
    if let Some(at) = has { return Ok(Ok(at as u64)); }
    if members::is_program(conn, who) || crate::sessions::member_session(conn, who).is_some() { return Ok(Err("only members can open a ticket".into())); }
    let now = db::now() as i64;
    let today: i64 = conn.query_row("SELECT COUNT(*) FROM tickets WHERE opener = ?1 AND opened_at > ?2", params![me, now - 86_400], |r| r.get(0))?;
    if today >= A_DAY { return Ok(Err("you have opened many tickets today: use one of those, or try again tomorrow".into())); }
    let mut all = helpers(conn, desk, who)?;
    if all.is_empty() { return Ok(Err("there is nobody here to answer a ticket right now".into())); }
    all.insert(0, who.clone());
    let owner = crate::bots::get_or_create_system_identity(conn)?;
    let tx = conn.unchecked_transaction()?;
    // The number is never used again, also when the ticket is gone.
    let number: i64 = tx.query_row("SELECT COALESCE((SELECT CAST(value AS INTEGER) FROM server_settings WHERE key = 'last_ticket'), 0) + 1", [], |r| r.get(0))?;
    tx.execute("INSERT OR REPLACE INTO server_settings (key, value) VALUES ('last_ticket', ?1)", params![number.to_string()])?;
    let id = groups::found(&tx, &owner, &name(number, false), &all)?;
    tx.execute("INSERT INTO tickets (channel_id, number, card_id, opener, opened_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![id as i64, number, card_id, me, now])?;
    tx.commit()?;
    Ok(Ok(id))
}

fn name(number: i64, closed: bool) -> String { format!("Ticket {number}{}", if closed { " (closed)" } else { "" }) }

pub fn is_one(conn: &Connection, channel_id: u64) -> Result<bool> {
    Ok(conn.query_row("SELECT EXISTS (SELECT 1 FROM tickets WHERE channel_id = ?1)", [channel_id as i64], |r| r.get(0))?)
}

pub fn is_closed(conn: &Connection, channel_id: u64) -> Result<bool> {
    Ok(conn.query_row("SELECT EXISTS (SELECT 1 FROM tickets WHERE channel_id = ?1 AND closed_at IS NOT NULL)", [channel_id as i64], |r| r.get(0))?)
}

/// The tickets this person is in.
pub fn list(conn: &Connection, who: &PublicKey) -> Result<Vec<TicketInfo>> {
    let mut stmt = conn.prepare("SELECT t.channel_id, t.number, t.opener, t.closed_at FROM tickets t JOIN dm_participants p ON p.channel_id = t.channel_id WHERE p.user_key = ?1 ORDER BY t.number")?;
    let rows = stmt.query_map([who.as_bytes().as_slice()], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, Option<i64>>(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter().map(|(c, n, by, closed)| Ok(TicketInfo {
        channel_id: c as u64, number: n as u32, by: PublicKey::from_bytes(by.try_into().map_err(|_| anyhow::anyhow!("opener blob wrong length"))?), closed_at: closed.map(|t| t as u64),
    })).collect()
}

pub fn set(conn: &Connection, who: &PublicKey, channel_id: u64, open: bool) -> Answer<()> {
    // The same answer whether it does not exist or is somebody else's.
    let Some(t) = list(conn, who)?.into_iter().find(|t| t.channel_id == channel_id) else { return Ok(Err("ticket not found".into())) };
    let closed = (!open).then(|| t.closed_at.unwrap_or_else(db::now) as i64);
    conn.execute("UPDATE tickets SET closed_at = ?2 WHERE channel_id = ?1", params![channel_id as i64, closed])?;
    conn.execute("UPDATE group_chats SET name = ?2 WHERE channel_id = ?1", params![channel_id as i64, name(t.number as i64, !open)])?;
    Ok(Ok(()))
}

/// Deletes what has been closed for a week. Answer: who was in each.
pub fn delete_old(conn: &Connection, now: u64) -> Result<Vec<(Vec<PublicKey>, u64)>> {
    let mut stmt = conn.prepare("SELECT channel_id FROM tickets WHERE closed_at <= ?1")?;
    let old = stmt.query_map([now.saturating_sub(KEPT) as i64], |r| r.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut gone = Vec::new();
    for id in old.into_iter().map(|id| id as u64) {
        let all = groups::people(conn, id)?;
        // With the last one the chat goes, and all that was said in it.
        for pk in &all { groups::take_out(conn, id, pk)?; }
        gone.push((all, id));
    }
    Ok(gone)
}

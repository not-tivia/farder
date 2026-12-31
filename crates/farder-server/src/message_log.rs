//! Messages as they were before somebody changed or deleted them (docs/modules/helpers.md). Off until whoever manages the server turns it on,
//! and then every member can see that it is on (`GetKept`). Only what the server can read anyway: never private or encrypted channels.
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{ChannelType, LoggedMessage};
use rusqlite::{params, Connection, OptionalExtension};

use crate::db;

/// Asked BEFORE the message is changed or goes. The thread under it goes with it; those lines are listed in the channel, which is still there.
pub fn note(conn: &Connection, message_id: u64, by: &PublicKey, deleted: bool) -> Result<()> {
    if deleted {
        if let (Some(thread), Some(under)) = (crate::channels::get_thread_for_message(conn, message_id)?, crate::messages::channel_of(conn, message_id)?) {
            let lines: Vec<i64> = conn.prepare("SELECT id FROM messages WHERE channel_id = ?1 ORDER BY id")?.query_map([thread.id as i64], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            for line in lines { note(conn, line as u64, by, true)?; }
            conn.execute("UPDATE message_log SET channel_id = ?2 WHERE channel_id = ?1", params![thread.id as i64, under as i64])?;
        }
    }
    let on = crate::helpers::get(conn)?.message_log;
    if on.days == 0 { return Ok(()); }
    // A poll, an event or a card is not something a person wrote.
    let channel: Option<i64> = conn.query_row(
        "SELECT channel_id FROM messages WHERE id = ?1 AND timestamp >= ?2 AND widget IS NULL",
        params![message_id as i64, on.since as i64], |r| r.get(0),
    ).optional()?;
    let Some(channel) = channel else { return Ok(()) };
    let ordinary = crate::channels::get_channel(conn, channel as u64)?.is_some_and(|c| matches!(c.channel_type, ChannelType::Text | ChannelType::Announcement | ChannelType::Thread));
    if !ordinary || crate::channel_class::resolve(conn, channel as u64).refuses_server_authored_content() { return Ok(()); }
    conn.execute(
        "INSERT INTO message_log (message_id, channel_id, author, by_whom, deleted, text, files, written, at) \
         SELECT id, channel_id, author, ?2, ?3, content, (SELECT COUNT(*) FROM message_attachments a WHERE a.message_id = m.id), timestamp, ?4 FROM messages m WHERE id = ?1",
        params![message_id as i64, by.as_bytes().as_slice(), deleted, db::now() as i64],
    )?;
    Ok(())
}

const PAGE: usize = 50;

/// Newest first, only from channels `may_see` says yes to.
pub fn list(conn: &Connection, before: Option<i64>, mut may_see: impl FnMut(u64) -> Result<bool>) -> Result<Vec<LoggedMessage>> {
    let mut stmt = conn.prepare("SELECT id, message_id, channel_id, author, by_whom, deleted, text, files, written, at FROM message_log WHERE id < ?1 ORDER BY id DESC")?;
    let mut rows = stmt.query([before.unwrap_or(i64::MAX)])?;
    let (mut out, mut known) = (Vec::new(), std::collections::HashMap::new());
    while let Some(r) = rows.next()? {
        let channel_id = r.get::<_, i64>(2)? as u64;
        let seen = match known.get(&channel_id) { Some(yes) => *yes, None => { let yes = may_see(channel_id)?; known.insert(channel_id, yes); yes } };
        if !seen { continue; }
        let key = |i: usize| -> Result<PublicKey> { Ok(PublicKey::from_bytes(r.get::<_, Vec<u8>>(i)?.try_into().map_err(|_| anyhow::anyhow!("not a key"))?)) };
        out.push(LoggedMessage {
            id: r.get(0)?, message_id: r.get::<_, i64>(1)? as u64, channel_id, author: key(3)?, by: key(4)?, deleted: r.get(5)?,
            text: r.get(6)?, files: r.get(7)?, written: r.get::<_, i64>(8)? as u64, at: r.get::<_, i64>(9)? as u64,
        });
        if out.len() == PAGE { break; }
    }
    Ok(out)
}

/// What is older than the server says it keeps things. With 0 days: all of it.
pub fn forget_old(conn: &Connection, days: u32, now: u64) -> Result<usize> {
    Ok(conn.execute("DELETE FROM message_log WHERE at <= ?1", [now.saturating_sub(days as u64 * 86_400) as i64 + if days == 0 { 1 } else { 0 }])?)
}

/// Where messages go away after a while, what they said before goes with them.
pub fn forget_before(conn: &Connection, channel_id: u64, cutoff: u64) -> Result<usize> {
    Ok(conn.execute("DELETE FROM message_log WHERE channel_id = ?1 AND written < ?2", params![channel_id as i64, cutoff as i64])?)
}

/// Somebody wants their data gone.
pub fn forget_author(conn: &Connection, author: &PublicKey) -> Result<usize> {
    Ok(conn.execute("DELETE FROM message_log WHERE author = ?1", [author.as_bytes().as_slice()])?)
}

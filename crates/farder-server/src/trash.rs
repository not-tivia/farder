//! A deleted channel can come back for a while, and is erased after that (docs/modules/server-safety.md).
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{ChannelInfo, ChannelInfoV2, DeletedChannel, ServerEvent};
use rusqlite::{params, Connection, OptionalExtension};

use crate::events::{BroadcastEvent, EventTarget};
use crate::{channel_class, channels, forums, handlers, members, messages, permissions};

/// How long a deleted channel can come back.
pub const KEPT_SECS: u64 = 30 * 86_400;
/// Messages erased in one go, so that nobody else waits long for the database.
const AT_ONCE: usize = 200;

pub fn init(conn: &Connection) -> Result<()> {
    // `erased`: everything in it is gone. The row stays, so that a restart does not bring signed lines back (`reconcile_messages`).
    conn.execute("CREATE TABLE IF NOT EXISTS deleted_channels (channel_id INTEGER PRIMARY KEY, deleted_at INTEGER NOT NULL, erase_at INTEGER NOT NULL, erased INTEGER NOT NULL DEFAULT 0)", [])?;
    Ok(())
}

/// Somebody deleted this channel. (Threads, and the channels of sessions that ended, are not kept.)
pub fn put(conn: &Connection, channel_id: u64, now: u64) -> Result<()> {
    channels::soft_delete_channel(conn, channel_id)?;
    conn.execute("INSERT OR REPLACE INTO deleted_channels (channel_id, deleted_at, erase_at) VALUES (?1, ?2, ?3)", params![channel_id as i64, now as i64, (now + KEPT_SECS) as i64])?;
    Ok(())
}

/// The channel, while it can still come back.
pub fn waiting(conn: &Connection, channel_id: u64, now: u64) -> Result<Option<(ChannelInfo, DeletedChannel)>> {
    let times: Option<(i64, i64)> = conn.query_row("SELECT deleted_at, erase_at FROM deleted_channels WHERE channel_id = ?1 AND erased = 0 AND erase_at > ?2",
        params![channel_id as i64, now as i64], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    let (Some((deleted_at, erase_at)), Some(c)) = (times, channels::get_channel_including_deleted(conn, channel_id)?) else { return Ok(None) };
    let shown = DeletedChannel { id: c.id, name: c.name.clone(), channel_type: c.channel_type.clone(), deleted_at: deleted_at as u64, erase_at: erase_at as u64 };
    Ok(Some((c, shown)))
}

/// All of those, the last one deleted first.
pub fn list(conn: &Connection, now: u64) -> Result<Vec<(ChannelInfo, DeletedChannel)>> {
    let ids: Vec<i64> = conn.prepare("SELECT channel_id FROM deleted_channels WHERE erased = 0 AND erase_at > ?1 ORDER BY deleted_at DESC, channel_id DESC")?
        .query_map([now as i64], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for id in ids { out.extend(waiting(conn, id as u64, now)?); }
    Ok(out)
}

/// Brings it back as it was, and tells the people who may see it. Its category may be gone: then it has none.
pub fn restore(conn: &Connection, channel_id: u64, owner: Option<&PublicKey>) -> Result<Vec<BroadcastEvent>> {
    conn.execute("UPDATE channels SET deleted = 0, deleted_at = NULL, category_id = (SELECT id FROM categories k WHERE k.id = channels.category_id AND k.deleted = 0) WHERE id = ?1", [channel_id as i64])?;
    conn.execute("DELETE FROM deleted_channels WHERE channel_id = ?1", [channel_id as i64])?;
    let Some(channel) = channels::get_channel(conn, channel_id)? else { return Ok(Vec::new()) };
    let mut see = Vec::new();
    for m in members::list_members(conn)? {
        if permissions::has(handlers::resolve_member_perms_pub(conn, &m.public_key, channel_id, owner == Some(&m.public_key))?, permissions::VIEW_CHANNEL) { see.push(m.public_key); }
    }
    let event = match channel_class::resolve(conn, channel_id) {
        channel_class::ChannelWriteClass::Plaintext => ServerEvent::ChannelCreated { channel },
        _ => ServerEvent::ChannelCreatedV2 { channel: ChannelInfoV2 { base: channel, class: farder_crypto::event_log::ChannelClass::E2ee } },
    };
    let mut events = vec![BroadcastEvent { target: EventTarget::Members(see.clone()), event }];
    if forums::list(conn)?.contains(&channel_id) { events.push(BroadcastEvent { target: EventTarget::Members(see), event: ServerEvent::ForumChanged { channel_id, on: true } }); }
    Ok(events)
}

/// Nobody can bring it back any more; `sweep` does the rest.
pub fn erase(conn: &Connection, channel_id: u64, now: u64) -> Result<()> {
    conn.execute("UPDATE deleted_channels SET erase_at = MIN(erase_at, ?2) WHERE channel_id = ?1", params![channel_id as i64, now as i64])?;
    Ok(())
}

/// Erases some of what is due. Called every few seconds (`widgets.rs`), never on a copy.
pub fn sweep(conn: &Connection, now: u64) -> Result<()> {
    // Channels deleted before servers kept count of it: their time starts now.
    conn.execute("INSERT OR IGNORE INTO deleted_channels (channel_id, deleted_at, erase_at) SELECT id, COALESCE(deleted_at, ?1), ?2 FROM channels \
        WHERE deleted = 1 AND channel_type NOT IN ('thread', 'dm') AND id NOT IN (SELECT channel_id FROM sessions)", params![now as i64, (now + KEPT_SECS) as i64])?;
    let Some(id) = conn.query_row("SELECT channel_id FROM deleted_channels WHERE erased = 0 AND erase_at <= ?1 ORDER BY erase_at LIMIT 1", [now as i64], |r| r.get::<_, i64>(0)).optional()? else { return Ok(()) };
    // First what hangs on it and on its threads, while the messages still say which threads those are.
    let here = "(SELECT ?1 UNION SELECT t.id FROM channels t JOIN messages m ON m.id = t.thread_parent_message_id WHERE m.channel_id = ?1)";
    for (part, key, whole) in [("poll_votes", "poll_id", "polls"), ("poll_extra_votes", "poll_id", "polls"), ("poll_kinds", "poll_id", "polls"), ("giveaway_entries", "giveaway_id", "giveaways"),
        ("channel_event_rsvps", "event_id", "channel_events"), ("card_votes", "card_id", "cards")] {
        conn.execute(&format!("DELETE FROM {part} WHERE {key} IN (SELECT id FROM {whole} WHERE channel_id IN {here})"), [id])?;
    }
    for whole in ["polls", "giveaways", "channel_events", "cards", "plans", "follows", "webhooks", "message_log"] {
        conn.execute(&format!("DELETE FROM {whole} WHERE channel_id IN {here}"), [id])?;
    }
    let lines: Vec<i64> = conn.prepare("SELECT id FROM messages WHERE channel_id = ?1 ORDER BY id LIMIT ?2")?.query_map(params![id, AT_ONCE as i64], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    // The files nobody uses any more go with the hourly round (`retention.rs`).
    for line in &lines { messages::delete_message(conn, *line as u64)?; }
    if lines.len() < AT_ONCE {
        forums::forget(conn, id as u64)?;
        conn.execute("UPDATE channels SET name = '', topic = NULL WHERE id = ?1", [id])?;
        conn.execute("UPDATE deleted_channels SET erased = 1 WHERE channel_id = ?1", [id])?;
    }
    Ok(())
}

pub fn is_erased(conn: &Connection, channel_id: u64) -> Result<bool> {
    Ok(conn.query_row("SELECT 1 FROM deleted_channels WHERE channel_id = ?1 AND (erased = 1 OR erase_at <= ?2)", params![channel_id as i64, crate::db::now() as i64], |_| Ok(())).optional()?.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db, state::ServerState};
    use farder_crypto::identity::Keypair;
    use farder_protocol::server::{ChannelType, ServerRequest as R, ServerResponse as A};
    use std::sync::Arc;

    struct World { conn: Connection, state: Arc<ServerState>, owner: PublicKey, plain: PublicKey, helper: PublicKey }
    impl World {
        fn new() -> World {
            let conn = db::open_in_memory().unwrap();
            let key = || Keypair::generate().public_key();
            let (owner, plain, helper) = (key(), key(), key());
            let everyone = members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
            for k in [&owner, &plain, &helper] { members::register_member(&conn, k, "x").unwrap(); members::assign_role(&conn, k, everyone).unwrap(); }
            let role = members::create_role(&conn, "Helper", permissions::MANAGE_CHANNEL, None, 1, false, false).unwrap();
            members::assign_role(&conn, &helper, role).unwrap();
            let state = Arc::new(ServerState::new_for_test().unwrap());
            *state.owner.try_write().unwrap() = Some(owner.clone());
            World { conn, state, owner, plain, helper }
        }
        fn ask(&self, who: &PublicKey, r: R) -> handlers::HandleResult { handlers::handle_request(&self.conn, who, who == &self.owner, r, "", &self.state).unwrap() }
        fn no(&self, who: &PublicKey, r: R) -> bool { matches!(self.ask(who, r).response, A::Error { .. }) }
        fn deleted(&self, who: &PublicKey) -> Vec<String> { match self.ask(who, R::GetDeletedChannels).response { A::DeletedChannels { channels } => channels.into_iter().map(|c| c.name).collect(), o => panic!("{o:?}") } }
        fn count(&self, sql: &str) -> i64 { self.conn.query_row(sql, [], |r| r.get(0)).unwrap() }
    }

    #[test]
    fn a_deleted_channel_opens_for_nobody_and_comes_back_as_it_was() {
        let w = World::new();
        let cat = channels::create_category(&w.conn, "Games", 0).unwrap();
        let ch = channels::create_channel(&w.conn, "chess", ChannelType::Text, Some(cat), 3).unwrap();
        let m = messages::insert_message_with_ts(&w.conn, ch, &w.plain, "queen takes pawn", None, 5).unwrap();
        assert!(matches!(w.ask(&w.plain, R::CreateThread { message_id: m, name: Some("why".into()) }).response, A::Ok));
        let thread = channels::get_thread_for_message(&w.conn, m).unwrap().expect("a thread").id;
        messages::insert_message_with_ts(&w.conn, thread, &w.plain, "because", None, 6).unwrap();
        forums::set(&w.conn, ch, true).unwrap();
        assert!(w.deleted(&w.owner).is_empty());
        assert!(matches!(w.ask(&w.helper, R::DeleteChannel { channel_id: ch }).response, A::Ok));

        for who in [&w.owner, &w.helper, &w.plain] {
            for id in [ch, thread] {
                assert!(w.no(who, R::FetchHistory { channel_id: id, before_id: None, limit: 10 }), "a number is not enough to read it");
                assert!(w.no(who, R::SendMessage { channel_id: id, content: "x".into(), reply_to: None, attachment_ids: vec![] }));
            }
            match w.ask(who, R::Search { query: "queen".into(), channel_id: None, limit: 10 }).response { A::SearchResults { messages } => assert!(messages.is_empty()), o => panic!("{o:?}") }
        }
        assert!(w.deleted(&w.plain).is_empty() && w.no(&w.plain, R::RestoreChannel { channel_id: ch }) && w.no(&w.plain, R::EraseChannel { channel_id: ch }));
        assert_eq!(w.deleted(&w.helper), ["chess"]);
        channels::delete_category(&w.conn, cat).unwrap();

        let back = w.ask(&w.helper, R::RestoreChannel { channel_id: ch });
        assert!(matches!(&back.events[0], BroadcastEvent { event: ServerEvent::ChannelCreated { channel }, target: EventTarget::Members(all) } if channel.name == "chess" && channel.category_id.is_none() && all.len() == 3));
        assert!(matches!(back.events[1].event, ServerEvent::ForumChanged { on: true, .. }));
        assert!(back.events.iter().any(|e| matches!(&e.event, ServerEvent::AuditEventCreated { event } if event.action == "channel_restored")));
        for id in [ch, thread] { match w.ask(&w.plain, R::FetchHistory { channel_id: id, before_id: None, limit: 10 }).response { A::History { messages } => assert_eq!(messages.len(), 1), o => panic!("{o:?}") } }
        assert!(w.deleted(&w.owner).is_empty() && w.no(&w.owner, R::RestoreChannel { channel_id: ch }));
    }

    #[test]
    fn a_hidden_channel_is_named_only_to_who_could_see_it() {
        let w = World::new();
        let ch = channels::create_channel(&w.conn, "surprise", ChannelType::Text, None, 0).unwrap();
        let everyone = w.count("SELECT id FROM roles WHERE name = '@everyone'") as u64;
        channels::set_channel_override(&w.conn, ch, everyone, 0, permissions::VIEW_CHANNEL).unwrap();
        w.ask(&w.owner, R::DeleteChannel { channel_id: ch });
        assert!(w.deleted(&w.helper).is_empty() && w.no(&w.helper, R::RestoreChannel { channel_id: ch }));
        assert_eq!(w.deleted(&w.owner), ["surprise"]);
        let back = w.ask(&w.owner, R::RestoreChannel { channel_id: ch });
        assert!(matches!(&back.events[0].target, EventTarget::Members(all) if all == &[w.owner.clone()]));
    }

    #[test]
    fn after_its_time_or_when_asked_everything_in_it_is_erased_in_pieces() {
        let w = World::new();
        let now = db::now();
        let make = |name: &str| channels::create_channel(&w.conn, name, ChannelType::Text, None, 0).unwrap();
        let (ch, other, stays, old) = (make("chess"), make("draughts"), make("stays"), make("from before"));
        for n in 0..(AT_ONCE + 5) { messages::insert_message_with_ts(&w.conn, ch, &w.plain, "queen", None, n as u64).unwrap(); }
        for id in [other, stays, old] { messages::insert_message_with_ts(&w.conn, id, &w.plain, "rook", None, 9).unwrap(); }
        for id in [ch, other] { w.conn.execute("INSERT INTO plans (owner, private, channel_id, what, every, times, next) VALUES (x'00', 0, ?1, 'x', 'x', '', 1)", [id as i64]).unwrap(); }
        // One that was deleted by a server without `deleted_channels` gets its time from now.
        channels::soft_delete_channel(&w.conn, old).unwrap();
        for id in [ch, other] { w.ask(&w.owner, R::DeleteChannel { channel_id: id }); }
        let left = |id: u64| w.count(&format!("SELECT COUNT(*) FROM messages WHERE channel_id = {id}"));
        sweep(&w.conn, now + KEPT_SECS - 60).unwrap();
        assert_eq!((left(ch), left(other), left(old)), (AT_ONCE as i64 + 5, 1, 1), "not before its time");
        assert!(w.deleted(&w.owner).contains(&"from before".to_string()));

        w.ask(&w.owner, R::EraseChannel { channel_id: ch });
        assert!(w.no(&w.owner, R::RestoreChannel { channel_id: ch }) && is_erased(&w.conn, ch).unwrap());
        sweep(&w.conn, db::now()).unwrap();
        assert_eq!((left(ch), is_erased(&w.conn, ch).unwrap()), (5, true));
        sweep(&w.conn, db::now()).unwrap();
        assert_eq!((left(ch), left(other), left(stays)), (0, 1, 1));
        assert_eq!(w.count("SELECT COUNT(*) FROM channels WHERE name = 'chess'") + w.count(&format!("SELECT COUNT(*) FROM plans WHERE channel_id = {ch}")), 0);
        for _ in 0..3 { sweep(&w.conn, now + 3 * KEPT_SECS).unwrap(); }
        assert_eq!((left(other), left(old), left(stays)), (0, 0, 1), "each when its time is over");
        assert!(w.deleted(&w.owner).is_empty());
    }
}

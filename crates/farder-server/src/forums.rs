//! Forum channels (docs/modules/forums.md): an ordinary text channel where every message is a post. Its first line is the title, and the
//! answers are in the thread under it, which is there from the start. An app that does not know forums sees a text channel with threads.
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{ChannelType, MessageInfo, PostInfo, ServerEvent};
use rusqlite::{params, Connection, OptionalExtension};

use crate::{channels, db, events::{BroadcastEvent, EventTarget}, messages};

pub const CLOSED: &str = "this post is closed";
const LONGEST_TITLE: usize = 100;
pub const PAGE: u32 = 50;

pub fn is_forum(conn: &Connection, channel_id: u64) -> Result<bool> {
    Ok(conn.query_row("SELECT 1 FROM forums WHERE channel_id = ?1", [channel_id as i64], |_| Ok(())).optional()?.is_some())
}

pub fn list(conn: &Connection) -> Result<Vec<u64>> {
    let mut stmt = conn.prepare("SELECT f.channel_id FROM forums f JOIN channels c ON c.id = f.channel_id WHERE c.deleted = 0 ORDER BY f.channel_id")?;
    let ids = stmt.query_map([], |r| r.get::<_, i64>(0))?.map(|r| r.map(|id| id as u64)).collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

pub fn set(conn: &Connection, channel_id: u64, on: bool) -> Result<()> {
    conn.execute(if on { "INSERT OR IGNORE INTO forums (channel_id) VALUES (?1)" } else { "DELETE FROM forums WHERE channel_id = ?1" }, [channel_id as i64])?;
    Ok(())
}

/// The first line with something in it. Covered words stay out: everybody sees the title.
pub fn title(content: &str) -> String {
    let shown = crate::handlers::without_spoilers(content);
    shown.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Post").chars().take(LONGEST_TITLE).collect()
}

/// Called for every readable message as it is stored, whoever wrote it: in a forum it gets its thread.
pub fn stored(conn: &Connection, channel_id: u64, message_id: u64, content: &str) -> Result<()> {
    if is_forum(conn, channel_id)? { channels::create_thread(conn, &title(content), channel_id, message_id)?; }
    Ok(())
}

/// The forum this thread belongs to, and the message it hangs under.
pub fn of_thread(conn: &Connection, thread_id: u64) -> Result<Option<(u64, u64)>> {
    let Some(start) = channels::get_channel(conn, thread_id)?.filter(|c| c.channel_type == ChannelType::Thread).and_then(|c| c.thread_parent_message_id) else { return Ok(None) };
    let Some(forum) = messages::channel_of(conn, start)? else { return Ok(None) };
    Ok(is_forum(conn, forum)?.then_some((forum, start)))
}

/// Who closed this post, if it is closed.
pub fn closed_by(conn: &Connection, thread_id: u64) -> Result<Option<Vec<u8>>> {
    Ok(conn.query_row("SELECT by_whom FROM closed_posts WHERE thread_id = ?1", [thread_id as i64], |r| r.get(0)).optional()?)
}

pub fn set_closed(conn: &Connection, thread_id: u64, by: Option<&PublicKey>) -> Result<()> {
    match by {
        Some(by) => conn.execute("INSERT OR REPLACE INTO closed_posts (thread_id, by_whom, at) VALUES (?1, ?2, ?3)", params![thread_id as i64, by.as_bytes().as_slice(), db::now() as i64])?,
        None => conn.execute("DELETE FROM closed_posts WHERE thread_id = ?1", [thread_id as i64])?,
    };
    Ok(())
}

/// Pinned ones first, then where somebody wrote last, or (`newest`) the newest posts.
pub fn posts(conn: &Connection, channel_id: u64, newest: bool, skip: u32, limit: u32, viewer: &PublicKey) -> Result<Vec<PostInfo>> {
    // Written before the channel became a forum: no thread yet. The page that shows them makes them, so a long history costs nothing at once.
    let sql = format!(
        "SELECT m.id, t.id, COALESCE((SELECT MAX(r.timestamp) FROM messages r WHERE r.channel_id = t.id AND r.hidden_by IS NULL), m.timestamp) AS last, m.content \
         FROM messages m LEFT JOIN channels t ON t.thread_parent_message_id = m.id AND t.deleted = 0 \
         WHERE m.channel_id = ?1 AND m.hidden_by IS NULL AND m.is_e2ee = 0 ORDER BY m.pinned DESC, {} m.id DESC LIMIT ?2 OFFSET ?3",
        if newest { "" } else { "last DESC," });
    let found: Vec<(i64, Option<i64>, i64, String)> = conn.prepare(&sql)?
        .query_map(params![channel_id as i64, limit.min(PAGE) as i64, skip as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (id, thread, last, content) in found {
        let thread = match thread { Some(t) => t as u64, None => channels::create_thread(conn, &title(&content), channel_id, id as u64)? };
        let Some(message) = messages::get_message(conn, id as u64, viewer)? else { continue };
        out.push(PostInfo { message, last_at: last as u64, closed: closed_by(conn, thread)?.is_some() });
    }
    Ok(out)
}

/// What else to tell when this is told: a thread that went with its message, and what a forum shows.
#[derive(Default)]
pub struct Also {
    pub events: Vec<BroadcastEvent>,
    /// A new answer in a post, with everybody else who wrote there. Only for those of them who may still read the forum (`broadcast_event`).
    pub answer: Option<(u64, MessageInfo, Vec<PublicKey>)>,
}

pub fn also(conn: &Connection, event: &ServerEvent) -> Result<Also> {
    let mut out = Also::default();
    let channel_id = match event {
        ServerEvent::NewMessage { message } | ServerEvent::MessageRestored { message } => message.channel_id,
        ServerEvent::MessageEdited { channel_id, .. } | ServerEvent::MessageDeleted { channel_id, .. }
        | ServerEvent::MessagePinned { channel_id, .. } | ServerEvent::MessageUnpinned { channel_id, .. } => *channel_id,
        _ => return Ok(out),
    };
    if let ServerEvent::MessageDeleted { message_id, .. } = event {
        let gone: Option<i64> = conn.query_row("SELECT id FROM channels WHERE thread_parent_message_id = ?1 AND deleted = 1", [*message_id as i64], |r| r.get(0)).optional()?;
        if let Some(id) = gone { out.events.push(BroadcastEvent { target: EventTarget::Subscribers(channel_id), event: ServerEvent::ChannelDeleted { channel_id: id as u64 } }); }
    }
    let (forum, thread, start) = if is_forum(conn, channel_id)? { (channel_id, 0, 0) } else {
        match of_thread(conn, channel_id)? { Some((forum, start)) => (forum, channel_id, start), None => return Ok(out) }
    };
    out.events.push(BroadcastEvent { target: EventTarget::Subscribers(forum), event: ServerEvent::PostChanged { channel_id: forum, thread_id: thread, closed: closed_by(conn, thread)?.is_some() } });
    if let (ServerEvent::NewMessage { message }, true) = (event, thread != 0) {
        let keys: Vec<Vec<u8>> = conn.prepare("SELECT author FROM messages WHERE id = ?1 UNION SELECT author FROM messages WHERE channel_id = ?2")?
            .query_map(params![start as i64, thread as i64], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        let people = keys.into_iter().filter_map(|k| <[u8; 32]>::try_from(k).ok()).map(PublicKey::from_bytes).filter(|k| *k != message.author).collect();
        out.answer = Some((forum, message.clone(), people));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_up() -> (Connection, u64, PublicKey, PublicKey) {
        let conn = Connection::open_in_memory().unwrap();
        db::init_schema(&conn).unwrap();
        let forum = channels::create_channel(&conn, "help", ChannelType::Text, None, 0).unwrap();
        set(&conn, forum, true).unwrap();
        (conn, forum, PublicKey::from_bytes([1; 32]), PublicKey::from_bytes([2; 32]))
    }
    fn thread(conn: &Connection, message: u64) -> u64 { channels::get_thread_for_message(conn, message).unwrap().unwrap().id }

    #[test]
    fn a_message_in_a_forum_gets_its_thread_and_the_title_hides_what_is_covered() {
        let (conn, forum, ann, _) = set_up();
        let id = messages::insert_message(&conn, forum, &ann, "\n  Who did ||the butler|| do it?  \nLong story", None).unwrap();
        assert_eq!(channels::get_channel(&conn, thread(&conn, id)).unwrap().unwrap().name, "Who did (spoiler) do it?");
        // An answer does not get a thread of its own, and neither does a message elsewhere.
        let t = thread(&conn, id);
        let answer = messages::insert_message(&conn, t, &ann, "yes", None).unwrap();
        assert!(channels::get_thread_for_message(&conn, answer).unwrap().is_none());
        let hall = channels::create_channel(&conn, "hall", ChannelType::Text, None, 0).unwrap();
        let line = messages::insert_message(&conn, hall, &ann, "hello", None).unwrap();
        assert!(channels::get_thread_for_message(&conn, line).unwrap().is_none());
        assert_eq!(title(""), "Post");
        assert_eq!(title(&"x".repeat(500)).len(), 100);
    }

    #[test]
    fn posts_are_listed_where_somebody_wrote_last_with_pinned_ones_first() {
        let (conn, forum, ann, bob) = set_up();
        let post = |text: &str, at: u64| messages::insert_message_with_ts(&conn, forum, &ann, text, None, at).unwrap();
        let (a, b, c) = (post("a", 100), post("b", 200), post("c", 300));
        messages::insert_message_with_ts(&conn, thread(&conn, a), &bob, "answer", None, 400).unwrap();
        messages::pin_message(&conn, b).unwrap();
        let ids = |newest, skip, limit| posts(&conn, forum, newest, skip, limit, &bob).unwrap().iter().map(|p| p.message.id).collect::<Vec<_>>();
        assert_eq!(ids(false, 0, 50), [b, a, c]);
        assert_eq!(ids(true, 0, 50), [b, c, a]);
        assert_eq!((ids(false, 0, 2), ids(false, 2, 2)), (vec![b, a], vec![c]));
        let list = posts(&conn, forum, false, 0, 50, &bob).unwrap();
        assert_eq!((list[1].last_at, list[1].message.thread_message_count, list[1].closed), (400, Some(1), false));
        // Hidden by a moderator: not in the list. A hidden answer does not lift its post either.
        messages::set_hidden(&conn, c, Some(&bob)).unwrap();
        assert_eq!(ids(false, 0, 50), [b, a]);
    }

    #[test]
    fn a_channel_with_a_past_can_become_a_forum_and_go_back() {
        let (conn, forum, ann, _) = set_up();
        set(&conn, forum, false).unwrap();
        let old = messages::insert_message(&conn, forum, &ann, "from before", None).unwrap();
        assert!(channels::get_thread_for_message(&conn, old).unwrap().is_none());
        set(&conn, forum, true).unwrap();
        let list = posts(&conn, forum, false, 0, 50, &ann).unwrap();
        assert_eq!(list[0].message.thread_id, Some(thread(&conn, old)));
        set(&conn, forum, false).unwrap();
        assert_eq!(messages::get_message(&conn, old, &ann).unwrap().unwrap().thread_id, list[0].message.thread_id, "the answers are still there");
    }

    #[test]
    fn a_post_that_is_deleted_takes_its_answers_along_and_the_channel_is_told() {
        let (conn, forum, ann, bob) = set_up();
        let id = messages::insert_message(&conn, forum, &ann, "post", None).unwrap();
        let t = thread(&conn, id);
        let answer = messages::insert_message(&conn, t, &bob, "secret answer", None).unwrap();
        set_closed(&conn, t, Some(&bob)).unwrap();
        messages::delete_message(&conn, id).unwrap();
        assert!(messages::get_message(&conn, answer, &bob).unwrap().is_none());
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'secret'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert!(channels::get_channel(&conn, t).unwrap().is_none() && closed_by(&conn, t).unwrap().is_none());
        let told = also(&conn, &ServerEvent::MessageDeleted { message_id: id, channel_id: forum }).unwrap();
        assert!(matches!(told.events[..], [
            BroadcastEvent { event: ServerEvent::ChannelDeleted { channel_id }, .. }, BroadcastEvent { event: ServerEvent::PostChanged { thread_id: 0, .. }, .. }] if channel_id == t));
        // Messages that go because of their age take theirs along too.
        let old = messages::insert_message_with_ts(&conn, forum, &ann, "old", None, 10).unwrap();
        let late = messages::insert_message(&conn, thread(&conn, old), &bob, "late", None).unwrap();
        messages::delete_messages_before(&conn, forum, 20).unwrap();
        assert!(messages::get_message(&conn, late, &bob).unwrap().is_none());
    }

    #[test]
    fn an_answer_is_told_to_the_others_who_wrote_there() {
        let (conn, forum, ann, bob) = set_up();
        let cid = PublicKey::from_bytes([3; 32]);
        let id = messages::insert_message(&conn, forum, &ann, "post", None).unwrap();
        let t = thread(&conn, id);
        messages::insert_message(&conn, t, &bob, "one", None).unwrap();
        let last = messages::insert_message(&conn, t, &cid, "two", None).unwrap();
        let message = messages::get_message(&conn, last, &cid).unwrap().unwrap();
        let (f, _, people) = also(&conn, &ServerEvent::NewMessage { message }).unwrap().answer.unwrap();
        assert_eq!((f, people), (forum, vec![ann.clone(), bob]));
        // A new post is an ordinary new message in the channel.
        let message = messages::get_message(&conn, id, &ann).unwrap().unwrap();
        assert!(also(&conn, &ServerEvent::NewMessage { message }).unwrap().answer.is_none());
    }
}

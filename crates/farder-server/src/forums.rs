//! Forum channels (docs/modules/forums.md): an ordinary text channel where every message is a post. Its first line is the title, and the
//! answers are in the thread under it, which is there from the start. An app that does not know forums sees a text channel with threads.
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{ChannelType, ForumInfo, MessageInfo, PostInfo, PostLabel, ServerEvent};
use rusqlite::{params, Connection, OptionalExtension};

use crate::{channels, db, events::{BroadcastEvent, EventTarget}, messages};

pub const CLOSED: &str = "this post is closed";
const LONGEST_TITLE: usize = 100;
pub const PAGE: u32 = 50;
pub const STAFF_POSTS: &str = "only moderators start posts here; you can answer in them";
pub const MOST_LABELS: usize = 20;
pub const MOST_ON_A_POST: usize = 5;
const LONGEST_LABEL: usize = 30;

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

pub fn staff_posts(conn: &Connection, channel_id: u64) -> Result<bool> {
    Ok(is_forum(conn, channel_id)? && conn.query_row("SELECT 1 FROM staff_forums WHERE channel_id = ?1", [channel_id as i64], |_| Ok(())).optional()?.is_some())
}

pub fn info(conn: &Connection, channel_id: u64) -> Result<ForumInfo> {
    let labels = conn.prepare("SELECT id, name, staff FROM post_labels WHERE channel_id = ?1 ORDER BY position, id")?
        .query_map([channel_id as i64], |r| Ok(PostLabel { id: r.get(0)?, name: r.get(1)?, staff: r.get(2)? }))?.collect::<rusqlite::Result<_>>()?;
    Ok(ForumInfo { labels, staff_posts: staff_posts(conn, channel_id)? })
}

/// `Err` inside: why not, for the person who asked.
pub fn change(conn: &Connection, channel_id: u64, new: &ForumInfo) -> Result<Result<(), &'static str>> {
    let names: Vec<String> = new.labels.iter().map(|l| l.name.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
    if names.len() > MOST_LABELS { return Ok(Err("a forum has at most 20 labels")); }
    if names.iter().any(|n| n.is_empty() || n.chars().count() > LONGEST_LABEL) { return Ok(Err("a label has 1 to 30 letters")); }
    if names.iter().map(|n| n.to_lowercase()).collect::<std::collections::HashSet<_>>().len() < names.len() { return Ok(Err("there are two labels with the same name")); }
    let had: Vec<i64> = info(conn, channel_id)?.labels.iter().map(|l| l.id).collect();
    let tx = conn.unchecked_transaction()?;
    for id in had.iter().filter(|id| !new.labels.iter().any(|l| l.id == **id)) {
        tx.execute("DELETE FROM labels_of_posts WHERE label_id = ?1", [id])?;
        tx.execute("DELETE FROM post_labels WHERE id = ?1", [id])?;
    }
    for (at, (label, name)) in new.labels.iter().zip(&names).enumerate() {
        if label.id == 0 { tx.execute("INSERT INTO post_labels (channel_id, name, staff, position) VALUES (?1, ?2, ?3, ?4)", params![channel_id as i64, name, label.staff, at as i64])?; }
        // One that somebody else removed in the meantime stays away.
        else { tx.execute("UPDATE post_labels SET name = ?1, staff = ?2, position = ?3 WHERE id = ?4 AND channel_id = ?5", params![name, label.staff, at as i64, label.id, channel_id as i64])?; }
    }
    tx.execute(if new.staff_posts { "INSERT OR IGNORE INTO staff_forums (channel_id) VALUES (?1)" } else { "DELETE FROM staff_forums WHERE channel_id = ?1" }, [channel_id as i64])?;
    tx.commit()?;
    Ok(Ok(()))
}

/// The channel is gone for good.
pub fn forget(conn: &Connection, channel_id: u64) -> Result<()> {
    set(conn, channel_id, false)?;
    change(conn, channel_id, &ForumInfo::default())?.map_err(anyhow::Error::msg)
}

fn labels_of(conn: &Connection, message_id: u64) -> Result<Vec<i64>> {
    Ok(conn.prepare("SELECT o.label_id FROM labels_of_posts o JOIN post_labels l ON l.id = o.label_id WHERE o.message_id = ?1 ORDER BY l.position, l.id")?
        .query_map([message_id as i64], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

/// `Err` inside: why not. A `staff` label stays as it is unless a moderator changes it.
pub fn label(conn: &Connection, forum: u64, message_id: u64, labels: &[i64], moderates: bool) -> Result<Result<(), &'static str>> {
    let (known, had) = (info(conn, forum)?.labels, labels_of(conn, message_id)?);
    let labels: std::collections::BTreeSet<i64> = labels.iter().copied().collect();
    if labels.len() > MOST_ON_A_POST { return Ok(Err("a post has at most 5 labels")); }
    if labels.iter().any(|id| !known.iter().any(|l| l.id == *id)) { return Ok(Err("one of these labels is not there any more")); }
    if !moderates && known.iter().any(|l| l.staff && had.contains(&l.id) != labels.contains(&l.id)) { return Ok(Err("only moderators give or take this label")); }
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM labels_of_posts WHERE message_id = ?1", [message_id as i64])?;
    for id in labels { tx.execute("INSERT INTO labels_of_posts (message_id, label_id) VALUES (?1, ?2)", params![message_id as i64, id])?; }
    tx.commit()?;
    Ok(Ok(()))
}

/// Said so with `FollowPost`: yes or no. `None`: never said, so it counts whether they wrote there.
pub fn follow(conn: &Connection, thread_id: u64, member: &PublicKey, on: bool) -> Result<()> {
    conn.execute("INSERT OR REPLACE INTO post_follows (thread_id, member, is_on) VALUES (?1, ?2, ?3)", params![thread_id as i64, member.as_bytes().as_slice(), on])?;
    Ok(())
}

/// Everybody who hears of a new answer: who wrote there and who follows, without who said no.
fn followers(conn: &Connection, thread_id: u64, start: u64) -> Result<Vec<PublicKey>> {
    let keys: Vec<Vec<u8>> = conn.prepare("SELECT author FROM messages WHERE id = ?1 UNION SELECT author FROM messages WHERE channel_id = ?2 UNION SELECT member FROM post_follows WHERE thread_id = ?2 AND is_on = 1 \
         EXCEPT SELECT member FROM post_follows WHERE thread_id = ?2 AND is_on = 0")?
        .query_map(params![start as i64, thread_id as i64], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(keys.into_iter().filter_map(|k| <[u8; 32]>::try_from(k).ok()).map(PublicKey::from_bytes).collect())
}

/// The post that started this thread is deleted.
pub fn post_gone(conn: &Connection, thread_id: u64, message_id: u64) -> Result<()> {
    set_closed(conn, thread_id, None)?;
    conn.execute("DELETE FROM labels_of_posts WHERE message_id = ?1", [message_id as i64])?;
    conn.execute("DELETE FROM post_follows WHERE thread_id = ?1", [thread_id as i64])?;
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
pub fn posts(conn: &Connection, channel_id: u64, newest: bool, skip: u32, limit: u32, label: Option<i64>, viewer: &PublicKey) -> Result<Vec<PostInfo>> {
    find(conn, channel_id, newest, skip, limit, label, None, viewer)
}

pub fn post(conn: &Connection, channel_id: u64, message_id: u64, viewer: &PublicKey) -> Result<Vec<PostInfo>> {
    find(conn, channel_id, true, 0, 1, None, Some(message_id), viewer)
}

#[allow(clippy::too_many_arguments)]
fn find(conn: &Connection, channel_id: u64, newest: bool, skip: u32, limit: u32, label: Option<i64>, only: Option<u64>, viewer: &PublicKey) -> Result<Vec<PostInfo>> {
    // Written before the channel became a forum: no thread yet. The page that shows them makes them, so a long history costs nothing at once.
    let sql = format!(
        "SELECT m.id, t.id, COALESCE((SELECT MAX(r.timestamp) FROM messages r WHERE r.channel_id = t.id AND r.hidden_by IS NULL), m.timestamp) AS last, m.content, \
         COALESCE((SELECT MAX(r.id) FROM messages r WHERE r.channel_id = t.id AND r.hidden_by IS NULL), m.id) AS latest \
         FROM messages m LEFT JOIN channels t ON t.thread_parent_message_id = m.id AND t.deleted = 0 \
         WHERE m.channel_id = ?1 AND m.hidden_by IS NULL AND m.is_e2ee = 0 AND (?4 IS NULL OR EXISTS (SELECT 1 FROM labels_of_posts o WHERE o.message_id = m.id AND o.label_id = ?4)) AND (?5 IS NULL OR m.id = ?5) ORDER BY m.pinned DESC, {} m.id DESC LIMIT ?2 OFFSET ?3",
        if newest { "" } else { "last DESC, latest DESC," }); // `latest`: times are whole seconds
    let found: Vec<(i64, Option<i64>, i64, String)> = conn.prepare(&sql)?
        .query_map(params![channel_id as i64, limit.min(PAGE) as i64, skip as i64, label, only.map(|id| id as i64)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (id, thread, last, content) in found {
        let thread = match thread { Some(t) => t as u64, None => channels::create_thread(conn, &title(&content), channel_id, id as u64)? };
        let Some(message) = messages::get_message(conn, id as u64, viewer)? else { continue };
        out.push(PostInfo { message, last_at: last as u64, closed: closed_by(conn, thread)?.is_some(), labels: labels_of(conn, id as u64)?, following: followers(conn, thread, id as u64)?.contains(viewer) });
    }
    Ok(out)
}

/// What else to tell when this is told: a thread that went with its message, and what a forum shows.
#[derive(Default)]
pub struct Also {
    pub events: Vec<BroadcastEvent>,
    /// A new answer in a post, with everybody else who wrote there or follows it. Only for those of them who may still read the forum (`broadcast_event`).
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
        let people = followers(conn, thread, start)?.into_iter().filter(|k| *k != message.author).collect();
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
        let ids = |newest, skip, limit| posts(&conn, forum, newest, skip, limit, None, &bob).unwrap().iter().map(|p| p.message.id).collect::<Vec<_>>();
        assert_eq!(ids(false, 0, 50), [b, a, c]);
        assert_eq!(ids(true, 0, 50), [b, c, a]);
        assert_eq!((ids(false, 0, 2), ids(false, 2, 2)), (vec![b, a], vec![c]));
        let list = posts(&conn, forum, false, 0, 50, None, &bob).unwrap();
        assert_eq!((list[1].last_at, list[1].message.thread_message_count, list[1].closed), (400, Some(1), false));
        // An answer in the same second as a newer post still lifts its post.
        let d = post("d", 500);
        messages::insert_message_with_ts(&conn, thread(&conn, c), &bob, "quick", None, 500).unwrap();
        assert_eq!(ids(false, 0, 50), [b, c, d, a]);
        messages::delete_message(&conn, d).unwrap();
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
        let list = posts(&conn, forum, false, 0, 50, None, &ann).unwrap();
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
    fn who_follows_a_post_hears_of_answers_and_who_said_no_does_not() {
        let (conn, forum, ann, bob) = set_up();
        let cid = PublicKey::from_bytes([3; 32]);
        let id = messages::insert_message(&conn, forum, &ann, "post", None).unwrap();
        let t = thread(&conn, id);
        let told = || {
            let n = messages::insert_message(&conn, t, &bob, "one", None).unwrap();
            let message = messages::get_message(&conn, n, &bob).unwrap().unwrap();
            also(&conn, &ServerEvent::NewMessage { message }).unwrap().answer.unwrap().2
        };
        let follows = |who: &PublicKey| posts(&conn, forum, false, 0, 50, None, who).unwrap()[0].following;
        assert_eq!((told(), follows(&ann), follows(&bob), follows(&cid)), (vec![ann.clone()], true, true, false));
        follow(&conn, t, &cid, true).unwrap();
        follow(&conn, t, &ann, false).unwrap();
        assert_eq!((told(), follows(&ann), follows(&cid)), (vec![cid.clone()], false, true));
        messages::insert_message(&conn, t, &ann, "writing again is not following again", None).unwrap();
        assert_eq!(told(), vec![cid]);
        messages::delete_message(&conn, id).unwrap();
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM post_follows", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn labels_are_made_given_filtered_by_and_go_with_what_they_belong_to() {
        let (conn, forum, ann, _) = set_up();
        let l = |id: i64, name: &str, staff: bool| PostLabel { id, name: name.into(), staff };
        let set_to = |labels: Vec<PostLabel>| change(&conn, forum, &ForumInfo { labels, staff_posts: false }).unwrap();
        assert!(set_to(vec![l(0, " bug  report ", false), l(0, "Solved", true)]).is_ok());
        let made = info(&conn, forum).unwrap().labels;
        let (bug, solved) = (made[0].id, made[1].id);
        assert_eq!(made[0].name, "bug report");
        assert!(set_to(vec![l(0, "a", false), l(0, "A", false)]).is_err() && set_to(vec![l(0, " ", false)]).is_err() && set_to(vec![l(0, &"x".repeat(31), false)]).is_err());
        assert_eq!(info(&conn, forum).unwrap().labels, made, "nothing changed");

        let post = |text: &str| messages::insert_message(&conn, forum, &ann, text, None).unwrap();
        let (a, b) = (post("a"), post("b"));
        assert!(label(&conn, forum, a, &[bug, bug], false).unwrap().is_ok());
        assert_eq!(label(&conn, forum, a, &[bug, solved], false).unwrap(), Err("only moderators give or take this label"));
        assert!(label(&conn, forum, a, &[bug, solved], true).unwrap().is_ok());
        assert!(label(&conn, forum, a, &[bug], false).unwrap().is_err(), "nor take it away");
        assert!(label(&conn, forum, a, &[solved], false).unwrap().is_ok());
        assert!(label(&conn, forum, b, &[999], true).unwrap().is_err());
        let with = |x| posts(&conn, forum, false, 0, 50, x, &ann).unwrap().iter().map(|p| (p.message.id, p.labels.clone())).collect::<Vec<_>>();
        assert_eq!((with(None), with(Some(solved)), with(Some(bug))), (vec![(b, vec![]), (a, vec![solved])], vec![(a, vec![solved])], vec![]));

        // Other order, other name: the posts keep theirs. Left out: gone from the posts.
        assert!(set_to(vec![l(solved, "Done", true), l(bug, "bug report", false)]).is_ok());
        assert_eq!((info(&conn, forum).unwrap().labels[0].name.as_str(), with(Some(solved)).len()), ("Done", 1));
        assert!(set_to(vec![l(bug, "bug report", false)]).is_ok());
        assert_eq!(with(None), vec![(b, vec![]), (a, vec![])]);
        label(&conn, forum, a, &[bug], false).unwrap().unwrap();
        messages::delete_message(&conn, a).unwrap();
        let left = |table: &str| conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(left("labels_of_posts"), 0);
        forget(&conn, forum).unwrap();
        assert_eq!(left("post_labels"), 0);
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

//! Levels: how much somebody takes part, by the minutes in which they wrote (docs/modules/levels.md). Off until it is switched on.
//!
//! Only the total is kept, never when or where or what. By the server's clock, and only after a message was accepted and stored: what is brought
//! back from the history at a start does not count again.
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{ChannelType, LevelRow, LevelSettings, Levels, ServerEvent};
use rusqlite::{params, Connection, OptionalExtension};

use crate::{cards::{self, Answer}, channels, db, events::{BroadcastEvent, EventTarget}, helpers, members, messages, rules::{self, Here}};

const SHOWN: u32 = 100;
const MOST_ROLES: usize = 20;
const TOP: u32 = 200;

/// The minutes that make a level: 10, 30, 60, 100, 150 and so on.
pub fn needed(level: u32) -> u64 { 5 * level as u64 * (level as u64 + 1) }
pub fn level(points: u64) -> u32 { (0..TOP).take_while(|l| needed(l + 1) <= points).count() as u32 }

/// Checks what somebody chose and puts it in order. Roles that people have earned already are given at once.
pub fn set(conn: &Connection, by: &PublicKey, is_owner: bool, old: &LevelSettings, mut new: LevelSettings) -> Answer<LevelSettings> {
    new.text = new.text.trim().to_string();
    if new.text.chars().count() > 1000 { return Ok(Err("a text can have at most 1000 letters".into())); }
    if let Some(c) = new.channel { if !cards::open_to_the_server(conn, c)? { return Ok(Err("the server can only write in an ordinary channel that is not encrypted".into())); } }
    new.roles.sort_unstable();
    new.roles.dedup();
    if new.roles.len() > MOST_ROLES { return Ok(Err(format!("at most {MOST_ROLES} roles"))); }
    if new.roles.iter().any(|(l, _)| !(1..=TOP).contains(l)) { return Ok(Err(format!("choose a level from 1 to {TOP}"))); }
    new.quiet.sort_unstable();
    new.quiet.dedup();
    if new.quiet.len() > 200 { return Ok(Err("too many channels".into())); }
    // What somebody higher up chose before may stay, at the level they chose.
    let added: Vec<(u32, u64)> = new.roles.iter().filter(|r| !old.roles.contains(r)).copied().collect();
    if let Err(why) = cards::may_offer(conn, by, is_owner, &added.iter().map(|r| r.1).collect::<Vec<_>>())? { return Ok(Err(why)); }
    if new.on { for (l, role) in if old.on { &added } else { &new.roles } {
        if cards::free_role(conn, *role)?.is_none() { continue; }
        conn.execute("INSERT OR IGNORE INTO member_roles (member_key, role_id) SELECT l.public_key, ?1 FROM levels l JOIN members m ON m.public_key = l.public_key WHERE l.points >= ?2 AND l.hidden = 0", params![*role as i64, needed(*l) as i64])?;
    } }
    Ok(Ok(new))
}

/// Somebody has written something that is stored now.
pub fn wrote(conn: &Connection, here: Here, who: &PublicKey, channel: u64) -> Vec<BroadcastEvent> {
    // It never stops the message that set it off.
    count(conn, here, who, channel, db::now() / 60).unwrap_or_else(|e| { tracing::warn!("levels failed: {e}"); vec![] })
}

fn count(conn: &Connection, here: Here, who: &PublicKey, channel: u64, minute: u64) -> Result<Vec<BroadcastEvent>> {
    let set = helpers::get(conn)?.levels;
    if !set.on { return Ok(vec![]); }
    // A thread belongs to the channel it is in. Private chats, groups and tickets are nobody's business.
    let Some(c) = channels::get_channel(conn, channel)? else { return Ok(vec![]) };
    let home = match c.thread_parent_message_id { Some(m) => messages::channel_of(conn, m)?.unwrap_or(channel), None => channel };
    if c.channel_type == ChannelType::Dm || set.quiet.contains(&home) || rules::passing(conn, who) || !rules::is_person(conn, who)? { return Ok(vec![]); }
    let key = who.as_bytes().as_slice();
    let new = conn.execute(
        "INSERT INTO levels (public_key, points, minute, hidden) VALUES (?1, 1, ?2, 0) ON CONFLICT(public_key) DO UPDATE SET points = points + 1, minute = ?2 WHERE hidden = 0 AND minute != ?2",
        params![key, minute as i64])?;
    if new == 0 { return Ok(vec![]); }
    let points = conn.query_row("SELECT points FROM levels WHERE public_key = ?1", [key], |r| r.get::<_, i64>(0))? as u64;
    let now = level(points);
    if now == level(points - 1) { return Ok(vec![]); }
    let mut events = Vec::new();
    for (_, role) in set.roles.iter().filter(|(l, _)| *l == now) {
        if cards::free_role(conn, *role)?.is_none() || members::get_member_role_ids(conn, who)?.contains(role) { continue; }
        members::assign_role(conn, who, *role)?;
        events = vec![BroadcastEvent { target: EventTarget::All, event: ServerEvent::PermissionsChanged }];
    }
    if let Some(to) = set.channel.filter(|_| !set.text.is_empty()) {
        let name = helpers::name_of(conn, who, Some(to))?;
        events.extend(helpers::write(conn, Some(to), &helpers::with_words(&set.text, &[("{name}", &name), ("{level}", &now.to_string()), ("{server}", here.server)]))?);
    }
    Ok(events)
}

/// Everybody who can be seen in the list. Who left, was banned, or does not want to be counted is not.
const LISTED: &str = "FROM levels l JOIN members m ON m.public_key = l.public_key WHERE l.points > 0 AND l.hidden = 0 AND m.banned = 0 AND m.revoked = 0";

/// The list, and the place of `about`.
pub fn get(conn: &Connection, me: &PublicKey, about: &PublicKey) -> Result<Levels> {
    if !helpers::get(conn)?.levels.on { return Ok(Levels::default()); }
    let row = |key: Vec<u8>, points: i64, place: u32| -> Option<LevelRow> {
        let (points, who) = (points as u64, PublicKey::from_bytes(key.try_into().ok()?));
        let level = level(points);
        Some(LevelRow { who, points, level, place, next: needed(level + 1) })
    };
    let mut stmt = conn.prepare_cached(&format!("SELECT l.public_key, l.points {LISTED} ORDER BY l.points DESC, m.joined_at, l.public_key LIMIT {SHOWN}"))?;
    let found = stmt.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut top: Vec<LevelRow> = Vec::new();
    for (i, (k, p)) in found.into_iter().enumerate() {
        // The same minutes are the same place.
        let place = top.last().filter(|t| t.points == p as u64).map_or(i as u32 + 1, |t| t.place);
        top.extend(row(k, p, place));
    }
    let of = |who: &PublicKey| -> Result<Option<LevelRow>> {
        let points: Option<i64> = conn.query_row(&format!("SELECT l.points {LISTED} AND l.public_key = ?1"), [who.as_bytes().as_slice()], |r| r.get(0)).optional()?;
        let Some(points) = points else { return Ok(None) };
        let before: i64 = conn.query_row(&format!("SELECT COUNT(*) {LISTED} AND l.points > ?1"), [points], |r| r.get(0))?;
        Ok(row(who.as_bytes().to_vec(), points, before as u32 + 1))
    };
    let hidden = conn.query_row("SELECT hidden FROM levels WHERE public_key = ?1", [me.as_bytes().as_slice()], |r| r.get(0)).optional()?.unwrap_or(false);
    Ok(Levels { on: true, about: of(about)?, top, hidden })
}

/// Do not count me: what was counted goes at once. Counting again starts with nothing.
pub fn hide(conn: &Connection, me: &PublicKey, hidden: bool) -> Result<()> {
    conn.execute("INSERT INTO levels (public_key, points, minute, hidden) VALUES (?1, 0, 0, ?2) ON CONFLICT(public_key) DO UPDATE SET hidden = ?2, points = CASE WHEN ?2 THEN 0 ELSE points END, minute = CASE WHEN ?2 THEN 0 ELSE minute END",
        params![me.as_bytes().as_slice(), hidden])?;
    Ok(())
}

/// Everybody starts with nothing. Whoever does not want to be counted stays so.
pub fn start_over(conn: &Connection) -> Result<()> { conn.execute("DELETE FROM levels WHERE hidden = 0", [])?; Ok(()) }

/// They are not a member any more, or their data goes.
pub fn forget(conn: &Connection, who: &PublicKey) -> Result<()> { conn.execute("DELETE FROM levels WHERE public_key = ?1", [who.as_bytes().as_slice()])?; Ok(()) }

#[cfg(test)]
mod tests {
    use super::*;
    use farder_crypto::identity::Keypair;
    use farder_protocol::server::HelperChange;

    #[test]
    fn levels_get_further_apart() {
        assert_eq!([0, 9, 10, 29, 30, 59, 60, 99, 100].map(level), [0, 0, 1, 1, 2, 2, 3, 3, 4]);
        assert_eq!(level(u64::MAX), TOP);
    }

    #[test]
    fn a_minute_counts_once_and_a_level_brings_words_and_a_role() {
        let conn = db::open_in_memory().unwrap();
        let person = |name: &str| { let k = Keypair::generate().public_key(); members::register_member(&conn, &k, name).unwrap(); k };
        let (owner, ann, bob) = (person("Owner"), person("Ann"), person("Bob"));
        let make = |n, t| channels::create_channel(&conn, n, t, None, 0).unwrap();
        let (hall, bots, dm) = (make("hall", ChannelType::Text), make("bots", ChannelType::Text), make("dm", ChannelType::Dm));
        let role = members::create_role(&conn, "Regular", 0, None, 1, false, false).unwrap();
        let admin = members::create_role(&conn, "Admin", crate::permissions::MANAGE_SERVER, None, 2, false, false).unwrap();
        let here = Here { server: "Home", owner: Some(&owner) };
        let go = |who: &PublicKey, c: u64, m: u64| count(&conn, here, who, c, m).unwrap();
        let said = |e: &[BroadcastEvent]| e.iter().filter_map(|e| match &e.event { ServerEvent::NewMessage { message } => Some(message.content.clone()), _ => None }).collect::<Vec<_>>();
        let points = |who: &PublicKey| get(&conn, who, who).unwrap().about.map(|r| r.points);
        let change = |s: LevelSettings| helpers::set(&conn, &owner, true, HelperChange::Levels(s)).unwrap();

        go(&ann, hall, 1);
        assert_eq!((points(&ann), get(&conn, &ann, &ann).unwrap()), (None, Levels::default()), "off");
        let set = LevelSettings { on: true, channel: Some(hall), text: "{name} is level {level} at {server}".into(), roles: vec![(1, role)], quiet: vec![bots] };
        assert!(change(LevelSettings { roles: vec![(1, admin)], ..set.clone() }).is_err(), "never a role with power");
        assert!(change(LevelSettings { channel: Some(dm), ..set.clone() }).is_err() && change(LevelSettings { roles: vec![(0, role)], ..set.clone() }).is_err());
        change(set.clone()).unwrap();
        for m in 1..=9 { for _ in 0..3 { assert!(go(&ann, hall, m).is_empty()); } }
        for c in [bots, dm, 999] { go(&ann, c, 20); }
        assert_eq!(points(&ann), Some(9), "each minute once, and only where it counts");
        let e = go(&ann, hall, 10);
        assert_eq!(said(&e), ["Ann is level 1 at Home"]);
        assert!(matches!(e[0].event, ServerEvent::PermissionsChanged) && members::get_member_role_ids(&conn, &ann).unwrap().contains(&role));
        members::unassign_role(&conn, &ann, role).unwrap();
        go(&ann, hall, 11);
        assert!(!members::get_member_role_ids(&conn, &ann).unwrap().contains(&role), "taken away by hand, it stays away");

        for m in 1..=12 { go(&bob, hall, m); }
        go(&ann, hall, 12);
        let l = get(&conn, &ann, &bob).unwrap();
        assert_eq!(l.top.iter().map(|r| (r.points, r.level, r.place, r.next)).collect::<Vec<_>>(), [(12, 1, 1, 30), (12, 1, 1, 30)], "as many are the same place");
        assert_eq!(l.about.unwrap().who, bob);

        // Not me.
        hide(&conn, &bob, true).unwrap();
        go(&bob, hall, 13);
        let l = get(&conn, &bob, &bob).unwrap();
        assert!(l.hidden && l.about.is_none() && l.top.len() == 1);
        // A role added later is for those who are there already, not for whoever hides.
        let second = members::create_role(&conn, "Second", 0, None, 1, false, false).unwrap();
        change(LevelSettings { roles: vec![(1, role), (1, second)], ..set.clone() }).unwrap();
        assert_eq!([&ann, &bob].map(|w| members::get_member_role_ids(&conn, w).unwrap().contains(&second)), [true, false]);
        assert!(!members::get_member_role_ids(&conn, &ann).unwrap().contains(&role), "and the old one is not given again");
        start_over(&conn).unwrap();
        hide(&conn, &ann, false).unwrap();
        assert_eq!((points(&ann), get(&conn, &bob, &bob).unwrap().hidden), (None, true));
        hide(&conn, &bob, false).unwrap();
        go(&bob, hall, 14);
        assert_eq!(points(&bob), Some(1));
        members::remove_member(&conn, &bob).unwrap();
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM levels WHERE public_key = ?1", [bob.as_bytes().as_slice()], |r| r.get::<_, i64>(0)).unwrap(), 0, "who leaves is forgotten");
    }

    #[test]
    fn no_bots_and_no_guests() {
        let conn = db::open_in_memory().unwrap();
        let hall = channels::create_channel(&conn, "hall", ChannelType::Text, None, 0).unwrap();
        let owner = Keypair::generate().public_key();
        members::register_member(&conn, &owner, "Owner").unwrap();
        helpers::set(&conn, &owner, true, HelperChange::Levels(LevelSettings { on: true, ..Default::default() })).unwrap().unwrap();
        let bot = crate::bots::get_or_create_system_identity(&conn).unwrap();
        let guest = Keypair::generate().public_key();
        members::register_member(&conn, &guest, "Guest").unwrap();
        conn.execute("UPDATE members SET guest_expires_at = ?2 WHERE public_key = ?1", params![guest.as_bytes().as_slice(), db::now() as i64 + 900]).unwrap();
        for w in [&bot, &guest, &owner] { count(&conn, Here { server: "", owner: None }, w, hall, 5).unwrap(); }
        assert_eq!(get(&conn, &owner, &owner).unwrap().top.iter().map(|r| r.who.clone()).collect::<Vec<_>>(), [owner]);
    }
}

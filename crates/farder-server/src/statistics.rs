//! Statistics for whoever runs the server (docs/modules/statistics.md). Counted when somebody asks, from the messages that are there anyway:
//! nothing is written down for it, and the answer names nobody.
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{ChannelType, DayCount, Statistics};
use rusqlite::{params, Connection};
use std::collections::{HashMap, HashSet};

use crate::{bots, channels, handlers, members};

pub const MOST_DAYS: u32 = 90;
const BUSIEST: usize = 10;
const DAY: i64 = 86_400;

/// The last `days` days, the running one included. A day begins at midnight of a clock that is `ahead` minutes before UTC.
/// Only channels that `who` can see, and only what people wrote.
pub fn get(conn: &Connection, who: &PublicKey, is_owner: bool, days: u32, ahead: i32, now: u64) -> Result<Statistics> {
    let days = days.clamp(1, MOST_DAYS) as i64;
    let shift = ahead.clamp(-14 * 60, 14 * 60) as i64 * 60;
    let day_of = |ts: i64| (ts + shift).div_euclid(DAY);
    let (today, first) = (day_of(now as i64), day_of(now as i64) - days + 1);
    let begin = first * DAY - shift;
    let mut out = Statistics { days: vec![DayCount::default(); days as usize], hours: vec![0; 24], ..Default::default() };

    let bot = |key: &[u8; 32]| -> Result<bool> {
        let k = PublicKey::from_bytes(*key);
        // Somebody who left was a person here all the same.
        Ok(members::get_member(conn, &k)?.is_some_and(|m| m.is_bot) || members::is_program(conn, &k) || bots::is_system_identity(conn, &k)?)
    };
    let mut bots: HashMap<[u8; 32], bool> = HashMap::new();
    let mut busy: HashMap<u64, u32> = HashMap::new();
    let mut seen: HashMap<u64, bool> = HashMap::new();
    let mut wrote: HashSet<(i64, [u8; 32])> = HashSet::new();
    let mut everybody: HashSet<[u8; 32]> = HashSet::new();

    // A thread belongs to the channel it is in.
    let mut places = conn.prepare_cached("SELECT c.id, COALESCE(m.channel_id, c.id) FROM channels c LEFT JOIN messages m ON m.id = c.thread_parent_message_id WHERE c.deleted = 0 AND c.channel_type != 'dm'")?;
    let places = places.query_map([], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut lines = conn.prepare_cached("SELECT author, timestamp FROM messages WHERE channel_id = ?1 AND timestamp >= ?2 AND author_badge IS NULL")?;
    for (place, home) in places {
        let ok = match seen.get(&home) {
            Some(ok) => *ok,
            None => {
                let ok = channels::get_channel(conn, home)?.is_some_and(|c| c.channel_type != ChannelType::Dm) && handlers::channel_visible(conn, who, home, is_owner)?;
                seen.insert(home, ok);
                ok
            }
        };
        if !ok { continue; }
        let mut rows = lines.query(params![place as i64, begin - days * DAY])?;
        while let Some(r) = rows.next()? {
            let (Ok(author), ts) = (<[u8; 32]>::try_from(r.get::<_, Vec<u8>>(0)?), r.get::<_, i64>(1)?) else { continue };
            let is_bot = match bots.get(&author) { Some(b) => *b, None => { let b = bot(&author)?; bots.insert(author, b); b } };
            if is_bot { continue; }
            let day = day_of(ts);
            if day < first { out.messages_before += 1; continue; }
            // A clock that ran ahead: not in this list.
            if day > today { continue; }
            out.messages += 1;
            out.days[(day - first) as usize].messages += 1;
            out.hours[((ts + shift).rem_euclid(DAY) / 3600) as usize] += 1;
            *busy.entry(home).or_default() += 1;
            if wrote.insert((day, author)) { out.days[(day - first) as usize].people += 1; }
            everybody.insert(author);
        }
    }
    out.people = everybody.len() as u32;
    let mut busy: Vec<(u64, u32)> = busy.into_iter().collect();
    busy.sort_unstable_by_key(|(id, n)| (std::cmp::Reverse(*n), *id));
    busy.truncate(BUSIEST);
    out.channels = busy;

    let mut joined = conn.prepare_cached("SELECT joined_at FROM members WHERE banned = 0 AND revoked = 0 AND is_bot = 0 AND program = 0 AND guest_expires_at IS NULL")?;
    for ts in joined.query_map([], |r| r.get::<_, i64>(0))? {
        out.members += 1;
        let day = day_of(ts?);
        if (first..=today).contains(&day) { out.days[(day - first) as usize].joined += 1; }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db, messages};
    use farder_crypto::identity::Keypair;

    #[test]
    fn what_people_wrote_by_day_hour_and_channel() {
        let conn = db::open_in_memory().unwrap();
        let person = |name: &str| { let k = Keypair::generate().public_key(); members::register_member(&conn, &k, name).unwrap(); k };
        let (ann, bob) = (person("Ann"), person("Bob"));
        let text = |name: &str| channels::create_channel(&conn, name, ChannelType::Text, None, 0).unwrap();
        let (hall, quiet) = (text("hall"), text("quiet"));
        let now = 20_000 * DAY + 10 * 3600; // ten in the morning
        let say = |who: &PublicKey, place: u64, at: i64| {
            let id = messages::insert_message(&conn, place, who, "x", None).unwrap();
            conn.execute("UPDATE messages SET timestamp = ?2 WHERE id = ?1", params![id as i64, at]).unwrap();
            id
        };
        conn.execute("UPDATE members SET joined_at = ?1", [now - 100 * DAY]).unwrap();
        conn.execute("UPDATE members SET joined_at = ?2 WHERE public_key = ?1", params![bob.as_bytes().as_slice(), now - DAY]).unwrap();
        let start = say(&ann, hall, now);
        say(&ann, hall, now - 60);
        say(&bob, hall, now - DAY);
        let thread = channels::create_thread(&conn, "t", hall, start).unwrap();
        say(&bob, thread, now);
        say(&bob, quiet, now - 6 * DAY);
        say(&bob, quiet, now - 7 * DAY); // the week before
        say(&bob, quiet, now - 14 * DAY); // before that
        let bot = bots::get_or_create_system_identity(&conn).unwrap();
        say(&bot, hall, now);

        let s = get(&conn, &ann, true, 7, 0, now as u64).unwrap();
        assert_eq!((s.messages, s.messages_before, s.people, s.members), (5, 1, 2, 2));
        assert_eq!(s.days.iter().map(|d| (d.messages, d.people, d.joined)).collect::<Vec<_>>(), [(1, 1, 0), (0, 0, 0), (0, 0, 0), (0, 0, 0), (0, 0, 0), (1, 1, 1), (3, 2, 0)]);
        assert_eq!(s.channels, [(hall, 4), (quiet, 1)], "a thread counts for its channel");
        assert_eq!((s.hours[10], s.hours[9], s.hours.iter().sum::<u32>()), (4, 1, 5));
        // Fifteen hours... at most fourteen: there it is midnight, so the message a minute earlier was yesterday.
        let s = get(&conn, &ann, true, 7, 15 * 60, now as u64).unwrap();
        assert_eq!((s.days[6].messages, s.days[5].messages, s.hours[0], s.hours[23]), (2, 2, 4, 1));
        // Who leaves was here all the same.
        members::remove_member(&conn, &bob).unwrap();
        let s = get(&conn, &ann, true, 7, 0, now as u64).unwrap();
        assert_eq!((s.messages, s.people, s.members), (5, 2, 1));
        assert_eq!(get(&conn, &ann, true, 100_000, 0, now as u64).unwrap().days.len(), MOST_DAYS as usize);
    }
}

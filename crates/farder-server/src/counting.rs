//! A channel where people count together: 1, 2, 3 and so on, nobody twice in a row (docs/modules/helpers.md).
//!
//! What does not fit is refused before it is stored. A wrong number is let through where it ends the game, so that everybody sees it.
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::Counting;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::{cards::{self, Answer}, db, events::BroadcastEvent, helpers};

const KEY: &str = "counting";

#[derive(Default, Serialize, Deserialize)]
struct Game {
    channel: Option<u64>,
    start_again: bool,
    /// The last number that was right, who wrote it and in which message.
    last: u64,
    by: Option<[u8; 32]>,
    message: Option<u64>,
    /// How far they got before the last time it went wrong.
    best: u64,
}

fn game(conn: &Connection) -> Result<Game> { Ok(db::get_setting(conn, KEY)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()) }
fn keep(conn: &Connection, g: &Game) -> Result<()> { db::set_setting(conn, KEY, &serde_json::to_string(g)?) }

pub fn get(conn: &Connection) -> Result<Counting> {
    let g = game(conn)?;
    Ok(if g.channel.is_none() { Counting::default() } else { Counting { channel: g.channel, start_again: g.start_again, next: g.last + 1, best: g.best.max(g.last) } })
}

/// The events are the explanation in a channel that is new to the game.
pub fn set(conn: &Connection, channel: Option<u64>, start_again: bool) -> Answer<Vec<BroadcastEvent>> {
    let old = game(conn)?;
    let Some(c) = channel else { keep(conn, &Game::default())?; return Ok(Ok(vec![])) };
    if !cards::open_to_the_server(conn, c)? { return Ok(Err("the server can only count along in an ordinary channel that is not encrypted".into())); }
    let new = old.channel != channel;
    keep(conn, &if new { Game { channel, start_again, ..Default::default() } } else { Game { start_again, ..old } })?;
    if !new { return Ok(Ok(vec![])); }
    say(conn, c, "Count together here: 1, then 2, then 3 and so on. Only numbers, and nobody twice in a row.").map(Ok)
}

fn say(conn: &Connection, channel: u64, text: &str) -> Result<Vec<BroadcastEvent>> { Ok(vec![cards::shown(conn, cards::say(conn, channel, text, "Farder")?)?]) }

/// What somebody is about to write, seen by the game.
#[derive(Debug, Default, PartialEq)]
pub enum Said {
    /// Nothing to do with it.
    #[default]
    NotHere,
    No(String),
    Right(u64),
    /// Ends the game; it goes on with 1.
    Wrong(u64),
}

fn number(text: &str) -> Option<u64> { let t = text.trim(); if t.bytes().all(|b| b.is_ascii_digit()) { t.parse().ok() } else { None } }

/// `late`: written a while ago, when the numbers may have been others. Then a wrong one ends nothing.
pub fn look(conn: &Connection, channel: u64, who: &PublicKey, text: &str, late: bool) -> Result<Said> {
    let g = game(conn)?;
    if g.channel != Some(channel) || !cards::open_to_the_server(conn, channel)? { return Ok(Said::NotHere); }
    let no = |why: String| Ok(Said::No(why));
    let Some(n) = number(text) else { return no("only numbers can be written here: people count together in this channel".into()) };
    if g.by == Some(*who.as_bytes()) { return no("somebody else has to write the next number".into()); }
    let next = g.last + 1;
    if n == next { return Ok(Said::Right(n)); }
    if g.last == 0 { return no("start with 1".into()); }
    if !g.start_again || late { return no(format!("the next number here is {next}")); }
    Ok(Said::Wrong(n))
}

/// The message is stored. The events are what the server says to it.
pub fn stored(conn: &Connection, said: &Said, who: &PublicKey, message: u64) -> Result<Vec<BroadcastEvent>> {
    let mut g = game(conn)?;
    let Some(channel) = g.channel else { return Ok(vec![]) };
    match said {
        Said::NotHere | Said::No(_) => Ok(vec![]),
        Said::Right(n) => { (g.last, g.by, g.message) = (*n, Some(*who.as_bytes()), Some(message)); keep(conn, &g)?; Ok(vec![]) }
        Said::Wrong(n) => {
            let (last, name) = (g.last, helpers::name_of(conn, who, Some(channel))?);
            let record = if last > g.best { format!("{last} is the new record") } else { format!("The record is {}", g.best) };
            keep(conn, &Game { channel: g.channel, start_again: g.start_again, best: g.best.max(last), ..Default::default() })?;
            say(conn, channel, &format!("{name} wrote {n}, but after {last} comes {}. {record}. Start again with 1!", last + 1))
        }
    }
}

/// A number stays as it was written, or nobody knows where they are.
pub fn may_change(conn: &Connection, channel: u64, before: &str) -> Result<bool> { Ok(game(conn)?.channel != Some(channel) || number(before).is_none()) }

/// Without the last number nobody would know how to go on.
pub fn deleted(conn: &Connection, message: u64) -> Result<Vec<BroadcastEvent>> {
    let mut g = game(conn)?;
    let Some(channel) = g.channel.filter(|_| g.message == Some(message)) else { return Ok(vec![]) };
    g.message = None;
    keep(conn, &g)?;
    if !cards::open_to_the_server(conn, channel)? { return Ok(vec![]); }
    say(conn, channel, &format!("The number {} was deleted, but it counts. The next one is {}.", g.last, g.last + 1))
}

/// Their data goes.
pub fn forget(conn: &Connection, who: &PublicKey) -> Result<()> {
    let mut g = game(conn)?;
    if g.by == Some(*who.as_bytes()) { g.by = None; keep(conn, &g)?; }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use farder_crypto::identity::Keypair;
    use farder_protocol::server::{ChannelType, ServerEvent};

    fn words(e: &[BroadcastEvent]) -> Vec<String> { e.iter().map(|e| match &e.event { ServerEvent::NewMessage { message } => message.content.clone(), o => panic!("{o:?}") }).collect() }

    #[test]
    fn people_count_and_a_wrong_number_starts_again() {
        let conn = db::open_in_memory().unwrap();
        let (ann, bob) = (Keypair::generate().public_key(), Keypair::generate().public_key());
        for (k, n) in [(&ann, "Ann"), (&bob, "Bob")] { crate::members::register_member(&conn, k, n).unwrap(); }
        let make = |n| crate::channels::create_channel(&conn, n, ChannelType::Text, None, 0).unwrap();
        let (c, other) = (make("count"), make("other"));
        let id = std::cell::Cell::new(0);
        let write = |who: &PublicKey, text: &str| -> std::result::Result<Vec<String>, String> {
            let said = look(&conn, c, who, text, false).unwrap();
            if let Said::No(why) = said { return Err(why); }
            id.set(id.get() + 1);
            Ok(words(&stored(&conn, &said, who, id.get()).unwrap()))
        };
        assert_eq!(write(&ann, "hello"), Ok(vec![]), "no game yet");
        assert_eq!(words(&set(&conn, Some(c), true).unwrap().unwrap()).len(), 1, "it explains itself");
        assert!(set(&conn, Some(c), true).unwrap().unwrap().is_empty(), "once");
        assert_eq!(look(&conn, other, &ann, "hello", false).unwrap(), Said::NotHere);
        for (who, text) in [(&ann, "2"), (&ann, "hello"), (&ann, ""), (&ann, "1 and more"), (&ann, "-1")] { assert!(write(who, text).is_err(), "{text}"); }
        assert_eq!((write(&ann, " 1 "), write(&bob, "2")), (Ok(vec![]), Ok(vec![])));
        assert!(write(&bob, "3").is_err(), "not twice in a row");
        assert_eq!(get(&conn).unwrap(), Counting { channel: Some(c), start_again: true, next: 3, best: 2 });
        assert!(!may_change(&conn, c, "2").unwrap() && may_change(&conn, other, "2").unwrap() && may_change(&conn, c, "from before the game").unwrap());

        assert!(matches!(look(&conn, c, &ann, "9", true).unwrap(), Said::No(_)), "a late one ends nothing");
        assert_eq!(write(&ann, "4"), Ok(vec!["Ann wrote 4, but after 2 comes 3. 2 is the new record. Start again with 1!".into()]));
        assert!(write(&bob, "3").is_err(), "it starts with 1");
        assert_eq!((write(&ann, "1"), write(&bob, "5")), (Ok(vec![]), Ok(vec!["Bob wrote 5, but after 1 comes 2. The record is 2. Start again with 1!".into()])), "whoever got it wrong may begin");

        // Without the start again: only the right one gets in.
        set(&conn, Some(c), false).unwrap().unwrap();
        assert_eq!((write(&bob, "1"), write(&ann, "3")), (Ok(vec![]), Err("the next number here is 2".into())));
        let id = game(&conn).unwrap().message.unwrap();
        assert_eq!(words(&deleted(&conn, id).unwrap()), ["The number 1 was deleted, but it counts. The next one is 2."]);
        assert!(deleted(&conn, id).unwrap().is_empty());
        forget(&conn, &bob).unwrap();
        assert_eq!(write(&bob, "2"), Ok(vec![]), "nobody knows any more who was last");
        set(&conn, None, true).unwrap().unwrap();
        assert_eq!((write(&bob, "hello"), get(&conn).unwrap()), (Ok(vec![]), Counting::default()));
    }

    #[test]
    fn not_where_the_server_cannot_read() {
        let conn = db::open_in_memory().unwrap();
        let voice = crate::channels::create_channel(&conn, "v", ChannelType::Voice, None, 0).unwrap();
        assert!(set(&conn, Some(voice), true).unwrap().is_err() && set(&conn, Some(999), true).unwrap().is_err());
    }
}

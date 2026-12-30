//! A check before somebody new can write (docs/modules/server-safety.md): agree to the rules, or answer a question. Until then they read along.
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{CheckInfo, NewcomerCheck, ServerRequest};
use rusqlite::{params, Connection};

use crate::{cards::Answer, db, members};

const KEY: &str = "newcomer_check";
/// What somebody hears who writes before passing it.
pub const FIRST: &str = "this server asks something before you can write: Farder shows it above the place where you write (update Farder if you do not see it)";

pub fn setting(conn: &Connection) -> Result<NewcomerCheck> { Ok(db::get_setting(conn, KEY)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()) }

pub fn set(conn: &Connection, new: NewcomerCheck, now: u64) -> Answer<()> {
    let clean = |s: &str| s.trim().to_string();
    let answers: Vec<String> = new.answers.iter().map(|a| clean(a)).filter(|a| !plain(a).is_empty()).collect();
    let was = setting(conn)?;
    let mut new = NewcomerCheck { text: clean(&new.text), question: clean(&new.question), answers, since: 0 };
    if new.text.chars().count() > 2000 || new.question.chars().count() > 200 { return Ok(Err("the text can have at most 2000 letters and the question 200".into())); }
    if new.answers.len() > 20 || new.answers.iter().any(|a| a.chars().count() > 100) { return Ok(Err("at most 20 answers of at most 100 letters".into())); }
    if !new.question.is_empty() && new.answers.is_empty() { return Ok(Err("write at least one answer that is right".into())); }
    if new.question.is_empty() { new.answers.clear(); }
    // Whoever is here already is not asked.
    if on(&new) { new.since = if on(&was) { was.since } else { now }; }
    db::set_setting(conn, KEY, &serde_json::to_string(&new)?)?;
    Ok(Ok(()))
}

fn on(c: &NewcomerCheck) -> bool { !c.text.is_empty() || !c.question.is_empty() }

/// Does this person have to pass it before writing? `is_owner`: never then. Nor do guests from a link and people who are here for one session,
/// whom somebody let in for a while.
pub fn needed(conn: &Connection, who: &PublicKey, is_owner: bool) -> Result<bool> {
    if is_owner { return Ok(false); }
    let check = setting(conn)?;
    if !on(&check) { return Ok(false); }
    let new: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM members WHERE public_key = ?1 AND joined_at >= ?2 AND is_bot = 0) AND NOT EXISTS (SELECT 1 FROM checks_passed WHERE member_key = ?1)",
        params![who.as_bytes().as_slice(), check.since as i64], |r| r.get(0))?;
    Ok(new && members::guest_expiry(conn, who).is_none() && crate::sessions::member_session(conn, who).is_none())
}

pub fn info(conn: &Connection, who: &PublicKey, is_owner: bool) -> Result<CheckInfo> {
    if !needed(conn, who, is_owner)? { return Ok(CheckInfo::default()); }
    let c = setting(conn)?;
    Ok(CheckInfo { needed: true, text: c.text, question: c.question })
}

/// `answer` is not looked at when there is no question: sending it is the agreeing.
pub fn pass(conn: &Connection, who: &PublicKey, answer: &str) -> Answer<()> {
    let check = setting(conn)?;
    if !check.question.is_empty() && !check.answers.iter().any(|a| plain(a) == plain(answer)) { return Ok(Err("that is not the right answer".into())); }
    conn.execute("INSERT OR IGNORE INTO checks_passed (member_key) VALUES (?1)", params![who.as_bytes().as_slice()])?;
    Ok(Ok(()))
}

/// They are gone: whoever comes back is asked again.
pub fn forget(conn: &Connection, who: &PublicKey) -> Result<()> { conn.execute("DELETE FROM checks_passed WHERE member_key = ?1", params![who.as_bytes().as_slice()])?; Ok(()) }

/// Ways to put words in front of others that do not go through `handlers::may_write`. Pressing a button without words stays open: somebody new may
/// open a ticket to ask for help.
pub fn has_words(request: &ServerRequest) -> bool {
    use farder_protocol::server::GroupChange;
    match request {
        ServerRequest::PressCard { answers, .. } => !answers.is_empty(),
        ServerRequest::ChangeGroup { change, .. } => !matches!(change, GroupChange::Remove(_)),
        ServerRequest::EditMessage { .. } | ServerRequest::CreateThread { .. } | ServerRequest::CreateGroup { .. } | ServerRequest::MakePlan { .. } | ServerRequest::EditEvent { .. } => true,
        _ => false,
    }
}

/// "The Blue Door!" is "the blue door".
fn plain(s: &str) -> String {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_people_who_come_after_it_was_switched_on_are_asked_and_only_until_they_answer() {
        let conn = db::open_in_memory().unwrap();
        let person = |at: i64| { let k = farder_crypto::identity::Keypair::generate().public_key(); members::register_member(&conn, &k, "x").unwrap(); conn.execute("UPDATE members SET joined_at = ?1 WHERE public_key = ?2", params![at, k.as_bytes().as_slice()]).unwrap(); k };
        let (old, new, guest) = (person(99), person(100), person(100));
        members::set_guest_expiry(&conn, &guest, 1 << 40).unwrap();
        assert!(!needed(&conn, &new, false).unwrap(), "nothing is set");
        let check = |text: &str, question: &str, answers: &[&str]| NewcomerCheck { text: text.into(), question: question.into(), answers: answers.iter().map(|a| a.to_string()).collect(), since: 7 };
        assert!(set(&conn, check("", "What colour is the door?", &[" ", "?!"]), 100).unwrap().is_err());
        set(&conn, check("Be kind.", "What colour is the door?", &["Blue", "dark blue"]), 100).unwrap().unwrap();
        assert_eq!([&old, &new, &guest].map(|p| needed(&conn, p, false).unwrap()), [false, true, false]);
        assert!(!needed(&conn, &new, true).unwrap());
        let i = info(&conn, &new, false).unwrap();
        assert_eq!((i.needed, i.question.as_str()), (true, "What colour is the door?"));
        assert_eq!(info(&conn, &old, false).unwrap(), CheckInfo::default());
        // Changed, not switched on again: the same people are asked.
        set(&conn, check("Be very kind.", "What colour is the door?", &["Blue", "dark blue"]), 5000).unwrap().unwrap();
        assert_eq!(setting(&conn).unwrap().since, 100);
        for wrong in ["", "red", "blueish", "blue blue"] { assert!(pass(&conn, &new, wrong).unwrap().is_err(), "{wrong}"); }
        assert!(needed(&conn, &new, false).unwrap());
        pass(&conn, &new, " Dark  BLUE! ").unwrap().unwrap();
        assert!(!needed(&conn, &new, false).unwrap());
        // Rules alone: agreeing is enough. Off: nobody is asked.
        let later = person(6000);
        set(&conn, check("Be kind.", "", &["left over"]), 7000).unwrap().unwrap();
        assert!(needed(&conn, &later, false).unwrap() && setting(&conn).unwrap().answers.is_empty());
        pass(&conn, &later, "").unwrap().unwrap();
        assert!(!needed(&conn, &later, false).unwrap());
        let last = person(8000);
        set(&conn, check("", "", &[]), 9000).unwrap().unwrap();
        assert!(!needed(&conn, &last, false).unwrap());
    }
}

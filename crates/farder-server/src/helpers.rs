//! What the server does by itself, as switches in Server Settings (docs/modules/helpers.md). Kept as one setting.
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{HelperChange, Helpers, JoinAnswer, ServerEvent, Welcome};
use rusqlite::{params, Connection, OptionalExtension};

use crate::{cards::{self, Answer}, db, events::{BroadcastEvent, EventTarget}, members, rules::{self, Here}};

const KEY: &str = "helpers";
const LONGEST: usize = 1000;

pub fn get(conn: &Connection) -> Result<Helpers> {
    let all: Helpers = db::get_setting(conn, KEY)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    // Kept by itself, because it changes with every number.
    Ok(Helpers { counting: crate::counting::get(conn)?, games: Some(all.games.unwrap_or(true)), check: Some(crate::newcomers::setting(conn)?), ..all })
}

/// Nobody new for so many minutes from `now` (`crowd.rs`).
pub fn shut_door(conn: &Connection, minutes: u32, now: u64) -> Result<Helpers> {
    let mut all = get(conn)?;
    all.crowd.closed_until = if minutes == 0 { 0 } else { now + minutes as u64 * 60 };
    all.crowd.counted_from = all.crowd.closed_until.max(now);
    db::set_setting(conn, KEY, &serde_json::to_string(&all)?)?;
    Ok(all)
}

pub fn set(conn: &Connection, by: &PublicKey, is_owner: bool, change: HelperChange) -> Answer<Helpers> {
    set_at(conn, by, is_owner, change, db::now())
}

pub(crate) fn set_at(conn: &Connection, by: &PublicKey, is_owner: bool, change: HelperChange, at: u64) -> Answer<Helpers> {
    let mut now = get(conn)?;
    match change {
        HelperChange::Welcome(mut w) => {
            for t in [&mut w.text, &mut w.goodbye, &mut w.private_text] {
                *t = t.trim().to_string();
                if t.chars().count() > LONGEST { return Ok(Err(format!("a text can have at most {LONGEST} letters"))); }
            }
            match w.channel {
                Some(c) if !cards::open_to_the_server(conn, c)? => return Ok(Err("the server can only write in an ordinary channel that is not encrypted".into())),
                None if !w.text.is_empty() || !w.goodbye.is_empty() => return Ok(Err("choose the channel for the message".into())),
                _ => {}
            }
            w.roles.sort_unstable();
            w.roles.dedup();
            // What somebody higher up chose before may stay.
            let new: Vec<u64> = w.roles.iter().filter(|r| !now.welcome.roles.contains(r)).copied().collect();
            if let Err(why) = cards::may_offer(conn, by, is_owner, &new)? { return Ok(Err(why)); }
            now.welcome = w;
        }
        HelperChange::Questions(mut q) => {
            q.text = q.text.trim().to_string();
            q.questions = q.questions.iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
            if q.text.chars().count() > LONGEST || q.questions.iter().any(|x| x.chars().count() > 200) { return Ok(Err("a question can have at most 200 letters, and the text above them 1000".into())); }
            if q.questions.len() > 5 { return Ok(Err("at most 5 questions".into())); }
            now.questions = q;
        }
        HelperChange::MessageLog { days } => {
            if days > 30 { return Ok(Err("at most 30 days".into())); }
            if now.message_log.days == 0 { now.message_log.since = db::now(); }
            now.message_log.days = days;
            crate::message_log::forget_old(conn, days, db::now())?;
        }
        HelperChange::Crowd { most, minutes, close_minutes } => {
            if most == 1 || most > 1000 { return Ok(Err("choose from 2 to 1000 people".into())); }
            if !(1..=1440).contains(&minutes) || !(1..=10_080).contains(&close_minutes) { return Ok(Err("choose at least a minute, and at most a day to count and a week to stay shut".into())); }
            // Who is here already is no crowd.
            if now.crowd.most == 0 { now.crowd.counted_from = at; }
            (now.crowd.most, now.crowd.minutes, now.crowd.close_minutes) = (most, minutes, close_minutes);
        }
        HelperChange::Misuse { most, minutes, timeout_minutes } => {
            if most == 1 || most > 100 { return Ok(Err("choose from 2 to 100 messages".into())); }
            if !(1..=1440).contains(&minutes) || !(1..=40_320).contains(&timeout_minutes) { return Ok(Err("choose at least a minute, and at most a day to count and 28 days for the timeout".into())); }
            now.misuse = farder_protocol::server::Misuse { most, minutes, timeout_minutes };
        }
        HelperChange::Games { on } => now.games = Some(on),
        HelperChange::Check(check) => if let Err(reason) = crate::newcomers::set(conn, check, at)? { return Ok(Err(reason)); },
        // `counting::set` in the handler: it also says something.
        HelperChange::Counting { .. } => return Ok(Err("this is not set here".into())),
        HelperChange::Levels(new) => match crate::levels::set(conn, by, is_owner, &now.levels, new)? { Ok(l) => now.levels = l, Err(why) => return Ok(Err(why)) },
        HelperChange::LevelsStartOver => crate::levels::start_over(conn)?,
        HelperChange::Door { closed_minutes } => {
            if closed_minutes > 10_080 { return Ok(Err("at most a week".into())); }
            return Ok(Ok(shut_door(conn, closed_minutes, at)?));
        }
    }
    db::set_setting(conn, KEY, &serde_json::to_string(&now)?)?;
    Ok(Ok(get(conn)?))
}

fn filled_in(text: &str, name: &str, server: &str, count: i64) -> String {
    with_words(text, &[("{name}", name), ("{server}", server), ("{count}", &count.to_string())])
}

pub fn with_words(text: &str, known: &[(&str, &str)]) -> String {
    // In one pass, so a name like "{server}" stays a name.
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        match known.iter().find(|(k, _)| rest.starts_with(k)) {
            Some((k, v)) => { out.push_str(v); rest = &rest[k.len()..]; }
            None => { out.push('{'); rest = &rest[1..]; }
        }
    }
    out + rest
}

/// `members.greeted`: 0 not a member yet, 1 greeted, and more than that: when they came in, while their name is still on its way (an app sends
/// it only after joining; until then the server knows them as `vk_...`).
const GREETED: i64 = 1;
/// Then they are greeted without a name.
const WAIT_FOR_NAME: u64 = 60;
const NOBODYS: &str = "vk_";

/// Somebody has just become a member: joined, or was let in. Each person once, and never a bot, a guest from a link, or somebody who
/// is here for one session. They get their roles at once, and the words when their name is known.
pub fn joined(conn: &Connection, here: Here, who: &PublicKey) -> Result<Vec<BroadcastEvent>> {
    if members::guest_expiry(conn, who).is_some() || crate::sessions::has_mark(conn, who) || members::is_program(conn, who) { return Ok(vec![]); }
    let new = conn.execute("UPDATE members SET greeted = ?2 WHERE public_key = ?1 AND greeted = 0 AND is_bot = 0 AND banned = 0", params![who.as_bytes().as_slice(), db::now() as i64])?;
    if new == 0 { return Ok(vec![]); }
    let mut events = Vec::new();
    for r in get(conn)?.welcome.roles { if cards::free_role(conn, r)?.is_some() { members::assign_role(conn, who, r)?; events = vec![BroadcastEvent { target: EventTarget::All, event: ServerEvent::PermissionsChanged }]; } }
    events.extend(named(conn, here, who)?);
    Ok(events)
}

/// Their name may be known now.
pub fn named(conn: &Connection, here: Here, who: &PublicKey) -> Result<Vec<BroadcastEvent>> {
    let known: bool = conn.query_row("SELECT greeted > 1 AND display_name NOT GLOB 'vk_*' FROM members WHERE public_key = ?1", params![who.as_bytes().as_slice()], |r| r.get(0)).optional()?.unwrap_or(false);
    if known { greet(conn, here, who) } else { Ok(vec![]) }
}

/// Those whose name never came.
pub fn greet_the_nameless(conn: &Connection, here: Here, now: u64) -> Result<Vec<BroadcastEvent>> {
    let mut stmt = conn.prepare("SELECT public_key FROM members WHERE greeted > 1 AND greeted <= ?1 AND banned = 0 LIMIT 50")?;
    let keys = stmt.query_map([now.saturating_sub(WAIT_FOR_NAME) as i64], |r| r.get::<_, Vec<u8>>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut events = Vec::new();
    for k in keys { if let Ok(k) = k.try_into() { events.extend(greet(conn, here, &PublicKey::from_bytes(k))?); } }
    Ok(events)
}

fn greet(conn: &Connection, here: Here, who: &PublicKey) -> Result<Vec<BroadcastEvent>> {
    conn.execute("UPDATE members SET greeted = ?2 WHERE public_key = ?1", params![who.as_bytes().as_slice(), GREETED])?;
    // It turned out to be a program.
    if members::is_program(conn, who) { return Ok(vec![]); }
    let Welcome { channel, text, private_text, .. } = get(conn)?.welcome;
    let (name, count) = (name_of(conn, who, channel)?, how_many(conn)?);
    if !private_text.is_empty() { tell(conn, who, &filled_in(&private_text, &name, here.server, count))?; }
    let mut events = write(conn, channel, &filled_in(&text, &name, here.server, count))?;
    events.extend(rules::happened(conn, here, who, rules::Happened::Joined));
    Ok(events)
}

pub fn how_many(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("SELECT COUNT(*) FROM members WHERE greeted > 0 AND banned = 0 AND revoked = 0", [], |r| r.get(0))?)
}

/// Somebody is not a member any more. Asked BEFORE their row goes, because it has the name.
pub fn left(conn: &Connection, here: Here, who: &PublicKey) -> Result<Vec<BroadcastEvent>> {
    let was: i64 = conn.query_row("SELECT greeted FROM members WHERE public_key = ?1", params![who.as_bytes().as_slice()], |r| r.get(0)).optional()?.unwrap_or(0);
    if was == 0 { return Ok(vec![]); }
    let w = get(conn)?.welcome;
    let name = name_of(conn, who, w.channel)?;
    conn.execute("UPDATE members SET greeted = 0 WHERE public_key = ?1", params![who.as_bytes().as_slice()])?;
    // Gone before anybody was told they came.
    if was != GREETED { return Ok(vec![]); }
    let mut events = write(conn, w.channel, &filled_in(&w.goodbye, &name, here.server, how_many(conn)?))?;
    events.extend(rules::happened(conn, here, who, rules::Happened::Left));
    Ok(events)
}

/// A name nobody chose, or one the word filter would not let its owner write, is not said out loud by the server either.
const ANSWER: usize = 500;

/// What somebody who waits says to the questions of now.
pub fn answer(conn: &Connection, who: &PublicKey, answers: Vec<String>) -> Answer<()> {
    let questions = get(conn)?.questions.questions;
    if questions.is_empty() || answers.len() != questions.len() { return Ok(Err("the questions have changed: look at them again".into())); }
    let answers: Vec<String> = answers.iter().map(|a| a.trim().to_string()).collect();
    if answers.iter().any(|a| a.is_empty()) { return Ok(Err("answer every question".into())); }
    if answers.iter().any(|a| a.chars().count() > ANSWER) { return Ok(Err(format!("an answer can have at most {ANSWER} letters"))); }
    let both: Vec<(String, String)> = questions.into_iter().zip(answers).collect();
    conn.execute("INSERT INTO join_answers (public_key, answers, at) VALUES (?1, ?2, ?3) ON CONFLICT(public_key) DO UPDATE SET answers = ?2, at = ?3",
        params![who.as_bytes().as_slice(), serde_json::to_string(&both)?, db::now() as i64])?;
    Ok(Ok(()))
}

pub fn answers_of(conn: &Connection, who: &PublicKey) -> Result<Option<JoinAnswer>> {
    let row = conn.query_row("SELECT answers, at FROM join_answers WHERE public_key = ?1", params![who.as_bytes().as_slice()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).optional()?;
    row.map(|(a, at)| Ok(JoinAnswer { public_key: who.clone(), answers: serde_json::from_str(&a)?, at: at as u64 })).transpose()
}

/// It is decided, or they do not wait any more: nobody needs to know it from now on.
pub fn forget_answers(conn: &Connection, who: &PublicKey) -> Result<()> {
    conn.execute("DELETE FROM join_answers WHERE public_key = ?1", params![who.as_bytes().as_slice()])?;
    Ok(())
}

pub fn name_of(conn: &Connection, who: &PublicKey, channel: Option<u64>) -> Result<String> {
    let name: Option<String> = conn.query_row("SELECT display_name FROM members WHERE public_key = ?1", params![who.as_bytes().as_slice()], |r| r.get(0)).optional()?;
    let name = name.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.starts_with(NOBODYS) { return Ok("Somebody".into()); }
    let refused = match channel { Some(c) => crate::word_filter::not_allowed(conn, who, false, c, &name)?.is_some(), None => false };
    Ok(if refused { "Somebody".into() } else { name })
}

/// Nothing to say, no channel, or one that has been deleted or encrypted since: then nothing. A helper never stops what set it off.
pub(crate) fn write(conn: &Connection, channel: Option<u64>, text: &str) -> Result<Vec<BroadcastEvent>> {
    let Some(channel) = channel.filter(|_| !text.is_empty()) else { return Ok(vec![]) };
    if !cards::open_to_the_server(conn, channel)? { return Ok(vec![]); }
    let id = cards::say(conn, channel, text, "Farder")?;
    Ok(vec![cards::shown(conn, id)?])
}

/// A private message from the server. The sweeper (`widgets.rs`) sends it within some seconds: locking it for its reader and handing it
/// out cannot be done in the middle of a request.
pub fn tell(conn: &Connection, who: &PublicKey, text: &str) -> Result<()> {
    conn.execute("INSERT INTO outbox (recipient, text) VALUES (?1, ?2)", params![who.as_bytes().as_slice(), text])?;
    Ok(())
}

/// Takes what is waiting out of the box: at most once, like the reminders.
pub fn take_outbox(conn: &Connection) -> Result<Vec<(PublicKey, String)>> {
    let mut stmt = conn.prepare("DELETE FROM outbox WHERE id IN (SELECT id FROM outbox ORDER BY id LIMIT 200) RETURNING recipient, text")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.into_iter().filter_map(|(k, t)| Some((PublicKey::from_bytes(k.try_into().ok()?), t))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{channels, permissions};
    use farder_crypto::identity::Keypair;
    use farder_protocol::server::{ChannelType, RoleMenu};

    const HOME: Here = Here { server: "Home", owner: None };
    fn person(conn: &Connection, name: &str) -> PublicKey { let k = Keypair::generate().public_key(); members::register_member(conn, &k, name).unwrap(); k }
    fn said(events: &[BroadcastEvent]) -> Vec<String> { events.iter().filter_map(|e| match &e.event { ServerEvent::NewMessage { message } => Some(message.content.clone()), _ => None }).collect() }

    #[test]
    fn the_words_are_filled_in_once() {
        assert_eq!(filled_in("Hi {name}, welcome to {server} (#{count}) {x} {", "{server}", "Home", 3), "Hi {server}, welcome to Home (#3) {x} {");
    }

    #[test]
    fn a_new_member_is_greeted_once_gets_the_roles_and_a_goodbye() {
        let conn = db::open_in_memory().unwrap();
        let (owner, ch) = (person(&conn, "Owner"), channels::create_channel(&conn, "hello", ChannelType::Text, None, 0).unwrap());
        let role = members::create_role(&conn, "Guest", permissions::SEND_MESSAGES, None, 1, false, false).unwrap();
        let w = Welcome { channel: Some(ch), text: " Hi {name}! ".into(), private_text: "Read the rules, {name}".into(), goodbye: "{name} is gone".into(), roles: vec![role, role] };
        assert_eq!(set(&conn, &owner, true, HelperChange::Welcome(w)).unwrap().unwrap().welcome.roles, [role]);
        let ann = person(&conn, "Ann");
        let events = joined(&conn, HOME, &ann).unwrap();
        assert_eq!(said(&events), ["Hi Ann!"]);
        assert!(members::get_member_role_ids(&conn, &ann).unwrap().contains(&role));
        assert_eq!(take_outbox(&conn).unwrap(), [(ann.clone(), "Read the rules, Ann".to_string())]);
        assert!(take_outbox(&conn).unwrap().is_empty());
        assert!(joined(&conn, HOME, &ann).unwrap().is_empty(), "once");
        assert_eq!(said(&left(&conn, HOME, &ann).unwrap()), ["Ann is gone"]);
        assert!(left(&conn, HOME, &ann).unwrap().is_empty());
        // The channel goes: nobody is kept out by that.
        channels::soft_delete_channel(&conn, ch).unwrap();
        assert!(said(&joined(&conn, HOME, &person(&conn, "Ben")).unwrap()).is_empty());
    }

    #[test]
    fn the_greeting_waits_for_the_name_but_not_forever() {
        let conn = db::open_in_memory().unwrap();
        let (owner, ch) = (person(&conn, "Owner"), channels::create_channel(&conn, "hello", ChannelType::Text, None, 0).unwrap());
        set(&conn, &owner, true, HelperChange::Welcome(Welcome { channel: Some(ch), text: "Hi {name}".into(), goodbye: "Bye {name}".into(), ..Default::default() })).unwrap().unwrap();
        let (ann, ben, cat) = (person(&conn, "vk_12345678"), person(&conn, "vk_87654321"), person(&conn, "vk_00000000"));
        for p in [&ann, &ben, &cat] { assert!(joined(&conn, HOME, p).unwrap().is_empty()); }
        members::set_member_profile(&conn, &ann, "Ann", b"x", "h").unwrap();
        assert_eq!(said(&named(&conn, HOME, &ann).unwrap()), ["Hi Ann"]);
        assert!(named(&conn, HOME, &ann).unwrap().is_empty(), "a new name later is no new member");
        assert!(left(&conn, HOME, &cat).unwrap().is_empty(), "nobody was told that they came");
        assert!(greet_the_nameless(&conn, HOME, db::now()).unwrap().is_empty());
        assert_eq!(said(&greet_the_nameless(&conn, HOME, db::now() + 61).unwrap()), ["Hi Somebody"]);
        assert!(greet_the_nameless(&conn, HOME, db::now() + 61).unwrap().is_empty());
    }

    #[test]
    fn questions_are_answered_all_or_not_at_all_and_forgotten() {
        let conn = db::open_in_memory().unwrap();
        let (owner, ann) = (person(&conn, "Owner"), person(&conn, "Ann"));
        let ask = |q: &[&str]| set(&conn, &owner, true, HelperChange::Questions(farder_protocol::server::JoinQuestions { text: String::new(), questions: q.iter().map(|x| x.to_string()).collect() })).unwrap();
        assert!(answer(&conn, &ann, vec![]).unwrap().is_err(), "nothing is asked");
        assert!(ask(&["1", "2", "3", "4", "5", "6"]).is_err());
        assert_eq!(ask(&["Who sent you? ", " ", "Age?"]).unwrap().questions.questions, ["Who sent you?", "Age?"]);
        let say = |a: &[&str]| answer(&conn, &ann, a.iter().map(|x| x.to_string()).collect()).unwrap();
        assert!(say(&["Ben"]).is_err() && say(&["Ben", " "]).is_err() && say(&["Ben", &"x".repeat(501)]).is_err());
        say(&["Ben", "40"]).unwrap();
        ask(&["Other?"]).unwrap();
        assert_eq!(answers_of(&conn, &ann).unwrap().unwrap().answers, [("Who sent you?".to_string(), "Ben".to_string()), ("Age?".into(), "40".into())]);
        forget_answers(&conn, &ann).unwrap();
        assert!(answers_of(&conn, &ann).unwrap().is_none());
    }

    #[test]
    fn a_role_with_power_is_never_given_out_by_itself() {
        let conn = db::open_in_memory().unwrap();
        let (owner, ann, ch) = (person(&conn, "Owner"), person(&conn, "Ann"), channels::create_channel(&conn, "c", ChannelType::Text, None, 0).unwrap());
        let role = |name: &str, p| members::create_role(&conn, name, p, None, 1, false, false).unwrap();
        let (red, blue, boss, sly) = (role("Red", 0), role("Blue", permissions::SEND_MESSAGES), role("Boss", permissions::KICK_MEMBERS), role("Sly", 0));
        channels::set_channel_override(&conn, ch, sly, permissions::MANAGE_MESSAGES, 0).unwrap();
        assert!(cards::may_offer(&conn, &owner, true, &[red, blue]).unwrap().is_ok());
        for bad in [boss, sly, 999] { assert!(cards::may_offer(&conn, &owner, true, &[red, bad]).unwrap().is_err()); }
        assert!(cards::may_offer(&conn, &ann, false, &[red]).unwrap().is_err(), "not below Ann's own");
        let menu = RoleMenu { title: "Colour".into(), text: String::new(), roles: vec![red, blue, boss], one_only: true };
        let (id, events) = cards::post(&conn, ch, "Farder", &cards::Body::Roles(menu)).unwrap();
        assert_eq!(said(&events), ["Colour\nRed, Blue"]);
        let row = cards::get(&conn, id).unwrap().unwrap();
        assert!(cards::press(&conn, &row, &ann, false, boss, &[]).unwrap().is_err());
        for (button, now) in [(red, vec![red]), (blue, vec![blue]), (blue, vec![])] {
            cards::press(&conn, &row, &ann, false, button, &[]).unwrap().unwrap();
            assert_eq!(cards::mine(&conn, &row, &ann).unwrap(), now);
        }
        // Red gets a power later: no longer to be had.
        conn.execute("UPDATE roles SET permissions = ?2 WHERE id = ?1", params![red as i64, permissions::BAN_MEMBERS as i64]).unwrap();
        assert!(cards::press(&conn, &row, &ann, false, red, &[]).unwrap().is_err());
        assert_eq!(cards::info(&conn, &row).unwrap().buttons.len(), 1);
    }
}

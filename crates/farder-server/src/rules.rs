//! "When this happens, do that": rules people put together themselves (docs/modules/rules.md).
//!
//! A rule may never do more than the person who made it, and that is asked again every time (`trouble`). Only what people do sets one off:
//! nothing the server, a rule, a bot or a program does, so rules cannot set each other off. A rule that fails is noted and stops nothing.
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{ChannelType, Rule, RuleInfo, RulePart, ServerEvent};
use rusqlite::{params, Connection, OptionalExtension};

use crate::{audit, bots, cards::{self, Answer}, channel_class, channels, db, events::{BroadcastEvent, EventTarget}, forums, handlers, helpers, members, messages, permissions, word_filter};

const MOST: i64 = 50;
const MOST_STEPS: usize = 6;
const LONGEST: usize = 1000;
const LONGEST_TIMEOUT: u32 = 28 * 24 * 60;
/// How often a rule talks in a minute: because of one person, and altogether. What it does besides talking has no such end, or writing the
/// word often enough would be the way past it.
const TALKS_FOR_ONE: i64 = 3;
const TALKS: i64 = 30;
const READS: u64 = permissions::VIEW_CHANNEL | permissions::READ_MESSAGES;

struct Row { id: i64, rule: Rule, by: Option<PublicKey>, on: bool }

/// Where a rule runs, and who owns the server.
#[derive(Clone, Copy)]
pub struct Here<'a> { pub server: &'a str, pub owner: Option<&'a PublicKey> }

pub enum Happened { Joined, Left, GotRole(u64), LostRole(u64) }

fn rows(conn: &Connection) -> Result<Vec<Row>> {
    let mut stmt = conn.prepare_cached("SELECT id, body, by_whom, is_on FROM rules ORDER BY id")?;
    let found = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, bool>(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    found.into_iter().map(|(id, body, by, on)| Ok(Row { id, rule: serde_json::from_str(&body)?, by: <[u8; 32]>::try_from(by).ok().map(PublicKey::from_bytes), on })).collect()
}

pub fn list(conn: &Connection, owner: Option<&PublicKey>) -> Result<Vec<RuleInfo>> {
    rows(conn)?.into_iter().map(|r| Ok(RuleInfo { id: r.id, trouble: trouble(conn, owner, r.by.as_ref(), &r.rule)?, rule: r.rule, by: r.by, on: r.on })).collect()
}

/// Makes one, or (`id`) puts this in its place. Whoever saves it is the one who made it.
pub fn save(conn: &Connection, owner: Option<&PublicKey>, by: &PublicKey, id: Option<i64>, mut rule: Rule) -> Answer<()> {
    if let Err(why) = tidy(&mut rule) { return Ok(Err(why)); }
    if let Some(why) = trouble(conn, owner, Some(by), &rule)? { return Ok(Err(why)); }
    let (body, by) = (serde_json::to_string(&rule)?, by.as_bytes().as_slice());
    match id {
        Some(id) => if conn.execute("UPDATE rules SET body = ?2, by_whom = ?3 WHERE id = ?1", params![id, body, by])? == 0 { return Ok(Err("this rule is gone".into())); },
        None => {
            if conn.query_row("SELECT COUNT(*) FROM rules", [], |r| r.get::<_, i64>(0))? >= MOST { return Ok(Err(format!("this server has {MOST} rules already: delete one first"))); }
            conn.execute("INSERT INTO rules (body, by_whom, is_on) VALUES (?1, ?2, 1)", params![body, by])?;
        }
    }
    Ok(Ok(()))
}

/// Whoever turns one on answers for it from then on, so it cannot bring back what somebody higher up had turned off.
pub fn switch(conn: &Connection, owner: Option<&PublicKey>, by: &PublicKey, id: i64, on: bool) -> Answer<()> {
    let Some(row) = rows(conn)?.into_iter().find(|r| r.id == id) else { return Ok(Err("this rule is gone".into())) };
    if !on { conn.execute("UPDATE rules SET is_on = 0 WHERE id = ?1", [id])?; return Ok(Ok(())); }
    if row.on { return Ok(Ok(())); }
    if let Some(why) = trouble(conn, owner, Some(by), &row.rule)? { return Ok(Err(why)); }
    conn.execute("UPDATE rules SET is_on = 1, by_whom = ?2 WHERE id = ?1", params![id, by.as_bytes().as_slice()])?;
    Ok(Ok(()))
}

pub fn remove(conn: &Connection, id: i64) -> Result<bool> { Ok(conn.execute("DELETE FROM rules WHERE id = ?1", [id])? > 0) }

/// Their data goes: a rule of theirs stays for the server to see, but does nothing until somebody saves it as theirs.
pub fn forget_maker(conn: &Connection, who: &PublicKey) -> Result<()> { conn.execute("UPDATE rules SET by_whom = X'' WHERE by_whom = ?1", [who.as_bytes().as_slice()])?; Ok(()) }

fn tidy(rule: &mut Rule) -> std::result::Result<(), String> {
    let no = |why: &str| Err(why.to_string());
    rule.name = rule.name.trim().to_string();
    if rule.name.is_empty() || rule.name.chars().count() > 60 { return no("give the rule a name of at most 60 letters"); }
    let when = &mut rule.when;
    match when.kind.as_str() {
        "says" => {
            when.words = when.words.iter().map(|w| w.trim().to_lowercase()).filter(|w| word_filter::can_match(w)).collect();
            when.words.sort_unstable();
            when.words.dedup();
            when.channels.sort_unstable();
            when.channels.dedup();
            if when.words.is_empty() { return no("write at least one word to look for"); }
            if when.words.len() > 50 || when.words.iter().any(|w| w.chars().count() > 100) { return no("at most 50 words, each with at most 100 letters"); }
            *when = RulePart { kind: "says".into(), words: std::mem::take(&mut when.words), channels: std::mem::take(&mut when.channels), ..Default::default() };
        }
        "gets_role" | "loses_role" => { if when.role.is_none() { return no("choose the role"); } *when = RulePart { kind: when.kind.clone(), role: when.role, ..Default::default() }; }
        "joins" | "leaves" => *when = RulePart { kind: when.kind.clone(), ..Default::default() },
        _ => return no("this server does not know when that would be: it is older than your app"),
    }
    if rule.steps.is_empty() { return no("choose what the rule does"); }
    if rule.steps.len() > MOST_STEPS { return no(&format!("a rule can do at most {MOST_STEPS} things")); }
    let says = rule.when.kind == "says";
    for s in &mut rule.steps {
        s.text = s.text.trim().to_string();
        match s.kind.as_str() {
            "say" | "tell" => {
                if s.text.is_empty() { return no("write the message"); }
                if s.text.chars().count() > LONGEST { return no(&format!("a text can have at most {LONGEST} letters")); }
                if s.kind == "say" && s.channels.is_empty() && !says { return no("choose the channel for the message"); }
                s.channels.truncate(if s.kind == "say" { 1 } else { 0 });
            }
            "give_role" | "take_role" => if s.role.is_none() { return no("choose the role"); },
            "stop_message" | "timeout" if !says => return no("only a rule about what somebody writes can do that"),
            "stop_message" => {}
            "timeout" => if !(1..=LONGEST_TIMEOUT).contains(&s.minutes) { return no("a timeout lasts from one minute to 28 days"); },
            _ => return no("this server cannot do that: it is older than your app"),
        }
        if rule.when.kind == "leaves" && s.kind != "say" { return no("somebody who has left can only be named in a channel"); }
    }
    Ok(())
}

/// Why this rule does nothing: it is not something the person who made it could do themselves, or a part of it is gone.
fn trouble(conn: &Connection, owner: Option<&PublicKey>, by: Option<&PublicKey>, rule: &Rule) -> Result<Option<String>> {
    let there = match by { Some(b) => members::get_member(conn, b)?.filter(|m| !m.banned && !m.revoked).map(|_| b), None => None };
    let Some(by) = there else { return Ok(Some("whoever made this rule has left: open it and save it again".into())) };
    let is_owner = owner == Some(by);
    let base = handlers::resolve_base_perms(conn, by, is_owner)?;
    if !permissions::has(base, permissions::MANAGE_SERVER) { return Ok(Some("whoever made this rule does not manage the server any more: open it and save it again".into())); }
    let stops = rule.steps.iter().any(|s| s.kind == "stop_message");
    for c in &rule.when.channels {
        if !is_open(conn, *c)? { return Ok(Some("a channel it listens in is gone or encrypted".into())); }
        if let Some(why) = may_listen(conn, by, is_owner, *c, stops)? { return Ok(Some(why.into())); }
    }
    if stops && rule.when.channels.is_empty() && !permissions::has(base, permissions::MANAGE_MESSAGES) { return Ok(Some("only somebody who may delete messages can have them stopped".into())); }
    if let Some(r) = rule.when.role { if members::get_role(conn, r)?.is_none_or(|r| r.name == "@everyone") { return Ok(Some("the role it waits for is gone".into())); } }
    for s in &rule.steps {
        match s.kind.as_str() {
            "say" => if let Some(c) = s.channels.first() {
                if !cards::open_to_the_server(conn, *c)? { return Ok(Some("the server can only write in an ordinary channel that is not encrypted".into())); }
                let needs = permissions::VIEW_CHANNEL | permissions::SEND_MESSAGES;
                if handlers::resolve_member_perms_pub(conn, by, *c, is_owner)? & needs != needs { return Ok(Some("a rule can only write where its maker may write".into())); }
            },
            "give_role" | "take_role" => if let Err(why) = cards::may_offer(conn, by, is_owner, &[s.role.unwrap_or(0)])? { return Ok(Some(why)); },
            "timeout" => if !permissions::has(base, permissions::TIMEOUT_MEMBERS) { return Ok(Some("only somebody who may give a timeout can have one given".into())); },
            _ => {}
        }
    }
    Ok(None)
}

/// A channel for everybody that the server can read. Never a private chat, a group or a ticket.
fn is_open(conn: &Connection, channel: u64) -> Result<bool> {
    Ok(!channel_class::resolve(conn, channel).refuses_server_authored_content() && channels::get_channel(conn, channel)?.is_some_and(|c| c.channel_type != ChannelType::Dm))
}

fn may_listen(conn: &Connection, by: &PublicKey, is_owner: bool, channel: u64, stops: bool) -> Result<Option<&'static str>> {
    let may = handlers::resolve_member_perms_pub(conn, by, channel, is_owner)?;
    if may & READS != READS { return Ok(Some("a rule can only listen where its maker may read")); }
    Ok((stops && !permissions::has(may, permissions::MANAGE_MESSAGES)).then_some("only somebody who may delete messages there can have them stopped"))
}

/// Does this rule count for this person? What is done AGAINST somebody only where its maker could do it: never to the owner, nor to
/// anybody who is not below its maker. Then the rule leaves them alone altogether.
fn counts_for(conn: &Connection, owner: Option<&PublicKey>, row: &Row, who: &PublicKey) -> Result<bool> {
    if !row.on || trouble(conn, owner, row.by.as_ref(), &row.rule)?.is_some() { return Ok(false); }
    if !row.rule.steps.iter().any(|s| s.kind == "stop_message" || s.kind == "timeout") { return Ok(true); }
    if owner == Some(who) || row.by.as_ref() == Some(who) { return Ok(false); }
    Ok(row.by.is_some() && row.by.as_ref() == owner || match &row.by { Some(by) => members::get_highest_role_position(conn, by)? > members::get_highest_role_position(conn, who)?, None => false })
}

/// Somebody who counts as a person here: no bot, no program, not the server itself.
pub(crate) fn is_person(conn: &Connection, who: &PublicKey) -> Result<bool> {
    Ok(members::get_member(conn, who)?.is_some_and(|m| !m.is_bot) && !members::is_program(conn, who) && !bots::is_system_identity(conn, who)?)
}

pub(crate) fn passing(conn: &Connection, who: &PublicKey) -> bool { members::guest_expiry(conn, who).is_some() || crate::sessions::has_mark(conn, who) }

/// Something happened to somebody. Asked for a person who leaves BEFORE their row goes, because it has the name.
pub fn happened(conn: &Connection, here: Here, who: &PublicKey, what: Happened) -> Vec<BroadcastEvent> {
    let go = || -> Result<Vec<BroadcastEvent>> {
        let (kind, role) = match what { Happened::Joined => ("joins", None), Happened::Left => ("leaves", None), Happened::GotRole(r) => ("gets_role", Some(r)), Happened::LostRole(r) => ("loses_role", Some(r)) };
        let all: Vec<Row> = rows(conn)?.into_iter().filter(|r| r.on && r.rule.when.kind == kind && r.rule.when.role == role).collect();
        if all.is_empty() || passing(conn, who) || !is_person(conn, who)? { return Ok(vec![]); }
        let mut events = Vec::new();
        for r in &all { if counts_for(conn, here.owner, r, who)? { events.extend(run(conn, here, r, who, None)); } }
        Ok(events)
    };
    go().unwrap_or_else(|e| { tracing::warn!("rules failed: {e}"); vec![] })
}

/// The rules that somebody's words set off. Asked before the message is stored.
#[derive(Default)]
pub struct Heard { hit: Vec<Row> }

/// `before`: what the message said until now, if it is being changed. What it said already does not count again.
pub fn heard(conn: &Connection, here: Here, who: &PublicKey, channel: u64, text: &str, before: Option<&str>) -> Heard {
    let go = || -> Result<Heard> {
        let mut hit = Vec::new();
        for r in rows(conn)?.into_iter().filter(|r| r.on && r.rule.when.kind == "says") {
            let when = &r.rule.when;
            if !word_filter::matches(&when.words, text) || before.is_some_and(|b| word_filter::matches(&when.words, b)) { continue; }
            if !is_open(conn, channel)? || !is_person(conn, who)? { return Ok(Heard::default()); }
            // A thread belongs to the channel it is in.
            let start = channels::get_channel(conn, channel)?.and_then(|c| c.thread_parent_message_id);
            let home = match start { Some(m) => messages::channel_of(conn, m)?.unwrap_or(channel), None => channel };
            if !when.channels.is_empty() && !when.channels.contains(&home) { continue; }
            if !counts_for(conn, here.owner, &r, who)? { continue; }
            let Some(by) = &r.by else { continue };
            if may_listen(conn, by, here.owner == Some(by), channel, r.stops())?.is_none() { hit.push(r); }
        }
        Ok(Heard { hit })
    };
    go().unwrap_or_else(|e| { tracing::warn!("rules failed: {e}"); Heard::default() })
}

impl Row { fn stops(&self) -> bool { self.rule.steps.iter().any(|s| s.kind == "stop_message") } }

impl Heard {
    /// The message is not to be stored. It never says which word it was.
    pub fn stops(&self) -> Option<String> { self.hit.iter().find(|r| r.stops()).map(|r| format!("a rule of this server (\"{}\") does not let this through", r.rule.name)) }

    /// Does what the rules say. `message`: the one that was stored, `None` if it was stopped.
    pub fn run(&self, conn: &Connection, here: Here, who: &PublicKey, channel: u64, message: Option<u64>) -> Vec<BroadcastEvent> {
        self.hit.iter().flat_map(|r| run(conn, here, r, who, Some((channel, message)))).collect()
    }
}

fn run(conn: &Connection, here: Here, row: &Row, who: &PublicKey, at: Option<(u64, Option<u64>)>) -> Vec<BroadcastEvent> {
    let mut events = Vec::new();
    // Counted once, however much it says.
    let talks = row.rule.steps.iter().any(|s| s.kind == "say" || s.kind == "tell") && may_talk(conn, row, who, &mut events).unwrap_or(false);
    for s in &row.rule.steps {
        if !talks && (s.kind == "say" || s.kind == "tell") { continue; }
        match step(conn, here, row, s, who, at) { Ok(more) => events.extend(more), Err(e) => tracing::warn!("rule {} failed at {}: {e}", row.id, s.kind) }
    }
    events
}

/// Kept in memory only (a TEMP table): who set off which rule is nobody's business a minute later.
fn may_talk(conn: &Connection, row: &Row, who: &PublicKey, events: &mut Vec<BroadcastEvent>) -> Result<bool> {
    let (now, key) = (db::now() as i64, who.as_bytes().as_slice());
    conn.execute_batch("CREATE TEMP TABLE IF NOT EXISTS rule_talks (rule INTEGER NOT NULL, who BLOB NOT NULL, at INTEGER NOT NULL)")?;
    conn.execute("DELETE FROM temp.rule_talks WHERE at <= ?1", [now - 60])?;
    let (one, all, said): (i64, i64, i64) = conn.query_row("SELECT COUNT(*) FILTER (WHERE who = ?2), COUNT(*) FILTER (WHERE who != X''), COUNT(*) FILTER (WHERE who = X'') FROM temp.rule_talks WHERE rule = ?1", params![row.id, key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    if one >= TALKS_FOR_ONE { return Ok(false); }
    let full = all >= TALKS;
    if full && said > 0 { return Ok(false); }
    conn.execute("INSERT INTO temp.rule_talks (rule, who, at) VALUES (?1, ?2, ?3)", params![row.id, if full { &[][..] } else { key }, now])?;
    // Those who manage the server hear of it, once.
    if full { events.extend(note(conn, None, "rule_quiet", serde_json::json!({ "rule": row.rule.name }))); }
    Ok(!full)
}

fn note(conn: &Connection, about: Option<&PublicKey>, action: &str, meta: serde_json::Value) -> Option<BroadcastEvent> {
    bots::get_or_create_system_identity(conn).ok().and_then(|me| handlers::audit_emit(conn, &me, about, action, meta))
}

fn step(conn: &Connection, here: Here, row: &Row, s: &RulePart, who: &PublicKey, at: Option<(u64, Option<u64>)>) -> Result<Vec<BroadcastEvent>> {
    let everybody = |event| vec![BroadcastEvent { target: EventTarget::All, event }];
    Ok(match s.kind.as_str() {
        "say" => {
            let channel = match (s.channels.first(), at) {
                (Some(c), _) => *c,
                // Where it was written; in a forum that is the thread of the post, and one that was stopped has none.
                (None, Some((c, message))) => if forums::is_forum(conn, c)? {
                    let thread = message.map(|m| conn.query_row("SELECT id FROM channels WHERE thread_parent_message_id = ?1 AND deleted = 0", [m as i64], |r| r.get::<_, i64>(0)).optional()).transpose()?.flatten();
                    let Some(t) = thread else { return Ok(vec![]) };
                    t as u64
                } else { c },
                (None, None) => return Ok(vec![]),
            };
            let id = cards::say(conn, channel, &words(conn, here, &s.text, who, Some(channel), at)?, "Farder")?;
            vec![cards::shown(conn, id)?]
        }
        "tell" => { if !passing(conn, who) { helpers::tell(conn, who, &words(conn, here, &s.text, who, None, at)?)?; } vec![] }
        "give_role" | "take_role" => {
            let (Some(role), give) = (s.role, s.kind == "give_role") else { return Ok(vec![]) };
            if passing(conn, who) || members::get_member_role_ids(conn, who)?.contains(&role) == give { return Ok(vec![]); }
            if give { members::assign_role(conn, who, role)? } else { members::unassign_role(conn, who, role)? }
            everybody(ServerEvent::PermissionsChanged)
        }
        "timeout" => {
            let until = db::now() * 1000 + u64::from(s.minutes) * 60_000;
            let has: Option<i64> = conn.query_row("SELECT timeout_until FROM members WHERE public_key = ?1", [who.as_bytes().as_slice()], |r| r.get(0))?;
            if has.is_some_and(|h| h as u64 >= until) { return Ok(vec![]); }
            let reason = format!("Rule: {}", row.rule.name);
            members::set_timeout(conn, who, until, Some(&reason))?;
            let mut events = everybody(ServerEvent::MemberTimeoutChanged { public_key: who.clone(), until_ms: Some(until), reason: Some(reason) });
            events.extend(note(conn, Some(who), "timeout", serde_json::json!({ "until_ms": until, "rule": row.rule.name })));
            events
        }
        _ => vec![],
    })
}

fn words(conn: &Connection, here: Here, text: &str, who: &PublicKey, said_in: Option<u64>, at: Option<(u64, Option<u64>)>) -> Result<String> {
    let place = match at { Some((c, _)) => channels::get_channel(conn, c)?.map(|c| format!("#{}", c.name)), None => None }.unwrap_or_default();
    let count = helpers::how_many(conn)?.to_string();
    Ok(helpers::with_words(text, &[("{name}", &helpers::name_of(conn, who, said_in)?), ("{server}", here.server), ("{count}", &count), ("{channel}", &place)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use farder_crypto::identity::Keypair;

    struct World { conn: Connection, owner: PublicKey, ann: PublicKey, hall: u64, role: u64 }

    fn person(conn: &Connection, name: &str) -> PublicKey { let k = Keypair::generate().public_key(); members::register_member(conn, &k, name).unwrap(); k }
    fn world() -> World {
        let conn = db::open_in_memory().unwrap();
        let (owner, ann) = (person(&conn, "Owner"), person(&conn, "Ann"));
        let hall = channels::create_channel(&conn, "hall", ChannelType::Text, None, 0).unwrap();
        // What everybody may do is a role too.
        let all = members::list_roles(&conn).unwrap().into_iter().find(|r| r.name == "@everyone").map(|r| r.id).unwrap_or_else(|| members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, false, false).unwrap());
        for k in [&owner, &ann] { members::assign_role(&conn, k, all).unwrap(); }
        let role = members::create_role(&conn, "Fan", 0, None, 1, false, false).unwrap();
        World { conn, owner, ann, hall, role }
    }
    fn part(kind: &str) -> RulePart { RulePart { kind: kind.into(), ..Default::default() } }
    fn says(word: &str) -> RulePart { RulePart { words: vec![word.into()], ..part("says") } }
    fn say(text: &str, channel: Option<u64>) -> RulePart { RulePart { text: text.into(), channels: channel.into_iter().collect(), ..part("say") } }
    fn timeout(minutes: u32) -> RulePart { RulePart { minutes, ..part("timeout") } }
    fn with_role(kind: &str, role: u64) -> RulePart { RulePart { role: Some(role), ..part(kind) } }
    fn rule(when: RulePart, steps: Vec<RulePart>) -> Rule { Rule { name: "Test".into(), when, steps } }
    fn said(events: &[BroadcastEvent]) -> Vec<String> { events.iter().filter_map(|e| match &e.event { ServerEvent::NewMessage { message } => Some(message.content.clone()), _ => None }).collect() }

    impl World {
        fn here(&self) -> Here<'_> { Here { server: "Home", owner: Some(&self.owner) } }
        fn save(&self, by: &PublicKey, r: Rule) -> std::result::Result<(), String> { save(&self.conn, Some(&self.owner), by, None, r).unwrap() }
        /// Whether it was stopped, and what came of it.
        fn write(&self, who: &PublicKey, channel: u64, text: &str) -> (bool, Vec<BroadcastEvent>) {
            let h = heard(&self.conn, self.here(), who, channel, text, None);
            let stopped = h.stops().is_some();
            let id = (!stopped).then(|| messages::insert_message(&self.conn, channel, who, text, None).unwrap());
            (stopped, h.run(&self.conn, self.here(), who, channel, id))
        }
        fn has(&self, who: &PublicKey, role: u64) -> bool { members::get_member_role_ids(&self.conn, who).unwrap().contains(&role) }
        fn timed_out(&self, who: &PublicKey) -> Option<i64> { self.conn.query_row("SELECT timeout_until FROM members WHERE public_key = ?1", [who.as_bytes().as_slice()], |r| r.get(0)).unwrap() }
        fn boss(&self, name: &str, powers: u64, position: u32) -> (PublicKey, u64) {
            let k = person(&self.conn, name);
            let r = members::create_role(&self.conn, name, powers | permissions::DEFAULT_EVERYONE, None, position, false, false).unwrap();
            let all = members::list_roles(&self.conn).unwrap().into_iter().find(|r| r.name == "@everyone").unwrap().id;
            for r in [r, all] { members::assign_role(&self.conn, &k, r).unwrap(); }
            (k, r)
        }
    }

    #[test]
    fn a_word_is_answered_where_it_was_written_and_nothing_else_is() {
        let w = world();
        w.save(&w.owner, rule(says("Rules"), vec![say("{name}, see #info ({channel})", None), RulePart { text: "Hi {name} of {server}".into(), ..part("tell") }])).unwrap();
        assert_eq!(said(&w.write(&w.ann, w.hall, "where are the RULES?").1), ["Ann, see #info (#hall)"]);
        assert_eq!(helpers::take_outbox(&w.conn).unwrap(), [(w.ann.clone(), "Hi Ann of Home".into())]);
        assert!(w.write(&w.ann, w.hall, "a ruleset").1.is_empty());
        let me = bots::get_or_create_system_identity(&w.conn).unwrap();
        assert!(w.write(&me, w.hall, "rules").1.is_empty(), "not what the server says");
        // Changing a message counts when the word is new in it.
        let again = |before| heard(&w.conn, w.here(), &w.ann, w.hall, "the rules", Some(before)).hit.len();
        assert_eq!((again("the roles"), again("rules!")), (1, 0));
    }

    #[test]
    fn only_in_its_channels_and_their_threads_and_never_where_it_is_private() {
        let w = world();
        let desk = channels::create_channel(&w.conn, "desk", ChannelType::Text, None, 1).unwrap();
        w.save(&w.owner, rule(RulePart { channels: vec![w.hall], ..says("help") }, vec![say("coming", None)])).unwrap();
        w.save(&w.owner, rule(says("secret"), vec![say("heard", None)])).unwrap();
        let m = messages::insert_message(&w.conn, w.hall, &w.ann, "a start", None).unwrap();
        let thread = channels::create_thread(&w.conn, "a start", w.hall, m).unwrap();
        assert_eq!(said(&w.write(&w.ann, thread, "help").1), ["coming"]);
        assert!(w.write(&w.ann, desk, "help").1.is_empty());
        let group = crate::groups::create(&w.conn, &w.ann, "us", &[w.owner.clone()]).unwrap().unwrap();
        assert!(heard(&w.conn, w.here(), &w.ann, group, "secret", None).hit.is_empty());
        w.conn.execute("UPDATE channels SET content_class = 'e2ee' WHERE id = ?1", [w.hall as i64]).unwrap();
        assert!(heard(&w.conn, w.here(), &w.ann, w.hall, "secret help", None).hit.is_empty());
        assert!(list(&w.conn, Some(&w.owner)).unwrap()[0].trouble.is_some(), "and it says why");
    }

    #[test]
    fn stopping_and_timeouts_spare_the_owner_and_whoever_is_not_below_the_maker() {
        let w = world();
        let powers = permissions::MANAGE_SERVER | permissions::MANAGE_MESSAGES | permissions::TIMEOUT_MEMBERS;
        let ((mia, role), (peer, _)) = (w.boss("Mia", powers, 5), w.boss("Peer", 0, 5));
        w.save(&mia, rule(says("scam"), vec![part("stop_message"), timeout(10), say("{name} was stopped", None)])).unwrap();
        for spared in [&w.owner, &mia, &peer] { let (stopped, events) = w.write(spared, w.hall, "scam"); assert!(!stopped && events.is_empty() && w.timed_out(spared).is_none()); }
        let (stopped, events) = w.write(&w.ann, w.hall, "a scam");
        assert!(stopped);
        assert_eq!(said(&events), ["Ann was stopped"]);
        let until = w.timed_out(&w.ann).unwrap();
        assert!(until > db::now() as i64 * 1000);
        // A longer one is not made shorter, and writing it often is no way past the rule.
        members::set_timeout(&w.conn, &w.ann, until as u64 + 9_000_000, None).unwrap();
        for _ in 0..10 { assert!(w.write(&w.ann, w.hall, "scam").0); }
        assert_eq!(w.timed_out(&w.ann), Some(until + 9_000_000));
        // Mia may not delete messages any more: the rule sleeps, and says so.
        w.conn.execute("UPDATE roles SET permissions = ?2 WHERE id = ?1", params![role as i64, (powers & !permissions::MANAGE_MESSAGES) as i64]).unwrap();
        assert!(!w.write(&w.ann, w.hall, "scam").0);
        assert!(list(&w.conn, Some(&w.owner)).unwrap()[0].trouble.as_ref().unwrap().contains("delete messages"));
        // The words of a rule are in nothing that is written down.
        let log = serde_json::to_string(&audit::list(&w.conn, None, 50).unwrap()).unwrap();
        assert!(!log.contains("scam"), "{log}");
    }

    #[test]
    fn a_rule_does_no_more_than_its_maker_could() {
        let w = world();
        let (mia, _) = w.boss("Mia", permissions::MANAGE_SERVER, 5);
        let no = |r: Rule| w.save(&mia, r).unwrap_err();
        assert!(no(rule(says("x"), vec![part("stop_message")])).contains("delete messages"));
        assert!(no(rule(says("x"), vec![timeout(5)])).contains("timeout"));
        let high = members::create_role(&w.conn, "High", 0, None, 9, false, false).unwrap();
        let admin = members::create_role(&w.conn, "Admin", permissions::BAN_MEMBERS, None, 2, false, false).unwrap();
        for r in [high, admin, 9999] { no(rule(part("joins"), vec![with_role("give_role", r)])); }
        assert!(w.save(&w.owner, rule(part("joins"), vec![with_role("give_role", admin)])).is_err(), "not even the owner's rule hands out power");
        // A room Mia cannot look into.
        let room = channels::create_channel(&w.conn, "room", ChannelType::Text, None, 2).unwrap();
        let all = members::list_roles(&w.conn).unwrap().into_iter().find(|r| r.name == "@everyone").unwrap().id;
        w.conn.execute("INSERT INTO channel_overrides (channel_id, role_id, allow_bits, deny_bits) VALUES (?1, ?2, 0, ?3)", params![room as i64, all as i64, (READS | permissions::SEND_MESSAGES) as i64]).unwrap();
        no(rule(RulePart { channels: vec![room], ..says("x") }, vec![say("psst", Some(w.hall))]));
        no(rule(part("joins"), vec![say("hello", Some(room))]));
        w.save(&mia, rule(says("x"), vec![say("heard", Some(w.hall))])).unwrap();
        assert!(w.write(&w.owner, room, "x").1.is_empty(), "every channel means every channel Mia can read");
        // Turned off by the owner: Mia turns on only what she may have.
        w.save(&w.owner, rule(says("y"), vec![part("stop_message")])).unwrap();
        let id = list(&w.conn, None).unwrap()[1].id;
        switch(&w.conn, Some(&w.owner), &w.owner, id, false).unwrap().unwrap();
        assert!(!w.write(&w.ann, w.hall, "y").0);
        assert!(switch(&w.conn, Some(&w.owner), &mia, id, true).unwrap().is_err());
    }

    #[test]
    fn roles_that_give_each_other_do_not_go_round_and_one_with_power_later_is_not_given() {
        let w = world();
        let two = members::create_role(&w.conn, "Two", 0, None, 1, false, false).unwrap();
        w.save(&w.owner, rule(with_role("gets_role", w.role), vec![with_role("give_role", two), with_role("take_role", w.role)])).unwrap();
        w.save(&w.owner, rule(with_role("gets_role", two), vec![with_role("give_role", w.role), with_role("take_role", two)])).unwrap();
        members::assign_role(&w.conn, &w.ann, w.role).unwrap();
        happened(&w.conn, w.here(), &w.ann, Happened::GotRole(w.role));
        assert!(w.has(&w.ann, two) && !w.has(&w.ann, w.role), "one step, and that is all");
        members::unassign_role(&w.conn, &w.ann, two).unwrap();
        w.conn.execute("UPDATE roles SET permissions = ?2 WHERE id = ?1", params![two as i64, permissions::KICK_MEMBERS as i64]).unwrap();
        happened(&w.conn, w.here(), &w.ann, Happened::GotRole(w.role));
        assert!(!w.has(&w.ann, two));
        assert!(happened(&w.conn, w.here(), &w.ann, Happened::LostRole(w.role)).is_empty());
    }

    #[test]
    fn it_talks_only_so_often_and_says_once_that_it_went_quiet() {
        let w = world();
        w.save(&w.owner, rule(says("hey"), vec![say("ho", None), with_role("give_role", w.role)])).unwrap();
        let talks = (0..6).filter(|_| !said(&w.write(&w.ann, w.hall, "hey").1).is_empty()).count() as i64;
        assert_eq!(talks, TALKS_FOR_ONE);
        members::unassign_role(&w.conn, &w.ann, w.role).unwrap();
        w.write(&w.ann, w.hall, "hey");
        assert!(w.has(&w.ann, w.role), "what it does goes on");
        let more = (0..60).filter(|i| !said(&w.write(&person(&w.conn, &format!("P{i}")), w.hall, "hey").1).is_empty()).count() as i64;
        assert_eq!(talks + more, TALKS);
        assert_eq!(audit::list(&w.conn, None, 100).unwrap().iter().filter(|e| e.action == "rule_quiet").count(), 1);
    }

    #[test]
    fn nonsense_is_refused_and_a_rule_without_its_maker_sleeps() {
        let w = world();
        let hello = || rule(part("joins"), vec![say("hi {name}", Some(w.hall))]);
        for bad in [
            rule(part("joins"), vec![]), rule(part("moon"), vec![say("a", Some(w.hall))]), rule(part("joins"), vec![part("explode")]), rule(part("joins"), vec![say("a", None)]),
            rule(part("joins"), vec![part("stop_message")]), rule(says("*"), vec![say("a", None)]), rule(says("a"), vec![timeout(0)]), rule(part("leaves"), vec![with_role("give_role", w.role)]),
            Rule { name: " ".into(), ..hello() }, rule(part("joins"), vec![say("a", Some(w.hall)); 7]),
        ] { assert!(w.save(&w.owner, bad.clone()).is_err(), "{bad:?}"); }
        w.save(&w.owner, hello()).unwrap();
        assert_eq!(said(&happened(&w.conn, w.here(), &w.ann, Happened::Joined)), ["hi Ann"]);
        forget_maker(&w.conn, &w.owner).unwrap();
        assert!(happened(&w.conn, w.here(), &w.ann, Happened::Joined).is_empty());
        let id = list(&w.conn, Some(&w.owner)).unwrap()[0].id;
        save(&w.conn, Some(&w.owner), &w.owner, Some(id), hello()).unwrap().unwrap();
        assert_eq!(said(&happened(&w.conn, w.here(), &w.ann, Happened::Joined)).len(), 1);
        for _ in 1..MOST { w.save(&w.owner, hello()).unwrap(); }
        assert!(w.save(&w.owner, hello()).is_err() && remove(&w.conn, id).unwrap() && !remove(&w.conn, id).unwrap());
    }
}

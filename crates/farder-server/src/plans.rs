//! Things the server does again and again: private reminders, messages in a channel, events (docs/modules/helpers.md).
//!
//! The app sends every moment of the next year, so nothing here knows about days, months or clocks that change, and the server never learns
//! where anybody lives. A plan moves on BEFORE it is carried out, in one transaction: at most once, whatever happens in between.
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{Every, PlanInfo, PlanWhat, ServerEvent};
use rusqlite::{params, Connection, OptionalExtension};

use crate::{cards::Answer, channel_events::{self, ParsedEvent, WhenSpec}, events::{BroadcastEvent, EventTarget}, members, permissions};

const HOUR: u64 = 3600;
const LONGEST_AHEAD: u64 = 366 * 86_400;
const MOST_TIMES: usize = 400;
/// Private reminders of one person, events of one person, and what a whole server can have in its channels.
const MOST_EACH: i64 = 20;
const MOST_IN_ALL: i64 = 100;

struct Row { id: i64, owner: PublicKey, channel_id: u64, what: PlanWhat, every: Every, times: Vec<u64>, event_id: Option<i64> }

const COLUMNS: &str = "id, owner, channel_id, what, every, times, event_id";

fn rows(conn: &Connection, wanted: &str, args: impl rusqlite::Params) -> Result<Vec<Row>> {
    let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} FROM plans WHERE {wanted}"))?;
    let mut found = stmt.query(args)?;
    let mut out = Vec::new();
    while let Some(r) = found.next()? {
        out.push(Row {
            id: r.get(0)?,
            owner: PublicKey::from_bytes(r.get::<_, Vec<u8>>(1)?.try_into().map_err(|_| anyhow::anyhow!("not a key"))?),
            channel_id: r.get::<_, i64>(2)? as u64,
            what: serde_json::from_str(&r.get::<_, String>(3)?)?,
            every: serde_json::from_str(&r.get::<_, String>(4)?)?,
            times: serde_json::from_str(&r.get::<_, String>(5)?)?,
            event_id: r.get(6)?,
        });
    }
    Ok(out)
}

/// Their own, and with `manages` everybody's but the private ones. The next first.
pub fn list(conn: &Connection, who: &PublicKey, manages: bool) -> Result<Vec<PlanInfo>> {
    let all = rows(conn, "owner = ?1 OR (?2 AND private = 0) ORDER BY next, id", params![who.as_bytes().as_slice(), manages])?;
    Ok(all.into_iter().filter_map(|r| Some(PlanInfo {
        id: r.id, by: r.owner, channel_id: r.channel_id, what: r.what, every: r.every, next: *r.times.first()?, last: *r.times.last()?, event_id: r.event_id,
    })).collect())
}

/// Whoever made it, or for what is not private somebody who manages the server. False: there is no such plan for them.
pub fn stop(conn: &Connection, id: i64, who: &PublicKey, manages: bool) -> Result<bool> {
    Ok(conn.execute("DELETE FROM plans WHERE id = ?1 AND (owner = ?2 OR (?3 AND private = 0))", params![id, who.as_bytes().as_slice(), manages])? > 0)
}

/// The card of an event was deleted: it does not come back.
pub fn stop_event(conn: &Connection, event_id: i64) -> Result<usize> { Ok(conn.execute("DELETE FROM plans WHERE event_id = ?1", [event_id])?) }

pub fn forget_owner(conn: &Connection, who: &PublicKey) -> Result<usize> { Ok(conn.execute("DELETE FROM plans WHERE owner = ?1", [who.as_bytes().as_slice()])?) }

fn parsed(what: &PlanWhat, at: u64) -> Option<ParsedEvent> {
    let PlanWhat::Event { title, description, location, remind_lead } = what else { return None };
    Some(ParsedEvent { title: title.clone(), when: WhenSpec::Absolute(at), location: location.clone(), description: description.clone(), remind_lead: *remind_lead })
}

/// Checks everything but who may; that the handler did.
pub fn make(conn: &Connection, owner: &PublicKey, channel_id: u64, mut what: PlanWhat, every: Every, times: Vec<u64>, now: u64) -> Answer<Vec<BroadcastEvent>> {
    if times.len() < 2 || times.len() > MOST_TIMES || times.windows(2).any(|w| w[1] < w[0].saturating_add(HOUR)) { return Ok(Err("these times do not work: between 2 and 400 of them, at least an hour apart".into())); }
    if times[0] < now + 60 || times[times.len() - 1] > now + LONGEST_AHEAD { return Ok(Err("the first time has to be at least a minute from now, and the last one within a year".into())); }
    let tidy = |t: &mut Option<String>| *t = t.take().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    let private = matches!(what, PlanWhat::Reminder { .. });
    match &mut what {
        PlanWhat::Reminder { text } | PlanWhat::Post { text } => {
            *text = text.trim().to_string();
            let most = if private { crate::reminders::MAX_REMINDER_TEXT } else { 2000 };
            if text.is_empty() || text.chars().count() > most { return Ok(Err(format!("the text needs between 1 and {most} letters"))); }
        }
        PlanWhat::Event { title, description, location, remind_lead } => {
            *title = title.trim().to_string();
            tidy(description); tidy(location);
            if let Err(why) = channel_events::validate_event_fields(title, description.as_deref(), location.as_deref()) { return Ok(Err(why)); }
            if remind_lead.is_some_and(|l| !channel_events::REMIND_LEADS.contains(&l)) { return Ok(Err("a reminder comes 15 minutes, an hour or a day before".into())); }
        }
    }
    let count = |wanted: &str| conn.query_row(&format!("SELECT COUNT(*) FROM plans WHERE {wanted}"), params![owner.as_bytes().as_slice(), private], |r| r.get::<_, i64>(0));
    if count("owner = ?1 AND private = ?2")? >= MOST_EACH { return Ok(Err(format!("you have {MOST_EACH} of these already: stop one first"))); }
    if !private && count("private = ?2 AND ?1 IS NOT NULL")? >= MOST_IN_ALL { return Ok(Err(format!("this server has {MOST_IN_ALL} of these already: stop one first"))); }

    let tx = conn.unchecked_transaction()?;
    let (mut events, mut event_id) = (Vec::new(), None);
    if let Some(event) = parsed(&what, times[0]) {
        let (id, shown) = post_event(&tx, channel_id, owner, &event, now)?;
        event_id = Some(id);
        events = shown;
    }
    tx.execute(
        "INSERT INTO plans (owner, private, channel_id, what, every, times, next, event_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![owner.as_bytes().as_slice(), private, channel_id as i64, serde_json::to_string(&what)?, serde_json::to_string(&every)?, serde_json::to_string(&times)?, times[0] as i64, event_id],
    )?;
    tx.commit()?;
    Ok(Ok(events))
}

fn post_event(conn: &Connection, channel_id: u64, owner: &PublicKey, event: &ParsedEvent, now: u64) -> Result<(i64, Vec<BroadcastEvent>)> {
    let (message, event) = channel_events::event_card(conn, channel_id, owner, event, now)?;
    let to = || EventTarget::Subscribers(channel_id);
    Ok((event.id, vec![BroadcastEvent { target: to(), event: ServerEvent::NewMessage { message } }, BroadcastEvent { target: to(), event: ServerEvent::EventUpdated { event } }]))
}

fn still_here(conn: &Connection, who: &PublicKey) -> Result<bool> { Ok(members::get_member(conn, who)?.is_some_and(|m| !m.banned && !m.revoked)) }

/// Whether somebody may still have an event of theirs posted there. Whatever they were when they made it.
fn may_post(conn: &Connection, server_owner: Option<&PublicKey>, who: &PublicKey, channel_id: u64) -> Result<bool> {
    if !crate::cards::open_to_the_server(conn, channel_id)? || !still_here(conn, who)? { return Ok(false); }
    let needs = permissions::VIEW_CHANNEL | permissions::SEND_MESSAGES;
    Ok(crate::handlers::resolve_member_perms_pub(conn, who, channel_id, server_owner == Some(who))? & needs == needs)
}

/// What came of one plan.
#[derive(Default)]
pub struct Done { pub events: Vec<BroadcastEvent>, pub dm: Option<(PublicKey, String)> }

/// Everything whose time has come. One that fails does not stop the others, and is not tried again for the same time.
pub fn run_due(conn: &Connection, server_owner: Option<&PublicKey>, now: u64) -> Result<Vec<Done>> {
    let due = rows(conn, "next <= ?1 ORDER BY next, id LIMIT 200", [now as i64])?;
    let mut out = Vec::new();
    for plan in due {
        let (id, left) = (plan.id, plan.after(now));
        match run(conn, server_owner, plan, now) {
            Ok(done) => out.push(done),
            Err(e) => {
                tracing::warn!("plan {id} failed: {e}");
                move_on(conn, id, &left)?;
            }
        }
    }
    Ok(out)
}

impl Row {
    /// The server may have been off for days: what was missed is not made up for, one by one.
    fn after(&self, now: u64) -> Vec<u64> { self.times.iter().copied().filter(|t| *t > now + 60).collect() }
}

fn move_on(conn: &Connection, id: i64, left: &[u64]) -> Result<()> {
    match left.first() {
        Some(next) => conn.execute("UPDATE plans SET times = ?2, next = ?3 WHERE id = ?1", params![id, serde_json::to_string(left)?, *next as i64])?,
        None => conn.execute("DELETE FROM plans WHERE id = ?1", [id])?,
    };
    Ok(())
}

fn run(conn: &Connection, server_owner: Option<&PublicKey>, plan: Row, now: u64) -> Result<Done> {
    let tx = conn.unchecked_transaction()?;
    let was = plan.times.iter().copied().filter(|t| *t <= now).max().unwrap_or(now);
    let left = plan.after(now);
    move_on(&tx, plan.id, &left)?;
    let give_up = |tx: &Connection| tx.execute("DELETE FROM plans WHERE id = ?1", [plan.id]);
    let mut done = Done::default();
    match &plan.what {
        PlanWhat::Reminder { text } => {
            if still_here(&tx, &plan.owner)? { done.dm = Some((plan.owner.clone(), format!("⏰ {text}\n— this repeats. You can stop it in Settings, Reminders."))); } else { give_up(&tx)?; }
        }
        PlanWhat::Post { text } => {
            if !crate::cards::open_to_the_server(&tx, plan.channel_id)? { give_up(&tx)?; }
            // "Good morning" in the evening helps nobody.
            else if now < was + HOUR { let id = crate::cards::say(&tx, plan.channel_id, text, "Farder")?; done.events.push(crate::cards::shown(&tx, id)?); }
        }
        PlanWhat::Event { .. } => match left.first().and_then(|next| parsed(&plan.what, *next)) {
            Some(event) if may_post(&tx, server_owner, &plan.owner, plan.channel_id)? => {
                let (event_id, events) = post_event(&tx, plan.channel_id, &plan.owner, &event, now)?;
                tx.execute("UPDATE plans SET event_id = ?2 WHERE id = ?1", params![plan.id, event_id])?;
                done.events = events;
            }
            Some(_) => { give_up(&tx)?; }
            None => {}
        },
    }
    tx.commit()?;
    Ok(done)
}

/// Whether members may make events here at all: whoever manages the server decides that with a command for it.
pub fn events_allowed(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row("SELECT 1 FROM commands WHERE kind = 'event' LIMIT 1", [], |_| Ok(())).optional()?.is_some())
}

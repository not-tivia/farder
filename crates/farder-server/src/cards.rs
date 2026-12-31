//! Cards with buttons that the server posts (docs/modules/helpers.md). One kind of message for all helpers, so an app that knows
//! cards can show one that was thought of after it was made. A card is an ordinary message with the widget `{"type":"card","id":n}`;
//! its text is what an older app shows. What a card says is worked out anew each time, from its row and from what is true now.
use anyhow::{Context, Result};
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{CardButton, CardInfo, MessageInfo, ProgramButton, RoleInfo, RoleMenu, ServerEvent, SuggestionBox, TicketDesk};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::{events::{BroadcastEvent, EventTarget}, members, messages, permissions};

/// What a card is about, as it is kept.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Body {
    Roles(RoleMenu),
    Suggestions(SuggestionBox),
    Idea { by: PublicKey, text: String, status: Option<u64> },
    Tickets(TicketDesk),
    /// Dice, a coin, a pick: nothing to press.
    Luck { title: String, text: String },
    Game(crate::games::Game),
    /// Somebody looks for people to play with.
    Players(crate::games::Players),
    /// A message of a program, which is told who presses what.
    /// `edits`: how often it was changed. It is part of the numbers of its buttons, so a press meant for an old button never hits a new one.
    Program { by: PublicKey, text: String, buttons: Vec<ProgramButton>, edits: u64 },
}

const FOR: u64 = 1;
const AGAINST: u64 = 2;
/// What can become of an idea; the number is the button's.
const STATUS: [(u64, &str); 3] = [(10, "Planned"), (11, "Done"), (12, "Declined")];
/// Ideas of one person in a day.
const IDEAS_A_DAY: i64 = 10;

/// `rev`: how often it has changed, see `CardInfo.rev`.
pub struct Row { pub id: i64, pub channel_id: u64, pub message_id: u64, pub body: Body, pub rev: u64 }

/// What came of pressing a button.
#[derive(Default, Debug)]
pub struct Pressed { pub said: Option<String>, pub go_to: Option<u64>, pub events: Vec<BroadcastEvent> }

/// Either it worked, or the reason for the person who asked.
pub type Answer<T> = Result<std::result::Result<T, String>>;

pub fn get(conn: &Connection, id: i64) -> Result<Option<Row>> {
    // A card goes with its message.
    let row = conn.query_row(
        "SELECT c.channel_id, c.message_id, c.body, c.rev FROM cards c JOIN messages m ON m.id = c.message_id WHERE c.id = ?1 AND m.hidden_by IS NULL",
        [id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?)),
    ).optional()?;
    row.map(|(c, m, body, rev)| Ok(Row { rev: rev as u64, id, channel_id: c as u64, message_id: m as u64, body: serde_json::from_str(&body)? })).transpose()
}

/// Says something as the server itself. `Err` in an encrypted channel (`messages.rs`): ask [`open_to_the_server`] first.
pub fn say(conn: &Connection, channel_id: u64, text: &str, name: &str) -> Result<u64> {
    let me = crate::bots::get_or_create_system_identity(conn)?;
    messages::insert_message_with_author_name(conn, channel_id, &me, text, None, Some(name), Some("BOT"))
}

/// The event that shows a message the server wrote.
pub fn shown(conn: &Connection, message_id: u64) -> Result<BroadcastEvent> {
    let me = crate::bots::get_or_create_system_identity(conn)?;
    let message: MessageInfo = messages::get_message(conn, message_id, &me)?.context("the message is gone")?;
    Ok(BroadcastEvent { target: EventTarget::Subscribers(message.channel_id), event: ServerEvent::NewMessage { message } })
}

/// An ordinary text channel that is there and that the server can write in.
pub fn open_to_the_server(conn: &Connection, channel_id: u64) -> Result<bool> {
    use farder_protocol::server::ChannelType::{Announcement, Text};
    Ok(crate::channels::get_channel(conn, channel_id)?.is_some_and(|c| matches!(c.channel_type, Text | Announcement))
        && !crate::channel_class::resolve(conn, channel_id).refuses_server_authored_content())
}

pub fn post(conn: &Connection, channel_id: u64, name: &str, body: &Body) -> Result<(i64, Vec<BroadcastEvent>)> {
    let tx = conn.unchecked_transaction()?;
    let message_id = say(&tx, channel_id, "", name)?;
    tx.execute("INSERT INTO cards (channel_id, message_id, body) VALUES (?1, ?2, ?3)", params![channel_id as i64, message_id as i64, serde_json::to_string(body)?])?;
    let id = tx.last_insert_rowid();
    messages::set_widget(&tx, message_id, &serde_json::json!({ "type": "card", "id": id }).to_string())?;
    let card = info(&tx, &Row { id, channel_id, message_id, body: body.clone(), rev: 0 })?;
    messages::edit_message(&tx, message_id, &in_words(&card))?;
    tx.execute("UPDATE messages SET edited_at = NULL WHERE id = ?1", [message_id as i64])?;
    let shown = shown(&tx, message_id)?;
    tx.commit()?;
    Ok((id, vec![shown]))
}

/// The number of a program's first button is one more than this.
fn before_first(edits: u64) -> u64 { edits * 100 }

/// What can be wrong with the buttons of a program.
pub fn check_buttons(buttons: &[ProgramButton]) -> std::result::Result<(), &'static str> {
    let short = |s: &str, most: usize| !s.trim().is_empty() && s.chars().count() <= most && !s.chars().any(char::is_control);
    if buttons.len() > 10 { return Err("a message can have at most 10 buttons"); }
    if !buttons.iter().all(|b| short(&b.label, 60)) { return Err("every button needs a label of at most 60 characters"); }
    if !buttons.iter().all(|b| b.ask.as_deref().is_none_or(|a| short(a, 200))) { return Err("a question can have at most 200 characters"); }
    if !buttons.iter().all(|b| b.colour.as_deref().is_none_or(|c| !c.is_empty() && farder_crypto::about::is_colour(c))) { return Err("a colour is written like #336699"); }
    Ok(())
}

/// For apps that know no cards, for the search, for notifications, and for the filters.
pub fn program_words(text: &str, buttons: &[ProgramButton]) -> String {
    [text.to_string(), buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>().join(", ")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
}

/// Buttons below a message that is there already.
pub fn put_on(conn: &Connection, channel_id: u64, message_id: u64, body: &Body) -> Result<i64> {
    conn.execute("INSERT INTO cards (channel_id, message_id, body) VALUES (?1, ?2, ?3)", params![channel_id as i64, message_id as i64, serde_json::to_string(body)?])?;
    let id = conn.last_insert_rowid();
    messages::set_widget(conn, message_id, &serde_json::json!({ "type": "card", "id": id }).to_string())?;
    Ok(id)
}

/// The card has another content from now on.
pub fn change(conn: &Connection, row: &Row) -> Result<BroadcastEvent> {
    conn.execute("UPDATE cards SET body = ?2 WHERE id = ?1", params![row.id, serde_json::to_string(&row.body)?])?;
    updated(conn, row)
}

pub fn updated(conn: &Connection, row: &Row) -> Result<BroadcastEvent> {
    let rev: i64 = conn.query_row("UPDATE cards SET rev = rev + 1 WHERE id = ?1 RETURNING rev", [row.id], |r| r.get(0))?;
    let row = &Row { rev: rev as u64, body: row.body.clone(), ..*row };
    Ok(BroadcastEvent { target: EventTarget::Subscribers(row.channel_id), event: ServerEvent::CardUpdated { card: info(conn, row)? } })
}

/// For apps that know no cards, for the search and for notifications.
fn in_words(card: &CardInfo) -> String {
    let buttons = card.buttons.iter().filter(|b| !b.staff).map(|b| b.label.as_str()).collect::<Vec<_>>().join(", ");
    [card.title.as_str(), card.text.as_str(), buttons.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
}

pub fn info(conn: &Connection, row: &Row) -> Result<CardInfo> {
    let blank = CardInfo { id: row.id, channel_id: row.channel_id, kind: String::new(), title: String::new(), text: String::new(), status: None, buttons: vec![], rev: row.rev };
    Ok(match &row.body {
        Body::Roles(menu) => {
            let mut buttons = Vec::new();
            for role in offered(conn, menu)? {
                let count: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM member_roles r JOIN members m ON m.public_key = r.member_key WHERE r.role_id = ?1 AND m.banned = 0 AND m.revoked = 0",
                    [role.id as i64], |r| r.get(0))?;
                buttons.push(CardButton { id: role.id, label: role.name, count: Some(count as u32), colour: role.color, ask: vec![], staff: false });
            }
            CardInfo { kind: if menu.one_only { "roles-one" } else { "roles" }.into(), title: menu.title.clone(), text: menu.text.clone(), status: Some(if menu.one_only { "Pick one" } else { "Pick what you like" }.into()), buttons, ..blank }
        }
        Body::Suggestions(b) => CardInfo { kind: "suggestions".into(), title: b.title.clone(), text: b.text.clone(), buttons: vec![button(1, "Make a suggestion", None, &["Your suggestion"])], ..blank },
        Body::Tickets(d) => CardInfo { kind: "tickets".into(), title: d.title.clone(), text: d.text.clone(), buttons: vec![button(1, "Open a ticket", None, &[])], ..blank },
        Body::Luck { title, text } => CardInfo { kind: "luck".into(), title: title.clone(), text: text.clone(), ..blank },
        Body::Game(g) => crate::games::info(conn, g, blank)?,
        Body::Players(p) => p.info(conn, blank)?,
        Body::Program { text, buttons, edits, .. } => CardInfo {
            kind: "program".into(), text: text.clone(),
            buttons: buttons.iter().enumerate().map(|(n, b)| CardButton { colour: b.colour.clone(), ..button(before_first(*edits) + n as u64 + 1, &b.label, None, &b.ask.as_deref().into_iter().collect::<Vec<_>>()) }).collect(), ..blank
        },
        Body::Idea { by, text, status } => {
            let votes = |b: u64| -> Result<Option<u32>> {
                let n: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM card_votes v JOIN members m ON m.public_key = v.member_key WHERE v.card_id = ?1 AND v.button = ?2 AND m.banned = 0 AND m.revoked = 0",
                    params![row.id, b as i64], |r| r.get(0))?;
                Ok(Some(n as u32))
            };
            let mut buttons = vec![button(FOR, "For", votes(FOR)?, &[]), button(AGAINST, "Against", votes(AGAINST)?, &[])];
            buttons.extend(STATUS.iter().map(|(id, name)| CardButton { staff: true, ..button(*id, name, None, &[]) }));
            let who = members::get_member(conn, by)?.map(|m| m.display_name).unwrap_or_else(|| "somebody who left".into());
            let status = STATUS.iter().find(|(id, _)| Some(*id) == *status).map_or("Open for votes", |(_, name)| name);
            CardInfo { kind: "idea".into(), title: format!("Suggestion by {who}"), text: text.clone(), status: Some(status.into()), buttons, ..blank }
        }
    })
}

fn button(id: u64, label: &str, count: Option<u32>, ask: &[&str]) -> CardButton {
    CardButton { id, label: label.into(), count, colour: None, ask: ask.iter().map(|a| a.to_string()).collect(), staff: false }
}

/// Which buttons are on for this person.
pub fn mine(conn: &Connection, row: &Row, who: &PublicKey) -> Result<Vec<u64>> {
    Ok(match &row.body {
        Body::Roles(menu) => members::get_member_role_ids(conn, who)?.into_iter().filter(|r| menu.roles.contains(r)).collect(),
        Body::Idea { status, .. } => {
            let vote: Option<i64> = conn.query_row("SELECT button FROM card_votes WHERE card_id = ?1 AND member_key = ?2", params![row.id, who.as_bytes().as_slice()], |r| r.get(0)).optional()?;
            vote.map(|v| v as u64).into_iter().chain(*status).collect()
        }
        Body::Game(g) => crate::games::mine(g, who),
        Body::Players(p) => if p.who.contains(who) { vec![crate::games::IN] } else { vec![] },
        Body::Suggestions(_) | Body::Tickets(_) | Body::Luck { .. } | Body::Program { .. } => vec![],
    })
}

/// `staff`: whoever presses manages the server.
pub fn press(conn: &Connection, row: &Row, who: &PublicKey, staff: bool, button: u64, answers: &[String]) -> Answer<Pressed> {
    match &row.body {
        Body::Luck { .. } => Ok(Err("there is no such button".into())),
        Body::Players(p) => {
            let (p, full) = match p.press(who, staff, button) { Ok(p) => p, Err(reason) => return Ok(Err(reason.into())) };
            let mut events = vec![change(conn, &Row { body: Body::Players(p.clone()), ..*row })?];
            // A message, so that who waits hears of it.
            if full { events.push(shown(conn, say(conn, row.channel_id, &p.all_there(conn)?, "Farder")?)?); }
            Ok(Ok(Pressed { events, ..Default::default() }))
        }
        Body::Game(g) => {
            let g = match crate::games::press(g, who, button) { Ok(g) => g, Err(reason) => return Ok(Err(reason.into())) };
            Ok(Ok(Pressed { events: vec![change(conn, &Row { body: Body::Game(g), ..*row })?], ..Default::default() }))
        }
        Body::Program { by, buttons, edits, .. } => {
            let place = button.checked_sub(before_first(*edits)).unwrap_or(0);
            let Some(b) = place.checked_sub(1).and_then(|n| buttons.get(usize::try_from(n).ok()?)) else { return Ok(Err("this button is no longer there".into())) };
            let answer = b.ask.as_ref().map(|_| answers.first().map(|a| a.trim().to_string()).unwrap_or_default());
            if answer.as_ref().is_some_and(|a| a.is_empty() || a.chars().count() > 1000) { return Ok(Err("write an answer first (at most 1000 characters)".into())); }
            if !members::is_program(conn, by) { return Ok(Err("the program that wrote this is no longer here".into())); }
            let name = members::get_member(conn, by)?.map(|m| m.display_name).unwrap_or_default();
            let event = ServerEvent::ButtonPressed { card_id: row.id, channel_id: row.channel_id, message_id: row.message_id, button: place, label: b.label.clone(), who: who.clone(), answer };
            Ok(Ok(Pressed { events: vec![BroadcastEvent { target: EventTarget::Members(vec![by.clone()]), event }], said: Some(format!("{name} has your answer.")), ..Default::default() }))
        }
        Body::Suggestions(b) => {
            let text = answers.first().map(|a| a.trim()).unwrap_or_default();
            if button != 1 || text.is_empty() { return Ok(Err("write your suggestion first".into())); }
            if text.chars().count() > 1000 { return Ok(Err("a suggestion can have at most 1000 letters".into())); }
            let to = b.to.unwrap_or(row.channel_id);
            if !open_to_the_server(conn, to)? { return Ok(Err("the channel for suggestions is gone".into())); }
            if let Some(reason) = crate::word_filter::not_allowed(conn, who, false, to, text)? { return Ok(Err(reason)); }
            let today: i64 = conn.query_row(
                "SELECT COUNT(*) FROM cards c JOIN messages m ON m.id = c.message_id WHERE json_extract(c.body, '$.Idea.by') = json_extract(?1, '$') AND m.timestamp > ?2",
                params![serde_json::to_string(who)?, crate::db::now() as i64 - 86_400], |r| r.get(0))?;
            if today >= IDEAS_A_DAY { return Ok(Err(format!("you have made {IDEAS_A_DAY} suggestions today: more tomorrow"))); }
            let (_, events) = post(conn, to, "Farder", &Body::Idea { by: who.clone(), text: text.into(), status: None })?;
            Ok(Ok(Pressed { said: Some("Your suggestion is posted.".into()), events, ..Default::default() }))
        }
        Body::Idea { by, text, status } if STATUS.iter().any(|(id, _)| *id == button) => {
            if !staff { return Ok(Err("only those who manage the server decide about suggestions".into())); }
            let status = (*status != Some(button)).then_some(button);
            let row = Row { body: Body::Idea { by: by.clone(), text: text.clone(), status }, ..*row };
            Ok(Ok(Pressed { events: vec![change(conn, &row)?], ..Default::default() }))
        }
        Body::Idea { status, .. } => {
            if button != FOR && button != AGAINST { return Ok(Err("there is no such button".into())); }
            // Planned is not the end of it: what is wanted most can still go first.
            if status.is_some_and(|s| s != STATUS[0].0) { return Ok(Err("this suggestion has been decided".into())); }
            let again = conn.execute("DELETE FROM card_votes WHERE card_id = ?1 AND member_key = ?2 AND button = ?3", params![row.id, who.as_bytes().as_slice(), button as i64])? > 0;
            if !again { conn.execute("INSERT OR REPLACE INTO card_votes (card_id, member_key, button) VALUES (?1, ?2, ?3)", params![row.id, who.as_bytes().as_slice(), button as i64])?; }
            Ok(Ok(Pressed { events: vec![updated(conn, row)?], ..Default::default() }))
        }
        Body::Tickets(desk) => Ok(crate::tickets::open(conn, row.id, desk, who)?.map(|at| Pressed { go_to: Some(at), ..Default::default() })),
        Body::Roles(menu) => {
            // Asked again at every click: the role may have been given powers since the menu was made.
            if !offered(conn, menu)?.iter().any(|r| r.id == button) { return Ok(Err("this role cannot be picked any more".into())); }
            let has = members::get_member_role_ids(conn, who)?;
            if has.contains(&button) {
                members::unassign_role(conn, who, button)?;
            } else {
                if menu.one_only { for r in menu.roles.iter().filter(|r| has.contains(r)) { members::unassign_role(conn, who, *r)?; } }
                members::assign_role(conn, who, button)?;
            }
            Ok(Ok(Pressed { events: vec![BroadcastEvent { target: EventTarget::All, event: ServerEvent::PermissionsChanged }, updated(conn, row)?], ..Default::default() }))
        }
    }
}

fn offered(conn: &Connection, menu: &RoleMenu) -> Result<Vec<RoleInfo>> {
    let mut all = Vec::new();
    for id in &menu.roles { if let Some(r) = free_role(conn, *id)? { all.push(r); } }
    Ok(all)
}

/// This role, if anybody may have it without being given it by a person: it is there, is not @everyone, and holds no power over
/// others, neither on the whole server nor in a single channel or category.
pub fn free_role(conn: &Connection, id: u64) -> Result<Option<RoleInfo>> {
    let powers = !permissions::DEFAULT_EVERYONE;
    let Some(role) = members::get_role(conn, id)?.filter(|r| r.name != "@everyone" && r.permissions & powers == 0) else { return Ok(None) };
    let somewhere: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM channel_overrides WHERE role_id = ?1 AND allow_bits & ?2 != 0) OR EXISTS (SELECT 1 FROM category_overrides WHERE role_id = ?1 AND allow_bits & ?2 != 0)",
        params![id as i64, powers as i64], |r| r.get(0))?;
    Ok((!somewhere).then_some(role))
}

/// May this person offer these roles to others? Only free ones, and only those below their own highest.
pub fn may_offer(conn: &Connection, by: &PublicKey, is_owner: bool, roles: &[u64]) -> Answer<()> {
    let top = members::get_highest_role_position(conn, by)?;
    for id in roles {
        let Some(role) = free_role(conn, *id)? else {
            let name = members::get_role(conn, *id)?.map(|r| r.name).unwrap_or_else(|| "this role".into());
            return Ok(Err(format!("\"{name}\" cannot be given out automatically: it is gone, or it has power over other people")));
        };
        if !is_owner && role.position >= top { return Ok(Err(format!("\"{}\" is not below your own role", role.name))); }
    }
    Ok(Ok(()))
}

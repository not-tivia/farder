//! Cards with buttons that the server posts (docs/modules/helpers.md). One kind of message for all helpers, so an app that knows
//! cards can show one that was thought of after it was made. A card is an ordinary message with the widget `{"type":"card","id":n}`;
//! its text is what an older app shows. What a card says is worked out anew each time, from its row and from what is true now.
use anyhow::{Context, Result};
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{CardButton, CardInfo, MessageInfo, RoleInfo, RoleMenu, ServerEvent};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::{events::{BroadcastEvent, EventTarget}, members, messages, permissions};

/// What a card is about, as it is kept.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Body {
    Roles(RoleMenu),
}

pub struct Row { pub id: i64, pub channel_id: u64, pub message_id: u64, pub body: Body }

/// What came of pressing a button.
#[derive(Default, Debug)]
pub struct Pressed { pub said: Option<String>, pub go_to: Option<u64>, pub events: Vec<BroadcastEvent> }

/// Either it worked, or the reason for the person who asked.
pub type Answer<T> = Result<std::result::Result<T, String>>;

pub fn get(conn: &Connection, id: i64) -> Result<Option<Row>> {
    // A card goes with its message.
    let row = conn.query_row(
        "SELECT c.channel_id, c.message_id, c.body FROM cards c JOIN messages m ON m.id = c.message_id WHERE c.id = ?1 AND m.hidden_by IS NULL",
        [id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)),
    ).optional()?;
    row.map(|(c, m, body)| Ok(Row { id, channel_id: c as u64, message_id: m as u64, body: serde_json::from_str(&body)? })).transpose()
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
    let card = info(&tx, &Row { id, channel_id, message_id, body: body.clone() })?;
    messages::edit_message(&tx, message_id, &in_words(&card))?;
    tx.execute("UPDATE messages SET edited_at = NULL WHERE id = ?1", [message_id as i64])?;
    let shown = shown(&tx, message_id)?;
    tx.commit()?;
    Ok((id, vec![shown]))
}

/// The card has another content from now on.
pub fn change(conn: &Connection, row: &Row) -> Result<BroadcastEvent> {
    conn.execute("UPDATE cards SET body = ?2 WHERE id = ?1", params![row.id, serde_json::to_string(&row.body)?])?;
    updated(conn, row)
}

pub fn updated(conn: &Connection, row: &Row) -> Result<BroadcastEvent> {
    Ok(BroadcastEvent { target: EventTarget::Subscribers(row.channel_id), event: ServerEvent::CardUpdated { card: info(conn, row)? } })
}

/// For apps that know no cards, for the search and for notifications.
fn in_words(card: &CardInfo) -> String {
    let buttons = card.buttons.iter().filter(|b| !b.staff).map(|b| b.label.as_str()).collect::<Vec<_>>().join(", ");
    [card.title.as_str(), card.text.as_str(), buttons.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
}

pub fn info(conn: &Connection, row: &Row) -> Result<CardInfo> {
    let blank = CardInfo { id: row.id, channel_id: row.channel_id, kind: String::new(), title: String::new(), text: String::new(), status: None, buttons: vec![] };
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
    })
}

/// Which buttons are on for this person.
pub fn mine(conn: &Connection, row: &Row, who: &PublicKey) -> Result<Vec<u64>> {
    Ok(match &row.body {
        Body::Roles(menu) => members::get_member_role_ids(conn, who)?.into_iter().filter(|r| menu.roles.contains(r)).collect(),
    })
}

pub fn press(conn: &Connection, row: &Row, who: &PublicKey, button: u64) -> Answer<Pressed> {
    match &row.body {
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

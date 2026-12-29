//! A server's setup as text (docs/modules/server-setup.md): roles, categories, channels and their rights, to use on another server.
//! No people, no messages, no keys. Adding one to a server never changes or removes what is there: things with a name it has stay as they are.
use anyhow::Result;
use farder_protocol::server::{AddedSetup, ChannelType, OverrideInfo, WordFilter};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::{cards::Answer, channels, forums, members, permissions as p, word_filter};

pub const LARGEST: usize = 1024 * 1024;
/// What somebody else's setup may give to people who are here already: nothing with power over others.
const ORDINARY: u64 = p::DEFAULT_EVERYONE;

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Setup {
    /// 1. A file without it is something else.
    pub farder_setup: u32,
    /// What everybody may do.
    pub everybody: Option<u64>,
    pub roles: Vec<Role>,
    pub categories: Vec<Category>,
    pub channels: Vec<Channel>,
    pub word_filter: WordFilter,
    /// How many encrypted channels there were. Only their owner's app can make those, and an ordinary one in their place would be a lie.
    pub encrypted: u32,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Role { pub name: String, pub permissions: u64, pub color: Option<String>, pub position: u32, pub apart: bool }

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Category { pub name: String, pub rights: Vec<Right> }

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Channel {
    pub name: String,
    /// "text", "announcement", "voice" or "forum". Something newer than this server becomes "text".
    pub kind: String,
    /// Its place in `categories`.
    pub category: Option<usize>,
    pub topic: Option<String>,
    pub nsfw: bool,
    pub slow: u32,
    pub rights: Vec<Right>,
}

/// `role`: its place in `roles`; none: everybody.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Right { pub role: Option<usize>, pub allow: u64, pub deny: u64 }

fn everybody(conn: &Connection) -> Result<Option<(u64, u64)>> {
    Ok(conn.query_row("SELECT id, permissions FROM roles WHERE name = '@everyone' AND builtin = 1", [], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64))).optional()?)
}

pub fn read(conn: &Connection) -> Result<Setup> {
    let builtin: Vec<i64> = conn.prepare("SELECT id FROM roles WHERE builtin = 1")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let roles: Vec<_> = members::list_roles(conn)?.into_iter().filter(|r| !builtin.contains(&(r.id as i64))).collect();
    let all = everybody(conn)?;
    let rights = |list: Vec<OverrideInfo>| -> Vec<Right> {
        list.into_iter().filter_map(|o| {
            let role = if Some(o.role_id) == all.map(|a| a.0) { None } else { Some(roles.iter().position(|r| r.id == o.role_id)?) };
            (o.allow | o.deny != 0).then_some(Right { role, allow: o.allow, deny: o.deny })
        }).collect()
    };
    let categories = channels::list_categories(conn)?;
    let mut out = Setup { farder_setup: 1, everybody: all.map(|a| a.1), word_filter: word_filter::get(conn)?, ..Default::default() };
    for c in &categories { out.categories.push(Category { name: c.name.clone(), rights: rights(channels::get_category_overrides(conn, c.id)?) }); }
    for c in channels::list_channels(conn)? {
        // The room of a session goes away by itself.
        if conn.query_row("SELECT 1 FROM sessions WHERE channel_id = ?1", [c.id as i64], |_| Ok(())).optional()?.is_some() { continue; }
        if crate::channel_class::resolve(conn, c.id).refuses_server_authored_content() { out.encrypted += 1; continue; }
        let kind = match c.channel_type { ChannelType::Voice => "voice", ChannelType::Announcement => "announcement", _ if forums::is_forum(conn, c.id)? => "forum", _ => "text" };
        out.channels.push(Channel {
            category: c.category_id.and_then(|id| categories.iter().position(|x| x.id == id)),
            rights: rights(channels::get_channel_overrides(conn, c.id)?),
            name: c.name, kind: kind.into(), topic: c.topic, nsfw: c.nsfw, slow: c.slow_mode_secs,
        });
    }
    out.roles = roles.into_iter().map(|r| Role { name: r.name, permissions: r.permissions, color: r.color, position: r.position, apart: r.hoist }).collect();
    Ok(out)
}

fn parse(text: &str) -> std::result::Result<Setup, String> {
    let bad = || "this is not a setup of a Farder server".to_string();
    if text.len() > LARGEST { return Err(bad()); }
    let s: Setup = serde_json::from_str(text).map_err(|_| bad())?;
    if s.farder_setup == 0 { return Err(bad()); }
    if s.farder_setup > 1 { return Err("this setup is from a newer Farder: update this server first".into()); }
    if s.roles.len() > 200 || s.categories.len() > 100 || s.channels.len() > 500 { return Err("this setup is too large: at most 200 roles, 100 categories and 500 channels".into()); }
    let name = |n: &str| !n.trim().is_empty() && n.chars().count() <= 100 && !n.chars().any(char::is_control);
    if !s.roles.iter().map(|r| &r.name).chain(s.categories.iter().map(|c| &c.name)).chain(s.channels.iter().map(|c| &c.name)).all(|n| name(n)) { return Err("there is a name in it that is empty or too long".into()); }
    if s.roles.iter().any(|r| r.name == "@everyone") { return Err(bad()); }
    if s.channels.iter().any(|c| c.topic.as_ref().is_some_and(|t| t.chars().count() > 1024)) { return Err("there is a topic in it that is too long".into()); }
    Ok(s)
}

fn color(c: Option<String>) -> Option<String> { c.filter(|c| c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit())) }

/// Adds what is not there. The caller has a transaction around it, and takes it back when this was only to see what would happen.
pub fn add(conn: &Connection, text: &str, with_everybody: bool) -> Answer<AddedSetup> {
    let setup = match parse(text) { Ok(s) => s, Err(why) => return Ok(Err(why)) };
    let mut done = AddedSetup { encrypted: setup.encrypted, ..Default::default() };
    let Some((all, all_now)) = everybody(conn)? else { return Ok(Err("this server has no role for everybody".into())) };

    // Each of ours answers to one of theirs, so two roles with one name stay two.
    let mut ours = members::list_roles(conn)?;
    ours.retain(|r| r.id != all);
    let mut roles: Vec<(u64, bool)> = Vec::new();
    for r in setup.roles {
        if let Some(i) = ours.iter().position(|o| o.name == r.name) { roles.push((ours.remove(i).id, false)); done.kept += 1; continue; }
        let may = r.permissions & p::ALL_PERMISSIONS;
        if may & !ORDINARY != 0 { done.powerful.push(r.name.clone()); }
        roles.push((members::create_role(conn, &r.name, may, color(r.color).as_deref(), r.position.min(1000), false, r.apart)?, true));
        done.roles.push(r.name);
    }
    // For people who are here already only what gives no power; a new role is nobody's yet.
    let rights = |list: Vec<Right>| -> Vec<(u64, u64, u64)> {
        list.into_iter().filter_map(|r| {
            let (id, new) = match r.role { None => (all, false), Some(i) => *roles.get(i)? };
            Some((id, r.allow & if new { p::OF_ONE_CHANNEL } else { ORDINARY }, r.deny & p::OF_ONE_CHANNEL))
        }).collect()
    };

    let mut have = channels::list_categories(conn)?;
    let mut place = have.iter().map(|c| c.position + 1).max().unwrap_or(0);
    let mut categories = Vec::new();
    for c in setup.categories {
        if let Some(i) = have.iter().position(|h| h.name == c.name) { categories.push(have.remove(i).id); done.kept += 1; continue; }
        let id = channels::create_category(conn, &c.name, place)?;
        place += 1;
        for (role, allow, deny) in rights(c.rights) { channels::set_category_override(conn, id, role, allow, deny)?; }
        categories.push(id);
        done.categories.push(c.name);
    }

    let mut have = channels::list_channels(conn)?;
    let mut place = have.iter().map(|c| c.position + 1).max().unwrap_or(0);
    for c in setup.channels {
        let category = c.category.and_then(|i| categories.get(i).copied());
        let kind = match c.kind.as_str() { "voice" => ChannelType::Voice, "announcement" => ChannelType::Announcement, _ => ChannelType::Text };
        if let Some(i) = have.iter().position(|h| h.name == c.name && h.category_id == category && (h.channel_type == ChannelType::Voice) == (kind == ChannelType::Voice)) { have.remove(i); done.kept += 1; continue; }
        let id = channels::create_channel(conn, &c.name, kind, category, place)?;
        place += 1;
        conn.execute("UPDATE channels SET topic = ?2, nsfw = ?3, slow_mode_secs = ?4 WHERE id = ?1", params![id as i64, c.topic, c.nsfw, c.slow.min(crate::pace::MAX_SLOW)])?;
        if c.kind == "forum" { forums::set(conn, id, true)?; }
        for (role, allow, deny) in rights(c.rights) { channels::set_channel_override(conn, id, role, allow, deny)?; }
        done.channels.push(c.name);
    }

    let wanted = setup.everybody.map(|e| e & ORDINARY);
    done.everybody = wanted.is_some_and(|w| w != all_now & ORDINARY);
    if let (true, true, Some(w)) = (with_everybody, done.everybody, wanted) {
        // Power this server gave to everybody itself is not this setup's business.
        members::update_role(conn, all, None, Some(all_now & !ORDINARY | w), None, None, None)?;
    }

    let mut filter = word_filter::get(conn)?;
    let new: Vec<String> = setup.word_filter.words.into_iter().filter(|w| !filter.words.contains(w)).collect();
    if !new.is_empty() || setup.word_filter.links && !filter.links || setup.word_filter.invites && !filter.invites {
        done.filter = true;
        filter.words.extend(new);
        filter.links |= setup.word_filter.links;
        filter.invites |= setup.word_filter.invites;
        if let Err(why) = word_filter::set(conn, filter)? { return Ok(Err(why)); }
    }
    Ok(Ok(done))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Connection { let c = Connection::open_in_memory().unwrap(); crate::db::init_schema(&c).unwrap(); if everybody(&c).unwrap().is_none() { members::create_role(&c, "@everyone", ORDINARY, None, 0, true, false).unwrap(); } c }
    fn text(c: &Connection) -> String { serde_json::to_string(&read(c).unwrap()).unwrap() }

    /// A server with a bit of everything.
    fn full() -> Connection {
        let c = server();
        let all = everybody(&c).unwrap().unwrap().0;
        let staff = members::create_role(&c, "Staff", p::MANAGE_MESSAGES | p::VIEW_CHANNEL, Some("#112233"), 5, false, true).unwrap();
        let office = channels::create_category(&c, "Office", 0).unwrap();
        channels::set_category_override(&c, office, all, 0, p::VIEW_CHANNEL).unwrap();
        channels::set_category_override(&c, office, staff, p::VIEW_CHANNEL, 0).unwrap();
        let desk = channels::create_channel(&c, "desk", ChannelType::Text, Some(office), 0).unwrap();
        channels::set_channel_override(&c, desk, staff, p::MANAGE_CHANNEL, 0).unwrap();
        c.execute("UPDATE channels SET topic = 'work', slow_mode_secs = 30 WHERE id = ?1", [desk as i64]).unwrap();
        let help = channels::create_channel(&c, "help", ChannelType::Text, None, 1).unwrap();
        forums::set(&c, help, true).unwrap();
        channels::create_channel(&c, "talk", ChannelType::Voice, None, 2).unwrap();
        members::update_role(&c, all, None, Some(p::VIEW_CHANNEL | p::READ_MESSAGES), None, None, None).unwrap();
        word_filter::set(&c, WordFilter { words: vec!["bad".into()], links: true, invites: false }).unwrap().unwrap();
        c
    }

    #[test]
    fn a_setup_comes_back_the_same_on_an_empty_server_and_twice_adds_nothing() {
        let (from, to) = (full(), server());
        let setup = text(&from);
        let done = add(&to, &setup, true).unwrap().unwrap();
        assert_eq!((done.roles, done.powerful, done.categories, done.channels, done.kept), (vec!["Staff".to_string()], vec!["Staff".to_string()], vec!["Office".to_string()], vec!["desk".into(), "help".into(), "talk".into()], 0));
        assert!(done.everybody && done.filter);
        assert_eq!(text(&to), setup);
        let again = add(&to, &setup, true).unwrap().unwrap();
        assert_eq!((again.roles.len(), again.categories.len(), again.channels.len(), again.kept, again.everybody, again.filter), (0, 0, 0, 5, false, false));
        assert_eq!(text(&to), setup);
    }

    #[test]
    fn nothing_private_gets_into_a_setup() {
        use farder_crypto::identity::Keypair;
        let c = full();
        let (a, b) = (Keypair::generate().public_key(), Keypair::generate().public_key());
        for (k, n) in [(&a, "Ann-secret"), (&b, "Ben-secret")] { members::register_member(&c, k, n).unwrap(); }
        let talk = |channel: u64, words: &str| crate::messages::insert_message(&c, channel, &a, words, None).unwrap();
        let of = |name: &str| channels::list_channels(&c).unwrap().into_iter().find(|x| x.name == name).unwrap().id;
        let m = talk(of("desk"), "root-secret");
        let thread = channels::create_thread(&c, "root-secret", of("desk"), m).unwrap();
        talk(thread, "answer-secret");
        talk(of("help"), "post-secret");
        let group = crate::groups::create(&c, &a, "group-secret", &[b.clone()]).unwrap().unwrap();
        talk(group, "said-secret");
        let gone = channels::create_channel(&c, "gone-secret", ChannelType::Text, None, 9).unwrap();
        channels::soft_delete_channel(&c, gone).unwrap();
        crate::db::set_setting(&c, "something", "key-secret").unwrap();
        let s = text(&c);
        assert!(!s.contains("secret"), "{s}");
        assert_eq!(read(&c).unwrap().channels.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["desk", "help", "talk"]);
    }

    #[test]
    fn what_is_there_stays_and_nobody_who_is_there_gets_power() {
        let to = server();
        let all = everybody(&to).unwrap().unwrap().0;
        let own = members::create_role(&to, "Staff", p::VIEW_CHANNEL, None, 1, false, false).unwrap();
        // Every right there is, for everybody, for a role we have, and for a new one.
        let u = u64::MAX;
        let evil = serde_json::json!({ "farder_setup": 1, "everybody": u, "roles": [{ "name": "Staff", "permissions": u }, { "name": "New", "permissions": u, "color": "red;}" }],
            "categories": [{ "name": "C", "rights": [{ "allow": u }, { "role": 0, "allow": u }, { "role": 1, "allow": u }, { "role": 99, "allow": u }] }],
            "channels": [{ "name": "x", "kind": "hologram", "category": 0, "rights": [{ "role": 0, "allow": u }] }, { "name": "y", "category": 77, "slow": 4_000_000_000u32 }] }).to_string();
        let done = add(&to, &evil, true).unwrap().unwrap();
        assert_eq!((done.powerful, done.kept), (vec!["New".to_string()], 1));
        assert_eq!(everybody(&to).unwrap().unwrap().1 & !ORDINARY, 0);
        assert_eq!(members::get_role(&to, own).unwrap().unwrap().permissions, p::VIEW_CHANNEL);
        let new = members::list_roles(&to).unwrap().into_iter().find(|r| r.name == "New").unwrap();
        assert_eq!((new.permissions & !p::ALL_PERMISSIONS, new.color), (0, None));
        for (list, what) in [(channels::get_category_overrides(&to, channels::list_categories(&to).unwrap()[0].id).unwrap(), "category"), (channels::get_channel_overrides(&to, channels::list_channels(&to).unwrap()[0].id).unwrap(), "channel")] {
            for o in list { assert!(o.role_id == new.id || o.allow & !ORDINARY == 0, "{what} gives power to {}", if o.role_id == all { "everybody" } else { "a role people have" }); }
        }
        assert_eq!(channels::list_channels(&to).unwrap()[1].slow_mode_secs, crate::pace::MAX_SLOW);
    }

    #[test]
    fn other_files_are_refused_and_everybody_only_changes_when_asked() {
        let to = server();
        for bad in ["", "{}", "[]", "hello", "{\"farder_setup\":\"x\"}", "{\"farder_setup\":1,\"roles\":[{\"name\":\"\"}]}", "{\"farder_setup\":1,\"roles\":[{\"name\":\"@everyone\"}]}"] { assert!(add(&to, bad, true).unwrap().is_err(), "{bad}"); }
        assert!(add(&to, "{\"farder_setup\":2}", true).unwrap().unwrap_err().contains("newer"));
        let before = everybody(&to).unwrap().unwrap().1;
        let done = add(&to, &serde_json::json!({ "farder_setup": 1, "everybody": 1, "channels": [{ "name": "hall" }] }).to_string(), false).unwrap().unwrap();
        assert!(done.everybody, "it is told");
        assert_eq!(everybody(&to).unwrap().unwrap().1, before, "and not done");
    }
}

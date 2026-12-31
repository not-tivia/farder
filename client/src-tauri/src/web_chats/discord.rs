//! What is particular to Discord. Everything else about chat services is in `mod.rs`.

use super::{clean_name, Live, Service};
use tauri::Url;

pub static SERVICE: Service = Service {
    key: "discord",
    name: "Discord",
    label: "web-discord",
    settings_key: "web_chats",
    home: "https://discord.com/",
    hosts: &["discord.com"],
    pictures: &["cdn.discordapp.com", "media.discordapp.net"],
    start: "channels/@me",
    is_id,
    conversation,
    address: |id| format!("channels/@me/{id}"),
    read_title,
    // Its title for a message in a server is `ann (#general, My server)`.
    is_direct: |title| !title.contains("(#"),
    silent: "To see who: click here, then the gear, Notifications, Enable Desktop Notifications.",
    read_js: Some(include_str!("discord/read.js")),
    sweep_js: include_str!("discord/sweep.js"),
    small_js: Some(include_str!("discord/small.js")),
    address_tells: true,
    reloads: false,
    one_page: false,
    ids_move: false,
    live: Live::new(),
};

fn is_id(s: &str) -> bool {
    (1..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

/// The number of the direct conversation (one person or a group) at this address.
fn conversation(url: &Url) -> Option<String> {
    let mut p = url.path_segments()?;
    let id = (p.next() == Some("channels") && p.next() == Some("@me")).then(|| p.next())??;
    is_id(id).then(|| id.to_string())
}

/// `(3) Discord | @ann`: the unread number and the name of what is open.
fn read_title(title: &str) -> (u32, String) {
    let (unread, t) = super::title_number(title);
    let t = t.trim_start_matches('•').trim_start();
    let name = t.split_once(" | ").map_or("", |(_, n)| n.split(" | ").next().unwrap_or(""));
    (unread, clean_name(name.trim_start_matches('@')))
}

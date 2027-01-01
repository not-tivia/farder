//! What is particular to Telegram: its web version K, `web.telegram.org/k`. Everything else about chat services is in `mod.rs`.

use super::{Live, Service};
use tauri::Url;

pub static SERVICE: Service = Service {
    key: "telegram",
    name: "Telegram",
    label: "web-telegram",
    settings_key: "web_chats_telegram",
    home: "https://web.telegram.org/",
    hosts: &["web.telegram.org"],
    pictures: &[],
    start: "k/",
    is_id,
    conversation,
    address: |id| format!("k/#{id}"),
    // Its title says "Telegram Web", and every other second the number of notifications: nothing to go by.
    read_title: |_| (0, String::new()),
    is_direct: |_| true,
    silent: "To see who: click here, then the menu, Settings, Notifications.",
    read_js: Some(concat!(include_str!("read.js"), include_str!("telegram/read.js"))),
    sweep_js: "",
    small_js: Some(concat!(include_str!("small.js"), include_str!("telegram/small.js"))),
    // Whoever has a user name has that in the address, not the number the list knows them by.
    address_tells: false,
    reloads: false,
    one_page: false,
    ids_move: false,
    live: Live::new(),
};

/// The number of a person, or with a minus of a group or channel.
fn is_id(s: &str) -> bool {
    let n = s.strip_prefix('-').unwrap_or(s);
    (1..=20).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())
}

fn conversation(url: &Url) -> Option<String> {
    if !matches!(url.path(), "/k/" | "/k") { return None; }
    url.fragment().filter(|f| is_id(f)).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_there_and_back() {
        for (a, id) in [("k/#123", Some("123")), ("k/#-1001234567890", Some("-1001234567890")), ("k/#@ann", None), ("k/", None), ("a/#123", None), ("k/#?tgaddr=x", None)] {
            let u = Url::parse(SERVICE.home).unwrap().join(a).unwrap();
            assert_eq!(conversation(&u).as_deref(), id, "{a}");
            if let Some(id) = id { assert_eq!((SERVICE.address)(id), a); }
        }
    }
}

//! What is particular to Twitter's (X's) direct messages: `x.com/i/chat`. Everything else about chat services is in `mod.rs`.

use super::{Live, Service};
use tauri::Url;

pub static SERVICE: Service = Service {
    key: "twitter",
    name: "Twitter",
    label: "web-twitter",
    settings_key: "web_chats_twitter",
    home: "https://x.com/",
    hosts: &["x.com", "twitter.com"],
    pictures: &["pbs.twimg.com", "abs.twimg.com"],
    start: "i/chat",
    is_id,
    conversation,
    address: |id| format!("i/chat/{id}"),
    // `(3) Chat / X`: no names in it.
    read_title: |t| (super::title_number(t).0, String::new()),
    is_direct: |_| true,
    silent: "To see who: click here and look for notifications in its settings.",
    read_js: Some(concat!(include_str!("read.js"), include_str!("twitter/read.js"))),
    sweep_js: "",
    small_js: Some(concat!(include_str!("small.js"), include_str!("twitter/small.js"))),
    address_tells: true,
    reloads: true,
    one_page: false,
    ids_move: false,
    live: Live::new(),
};

/// `123-456` (two people; also with a colon) or `g123` (a group).
fn is_id(s: &str) -> bool {
    let n = s.strip_prefix('g').unwrap_or(s);
    (1..=60).contains(&n.len()) && n.starts_with(|c: char| c.is_ascii_digit()) && n.bytes().all(|b| b.is_ascii_digit() || b == b'-' || b == b':')
}

fn conversation(url: &Url) -> Option<String> {
    let mut p = url.path_segments()?;
    let id = (p.next() == Some("i") && p.next() == Some("chat")).then(|| p.next())??.replace("%3A", ":");
    is_id(&id).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_there_and_back() {
        for (a, id) in [("i/chat/12-34", Some("12-34")), ("i/chat/12:34", Some("12:34")), ("i/chat/g1834", Some("g1834")), ("i/chat", None), ("i/chat/requests", None), ("messages/12-34", None), ("ann", None)] {
            let u = Url::parse(SERVICE.home).unwrap().join(a).unwrap();
            assert_eq!(conversation(&u).as_deref(), id, "{a}");
            if let Some(id) = id { assert_eq!((SERVICE.address)(id), a); }
        }
        assert_eq!((SERVICE.read_title)("(3) Chat / X"), (3, String::new()));
    }
}

//! What is particular to Messenger, which since April 2026 has no site of its own: it is `facebook.com/messages`.
//! Everything else about chat services is in `mod.rs`.

use super::{clean_name, Live, Service};
use tauri::Url;

pub static SERVICE: Service = Service {
    key: "messenger",
    name: "Messenger",
    label: "web-messenger",
    settings_key: "web_chats_messenger",
    home: "https://www.facebook.com/",
    hosts: &["facebook.com"],
    pictures: &["fbcdn.net"],
    // Not `messages/`, which may open the newest conversation by itself and so mark it as seen.
    start: "messages/new/",
    is_id,
    conversation,
    address: |id| match id.strip_prefix('e') { Some(id) => format!("messages/e2ee/t/{id}/"), None => format!("messages/t/{id}/") },
    read_title,
    is_direct: |_| true,
    silent: "To see who: click here and look for its switch for notifications.",
    read_js: Some(concat!(include_str!("read.js"), include_str!("messenger/read.js"))),
    // Never: on the user's main account nothing may look like a machine at work.
    sweep_js: "",
    small_js: Some(concat!(include_str!("small.js"), include_str!("messenger/small.js"))),
    address_tells: true,
    reloads: true,
    one_page: false,
    ids_move: false,
    live: Live::new(),
};

/// The number of a conversation; `e` in front for an end-to-end encrypted one, which has an address of its own.
fn is_id(s: &str) -> bool {
    let n = s.strip_prefix('e').unwrap_or(s);
    (1..=20).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())
}

/// `/messages/t/123` or `/messages/e2ee/t/123`.
fn conversation(url: &Url) -> Option<String> {
    let mut p = url.path_segments()?;
    if p.next() != Some("messages") { return None; }
    let (mark, t) = match p.next()? { "e2ee" => ("e", p.next()?), t => ("", t) };
    let id = p.next().filter(|_| t == "t")?;
    let id = format!("{mark}{id}");
    is_id(&id).then_some(id)
}

/// `(3) Ann Smith | Messenger`: the unread number and the name of what is open. The site's own names are nobody.
fn read_title(title: &str) -> (u32, String) {
    let (unread, t) = super::title_number(title);
    let name = clean_name(t.split(" | ").next().unwrap_or(""));
    (unread, if matches!(name.as_str(), "Messenger" | "Facebook" | "Chats" | "Messages") { String::new() } else { name })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_there_and_back() {
        for (a, id) in [("messages/t/123/", Some("123")), ("messages/e2ee/t/123/", Some("e123")), ("messages/t/123", Some("123")), ("messages/", None), ("messages/new/", None), ("messages/t/ann", None),
            ("messages/x/123", None), ("messages/e2ee/123", None), ("groups/t/123", None), ("", None)] {
            let u = Url::parse(SERVICE.home).unwrap().join(a).unwrap();
            assert_eq!(conversation(&u).as_deref(), id, "{a}");
            if let Some(id) = id { assert_eq!(conversation(&Url::parse(SERVICE.home).unwrap().join(&(SERVICE.address)(id)).unwrap()).as_deref(), Some(id)); }
        }
    }

    #[test]
    fn titles() {
        assert_eq!(read_title("(3) Ann Smith | Messenger"), (3, "Ann Smith".into()));
        for t in ["Messenger", "Messenger | Facebook", "(2) Facebook", ""] { assert_eq!(read_title(t).1, "", "{t}"); }
    }
}

//! What is particular to Google Messages, the text messages of an Android phone: `messages.google.com/web`.
//! Everything else about chat services is in `mod.rs`.

use super::{Live, Service};
use tauri::Url;

pub static SERVICE: Service = Service {
    key: "google_messages",
    name: "Google Messages",
    label: "web-google-messages",
    settings_key: "web_chats_google_messages",
    home: "https://messages.google.com/",
    // Not accounts.google.com: Google refuses its sign-in inside other apps, and a whole Google account has no business here.
    // The phone scans a square code instead, which stays on this one host.
    hosts: &["messages.google.com"],
    pictures: &["googleusercontent.com"],
    start: "web/conversations",
    is_id,
    conversation,
    address: |id| format!("web/conversations/{id}"),
    // No names in its title.
    read_title: |t| (super::title_number(t).0, String::new()),
    is_direct: |_| true,
    silent: "To see who: click here, then its menu, Settings, and switch notifications on.",
    read_js: Some(concat!(include_str!("read.js"), include_str!("google_messages/read.js"))),
    sweep_js: "",
    small_js: Some(concat!(include_str!("small.js"), include_str!("google_messages/small.js"))),
    address_tells: true,
    reloads: true,
    // "Only one computer can be active at a time" (its help page, December 2026).
    one_page: true,
    // The short numbers come from the phone's own storage; another phone counts anew.
    ids_move: true,
    live: Live::new(),
};

/// A number, or letters and digits. `new` is the page for a new message, and no id starts with `n` (`Waiting::id`).
fn is_id(s: &str) -> bool {
    (1..=80).contains(&s.len()) && !s.starts_with('n') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `/web/conversations/123`, also with the number of the signed-in account in it: `/web/u/0/conversations/123`.
fn conversation(url: &Url) -> Option<String> {
    let mut p = url.path_segments()?;
    if p.next() != Some("web") { return None; }
    let mut at = p.next()?;
    if at == "u" { p.next()?.parse::<u8>().ok()?; at = p.next()?; }
    let id = (at == "conversations").then(|| p.next())??;
    is_id(id).then(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_there_and_back() {
        for (a, id) in [("web/conversations/617", Some("617")), ("web/conversations/CgjICeSvgS_qfxICMTQ", Some("CgjICeSvgS_qfxICMTQ")), ("web/conversations/617?x=1", Some("617")),
            ("web/conversations", None), ("web/conversations/", None), ("web/conversations/new", None), ("web/welcome", None), ("web/archived/617", None), ("other/conversations/617", None)] {
            let u = Url::parse(SERVICE.home).unwrap().join(a).unwrap();
            assert_eq!(conversation(&u).as_deref(), id, "{a}");
            if let Some(id) = id { assert_eq!((SERVICE.address)(id), a.split('?').next().unwrap()); }
        }
        let u = |a| Url::parse(SERVICE.home).unwrap().join(a).unwrap();
        assert_eq!(conversation(&u("web/u/1/conversations/617")).as_deref(), Some("617"));
        assert_eq!(conversation(&u("web/u/x/conversations/617")), None);
        assert!(!super::super::allowed(&SERVICE, &Url::parse("https://accounts.google.com/signin").unwrap(), &Url::parse(SERVICE.home).unwrap()), "no Google sign-in inside Farder");
    }
}

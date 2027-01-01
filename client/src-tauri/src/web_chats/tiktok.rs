//! What is particular to TikTok's direct messages: `www.tiktok.com/messages`. Everything else about chat services is in `mod.rs`.

use super::{Live, Service};
use tauri::Url;

pub static SERVICE: Service = Service {
    key: "tiktok",
    name: "TikTok",
    label: "web-tiktok",
    settings_key: "web_chats_tiktok",
    home: "https://www.tiktok.com/",
    hosts: &["tiktok.com"],
    pictures: &["tiktokcdn.com", "tiktokcdn-us.com", "tiktokcdn-eu.com"],
    start: "messages",
    is_id,
    conversation: |_| None,
    // The address behind the button "Message" on a profile. Groups have none, so only people get rows.
    address: |id| format!("messages?u={id}"),
    read_title: |t| (super::title_number(t).0, String::new()),
    is_direct: |_| true,
    silent: "To see who: click here and look in its settings for notifications.",
    read_js: Some(concat!(include_str!("read.js"), include_str!("tiktok/read.js"))),
    sweep_js: "",
    small_js: Some(concat!(include_str!("small.js"), include_str!("tiktok/small.js"))),
    // It stays the same when another chat is opened there, so it never says who it is (`conversation`).
    address_tells: false,
    reloads: true,
    one_page: false,
    ids_move: false,
    live: Live::new(),
};

/// The number of the other person's account. It outlives a change of their name.
fn is_id(s: &str) -> bool { (5..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_ids() {
        assert!(is_id("7000000000000000001"));
        for no in ["", "1", "0:1:7000000000000000001:7000000000000000002", "ann", "7000000000000000001&x=1"] { assert!(!is_id(no), "{no}"); }
        let u = Url::parse(SERVICE.home).unwrap().join(&(SERVICE.address)("7000000000000000001")).unwrap();
        assert_eq!(u.as_str(), "https://www.tiktok.com/messages?u=7000000000000000001");
        assert_eq!((SERVICE.conversation)(&u), None);
        assert_eq!((SERVICE.read_title)("(2) Messages | TikTok").0, 2);
    }
}

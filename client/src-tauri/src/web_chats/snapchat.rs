//! What is particular to Snapchat: `www.snapchat.com/web`. Everything else about chat services is in `mod.rs`.

use super::{Live, Service};
use tauri::Url;

pub static SERVICE: Service = Service {
    key: "snapchat",
    name: "Snapchat",
    label: "web-snapchat",
    settings_key: "web_chats_snapchat",
    home: "https://www.snapchat.com/",
    hosts: &["snapchat.com"],
    pictures: &["sc-cdn.net", "sdk.bitmoji.com"],
    start: "web/",
    is_id,
    conversation,
    address: |id| format!("web/{id}"),
    read_title: |t| (super::title_number(t).0, String::new()),
    is_direct: |_| true,
    silent: "To see who: click here, then your picture, and look for notifications.",
    read_js: Some(concat!(include_str!("read.js"), include_str!("snapchat/read.js"))),
    sweep_js: "",
    small_js: Some(concat!(include_str!("small.js"), include_str!("snapchat/small.js"))),
    address_tells: true,
    reloads: true,
    one_page: false,
    ids_move: false,
    live: Live::new(),
};

/// `1b4e28ba-2fa1-11d2-883f-0016d3cca427`
fn is_id(s: &str) -> bool {
    s.len() == 36 && s.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { matches!(b, b'0'..=b'9' | b'a'..=b'f') })
}

fn conversation(url: &Url) -> Option<String> {
    let mut p = url.path_segments()?;
    let id = (p.next() == Some("web")).then(|| p.next())??;
    is_id(id).then(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_there_and_back() {
        let id = "1b4e28ba-2fa1-11d2-883f-0016d3cca427";
        let at = |a: &str| conversation(&Url::parse(SERVICE.home).unwrap().join(a).unwrap());
        assert_eq!(at(&(SERVICE.address)(id)).as_deref(), Some(id));
        for a in ["web/", "web", "web/1b4e28ba", "add/ann", "web/1b4e28ba-2fa1-11d2-883f-0016d3cca42Z"] { assert_eq!(at(a), None, "{a}"); }
    }
}

//! Websites of chat services (Discord, ...) in Farder windows, and the people the user has in the buddy list from them.
//!
//! This file is the part all services share; `Service` is what each of them has to tell, in a file of its own
//! (`discord.rs`). `docs/modules/adding-a-chat-service.md` says how to add one.
//!
//! The page is a stranger: its windows are labelled `web-...`, which matches nothing in `capabilities/default.json`, and
//! Tauri refuses every command to a page that is not Farder's own. The other way round Farder, unless the person switched
//! `read` or `small` on (against the services' rules, off by default), runs no script in the page and
//! reads nothing from it but what any browser shows: the address, the window title, and the notifications the page raises.
//! A saved person is the address of their conversation plus a name.
//!
//! A service's own window stays open, hidden, while the service is switched on: with no page open there is
//! nobody to notice a message.

mod discord;
mod google_messages;
mod messenger;
mod snapchat;
mod telegram;
mod tiktok;
mod twitter;

use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicU32;
use std::sync::{Mutex, MutexGuard};
use tauri::{AppHandle, Url};

/// All services, in the order shown.
static SERVICES: &[&Service] = &[&discord::SERVICE, &messenger::SERVICE, &telegram::SERVICE, &twitter::SERVICE, &snapchat::SERVICE, &google_messages::SERVICE, &tiktok::SERVICE];

/// What one service has to tell. The functions get only addresses of the service itself (`allowed`).
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
struct Service {
    /// Its name in commands and in the buddy list's rows. Never change it.
    key: &'static str,
    name: &'static str,
    /// Its window, and the folder of its cookies. Must start with `web-`; never change it.
    label: &'static str,
    settings_key: &'static str,
    /// The site, and the domains (with their subdomains) that open inside the window.
    home: &'static str,
    hosts: &'static [&'static str],
    /// Where the pictures of its people come from; `web_picture` asks nowhere else.
    pictures: &'static [&'static str],
    /// The page to rest at, where no conversation is open.
    start: &'static str,
    /// Is this the id of a conversation? It ends up in addresses. Must not start with `n` (`Waiting::id`).
    is_id: fn(&str) -> bool,
    /// The conversation with a person or group at this address.
    conversation: fn(&Url) -> Option<String>,
    /// The address of a conversation, after `home`.
    address: fn(&str) -> String,
    /// The unread number and the name of what is open.
    read_title: fn(&str) -> (u32, String),
    /// Is a notification with this title from a person or group, not from a server or page?
    is_direct: fn(&str) -> bool,
    /// Said when the number of unread messages rises without a notification: how to switch them on there.
    silent: &'static str,
    /// Who wrote; the walk through the list; the small chat. What they answer: see Discord's.
    /// None: not possible with this service (yet), and the settings do not offer it.
    read_js: Option<&'static str>,
    /// Empty: the page is never scrolled.
    sweep_js: &'static str,
    small_js: Option<&'static str>,
    /// Does the address always say which conversation is open? Otherwise `small_js` is asked now and then.
    address_tells: bool,
    /// The site loads anew to get to a conversation, which takes longer than a change within its page.
    reloads: bool,
    /// The site works in one place at a time: a second window would switch the first one off. Everybody opens in the service's own window.
    one_page: bool,
    /// After signing in anew an id may be somebody else's. A name given by the user does not outlive a change of the person behind it.
    ids_move: bool,
    live: Live,
}
type S = &'static Service;

/// What is known of a service only while Farder runs.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
struct Live {
    unread: AtomicU32,
    news: Mutex<Vec<String>>,
    waiting: Mutex<Vec<Waiting>>,
    /// Whose picture is where, as the page shows it: a conversation's id and an address (or the small picture itself).
    pictures: Mutex<Vec<(String, String)>>,
    /// Reading, changing and saving the list is one step: two windows may add somebody at once.
    saving: Mutex<()>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    window: window::Live,
}

impl Live {
    const fn new() -> Self {
        Live {
            unread: AtomicU32::new(0), news: Mutex::new(Vec::new()), waiting: Mutex::new(Vec::new()), pictures: Mutex::new(Vec::new()), saving: Mutex::new(()),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            window: window::Live::new(),
        }
    }
}

fn service(key: &str) -> Result<S, String> {
    SERVICES.iter().find(|s| s.key == key).copied().ok_or_else(|| "Farder does not know this service.".into())
}

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

/// Tells Farder's own windows that the list, or the unread number, changed.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
const CHANGED: &str = "web-chats:changed";
const MAX_PEOPLE: usize = 1000;
/// How many removed people are remembered, so that opening their chat does not bring them back.
const MAX_REMOVED: usize = 1000;
const RECENT: u8 = 5;
const MAX_RECENT: u8 = 50;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct WebPerson {
    /// The service's number for the conversation. Text, because it does not fit a JavaScript number.
    pub id: String,
    pub name: String,
    /// The name the service gives them, which its notifications carry. `name` may have been changed by the person.
    #[serde(default, alias = "discord_name")]
    pub their_name: String,
    /// In the buddy list also with nothing new.
    #[serde(default)]
    pub always: bool,
    /// Changes when their picture does; empty while Farder knows none (`web_picture`). Never saved.
    #[serde(skip_deserializing)]
    pub picture: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct WebChats {
    /// `Service::key` and `Service::name`. Never saved.
    #[serde(skip_deserializing)]
    pub service: &'static str,
    #[serde(skip_deserializing)]
    pub service_name: &'static str,
    /// Does Farder know its page well enough for `read` and `small`? Never saved.
    #[serde(skip_deserializing)]
    pub can_read: bool,
    #[serde(skip_deserializing)]
    pub can_small: bool,
    /// Does looking at the page also scroll through its list once? Never saved.
    #[serde(skip_deserializing)]
    pub scrolls: bool,
    /// Show the service in the buddy list. Off until the person turns it on.
    pub enabled: bool,
    /// Also look at the page for who wrote. Off until the person turns it on, after a warning.
    pub read: bool,
    /// Everybody in the buddy list, not only who wrote something new. (The list's search finds everybody either way.)
    pub show_all: bool,
    /// How many of the newest conversations are listed also with nothing new. `load` fills in the default.
    pub recent: Option<u8>,
    /// A person opens as a small chat window made of the service's own window, instead of the whole site in a window of their own.
    /// It restyles the service's page (`small_js`), so it is off until the person turns it on, after a warning.
    pub small: bool,
    /// In the order shown: who wrote or was written to last comes first, as far as Farder knows.
    pub people: Vec<WebPerson>,
    /// Ids of people taken out of the list. Opening their chat does not add them again; the window's menu does.
    pub removed: Vec<String>,
    /// Their names there: a message from them gets a pop-up but no row either.
    pub removed_names: Vec<String>,
    /// Unread, as the page's title counts it; 0 while no window of it is open. Never saved.
    #[serde(skip_deserializing)]
    pub unread: u32,
    /// Ids of the people who wrote since their conversation was last looked at. Never saved.
    #[serde(skip_deserializing)]
    pub news: Vec<String>,
    /// Who wrote and has no row yet. Farder knows only their name, not their conversation, until it is opened. Never saved.
    #[serde(skip_deserializing)]
    pub waiting: Vec<Waiting>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Waiting {
    /// `n` and the number of their newest notification: opening it lets the page go to the conversation itself.
    pub id: String,
    pub name: String,
    /// Not looked at yet.
    pub news: bool,
}
const MAX_WAITING: usize = 20;

fn load(s: S) -> WebChats {
    let mut c: WebChats = crate::commands::settings_get(s.settings_key).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    c.people.retain(|p| (s.is_id)(&p.id));
    c.recent = Some(c.recent.unwrap_or(RECENT).min(MAX_RECENT));
    for p in &mut c.people { if p.their_name.is_empty() { p.their_name = p.name.clone(); } }
    { let known = held(&s.live.pictures); for p in &mut c.people { p.picture = known.iter().find(|(id, _)| *id == p.id).map(|(_, src)| mark(src)).unwrap_or_default(); } }
    c.news = held(&s.live.news).iter().filter(|id| c.people.iter().any(|p| p.id == **id)).cloned().collect();
    c.waiting = held(&s.live.waiting).iter().filter(|w| sender(&c.people, &w.name).is_none()).cloned().collect();
    (c.service, c.service_name, c.can_read, c.can_small, c.scrolls) = (s.key, s.name, s.read_js.is_some(), s.small_js.is_some(), !s.sweep_js.is_empty());
    c.read &= c.can_read;
    c.small &= c.can_small;
    c.unread = s.live.unread.load(std::sync::atomic::Ordering::Relaxed);
    c
}

fn change(s: S, f: impl FnOnce(&mut WebChats) -> Result<(), String>) -> Result<WebChats, String> {
    let _one = held(&s.live.saving);
    let mut c = load(s);
    f(&mut c)?;
    let mut v = serde_json::to_value(&c).map_err(|e| e.to_string())?;
    if let Some(o) = v.as_object_mut() { for live in ["service", "service_name", "can_read", "can_small", "scrolls", "unread", "news", "waiting"] { o.remove(live); } }
    if let Some(all) = v["people"].as_array_mut() { for p in all { if let Some(p) = p.as_object_mut() { p.remove("picture"); } } }
    crate::commands::settings_set(s.settings_key, v)?;
    Ok(c)
}

fn clean_name(raw: &str) -> String {
    let s: String = raw.chars().filter(|c| !c.is_control()).collect();
    s.trim().chars().take(60).collect()
}

/// May this address be shown inside the window? The service only, over https. Everything else goes to the normal browser.
fn allowed(s: S, url: &Url, home: &Url) -> bool {
    if url.scheme() == "about" { return true; }
    let theirs = url.scheme() == "https" && url.port().is_none()
        && url.host_str().is_some_and(|h| s.hosts.iter().any(|x| h == *x || h.strip_suffix(x).is_some_and(|r| r.ends_with('.'))));
    // `home` is the service itself, except in the self-test, where it is a page on this computer.
    theirs || url.origin() == home.origin()
}

/// The conversation at this address of the service.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn conversation(s: S, url: &Url, home: &Url) -> Option<String> {
    if allowed(s, url, home) { (s.conversation)(url) } else { None }
}

/// The unread number most sites put in front of their title, `(3) ...`, and the rest of it.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn title_number(title: &str) -> (u32, &str) {
    let t = title.trim();
    if let Some((n, rest)) = t.strip_prefix('(').and_then(|r| r.split_once(')')) {
        if let Ok(n) = n.trim_end_matches('+').parse::<u32>() { return (n.min(999), rest.trim_start()); }
    }
    (0, t)
}

fn take_out(c: &mut WebChats, id: &str) {
    let Some(at) = c.people.iter().position(|p| p.id == id) else { return };
    let name = c.people.remove(at).their_name;
    c.removed_names.retain(|x| *x != name);
    c.removed_names.push(name);
    let extra = c.removed_names.len().saturating_sub(MAX_REMOVED);
    c.removed_names.drain(..extra);
    c.removed.retain(|x| x != id);
    c.removed.push(id.to_string());
    let extra = c.removed.len().saturating_sub(MAX_REMOVED);
    c.removed.drain(..extra);
}

/// The person opened this conversation: it gets a row, unless it was taken out before or the list is full. Somebody who
/// has a row and changed their name there gets the new one, but a name the user gave stays. Says whether anything changed.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn met(c: &mut WebChats, id: &str, name: &str) -> bool {
    if let Some(p) = c.people.iter_mut().find(|p| p.id == id) {
        if p.their_name == name { return false; }
        if p.name == p.their_name || service(&c.service).is_ok_and(|s| s.ids_move) { p.name = name.to_string(); }
        p.their_name = name.to_string();
        return true;
    }
    if c.people.len() >= MAX_PEOPLE || c.removed.iter().any(|x| x == id) { return false; }
    c.people.push(WebPerson { id: id.to_string(), name: name.to_string(), their_name: name.to_string(), always: false, picture: String::new() });
    true
}

/// A notification from somebody without a row: do they get one until their chat is opened? Direct messages only.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn wait_for(s: S, list: &mut Vec<Waiting>, c: &WebChats, title: &str, note: &str) -> bool {
    let name = clean_name(title);
    if name.is_empty() || !(s.is_direct)(title) || c.removed_names.contains(&name) || c.people.iter().any(|p| p.their_name == name) { return false; }
    list.retain(|w| w.name != name);
    list.push(Waiting { id: note.to_string(), name, news: true });
    let extra = list.len().saturating_sub(MAX_WAITING);
    list.drain(..extra);
    true
}

/// The colours of Farder's theme for the small chat window: the values of its `--xp-` variables, as JSON for `small_js`.
/// A theme file may come from anybody, and the values end up in a style sheet: anything but a plain colour or font is left out.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn look_of(css: &str) -> serde_json::Value {
    let var = |name: &str, or: &str| {
        let key = format!("--xp-{name}:");
        css.split(key.as_str()).nth(1).and_then(|r| r.split([';', '}']).next()).map(str::trim)
            .filter(|v| !v.is_empty() && v.len() < 200 && !v.contains("url") && v.chars().all(|c| c.is_ascii_alphanumeric() || "#(),.%\"'- ".contains(c)))
            .unwrap_or(or).to_string()
    };
    serde_json::json!({
        "paper": var("window-bg", "#ece9d8"), "ink": var("text-normal", "#111111"), "name": var("blue", "#0058e6"), "frame": var("panel-bg", "#f1efe2"), "box": var("window-bg", "#ece9d8"),
        "line": var("input-border", "#7f9db9"), "hover": var("panel-bg", "#f1efe2"), "font": var("font", "Tahoma, sans-serif"),
    })
}

/// Is this `#rrggbb` a dark colour? The bar and menu of the small chat window follow it.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn is_dark(colour: &str) -> Option<bool> {
    let n = u32::from_str_radix(colour.strip_prefix('#').filter(|h| h.len() == 6)?, 16).ok()?;
    Some(299 * (n >> 16) + 587 * (n >> 8 & 255) + 114 * (n & 255) < 128_000)
}

/// Whose conversation a notification is about: the one saved person of exactly this name. Two of the same name: nobody.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn sender<'a>(people: &'a [WebPerson], title: &str) -> Option<&'a WebPerson> {
    let title = clean_name(title);
    let mut hits = people.iter().filter(|p| !title.is_empty() && p.their_name == title);
    match (hits.next(), hits.next()) { (Some(p), None) => Some(p), _ => None }
}

/// The two lines of the card, as much as the person lets a pop-up say.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
pub(crate) fn card_text(service: &str, content: &str, title: &str, body: &str) -> (String, String) {
    let body: String = body.chars().map(|c| if c.is_control() { ' ' } else { c }).take(300).collect();
    let who = clean_name(title);
    let who = if who.is_empty() { service.to_string() } else { format!("{who} ({service})") };
    match content {
        "hidden" => (service.into(), "New message".into()),
        "sender" => (who, "New message".into()),
        _ => (who, body.trim().to_string()),
    }
}

fn home(s: S) -> Url {
    #[cfg(debug_assertions)]
    if crate::test_window::on() {
        // Self-test: a stand-in page on this computer, never the real site.
        if let Some(u) = std::env::var(format!("FARDER_TEST_WEB_{}", s.key.to_uppercase())).ok().and_then(|u| Url::parse(&u).ok()) {
            if u.host_str() == Some("127.0.0.1") { return u; }
        }
    }
    Url::parse(s.home).expect("a fixed address")
}

#[tauri::command]
pub fn get_web_chats() -> Vec<WebChats> {
    SERVICES.iter().map(|s| load(s)).collect()
}

#[tauri::command]
pub fn set_web_chats_enabled(app: AppHandle, service: String, enabled: bool) -> Result<WebChats, String> {
    let s = self::service(&service)?;
    let c = change(s, |c| { c.enabled = enabled; Ok(()) })?;
    told(s, &app);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    window::follow_switch(s, &app);
    Ok(c)
}

#[tauri::command]
pub fn set_web_chats_read(app: AppHandle, service: String, on: bool) -> Result<WebChats, String> {
    let s = self::service(&service)?;
    let c = change(s, |c| { c.read = on; Ok(()) })?;
    told(s, &app);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    window::look_now(s, &app);
    Ok(c)
}

/// What `read_js` answered: id, name and unread number of each conversation. The page is a stranger, so everything is checked.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn read_answer(s: S, json: &str) -> Option<Vec<Line>> {
    let all: Vec<(String, String, u32, u32, String)> = serde_json::from_str(json).ok()?;
    Some(all.into_iter().take(200).map(|(id, name, n, place, picture)| Line { id, name: clean_name(&name), unread: n.min(999), place, picture: if may_show(s, &picture) { picture } else { String::new() } })
        .filter(|l| (s.is_id)(&l.id) && !l.name.is_empty()).collect())
}

/// One conversation on the service's page.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
struct Line {
    id: String,
    name: String,
    unread: u32,
    /// Its place in the message list, counted from the top; 0 when it only stands elsewhere (Discord: above the servers).
    place: u32,
    /// The address of their picture, or a small one itself; empty if there is none Farder may use.
    picture: String,
}

/// A picture from a page: only from the service's own picture hosts, or a small one the page drew itself.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn may_show(s: S, src: &str) -> bool {
    if let Some(d) = src.strip_prefix("data:image/") {
        let Some((kind, body)) = d.split_once(";base64,") else { return false };
        return src.len() <= 40_000 && matches!(kind, "png" | "jpeg" | "webp") && body.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b));
    }
    let Ok(u) = Url::parse(src) else { return false };
    if src.len() > 2000 { return false; }
    let host = u.host_str().unwrap_or_default();
    (u.scheme() == "https" && u.port().is_none() && s.pictures.iter().any(|h| host == *h || host.strip_suffix(h).is_some_and(|r| r.ends_with('.'))))
        || (crate::test_window::on() && host == "127.0.0.1" && u.origin() == home(s).origin())
}

fn mark(src: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    src.hash(&mut h);
    format!("{:x}", h.finish())
}

/// The picture of somebody in the list, as a `data:` address. It is asked for without cookies, from the place where the
/// service's own page got it a moment ago, and kept only while Farder runs.
#[tauri::command]
pub async fn web_picture(service: String, id: String) -> Result<Option<String>, String> {
    static KEPT: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
    let s = self::service(&service)?;
    let Some(src) = held(&s.live.pictures).iter().find(|(i, _)| *i == id).map(|(_, p)| p.clone()) else { return Ok(None) };
    if src.starts_with("data:") { return Ok(Some(src)); }
    if let Some((_, d)) = held(&KEPT).iter().find(|(a, _)| *a == src) { return Ok(Some(d.clone())); }
    let net = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(std::time::Duration::from_secs(15)).build().map_err(|e| e.to_string())?;
    let mut r = net.get(&src).send().await.and_then(|r| r.error_for_status()).map_err(|e| e.without_url().to_string())?;
    let mut all = Vec::new();
    while let Some(part) = r.chunk().await.map_err(|e| e.without_url().to_string())? {
        all.extend_from_slice(&part);
        if all.len() > 600_000 { return Ok(None); }
    }
    // What it is, by its first bytes, not by what the server says.
    let kind = match all.as_slice() {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xff, 0xd8, 0xff, ..] => "jpeg",
        [b'G', b'I', b'F', b'8', ..] => "gif",
        a if a.len() > 12 && &a[..4] == b"RIFF" && &a[8..12] == b"WEBP" => "webp",
        _ => return Ok(None),
    };
    use base64::Engine;
    let d = format!("data:image/{kind};base64,{}", base64::engine::general_purpose::STANDARD.encode(&all));
    let mut kept = held(&KEPT);
    if kept.len() >= 200 { kept.remove(0); }
    kept.push((src, d.clone()));
    Ok(Some(d))
}

/// These to the front, in this order; the others keep theirs. Says whether anything moved.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn to_front(people: &mut [WebPerson], ids: &[String]) -> bool {
    let before: Vec<String> = people.iter().map(|p| p.id.clone()).collect();
    people.sort_by_key(|p| ids.iter().position(|i| *i == p.id).unwrap_or(usize::MAX));
    people.iter().zip(&before).any(|(p, b)| p.id != *b)
}

/// The service's order, newest first, if the page shows the s.live.window.top of its list (it draws only the part that is scrolled to).
/// `top` is the lowest place ever seen: the entries above the conversations count too, so it is not 1. Otherwise: who just wrote.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn new_order(now: &[Line], wrote: &[String], top: &mut u32) -> Vec<String> {
    let mut listed: Vec<&Line> = now.iter().filter(|l| l.place > 0).collect();
    listed.sort_by_key(|l| l.place);
    let Some(first) = listed.first().map(|l| l.place) else { return wrote.to_vec() };
    *top = first.min(*top);
    if first == *top { listed.iter().map(|l| l.id.clone()).collect() } else { wrote.to_vec() }
}

/// Whose number went up since the last look. The first look (`None`) only says how things are.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn who_wrote(before: Option<&std::collections::HashMap<String, u32>>, now: &[Line]) -> Vec<String> {
    let Some(before) = before else { return Vec::new() };
    now.iter().filter(|l| l.unread > before.get(&l.id).copied().unwrap_or(0)).map(|l| l.id.clone()).collect()
}

#[tauri::command]
pub fn rename_web_person(app: AppHandle, service: String, id: String, name: String) -> Result<WebChats, String> {
    let s = self::service(&service)?;
    let name = clean_name(&name);
    if name.is_empty() { return Err("Give a name.".into()); }
    let c = change(s, |c| {
        c.people.iter_mut().find(|p| p.id == id).ok_or("That person is not in the list any more.")?.name = name;
        Ok(())
    })?;
    told(s, &app);
    Ok(c)
}

#[tauri::command]
pub fn set_web_chats_show_all(app: AppHandle, service: String, on: bool) -> Result<WebChats, String> {
    let s = self::service(&service)?;
    let c = change(s, |c| { c.show_all = on; Ok(()) })?;
    told(s, &app);
    Ok(c)
}

#[tauri::command]
pub fn set_web_chats_recent(app: AppHandle, service: String, count: u8) -> Result<WebChats, String> {
    let s = self::service(&service)?;
    let c = change(s, |c| { c.recent = Some(count.min(MAX_RECENT)); Ok(()) })?;
    told(s, &app);
    Ok(c)
}

#[tauri::command]
pub fn set_web_chats_small(app: AppHandle, service: String, on: bool) -> Result<WebChats, String> {
    let s = self::service(&service)?;
    let c = change(s, |c| { c.small = on; Ok(()) })?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if !on { let app = app.clone(); tauri::async_runtime::spawn(async move { window::whole(s, &app).await }); }
    told(s, &app);
    Ok(c)
}

#[tauri::command]
pub fn set_web_person_always(app: AppHandle, service: String, id: String, on: bool) -> Result<WebChats, String> {
    let s = self::service(&service)?;
    let c = change(s, |c| {
        c.people.iter_mut().find(|p| p.id == id).ok_or("That person is not in the list any more.")?.always = on;
        Ok(())
    })?;
    told(s, &app);
    Ok(c)
}

#[tauri::command]
pub fn remove_web_person(app: AppHandle, service: String, id: String) -> Result<WebChats, String> {
    let s = self::service(&service)?;
    let c = change(s, |c| { take_out(c, &id); Ok(()) })?;
    told(s, &app);
    Ok(c)
}

fn told(s: S, app: &AppHandle) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    window::told(s, app);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = app;
}

/// At start: the window of each service that is switched on, hidden. A little later, one after the other, so it does not slow Farder's own start.
pub fn start(app: &AppHandle) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            for s in SERVICES {
                tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                if load(s).enabled { window::follow_switch(s, &app); }
            }
        });
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = app;
}

/// Open (or bring forward) the service, or with `id` the window of one saved person. (async on purpose: see `buddy.rs`.)
#[tauri::command]
pub async fn open_web_chat(app: AppHandle, service: String, id: Option<String>) -> Result<(), String> {
    // Not a website: its chats open in Farder's own chat windows, which the main window opens.
    if service == "signal" { crate::signal::open(&app, id); return Ok(()); }
    let s = self::service(&service)?;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    { let _ = (app, id); Err("not available on this platform".into()) }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let c = load(s);
        if !c.enabled { return Err(format!("Turn {} on first: Settings, Buddy list.", s.name)); }
        if let Some(note) = id.as_deref().filter(|i| i.starts_with('n')) { return window::open_note(s, &app, note); }
        let person = match id {
            None => None,
            Some(id) => Some(c.people.iter().cloned().find(|p| p.id == id).ok_or("That person is not in the list any more.")?),
        };
        if c.small {
            if let Some(p) = person { return window::open_small(s, &app, p).await; }
            window::whole(s, &app).await;
            return window::open(s, &app, None);
        }
        window::open(s, &app, person)
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod window {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;
    use tauri::menu::{MenuBuilder, MenuItem, MenuItemBuilder};
    use tauri::webview::NewWindowResponse;
    use tauri::{Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent, Wry};
    use tauri_plugin_shell::ShellExt;

    /// What is known of a service's windows only while Farder runs.
    pub struct Live {
        /// The unread numbers of the last look at the page; none before the first.
        seen: Mutex<Option<std::collections::HashMap<String, u32>>>,
        /// When a notification with this name last came, so that the look at the page does not tell it again.
        noted: Mutex<Vec<(String, Instant)>>,
        looking: AtomicBool,
        /// See `new_order`.
        top: Mutex<u32>,
        /// Whose small chat the service's own window is right now; none while it shows the whole site.
        chat: Mutex<Option<WebPerson>>,
        /// The small chat is on screen the way it should be, not still on its way there.
        settled: AtomicBool,
        /// The titles the pages gave themselves, by window. A small chat carries only the person's name.
        titles: Mutex<Vec<(String, String)>>,
        /// The "Add to buddy list" item of each window, so every one can be redrawn when the list changes.
        items: Mutex<Vec<(String, MenuItem<Wry>)>>,
        /// The size item of the service's own window.
        sizes: Mutex<Option<MenuItem<Wry>>>,
        /// One window is made at a time: the hidden one at start and a click may come together.
        making: Mutex<()>,
        last_note: Mutex<Option<Instant>>,
        /// That notifications are switched off there was said.
        said: AtomicBool,
        /// When the unread number last changed.
        since: Mutex<Option<Instant>>,
    }

    impl Live {
        pub const fn new() -> Self {
            Live {
                seen: Mutex::new(None), noted: Mutex::new(Vec::new()), looking: AtomicBool::new(false), top: Mutex::new(u32::MAX), chat: Mutex::new(None),
                settled: AtomicBool::new(false), titles: Mutex::new(Vec::new()), items: Mutex::new(Vec::new()), sizes: Mutex::new(None), making: Mutex::new(()),
                last_note: Mutex::new(None), said: AtomicBool::new(false), since: Mutex::new(None),
            }
        }
    }


    /// Looks at the service's own window every 3 seconds for as long as the switch is on. One loop at most.
    pub fn look_now(s: S, app: &AppHandle) {
        let wanted = move || { let c = load(s); c.enabled && c.read };
        *held(&s.live.window.seen) = None;
        if !wanted() || s.live.window.looking.swap(true, Ordering::AcqRel) { return; }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let (mut swept, mut elsewhere) = (false, 0);
            while wanted() {
                if let Some(w) = app.get_webview_window(s.label) {
                    let answer = look(s, &w).await;
                    if answer.as_deref() == Some("\"elsewhere\"") {
                        elsewhere += 1;
                        if elsewhere == 3 { pushed_out(s, &app); }
                    }
                    if let Some(all) = answer.and_then(|a| read_answer(s, &a)) {
                        elsewhere = 0;
                        let listed = all.iter().any(|l| l.place > 0);
                        tauri::async_runtime::spawn({ let app = app.clone(); async move { looked(s, &app, all).await } });
                        if listed && !swept && !s.sweep_js.is_empty() && !w.is_visible().unwrap_or(true) { swept = true; sweep(s, &w).await; }
                    }
                }
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            }
            s.live.window.looking.store(false, Ordering::Release);
        });
    }

    /// Run a script in the service's window and wait for its answer (JSON).
    async fn ask(s: S, w: &WebviewWindow, js: String) -> Option<String> {
        if !w.url().is_ok_and(|u| u.scheme() != "about" && allowed(s, &u, &home(s))) { return None; }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        w.eval_with_callback(js, move |s| { let _ = tx.send(s); }).ok()?;
        tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await.ok()?
    }

    async fn look(s: S, w: &WebviewWindow) -> Option<String> { ask(s, w, s.read_js?.to_string()).await }

    /// The site was opened in another browser and stopped here: nobody would notice a message any more. Said once each time.
    fn pushed_out(s: S, app: &AppHandle) {
        if crate::popup_place::in_a_game(app) { return; }
        let web = crate::notify_popup::WebTarget { service: s.key.into(), person: None };
        let _ = crate::commands::deliver_notification(app, format!("{} is open somewhere else", s.name),
            "New messages do not show up in Farder now. To bring it back: click here, then the page's button Use here.".into(), None, None, Some(web));
    }

    /// Once: down the whole message list and back up, to know the people further down too. Stops when the window is opened.
    async fn sweep(s: S, w: &WebviewWindow) {
        let step = |down: bool| ask(s, w, s.sweep_js.replace("(DOWN)", if down { "(true)" } else { "(false)" }));
        let mut found: std::collections::BTreeMap<u32, Line> = Default::default();
        for _ in 0..200 {
            if w.is_visible().unwrap_or(true) || step(true).await.as_deref() != Some("\"more\"") { break; }
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            for l in look(s, w).await.and_then(|a| read_answer(s, &a)).unwrap_or_default() { if l.place > 0 { found.insert(l.place, l); } }
        }
        step(false).await;
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let c = load(s);
        if !(c.enabled && c.read) || found.is_empty() { return; }
        match change(s, |c| { for l in found.values() { met(c, &l.id, &l.name); } Ok(()) }) {
            Ok(_) => super::told(s, w.app_handle()),
            Err(e) => eprintln!("[web-chat] could not save: {e}"),
        }
    }

    async fn looked(s: S, app: &AppHandle, all: Vec<Line>) {
        let mut c = load(s);
        if !(c.enabled && c.read) { return; }
        let (wrote, first) = {
            let mut seen = held(&s.live.window.seen);
            let wrote = who_wrote(seen.as_ref(), &all);
            let first = seen.is_none();
            *seen = Some(all.iter().map(|l| (l.id.clone(), l.unread)).collect());
            (wrote, first)
        };
        let faces = {
            let mut known = held(&s.live.pictures);
            let before = known.len();
            let mut any = false;
            for l in all.iter().filter(|l| !l.picture.is_empty()) {
                match known.iter_mut().find(|(id, _)| *id == l.id) {
                    Some((_, p)) => if *p != l.picture { p.clone_from(&l.picture); any = true; },
                    None => known.push((l.id.clone(), l.picture.clone())),
                }
            }
            let over = known.len().saturating_sub(MAX_PEOPLE);
            known.drain(..over);
            any || known.len() != before
        };
        if faces { super::told(s, app); }
        let order = new_order(&all, &wrote, &mut held(&s.live.window.top));
        let put = |c: &mut WebChats| all.iter().fold(false, |any, l| met(c, &l.id, &l.name) | any) | to_front(&mut c.people, &order);
        // Tried on a copy: most looks change nothing, and then nothing is written.
        if put(&mut c) {
            if let Err(e) = change(s, |c| { put(c); Ok(()) }) { eprintln!("[web-chat] could not save: {e}"); }
            super::told(s, app);
        }
        let changed = {
            let mut n = held(&s.live.news);
            let before = n.clone();
            // Read anywhere, also on the phone: not news any more.
            n.retain(|id| !all.iter().any(|l| l.id == *id && l.unread == 0));
            for l in &all { if (wrote.contains(&l.id) || (first && l.unread > 0)) && !n.contains(&l.id) { n.push(l.id.clone()); } }
            *n != before
        };
        if changed { let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ()); }
        if wrote.is_empty() { return; }
        // The page's own notification, which has the words too, may still be on its way.
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        for id in wrote {
            let Some(p) = load(s).people.into_iter().find(|p| p.id == id) else { continue };
            let told = held(&s.live.window.noted).iter().any(|(n, t)| *n == p.their_name && t.elapsed().as_secs() < 12);
            if !told && !reading(s, app, &id) { card(s, app, &p.name, "New message", id); }
        }
    }

    const SAVE: &str = "web-save";
    const RELOAD: &str = "web-reload";
    const SIZE: &str = "web-size";
    const WHOLE: (f64, f64) = (1100.0, 760.0);
    const SMALL: (f64, f64) = (420.0, 520.0);


    fn chat(s: S) -> Option<WebPerson> { held(&s.live.window.chat).clone() }
    fn set_chat(s: S, p: Option<WebPerson>) { *held(&s.live.window.chat) = p; }

    fn page_title(s: S, w: &WebviewWindow) -> String {
        held(&s.live.window.titles).iter().find(|(l, _)| l == w.label()).map(|(_, t)| t.clone())
            .unwrap_or_else(|| w.title().unwrap_or_default())
    }

    /// `small_js`: the small look on or off, and `to` a conversation without loading the page again (a call goes on).
    /// `go`: this is the first try, the page may start on its way there. `id`: whose conversation it has to be.
    async fn shape(s: S, w: &WebviewWindow, on: bool, to: Option<&str>, go: bool) -> Option<String> {
        let look = look_of(&crate::themes::get_active_theme().map(|t| t.css).unwrap_or_default());
        let bar = if on { look["paper"].as_str().and_then(is_dark) } else { None };
        let _ = w.set_theme(bar.map(|dark| if dark { tauri::Theme::Dark } else { tauri::Theme::Light }));
        let args = serde_json::json!({ "on": on, "to": to, "go": go, "id": if on { chat(s).map(|p| p.id) } else { None }, "name": if on { chat(s).map(|p| p.their_name) } else { None }, "look": look }).to_string();
        ask(s, w, s.small_js?.replace("(ARGS)", &format!("({args})"))).await
    }

    /// A person's name stands above a chat only once it is theirs.
    fn small_title(s: S, p: &WebPerson) -> String {
        if s.live.window.settled.load(Ordering::Relaxed) { p.name.clone() } else { format!("Opening {}...", p.name) }
    }

    /// The service's own window as the small chat with this person. If its page is not built the way Farder knows, or nobody
    /// is signed in, the whole site is shown instead.
    pub async fn open_small(s: S, app: &AppHandle, p: WebPerson) -> Result<(), String> {
        let w = { let _one = held(&s.live.window.making); make(s, app, None, true)? };
        let was_small = chat(s).is_some();
        let hidden = !w.is_visible().unwrap_or(false);
        thrifty(&w, false);
        s.live.window.settled.store(false, Ordering::Relaxed);
        set_chat(s, Some(p.clone()));
        let to = format!("/{}", (s.address)(&p.id));
        let (mut ok, mut gone) = (false, false);
        for i in 0..if s.reloads { 80 } else { 40 } {
            // Somebody else was clicked in the meantime, or the whole site was asked for.
            if chat(s).map(|c| c.id) != Some(p.id.clone()) { return Ok(()); }
            let said = shape(s, &w, true, Some(&to), !gone).await;
            gone |= said.as_deref().is_some_and(|a| a != "null");
            ok = said.as_deref() == Some("\"ok\"");
            if i == 0 && !was_small {
                let _ = w.set_min_size(Some(tauri::LogicalSize::new(300.0, 260.0)));
                let _ = w.set_size(tauri::LogicalSize::new(SMALL.0, SMALL.1));
            }
            if ok { s.live.window.settled.store(true, Ordering::Relaxed); }
            let _ = w.set_title(&small_title(s, &p));
            if ok || (i == 8 && hidden) {
                let _ = w.unminimize();
                w.show().map_err(|e| e.to_string())?;
                let _ = crate::test_window::focus(&w);
            }
            if ok { break; }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        if !ok { eprintln!("[web-chat] no small chat from this page, showing the whole site"); whole(s, app).await; open(s, app, None)?; }
        forget_news(s, app, Some(&p.id));
        super::told(s, app);
        if ok && !s.address_tells { tauri::async_runtime::spawn(keep_watch(s, w.clone(), p.id)); }
        tauri::async_runtime::spawn(meet(s, w));
        Ok(())
    }

    /// For a site whose address does not say who is open: the page itself is asked, as long as this small chat lasts.
    async fn keep_watch(s: S, w: WebviewWindow, id: String) {
        let mut away = 0;
        while chat(s).is_some_and(|c| c.id == id) {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            if !w.is_visible().unwrap_or(false) || !s.live.window.settled.load(Ordering::Relaxed) || chat(s).map(|c| c.id) != Some(id.clone()) { continue; }
            away = if shape(s, &w, true, None, false).await.as_deref() == Some("\"away\"") { away + 1 } else { 0 };
            if away == 2 { whole(s, w.app_handle()).await; }
        }
    }

    /// The whole site again, at whatever it shows.
    pub async fn whole(s: S, app: &AppHandle) {
        if chat(s).is_none() { return; }
        set_chat(s, None);
        let Some(w) = app.get_webview_window(s.label) else { return };
        shape(s, &w, false, None, false).await;
        let _ = w.set_min_size(Some(tauri::LogicalSize::new(420.0, 360.0)));
        let _ = w.set_size(tauri::LogicalSize::new(WHOLE.0, WHOLE.1));
        let _ = w.set_title(&page_title(s, &w));
        super::told(s, app);
    }

    /// The page went somewhere else by itself (a link in a message, a click on its notification): the window must not
    /// keep the name of the person before.
    async fn still_there(s: S, w: &WebviewWindow) {
        if !s.address_tells { return; }
        let Some(p) = chat(s) else { return };
        let away = |w: &WebviewWindow| s.live.window.settled.load(Ordering::Relaxed) && chat(s).is_some_and(|c| c.id == p.id)
            && w.url().ok().and_then(|u| conversation(s, &u, &home(s))).as_deref() != Some(p.id.as_str());
        if !away(w) { return; }
        tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
        if away(w) { whole(s, w.app_handle()).await; }
    }

    /// The size item of the menu: from the small chat to the whole site, or back.
    async fn other_size(s: S, w: WebviewWindow) {
        let app = w.app_handle().clone();
        if chat(s).is_some() { whole(s, &app).await; return; }
        let Some((id, name)) = shown(s, &w) else { return };
        let p = load(s).people.into_iter().find(|p| p.id == id).unwrap_or(WebPerson { id, name: name.clone(), their_name: name, always: false, picture: String::new() });
        if let Err(e) = open_small(s, &app, p).await { eprintln!("[web-chat] {e}"); }
    }




    fn ours(s: S, label: &str) -> bool { label == s.label || label.strip_prefix(s.label).is_some_and(|r| r.starts_with('-')) }

    pub fn told(s: S, app: &AppHandle) {
        let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
        let app = app.clone();
        // Not from inside a window's own event: asking a window for its address waits for the main thread.
        tauri::async_runtime::spawn(async move {
            for (label, w) in app.webview_windows() { if ours(s, &label) { redraw(s, &w); } }
        });
    }

    /// Switched on: the service's window is there, hidden. Off: all of them go.
    pub fn follow_switch(s: S, app: &AppHandle) {
        let app = app.clone();
        look_now(s, &app);
        std::thread::spawn(move || {
            let made = { let _one = held(&s.live.window.making); if load(s).enabled { make(s, &app, None, false).err() } else { None } };
            if let Some(e) = made { eprintln!("[web-chat] could not start {}: {e}", s.name); }
            if !load(s).enabled {
                for (label, w) in app.webview_windows() { if ours(s, &label) { let _ = w.destroy(); } }
            }
        });
    }

    fn forget_news(s: S, app: &AppHandle, id: Option<&str>) {
        let mut n = held(&s.live.news);
        let before = n.len();
        n.retain(|x| id.is_some_and(|id| x != id));
        let mut changed = n.len() != before;
        drop(n);
        if id.is_none() {
            let mut w = held(&s.live.waiting);
            changed |= !w.is_empty();
            w.clear();
        }
        if changed { let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ()); }
    }

    /// The person is looking at this window: its conversation is not news any more.
    fn looked_at(s: S, w: &WebviewWindow) {
        if let Some((id, _)) = shown(s, w) { forget_news(s, w.app_handle(), Some(&id)); }
    }

    /// The page of the service's own window raised a notification.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn arrived(s: S, app: &AppHandle, title: String, body: String, note: String) {
        let c = load(s);
        if !c.enabled { return; }
        {
            let mut n = held(&s.live.window.noted);
            n.retain(|(_, t)| t.elapsed().as_secs() < 60);
            n.push((clean_name(&title), Instant::now()));
        }
        let person = sender(&c.people, &title).cloned();
        if let Some(p) = &person {
            if reading(s, app, &p.id) { return; }
            let mut n = held(&s.live.news);
            if !n.contains(&p.id) { n.push(p.id.clone()); }
            drop(n);
            if c.people.first().is_some_and(|f| f.id != p.id) {
                let _ = change(s, |c| { to_front(&mut c.people, std::slice::from_ref(&p.id)); Ok(()) });
            }
            let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
        } else if wait_for(s, &mut held(&s.live.waiting), &c, &title, &note) {
            let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
        }
        let name = person.as_ref().map_or(title, |p| p.name.clone());
        card(s, app, &name, &body, person.map_or(note, |p| p.id));
    }

    /// Is the person looking at this conversation right now?
    fn reading(s: S, app: &AppHandle, id: &str) -> bool {
        app.webview_windows().into_iter().any(|(l, w)| ours(s, &l) && w.is_visible().unwrap_or(false)
            && w.is_focused().unwrap_or(false) && shown(s, &w).is_some_and(|(i, _)| i == id))
    }

    /// Farder's pop-up; a click opens `target` (`open_web_chat`).
    fn card(s: S, app: &AppHandle, name: &str, body: &str, target: String) {
        static LAST: std::sync::Mutex<Vec<std::time::Instant>> = std::sync::Mutex::new(Vec::new());
        {
            // A page gone wild must not bury the screen: at most 6 cards in 10 seconds.
            let mut l = LAST.lock().unwrap_or_else(|e| e.into_inner());
            l.retain(|t| t.elapsed().as_secs() < 10);
            if l.len() >= 6 { return; }
            l.push(Instant::now());
        }
        let (t, b) = card_text(s.name, &crate::commands::notification_popup_content(), name, body);
        let web = crate::notify_popup::WebTarget { service: s.key.into(), person: Some(target) };
        if let Err(e) = crate::commands::deliver_notification(app, t, b, None, None, Some(web)) { eprintln!("[web-chat] no pop-up: {e}"); }
    }

    #[cfg(windows)]
    thread_local! {
        /// The newest notifications, on the main thread, where they live. A click tells the page, which then goes to the message.
        static NOTES: std::cell::RefCell<Vec<(String, webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Notification)>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    #[cfg(target_os = "linux")]
    thread_local! {
        /// The same with WebKit.
        static NOTES: std::cell::RefCell<Vec<(String, webkit2gtk::Notification)>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// The service's own window, at the message of this notification. If the page has forgotten it: at whatever it shows.
    pub fn open_note(s: S, app: &AppHandle, note: &str) -> Result<(), String> {
        open(s, app, None)?;
        // The row stays: its conversation gives it a lasting one in a moment (`load` then leaves this one out).
        for w in held(&s.live.waiting).iter_mut().filter(|w| w.id == note) { w.news = false; }
        let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
        #[cfg(windows)]
        {
            let note = note.to_string();
            app.run_on_main_thread(move || {
                let found = NOTES.with(|n| { let n = n.borrow(); n.iter().find(|(i, _)| *i == note).map(|(_, n)| n.clone()) });
                if let Some(n) = found { if let Err(e) = unsafe { n.ReportClicked() } { eprintln!("[web-chat] the page did not take the click: {e}"); } }
            }).map_err(|e| e.to_string())?;
        }
        #[cfg(target_os = "linux")]
        {
            let note = note.to_string();
            app.run_on_main_thread(move || {
                use webkit2gtk::NotificationExt;
                if let Some(n) = NOTES.with(|n| n.borrow().iter().find(|(i, _)| *i == note).map(|(_, n)| n.clone())) { n.clicked(); }
            }).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// The service's total went up by a little. If the page raises no notification with it, its own switch for them is
    /// probably off, and only the person can turn it on: said once each time Farder runs.
    fn count_rose(s: S, app: &AppHandle) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            let heard = held(&s.live.window.last_note).is_some_and(|t| t.elapsed().as_secs() < 8);
            if heard || !load(s).enabled || load(s).read || app.get_webview_window(s.label).is_some_and(|w| w.is_focused().unwrap_or(false)) { return; }
            if crate::popup_place::in_a_game(&app) || s.live.window.said.swap(true, Ordering::Relaxed) { return; }
            let web = crate::notify_popup::WebTarget { service: s.key.into(), person: None };
            let _ = crate::commands::deliver_notification(&app, format!("New message on {}", s.name),
                s.silent.into(), None, None, Some(web));
        });
    }

    /// Farder shows the page's notifications itself: the page's own would not appear at all, or once per window. The one
    /// permission given beforehand is this one, to the service's address only; for the microphone and camera the browser asks.
    /// `then` is opened once the permission is there, because the page looks for it when it starts.
    #[cfg(windows)]
    fn hear(s: S, w: &WebviewWindow, main_one: bool, then: Url) {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use webview2_com::{take_pwstr, NotificationReceivedEventHandler, SetPermissionStateCompletedHandler};
        use windows_core_061::{Interface, HSTRING, PWSTR};
        let win = w.clone();
        let go = { let w = w.clone(); let then = then.clone(); move || {
            let (w, then) = (w.clone(), then.clone());
            tauri::async_runtime::spawn(async move { if let Err(e) = w.navigate(then) { eprintln!("[web-chat] could not open the page: {e}"); } });
        } };
        let late = go.clone();
        let asked = w.with_webview(move |view| {
            let set = || -> windows_core_061::Result<()> { unsafe {
                let core = view.controller().CoreWebView2()?;
                // Its sound obeys the volume and the loudness limit of Farder.
                let mut browser = 0u32;
                if core.BrowserProcessId(&mut browser).is_ok() { crate::site_sound::site_opened(browser); }
                let app = win.app_handle().clone();
                let mut token = 0i64;
                core.cast::<ICoreWebView2_24>()?.add_NotificationReceived(&NotificationReceivedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetHandled(true)?;
                    // Every open window of the service is told of the same message; only the one that is always there counts.
                    if !main_one { return Ok(()); }
                    let mut from = PWSTR::null();
                    args.SenderOrigin(&mut from)?;
                    let from = take_pwstr(from);
                    if !Url::parse(&from).is_ok_and(|u| u.scheme() != "about" && allowed(s, &u, &home(s))) { return Ok(()); }
                    let n = args.Notification()?;
                    let (mut t, mut b) = (PWSTR::null(), PWSTR::null());
                    n.Title(&mut t)?;
                    let t = take_pwstr(t);
                    n.Body(&mut b)?;
                    let b = take_pwstr(b);
                    let _ = n.ReportShown();
                    static NUMBER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                    let note = format!("n{}", NUMBER.fetch_add(1, Ordering::Relaxed));
                    NOTES.with(|l| { let mut l = l.borrow_mut(); l.push((note.clone(), n)); if l.len() > 60 { l.remove(0); } });
                    *held(&s.live.window.last_note) = Some(Instant::now());
                    let app = app.clone();
                    // Not here: asking a window for its address waits for this thread.
                    tauri::async_runtime::spawn(async move { arrived(s, &app, t, b, note) });
                    Ok(())
                })), &mut token)?;
                let profile = core.cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile4>()?;
                let origin = HSTRING::from(home(s).origin().ascii_serialization());
                let go = go.clone();
                profile.SetPermissionState(COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS, &origin, COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                    &SetPermissionStateCompletedHandler::create(Box::new(move |_| { go(); Ok(()) })))
            } };
            // An older WebView2 without this: the page still opens, only without pop-ups.
            if let Err(e) = set() { eprintln!("[web-chat] no notifications from this WebView2: {e}"); go(); }
        });
        if let Err(e) = asked { eprintln!("[web-chat] could not reach the page: {e}"); late(); }
    }

    /// WebKit's way of the same. A click on the pop-up is told to the page as well.
    #[cfg(target_os = "linux")]
    fn hear(s: S, w: &WebviewWindow, main_one: bool, then: Url) {
        use webkit2gtk::{glib::object::Cast, NotificationExt, NotificationPermissionRequest, PermissionRequestExt, SecurityOrigin, WebContextExt, WebViewExt};
        let win = w.clone();
        let asked = w.with_webview(move |view| {
            let view = view.inner();
            let ours = move |page: &webkit2gtk::WebView| page.uri().and_then(|u| Url::parse(&u).ok()).is_some_and(|u| allowed(s, &u, &home(s)));
            if let Some(c) = view.context() {
                c.connect_initialize_notification_permissions(move |c| c.initialize_notification_permissions(&[&SecurityOrigin::for_uri(home(s).as_str())], &[]));
            }
            view.connect_permission_request(move |page, asks| {
                let Some(p) = asks.downcast_ref::<NotificationPermissionRequest>() else { return false };
                if ours(page) { p.allow() } else { p.deny() }
                true
            });
            let app = win.app_handle().clone();
            view.connect_show_notification(move |page, n| {
                // Every open window of the service is told of the same message; only the one that is always there counts.
                if !main_one || !ours(page) { return true; }
                static NUMBER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                let note = format!("n{}", NUMBER.fetch_add(1, Ordering::Relaxed));
                NOTES.with(|l| { let mut l = l.borrow_mut(); l.push((note.clone(), n.clone())); if l.len() > 60 { l.remove(0); } });
                *held(&s.live.window.last_note) = Some(Instant::now());
                let (app, t, b) = (app.clone(), n.title().unwrap_or_default().to_string(), n.body().unwrap_or_default().to_string());
                tauri::async_runtime::spawn(async move { arrived(s, &app, t, b, note) });
                true
            });
            let _ = win.navigate(then);
        });
        if let Err(e) = asked { eprintln!("[web-chat] could not reach the page: {e}"); }
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    fn hear(_s: S, w: &WebviewWindow, _main_one: bool, then: Url) {
        let _ = w.navigate(then);
    }

    /// Hidden, the page may give memory back; it keeps running.
    fn thrifty(w: &WebviewWindow, on: bool) {
        #[cfg(windows)]
        let _ = w.with_webview(move |view| unsafe {
            use webview2_com::Microsoft::Web::WebView2::Win32::*;
            use windows_core_061::Interface;
            if let Ok(c) = view.controller().CoreWebView2().and_then(|c| c.cast::<ICoreWebView2_19>()) {
                let _ = c.SetMemoryUsageTargetLevel(if on { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW } else { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL });
            }
        });
        #[cfg(not(windows))]
        let _ = (w, on);
    }

    /// The conversation on screen, and the name its title gives.
    fn shown(s: S, w: &WebviewWindow) -> Option<(String, String)> {
        if !s.address_tells && w.label() == s.label && s.live.window.settled.load(Ordering::Relaxed) {
            if let Some(p) = chat(s) { return Some((p.id, p.their_name)); }
        }
        let id = conversation(s, &w.url().ok()?, &home(s))?;
        let name = (s.read_title)(&page_title(s, w)).1;
        Some((id, if name.is_empty() { format!("{} chat", s.name) } else { name }))
    }

    fn redraw(s: S, w: &WebviewWindow) {
        if w.label() == s.label {
            if let Some(i) = held(&s.live.window.sizes).clone() {
                let small = chat(s).is_some();
                let _ = i.set_text(if small { format!("Show full {}", s.name) } else { "Small chat".into() });
                let _ = i.set_enabled(small || (load(s).small && shown(s, w).is_some()));
            }
        }
        let item = held(&s.live.window.items).iter().find(|(l, _)| l == w.label()).map(|(_, i)| i.clone());
        let Some(item) = item else { return };
        let (text, on) = match shown(s, w) {
            None => ("Add to buddy list (open a direct message first)".to_string(), false),
            Some((id, name)) => match load(s).people.into_iter().find(|p| p.id == id) {
                Some(p) => (format!("Remove {} from buddy list", p.name.replace('&', "&&")), true),
                None => (format!("Add {} to buddy list", name.replace('&', "&&")), true),
            },
        };
        let _ = item.set_text(text);
        let _ = item.set_enabled(on);
    }

    /// A conversation that is on screen, and stays there, gets its row.
    async fn meet(s: S, w: WebviewWindow) {
        let named = |w: &WebviewWindow| {
            let id = conversation(s, &w.url().ok()?, &home(s))?;
            let name = (s.read_title)(&page_title(s, w)).1;
            (!name.is_empty() && w.is_visible().unwrap_or(false)).then_some((id, name))
        };
        let Some(first) = named(&w) else { return };
        // The address changes before the title does: for a moment the new conversation carries the old one's name.
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        if named(&w).as_ref() != Some(&first) { return; }
        let (id, name) = first;
        // Asked twice: most of the time nothing changes, and then nothing is written.
        if !load(s).enabled || !met(&mut load(s), &id, &name) { return; }
        match change(s, |c| { met(c, &id, &name); Ok(()) }) {
            Ok(_) => super::told(s, w.app_handle()),
            Err(e) => eprintln!("[web-chat] could not save: {e}"),
        }
    }

    fn save_or_remove(s: S, w: &WebviewWindow) {
        let Some((id, name)) = shown(s, w) else { return };
        let done = change(s, |c| {
            let before = c.people.len();
            take_out(c, &id);
            if c.people.len() == before {
                c.removed.retain(|x| *x != id);
                c.removed_names.retain(|x| *x != name);
                if before >= MAX_PEOPLE { return Err(format!("The buddy list holds at most {MAX_PEOPLE} people from {}.", s.name)); }
                c.people.push(WebPerson { id, their_name: name.clone(), name, always: false, picture: String::new() });
            }
            Ok(())
        });
        if let Err(e) = done { eprintln!("[web-chat] could not save: {e}"); }
        super::told(s, w.app_handle());
    }

    fn outside(app: &AppHandle, url: &Url) {
        if matches!(url.scheme(), "https" | "http") {
            #[allow(deprecated)]
            let _ = app.shell().open(url.as_str(), None);
        }
    }

    pub fn open(s: S, app: &AppHandle, person: Option<WebPerson>) -> Result<(), String> {
        let _one = held(&s.live.window.making);
        let id = person.as_ref().map(|p| p.id.clone());
        let w = make(s, app, if s.one_page { None } else { person }, true)?;
        if let Some(id) = id.as_deref().filter(|_| s.one_page) {
            let home = home(s);
            if w.url().ok().and_then(|u| conversation(s, &u, &home)).as_deref() != Some(id) {
                w.navigate(home.join(&(s.address)(id)).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            }
        }
        thrifty(&w, false);
        let _ = w.unminimize();
        w.show().map_err(|e| e.to_string())?;
        if let Some(id) = id { forget_news(s, app, Some(&id)); } else { looked_at(s, &w); }
        tauri::async_runtime::spawn(meet(s, w.clone()));
        crate::test_window::focus(&w)
    }

    /// WEBVIEW2_USER_DATA_FOLDER (set for every account but the first, `accounts::begin`) counts more than a window's own
    /// `data_directory`: one folder and one process for the services and Farder. So it is taken away while a service's window
    /// is made. Their logins are apart then, and so is their sound (`site_sound.rs`). Not in the self-test, whose driver reaches the
    /// services through Farder's own process, unless FARDER_OWN_WEB_FOLDERS is set.
    struct Apart(Vec<(&'static str, std::ffi::OsString)>);
    impl Drop for Apart { fn drop(&mut self) { for (k, v) in self.0.drain(..) { std::env::set_var(k, v); } } }
    fn own_folder() -> Apart {
        if crate::test_window::on() && std::env::var_os("FARDER_OWN_WEB_FOLDERS").is_none() { return Apart(Vec::new()); }
        Apart(["WEBVIEW2_USER_DATA_FOLDER", "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"].into_iter().filter_map(|k| { let v = std::env::var_os(k)?; std::env::remove_var(k); Some((k, v)) }).collect())
    }

    /// The window, made if it is not there yet. It is not shown here.
    fn make(s: S, app: &AppHandle, person: Option<WebPerson>, soon_shown: bool) -> Result<WebviewWindow, String> {
        let label = person.as_ref().map_or(s.label.to_string(), |p| format!("{}-{}", s.label, p.id));
        if let Some(w) = app.get_webview_window(&label) { return Ok(w); }
        let home = home(s);
        let path = person.as_ref().map_or(s.start.to_string(), |p| (s.address)(&p.id));
        let url = home.join(&path).map_err(|e| e.to_string())?;
        let item = MenuItemBuilder::with_id(SAVE, "Add to buddy list (open a direct message first)").enabled(false).build(app).map_err(|e| e.to_string())?;
        let reload = MenuItemBuilder::with_id(RELOAD, "Reload").build(app).map_err(|e| e.to_string())?;
        let menu = if person.is_none() {
            let size = MenuItemBuilder::with_id(SIZE, "Small chat").enabled(false).build(app).map_err(|e| e.to_string())?;
            *held(&s.live.window.sizes) = Some(size.clone());
            MenuBuilder::new(app).items(&[&item, &reload, &size]).build()
        } else {
            MenuBuilder::new(app).items(&[&item, &reload]).build()
        }.map_err(|e| e.to_string())?;
        {
            let mut items = held(&s.live.window.items);
            items.retain(|(l, _)| *l != label);
            items.push((label.clone(), item));
        }
        let (h1, a1, a2) = (home.clone(), app.clone(), app.clone());
        let size = if person.is_some() { (820.0, 640.0) } else { WHOLE };
        let own = own_folder();
        let win = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(Url::parse("about:blank").map_err(|e| e.to_string())?))
            .title(person.as_ref().map_or(s.name.into(), |p| format!("{} ({})", p.name, s.name)))
            .inner_size(size.0, size.1)
            .min_inner_size(420.0, 360.0)
            // Its own cookies and storage, one login per Farder account, away from Farder's own pages.
            .data_directory(crate::commands::farder_data_dir().join(s.label))
            .menu(menu)
            .visible(false)
            .focused(false)
            .on_navigation(move |u| { let ok = allowed(s, u, &h1); if !ok { outside(&a1, u); } ok })
            .on_new_window(move |u, _| {
                // The page opens no windows of its own: links meant for a new one go to the normal browser.
                outside(&a2, &u);
                NewWindowResponse::Deny
            })
            .on_document_title_changed(move |w, title| {
                if title.is_empty() || title == "about:blank" { return; }
                {
                    let mut t = held(&s.live.window.titles);
                    t.retain(|(l, _)| l != w.label());
                    t.push((w.label().to_string(), title.clone()));
                }
                let small = if w.label() == s.label { chat(s) } else { None };
                let _ = w.set_title(&small.as_ref().map_or_else(|| title.clone(), |p| small_title(s, p)));
                let n = (s.read_title)(&title).0;
                // Only the window that is always there counts: another one starts at 0 each time it is opened.
                let before = if w.label() == s.label { s.live.unread.swap(n, Ordering::Relaxed) } else { n };
                if before != n {
                    // Not the jump of a page that is only just loading.
                    let steady = held(&s.live.window.since).replace(Instant::now()).is_some_and(|t| t.elapsed().as_secs() >= 5);
                    if steady && n > before && n - before <= 5 { count_rose(s, w.app_handle()); }
                    let _ = w.app_handle().emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
                    if n == 0 {
                        // All read, maybe on the phone. Not at once: a page that reloads says 0 for a moment too.
                        let app = w.app_handle().clone();
                        tauri::async_runtime::spawn(async move {
                            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                            if s.live.unread.load(Ordering::Relaxed) == 0 { forget_news(s, &app, None); }
                        });
                    }
                }
                tauri::async_runtime::spawn(async move {
                    // After a reload the page has its own look again.
                    if small.is_some() && chat(s).is_some() { shape(s, &w, true, None, false).await; still_there(s, &w).await; }
                    redraw(s, &w);
                    if w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false) { looked_at(s, &w); }
                    meet(s, w).await;
                });
            })
            .build()
            .map_err(|e| e.to_string())?;
        win.on_menu_event({
            let w = win.clone();
            move |_, e| {
                let (w, id) = (w.clone(), e.id().0.clone());
                tauri::async_runtime::spawn(async move {
                    match id.as_str() { SAVE => save_or_remove(s, &w), RELOAD => { let _ = w.reload(); } SIZE => other_size(s, w).await, _ => {} }
                });
            }
        });
        win.on_window_event({
            let (app, label, win) = (app.clone(), label.clone(), win.clone());
            move |e| match e {
              // The service's own window only hides, so that its messages are still noticed. Its switch in the settings ends it.
              WindowEvent::CloseRequested { api, .. } if label == s.label => {
                api.prevent_close();
                let _ = win.hide();
                let w = win.clone();
                tauri::async_runtime::spawn(async move {
                    // Not left at the person's chat: the service could take what they write next for read.
                    if chat(s).is_some() { whole(s, w.app_handle()).await; shape(s, &w, false, Some(&format!("/{}", s.start)), true).await; }
                    else if s.one_page && w.url().is_ok_and(|u| conversation(s, &u, &super::home(s)).is_some()) {
                        if let Ok(u) = super::home(s).join(s.start) { let _ = w.navigate(u); }
                    }
                    if !w.is_visible().unwrap_or(true) { thrifty(&w, true); }
                });
              }
              WindowEvent::Focused(true) => { let w = win.clone(); tauri::async_runtime::spawn(async move { looked_at(s, &w) }); }
              WindowEvent::Destroyed => {
                held(&s.live.window.titles).retain(|(l, _)| *l != label);
                if label == s.label { set_chat(s, None); }
                held(&s.live.window.items).retain(|(l, _)| *l != label);
                // With that window gone nobody counts the unread messages any more: show none, not an old number.
                if label == s.label {
                    s.live.unread.store(0, Ordering::Relaxed);
                    held(&s.live.news).clear();
                    let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
                }
              }
              _ => {}
            }
        });
        // Given back once the page's process is there, which can be after `build`.
        let _ = win.with_webview(move |_| drop(own));
        hear(s, &win, label == s.label, url);
        if !soon_shown { thrifty(&win, true); }
        Ok(win)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    static D: S = &discord::SERVICE;

    fn u(s: &str) -> Url { Url::parse(s).unwrap() }
    fn d() -> Url { u("https://discord.com/") }

    #[test]
    fn only_discord_over_https_is_shown_inside() {
        for ok in ["https://discord.com/login", "https://discord.com/channels/@me/12", "https://ptb.discord.com/app", "about:blank"] {
            assert!(allowed(D, &u(ok), &d()), "{ok}");
        }
        for no in ["http://discord.com/", "https://discord.com.evil.example/", "https://evildiscord.com/", "https://discord.com:8443/",
            "https://discord.com@evil.example/", "https://example.com/discord.com", "http://127.0.0.1:1/", "javascript:alert(1)", "file:///c:/x", "tauri://localhost/", "http://tauri.localhost/"] {
            assert!(!allowed(D, &u(no), &d()), "{no}");
        }
    }

    #[test]
    fn services_do_not_get_in_each_others_way() {
        for s in SERVICES {
            assert!(s.label.starts_with("web-") && Url::parse(s.home).is_ok_and(|h| allowed(s, &h, &h) && h.join(s.start).is_ok()), "{}", s.key);
            assert!(!(s.is_id)("") && !(s.is_id)("n1") && !(s.is_id)("../x"), "{}", s.key);
            for o in SERVICES { assert!(s.key == o.key || (s.label != o.label && s.settings_key != o.settings_key && !o.label.starts_with(&format!("{}-", s.label)))); }
        }
        assert!(service("discord").is_ok() && service("nobody").is_err());
    }

    #[test]
    fn a_conversation_is_only_a_direct_one_on_discord() {
        assert_eq!(conversation(D, &u("https://discord.com/channels/@me/1586241689083973735"), &d()).as_deref(), Some("1586241689083973735"));
        for no in ["https://discord.com/channels/@me", "https://discord.com/channels/@me/", "https://discord.com/channels/123/456", "https://discord.com/channels/@me/12a",
            "https://discord.com/channels/@me/123456789012345678901", "https://example.com/channels/@me/12", "https://discord.com/login"] {
            assert_eq!(conversation(D, &u(no), &d()), None, "{no}");
        }
    }

    #[test]
    fn the_title_gives_the_unread_number_and_the_name() {
        assert_eq!((D.read_title)("(3) Discord | @ann"), (3, "ann".into()));
        assert_eq!((D.read_title)("Discord | @ann"), (0, "ann".into()));
        assert_eq!((D.read_title)("• Discord | Friends"), (0, "Friends".into()));
        assert_eq!((D.read_title)("(99+) Discord | #general | My server"), (99, "#general".into()));
        assert_eq!((D.read_title)("Discord"), (0, "".into()));
        assert_eq!((D.read_title)("(ann) Discord"), (0, "".into()));
        assert_eq!((D.read_title)(&format!("Discord | @{}\u{7}", "x".repeat(500))).1.len(), 60);
    }

    #[test]
    fn a_notification_finds_its_person_only_when_the_name_is_certain() {
        let p = |id: &str, name: &str, d: &str| WebPerson { id: id.into(), name: name.into(), their_name: d.into(), always: false, picture: String::new() };
        let all = [p("1", "Annie", "ann"), p("2", "ben", "ben"), p("3", "x", "twin"), p("4", "y", "twin")];
        assert_eq!(sender(&all, "ann").map(|p| p.id.as_str()), Some("1"), "by Discord's name, not the changed one");
        for no in ["Annie", "twin", "ann (#general, My server)", ""] { assert_eq!(sender(&all, no), None, "{no}"); }
    }

    #[test]
    fn who_is_opened_gets_a_row_and_who_is_removed_stays_out() {
        let mut c = WebChats::default();
        assert!(met(&mut c, "1", "ann") && met(&mut c, "2", "ben") && !met(&mut c, "1", "ann"));
        c.people[1].name = "Benny".into();
        assert!(met(&mut c, "1", "ann2") && met(&mut c, "2", "ben2"));
        assert_eq!((c.people[0].name.as_str(), c.people[1].name.as_str(), c.people[1].their_name.as_str()), ("ann2", "Benny", "ben2"));
        take_out(&mut c, "1");
        take_out(&mut c, "77");
        assert_eq!(c.removed_names, ["ann2"]);
        assert!(!met(&mut c, "1", "ann"), "taken out: opening the chat does not bring them back");
        assert_eq!((c.people.len(), c.removed.clone()), (1, vec!["1".to_string()]));
        for i in 100..100 + MAX_PEOPLE { met(&mut c, &i.to_string(), "x"); }
        assert_eq!(c.people.len(), MAX_PEOPLE);
    }

    #[test]
    fn a_number_that_now_belongs_to_somebody_else_does_not_keep_the_old_name() {
        for (key, kept) in [("discord", true), ("google_messages", false)] {
            let mut c = WebChats { service: key.into(), ..Default::default() };
            met(&mut c, "7", "Ann");
            c.people[0].name = "Sis".into();
            assert!(met(&mut c, "7", "Plumber"));
            assert_eq!((c.people[0].name.as_str(), c.people[0].their_name.as_str()), (if kept { "Sis" } else { "Plumber" }, "Plumber"), "{key}");
        }
    }

    #[test]
    fn who_writes_without_a_row_waits_for_one() {
        let mut c = WebChats { removed_names: vec!["gone".into()], ..Default::default() };
        met(&mut c, "1", "ann");
        let mut l = Vec::new();
        assert!(wait_for(D, &mut l, &c, "bape", "n1") && wait_for(D, &mut l, &c, "carl", "n2") && wait_for(D, &mut l, &c, "bape", "n3"));
        assert_eq!(l.iter().map(|w| (w.id.as_str(), w.name.as_str())).collect::<Vec<_>>(), [("n2", "carl"), ("n3", "bape")], "one row each, with the newest message");
        for no in ["ann", "gone", "", "dave (#general, My server)"] { assert!(!wait_for(D, &mut l, &c, no, "n4"), "{no}"); }
    }

    #[test]
    fn what_the_page_answers_is_checked_and_compared() {
        assert_eq!(read_answer(D, "null"), None);
        assert_eq!(read_answer(D, r#"{"a":1}"#), None);
        let now = read_answer(D, r#"[["1","ann",2,8,""],["../x","evil",1,1,""],["2","ben\n",0,7,"https://evil.example/a.png"],["3"," ",4,9,""],["4","carl",5000,0,""]]"#).unwrap();
        let l = |id: &str, name: &str, unread, place| Line { id: id.into(), name: name.into(), unread, place, picture: String::new() };
        assert_eq!(now, [l("1", "ann", 2, 8), l("2", "ben", 0, 7), l("4", "carl", 999, 0)]);
        let mut top = u32::MAX;
        assert_eq!(new_order(&now, &["4".into()], &mut top), ["2", "1"], "by Discord's places");
        assert_eq!(new_order(&[l("9", "x", 0, 40)], &["4".into()], &mut top), ["4"], "scrolled down: only who wrote moves");
        assert_eq!(new_order(&[l("4", "carl", 1, 0)], &["4".into()], &mut top), ["4"], "no list on the page");
        let mut c = WebChats::default();
        for i in ["1", "2", "3", "4"] { met(&mut c, i, i); }
        assert!(to_front(&mut c.people, &["4".into(), "2".into()]) && !to_front(&mut c.people, &["4".into()]) && !to_front(&mut c.people, &[]));
        assert_eq!(c.people.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["4", "2", "1", "3"]);
        assert!(who_wrote(None, &now).is_empty(), "the first look tells nobody anything");
        let before = [("1".to_string(), 1), ("4".to_string(), 999)].into();
        assert_eq!(who_wrote(Some(&before), &now), ["1"]);
    }

    #[test]
    fn pictures_come_only_from_the_service() {
        for (src, ok) in [("https://cdn.discordapp.com/avatars/1/a.webp?size=40", true), ("http://cdn.discordapp.com/a", false), ("https://cdn.discordapp.com.evil.example/a", false),
            ("https://evilcdn.discordapp.com/a", false), ("https://cdn.discordapp.com:8443/a", false), ("https://127.0.0.1/a", false), ("data:image/webp;base64,AAAA", true), ("data:image/svg+xml;base64,AAAA", false), ("data:image/png;base64,AA\"x", false), ("", false)] {
            assert_eq!(may_show(D, src), ok, "{src}");
        }
        let m = service("messenger").unwrap();
        assert!(may_show(m, "https://scontent-lax3-1.xx.fbcdn.net/v/1.jpg") && !may_show(m, "https://notfbcdn.net/1.jpg"));
    }

    #[test]
    fn a_theme_gives_colours_and_nothing_else() {
        let l = look_of(":root { --xp-input-border: #1a2942; --xp-font: \"Segoe UI\", Arial; --xp-blue: red} body{x:url(http://e.example)}; --xp-window-bg: url(http://e.example); --xp-border:1; }");
        assert_eq!((l["line"].as_str(), l["font"].as_str(), l["name"].as_str()), (Some("#1a2942"), Some("\"Segoe UI\", Arial"), Some("red")));
        assert_eq!(l["paper"], "#ece9d8", "an address is not a colour");
        assert_eq!(look_of("")["ink"], "#111111");
        assert_eq!((is_dark("#2e1a45"), is_dark("#ECE9D8"), is_dark("red")), (Some(true), Some(false), None));
    }

    #[test]
    fn a_card_says_no_more_than_the_person_allows() {
        assert_eq!(card_text("Discord", "full", "ann", "hi\nthere"), ("ann (Discord)".into(), "hi there".into()));
        assert_eq!(card_text("Discord", "sender", "ann", "hi"), ("ann (Discord)".into(), "New message".into()));
        assert_eq!(card_text("Discord", "hidden", "ann", "hi"), ("Discord".into(), "New message".into()));
        assert_eq!(card_text("Discord", "full", "", &"x".repeat(900)).1.len(), 300);
    }

    #[test]
    fn a_saved_list_from_a_changed_file_is_checked() {
        assert!((D.is_id)("1") && !(D.is_id)("") && !(D.is_id)("../x") && !(D.is_id)("１２"));
        let c: WebChats = serde_json::from_str(r#"{"enabled":true,"unread":7}"#).unwrap();
        assert_eq!((c.enabled, c.people.len(), c.unread), (true, 0, 0), "an unread number in the file is ignored");
        let p: WebPerson = serde_json::from_str(r#"{"id":"1","name":"ann"}"#).unwrap();
        let old: WebPerson = serde_json::from_str(r#"{"id":"1","name":"Annie","discord_name":"ann"}"#).unwrap();
        assert_eq!(old.their_name, "ann", "saved by a version that knew only Discord");
        assert_eq!(p.their_name, "", "saved before Discord's own name was kept: load() uses the name");
    }
}

//! Discord's own website in a Farder window, and the people the user put in the buddy list from it.
//!
//! The page is a stranger: its windows are labelled `web-...`, which matches nothing in `capabilities/default.json`, and
//! Tauri refuses every command to a page that is not Farder's own. The other way round Farder, unless the person switched
//! `read` on (`web_read.js`: a look at who wrote, against Discord's rules, off by default), runs no script in the page and
//! reads nothing from it but what any browser shows: the address, the window title, and the notifications the page raises.
//! A saved person is the address of their conversation plus a name.
//!
//! Discord's own window (`web-discord`) stays open, hidden, while Discord is switched on: with no page open there is
//! nobody to notice a message.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Url};

#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
const LABEL: &str = "web-discord";
const SETTINGS_KEY: &str = "web_chats";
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
    /// Discord's number for the conversation. Text, because it does not fit a JavaScript number.
    pub id: String,
    pub name: String,
    /// The name Discord gives them, which its notifications carry. `name` may have been changed by the person.
    #[serde(default)]
    pub discord_name: String,
    /// In the buddy list also with nothing new.
    #[serde(default)]
    pub always: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct WebChats {
    /// Show Discord in the buddy list. Off until the person turns it on.
    pub enabled: bool,
    /// Also look at the page for who wrote. Off until the person turns it on, after a warning.
    pub read: bool,
    /// Everybody in the buddy list, not only who wrote something new. (The list's search finds everybody either way.)
    pub show_all: bool,
    /// How many of the newest conversations are listed also with nothing new. `load` fills in the default.
    pub recent: Option<u8>,
    /// A person opens as a small chat window made of Discord's own window, instead of the whole site in a window of their own.
    /// It restyles Discord's page (`web_small.js`), so it is off until the person turns it on, after a warning.
    pub small: bool,
    /// In the order shown: who wrote or was written to last comes first, as far as Farder knows.
    pub people: Vec<WebPerson>,
    /// Ids of people taken out of the list. Opening their chat does not add them again; the window's menu does.
    pub removed: Vec<String>,
    /// Their names on Discord: a message from them gets a pop-up but no row either.
    pub removed_names: Vec<String>,
    /// Unread, as the page's title counts it; 0 while no Discord window is open. Never saved.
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
    /// `n` and the number of their newest notification: opening it lets Discord's page go to the conversation itself.
    pub id: String,
    pub name: String,
    /// Not looked at yet.
    pub news: bool,
}
const MAX_WAITING: usize = 20;
static WAITING: std::sync::Mutex<Vec<Waiting>> = std::sync::Mutex::new(Vec::new());

static UNREAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static NEWS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// Reading, changing and saving the list is one step: two windows may add somebody at once.
static SAVING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn load() -> WebChats {
    let mut c: WebChats = crate::commands::settings_get(SETTINGS_KEY).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    c.people.retain(|p| is_id(&p.id));
    c.recent = Some(c.recent.unwrap_or(RECENT).min(MAX_RECENT));
    for p in &mut c.people { if p.discord_name.is_empty() { p.discord_name = p.name.clone(); } }
    c.news = NEWS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|id| c.people.iter().any(|p| p.id == **id)).cloned().collect();
    c.waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|w| sender(&c.people, &w.name).is_none()).cloned().collect();
    c.unread = UNREAD.load(std::sync::atomic::Ordering::Relaxed);
    c
}

fn change(f: impl FnOnce(&mut WebChats) -> Result<(), String>) -> Result<WebChats, String> {
    let _one = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    let mut c = load();
    f(&mut c)?;
    let mut v = serde_json::to_value(&c).map_err(|e| e.to_string())?;
    if let Some(o) = v.as_object_mut() { o.remove("unread"); o.remove("news"); o.remove("waiting"); }
    crate::commands::settings_set(SETTINGS_KEY, v)?;
    Ok(c)
}

fn is_id(s: &str) -> bool {
    (1..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

fn clean_name(raw: &str) -> String {
    let s: String = raw.chars().filter(|c| !c.is_control()).collect();
    s.trim().chars().take(60).collect()
}

/// May this address be shown inside the window? Discord only, over https. Everything else goes to the normal browser.
fn allowed(url: &Url, home: &Url) -> bool {
    if url.scheme() == "about" { return true; }
    let discord = url.scheme() == "https" && url.port().is_none()
        && url.host_str().is_some_and(|h| h == "discord.com" || h.ends_with(".discord.com"));
    // `home` is Discord itself, except in the self-test, where it is a page on this computer.
    discord || url.origin() == home.origin()
}

/// The number of the direct conversation (one person or a group) at this address.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn conversation(url: &Url, home: &Url) -> Option<String> {
    if !allowed(url, home) { return None; }
    let mut p = url.path_segments()?;
    let id = (p.next() == Some("channels") && p.next() == Some("@me")).then(|| p.next())??;
    is_id(id).then(|| id.to_string())
}

/// Discord's title: `(3) Discord | @ann`. The unread number and the name of what is open.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn read_title(title: &str) -> (u32, String) {
    let mut t = title.trim();
    let mut unread = 0;
    if let Some((n, rest)) = t.strip_prefix('(').and_then(|r| r.split_once(')')) {
        if let Ok(n) = n.trim_end_matches('+').parse::<u32>() { unread = n; t = rest.trim_start(); }
    }
    let t = t.trim_start_matches('•').trim_start();
    let name = t.split_once(" | ").map_or("", |(_, n)| n.split(" | ").next().unwrap_or(""));
    (unread.min(999), clean_name(name.trim_start_matches('@')))
}

fn take_out(c: &mut WebChats, id: &str) {
    let Some(at) = c.people.iter().position(|p| p.id == id) else { return };
    let name = c.people.remove(at).discord_name;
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
/// has a row and changed their name on Discord gets the new one, but a name the user gave stays. Says whether anything changed.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn met(c: &mut WebChats, id: &str, name: &str) -> bool {
    if let Some(p) = c.people.iter_mut().find(|p| p.id == id) {
        if p.discord_name == name { return false; }
        if p.name == p.discord_name { p.name = name.to_string(); }
        p.discord_name = name.to_string();
        return true;
    }
    if c.people.len() >= MAX_PEOPLE || c.removed.iter().any(|x| x == id) { return false; }
    c.people.push(WebPerson { id: id.to_string(), name: name.to_string(), discord_name: name.to_string(), always: false });
    true
}

/// A notification from somebody without a row: do they get one until their chat is opened? Direct messages only: Discord's
/// title for a message in a server is `ann (#general, My server)`.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn wait_for(list: &mut Vec<Waiting>, c: &WebChats, title: &str, note: &str) -> bool {
    let name = clean_name(title);
    if name.is_empty() || title.contains("(#") || c.removed_names.contains(&name) || c.people.iter().any(|p| p.discord_name == name) { return false; }
    list.retain(|w| w.name != name);
    list.push(Waiting { id: note.to_string(), name, news: true });
    let extra = list.len().saturating_sub(MAX_WAITING);
    list.drain(..extra);
    true
}

/// The colours of Farder's theme for the small chat window: the values of its `--xp-` variables, as JSON for `web_small.js`.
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
    let mut hits = people.iter().filter(|p| !title.is_empty() && p.discord_name == title);
    match (hits.next(), hits.next()) { (Some(p), None) => Some(p), _ => None }
}

/// The two lines of the card, as much as the person lets a pop-up say.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn card_text(content: &str, title: &str, body: &str) -> (String, String) {
    let body: String = body.chars().map(|c| if c.is_control() { ' ' } else { c }).take(300).collect();
    let who = clean_name(title);
    let who = if who.is_empty() { "Discord".to_string() } else { format!("{who} (Discord)") };
    match content {
        "hidden" => ("Discord".into(), "New message".into()),
        "sender" => (who, "New message".into()),
        _ => (who, body.trim().to_string()),
    }
}

fn home() -> Url {
    #[cfg(debug_assertions)]
    if crate::test_window::on() {
        // Self-test: a stand-in page on this computer, never the real site.
        if let Some(u) = std::env::var("FARDER_TEST_WEB_CHAT").ok().and_then(|u| Url::parse(&u).ok()) {
            if u.host_str() == Some("127.0.0.1") { return u; }
        }
    }
    Url::parse("https://discord.com/").expect("a fixed address")
}

#[tauri::command]
pub fn get_web_chats() -> WebChats {
    load()
}

#[tauri::command]
pub fn set_web_chats_enabled(app: AppHandle, enabled: bool) -> Result<WebChats, String> {
    let c = change(|c| { c.enabled = enabled; Ok(()) })?;
    told(&app);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    window::follow_switch(&app);
    Ok(c)
}

#[tauri::command]
pub fn set_web_chats_read(app: AppHandle, on: bool) -> Result<WebChats, String> {
    let c = change(|c| { c.read = on; Ok(()) })?;
    told(&app);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    window::look_now(&app);
    Ok(c)
}

/// What `web_read.js` answered: id, name and unread number of each conversation. The page is a stranger, so everything is checked.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn read_answer(json: &str) -> Option<Vec<Line>> {
    let all: Vec<(String, String, u32, u32)> = serde_json::from_str(json).ok()?;
    Some(all.into_iter().take(200).map(|(id, name, n, place)| Line { id, name: clean_name(&name), unread: n.min(999), place })
        .filter(|l| is_id(&l.id) && !l.name.is_empty()).collect())
}

/// One conversation on Discord's page.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
struct Line {
    id: String,
    name: String,
    unread: u32,
    /// Its place in the message list, counted from the top; 0 when it only stands above the servers.
    place: u32,
}

/// These to the front, in this order; the others keep theirs. Says whether anything moved.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn to_front(people: &mut [WebPerson], ids: &[String]) -> bool {
    let before: Vec<String> = people.iter().map(|p| p.id.clone()).collect();
    people.sort_by_key(|p| ids.iter().position(|i| *i == p.id).unwrap_or(usize::MAX));
    people.iter().zip(&before).any(|(p, b)| p.id != *b)
}

/// Discord's order, newest first, if the page shows the TOP of its list (it draws only the part that is scrolled to).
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
pub fn rename_web_person(app: AppHandle, id: String, name: String) -> Result<WebChats, String> {
    let name = clean_name(&name);
    if name.is_empty() { return Err("Give a name.".into()); }
    let c = change(|c| {
        c.people.iter_mut().find(|p| p.id == id).ok_or("That person is not in the list any more.")?.name = name;
        Ok(())
    })?;
    told(&app);
    Ok(c)
}

#[tauri::command]
pub fn set_web_chats_show_all(app: AppHandle, on: bool) -> Result<WebChats, String> {
    let c = change(|c| { c.show_all = on; Ok(()) })?;
    told(&app);
    Ok(c)
}

#[tauri::command]
pub fn set_web_chats_recent(app: AppHandle, count: u8) -> Result<WebChats, String> {
    let c = change(|c| { c.recent = Some(count.min(MAX_RECENT)); Ok(()) })?;
    told(&app);
    Ok(c)
}

#[tauri::command]
pub fn set_web_chats_small(app: AppHandle, on: bool) -> Result<WebChats, String> {
    let c = change(|c| { c.small = on; Ok(()) })?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if !on { let app = app.clone(); tauri::async_runtime::spawn(async move { window::whole(&app).await }); }
    told(&app);
    Ok(c)
}

#[tauri::command]
pub fn set_web_person_always(app: AppHandle, id: String, on: bool) -> Result<WebChats, String> {
    let c = change(|c| {
        c.people.iter_mut().find(|p| p.id == id).ok_or("That person is not in the list any more.")?.always = on;
        Ok(())
    })?;
    told(&app);
    Ok(c)
}

#[tauri::command]
pub fn remove_web_person(app: AppHandle, id: String) -> Result<WebChats, String> {
    let c = change(|c| { take_out(c, &id); Ok(()) })?;
    told(&app);
    Ok(c)
}

fn told(app: &AppHandle) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    window::told(app);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = app;
}

/// At start: Discord's window, hidden, when it is switched on. A little later, so it does not slow Farder's own start.
pub fn start(app: &AppHandle) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(4)).await;
            if load().enabled { window::follow_switch(&app); }
        });
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = app;
}

/// Open (or bring forward) Discord, or with `id` the window of one saved person. (async on purpose: see `buddy.rs`.)
#[tauri::command]
pub async fn open_web_chat(app: AppHandle, id: Option<String>) -> Result<(), String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    { let _ = (app, id); Err("not available on this platform".into()) }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let c = load();
        if !c.enabled { return Err("Turn Discord on first: Settings, Buddy list.".into()); }
        if let Some(note) = id.as_deref().filter(|i| i.starts_with('n')) { return window::open_note(&app, note); }
        let person = match id {
            None => None,
            Some(id) => Some(c.people.iter().cloned().find(|p| p.id == id).ok_or("That person is not in the list any more.")?),
        };
        if c.small {
            if let Some(p) = person { return window::open_small(&app, p).await; }
            window::whole(&app).await;
            return window::open(&app, None);
        }
        window::open(&app, person)
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod window {
    use super::*;
    use std::sync::atomic::Ordering;
    use tauri::menu::{MenuBuilder, MenuItem, MenuItemBuilder};
    use tauri::webview::NewWindowResponse;
    use tauri::{Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent, Wry};
    use tauri_plugin_shell::ShellExt;

    /// The unread numbers of the last look at the page; none before the first.
    static SEEN: std::sync::Mutex<Option<std::collections::HashMap<String, u32>>> = std::sync::Mutex::new(None);
    /// When a notification with this name last came, so that the look at the page does not tell it again.
    static NOTED: std::sync::Mutex<Vec<(String, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());

    /// Looks at Discord's own window every 3 seconds for as long as the switch is on. One loop at most.
    pub fn look_now(app: &AppHandle) {
        static LOOKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let wanted = || { let c = load(); c.enabled && c.read };
        *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if !wanted() || LOOKING.swap(true, Ordering::AcqRel) { return; }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let mut swept = false;
            while wanted() {
                if let Some(w) = app.get_webview_window(LABEL) {
                    if let Some(all) = look(&w).await {
                        let listed = all.iter().any(|l| l.place > 0);
                        tauri::async_runtime::spawn({ let app = app.clone(); async move { looked(&app, all).await } });
                        if listed && !swept && !w.is_visible().unwrap_or(true) { swept = true; sweep(&w).await; }
                    }
                }
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            }
            LOOKING.store(false, Ordering::Release);
        });
    }

    /// Run a script in Discord's window and wait for its answer (JSON).
    async fn ask(w: &WebviewWindow, js: String) -> Option<String> {
        if !w.url().is_ok_and(|u| u.scheme() != "about" && allowed(&u, &home())) { return None; }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        w.eval_with_callback(js, move |s| { let _ = tx.send(s); }).ok()?;
        tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await.ok()?
    }

    async fn look(w: &WebviewWindow) -> Option<Vec<Line>> {
        read_answer(&ask(w, include_str!("web_read.js").to_string()).await?)
    }

    /// Once: down the whole message list and back up, to know the people further down too. Stops when the window is opened.
    async fn sweep(w: &WebviewWindow) {
        let step = |down: bool| ask(w, include_str!("web_sweep.js").replace("(DOWN)", if down { "(true)" } else { "(false)" }));
        let mut found: std::collections::BTreeMap<u32, Line> = Default::default();
        for _ in 0..200 {
            if w.is_visible().unwrap_or(true) || step(true).await.as_deref() != Some("\"more\"") { break; }
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            for l in look(w).await.unwrap_or_default() { if l.place > 0 { found.insert(l.place, l); } }
        }
        step(false).await;
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let c = load();
        if !(c.enabled && c.read) || found.is_empty() { return; }
        match change(|c| { for l in found.values() { met(c, &l.id, &l.name); } Ok(()) }) {
            Ok(_) => super::told(w.app_handle()),
            Err(e) => eprintln!("[web-chat] could not save: {e}"),
        }
    }

    async fn looked(app: &AppHandle, all: Vec<Line>) {
        static TOP: std::sync::Mutex<u32> = std::sync::Mutex::new(u32::MAX);
        let mut c = load();
        if !(c.enabled && c.read) { return; }
        let (wrote, first) = {
            let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
            let wrote = who_wrote(seen.as_ref(), &all);
            let first = seen.is_none();
            *seen = Some(all.iter().map(|l| (l.id.clone(), l.unread)).collect());
            (wrote, first)
        };
        let order = new_order(&all, &wrote, &mut TOP.lock().unwrap_or_else(|e| e.into_inner()));
        let put = |c: &mut WebChats| all.iter().fold(false, |any, l| met(c, &l.id, &l.name) | any) | to_front(&mut c.people, &order);
        // Tried on a copy: most looks change nothing, and then nothing is written.
        if put(&mut c) {
            if let Err(e) = change(|c| { put(c); Ok(()) }) { eprintln!("[web-chat] could not save: {e}"); }
            super::told(app);
        }
        let changed = {
            let mut n = NEWS.lock().unwrap_or_else(|e| e.into_inner());
            let before = n.clone();
            // Read anywhere, also on the phone: not news any more.
            n.retain(|id| !all.iter().any(|l| l.id == *id && l.unread == 0));
            for l in &all { if (wrote.contains(&l.id) || (first && l.unread > 0)) && !n.contains(&l.id) { n.push(l.id.clone()); } }
            *n != before
        };
        if changed { let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ()); }
        if wrote.is_empty() { return; }
        // Discord's own notification, which has the words too, may still be on its way.
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        for id in wrote {
            let Some(p) = load().people.into_iter().find(|p| p.id == id) else { continue };
            let told = NOTED.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(n, t)| *n == p.discord_name && t.elapsed().as_secs() < 12);
            if !told && !reading(app, &id) { card(app, &p.name, "New message", id); }
        }
    }

    const SAVE: &str = "web-save";
    const RELOAD: &str = "web-reload";
    const SIZE: &str = "web-size";
    const WHOLE: (f64, f64) = (1100.0, 760.0);
    const SMALL: (f64, f64) = (420.0, 520.0);

    /// Whose small chat Discord's own window is right now; none while it shows the whole site.
    static CHAT: std::sync::Mutex<Option<WebPerson>> = std::sync::Mutex::new(None);
    /// The small chat is on screen the way it should be, not still on its way there.
    static SETTLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// The titles the pages gave themselves, by window. A small chat carries only the person's name.
    static TITLES: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

    fn chat() -> Option<WebPerson> { CHAT.lock().unwrap_or_else(|e| e.into_inner()).clone() }
    fn set_chat(p: Option<WebPerson>) { *CHAT.lock().unwrap_or_else(|e| e.into_inner()) = p; }

    fn page_title(w: &WebviewWindow) -> String {
        TITLES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(l, _)| l == w.label()).map(|(_, t)| t.clone())
            .unwrap_or_else(|| w.title().unwrap_or_default())
    }

    /// `web_small.js`: the small look on or off, and `to` a conversation without loading the page again (a call goes on).
    async fn shape(w: &WebviewWindow, on: bool, to: Option<&str>) -> Option<String> {
        let look = look_of(&crate::themes::get_active_theme().map(|t| t.css).unwrap_or_default());
        let bar = if on { look["paper"].as_str().and_then(is_dark) } else { None };
        let _ = w.set_theme(bar.map(|dark| if dark { tauri::Theme::Dark } else { tauri::Theme::Light }));
        let args = serde_json::json!({ "on": on, "to": to, "look": look }).to_string();
        ask(w, include_str!("web_small.js").replace("(ARGS)", &format!("({args})"))).await
    }

    /// Discord's own window as the small chat with this person. If its page is not built the way Farder knows, or nobody
    /// is signed in, the whole site is shown instead.
    pub async fn open_small(app: &AppHandle, p: WebPerson) -> Result<(), String> {
        let w = { let _one = MAKING.lock().unwrap_or_else(|e| e.into_inner()); make(app, None, true)? };
        let was_small = chat().is_some();
        let hidden = !w.is_visible().unwrap_or(false);
        thrifty(&w, false);
        SETTLED.store(false, Ordering::Relaxed);
        set_chat(Some(p.clone()));
        let to = format!("/channels/@me/{}", p.id);
        let mut ok = false;
        for i in 0..40 {
            // Somebody else was clicked in the meantime, or the whole site was asked for.
            if chat().map(|c| c.id) != Some(p.id.clone()) { return Ok(()); }
            ok = shape(&w, true, Some(&to)).await.as_deref() == Some("\"ok\"");
            if i == 0 && !was_small {
                let _ = w.set_min_size(Some(tauri::LogicalSize::new(300.0, 260.0)));
                let _ = w.set_size(tauri::LogicalSize::new(SMALL.0, SMALL.1));
            }
            let _ = w.set_title(&p.name);
            if ok || (i == 8 && hidden) {
                let _ = w.unminimize();
                w.show().map_err(|e| e.to_string())?;
                let _ = crate::test_window::focus(&w);
            }
            if ok { SETTLED.store(true, Ordering::Relaxed); break; }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        if !ok { eprintln!("[web-chat] no small chat from this page, showing the whole site"); whole(app).await; open(app, None)?; }
        forget_news(app, Some(&p.id));
        super::told(app);
        tauri::async_runtime::spawn(meet(w));
        Ok(())
    }

    /// The whole site again, at whatever it shows.
    pub async fn whole(app: &AppHandle) {
        if chat().is_none() { return; }
        set_chat(None);
        let Some(w) = app.get_webview_window(LABEL) else { return };
        shape(&w, false, None).await;
        let _ = w.set_min_size(Some(tauri::LogicalSize::new(420.0, 360.0)));
        let _ = w.set_size(tauri::LogicalSize::new(WHOLE.0, WHOLE.1));
        let _ = w.set_title(&page_title(&w));
        super::told(app);
    }

    /// The page went somewhere else by itself (a link in a message, a click on Discord's notification): the window must not
    /// keep the name of the person before.
    async fn still_there(w: &WebviewWindow) {
        let Some(p) = chat() else { return };
        let away = |w: &WebviewWindow| SETTLED.load(Ordering::Relaxed) && chat().is_some_and(|c| c.id == p.id)
            && w.url().ok().and_then(|u| conversation(&u, &home())).as_deref() != Some(p.id.as_str());
        if !away(w) { return; }
        tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
        if away(w) { whole(w.app_handle()).await; }
    }

    /// The size item of the menu: from the small chat to the whole site, or back.
    async fn other_size(w: WebviewWindow) {
        let app = w.app_handle().clone();
        if chat().is_some() { whole(&app).await; return; }
        let Some((id, name)) = shown(&w) else { return };
        let p = load().people.into_iter().find(|p| p.id == id).unwrap_or(WebPerson { id, name: name.clone(), discord_name: name, always: false });
        if let Err(e) = open_small(&app, p).await { eprintln!("[web-chat] {e}"); }
    }

    /// The "Add to buddy list" item of each Discord window, so every one can be redrawn when the list changes.
    static ITEMS: std::sync::Mutex<Vec<(String, MenuItem<Wry>)>> = std::sync::Mutex::new(Vec::new());

    /// The size item of Discord's own window.
    static SIZES: std::sync::Mutex<Option<MenuItem<Wry>>> = std::sync::Mutex::new(None);

    /// One window is made at a time: the hidden one at start and a click may come together.
    static MAKING: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn ours(label: &str) -> bool { label == LABEL || label.starts_with("web-discord-") }

    pub fn told(app: &AppHandle) {
        let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
        let app = app.clone();
        // Not from inside a window's own event: asking a window for its address waits for the main thread.
        tauri::async_runtime::spawn(async move {
            for (label, w) in app.webview_windows() { if ours(&label) { redraw(&w); } }
        });
    }

    /// Switched on: Discord's window is there, hidden. Off: all of them go.
    pub fn follow_switch(app: &AppHandle) {
        let app = app.clone();
        look_now(&app);
        std::thread::spawn(move || {
            let made = { let _one = MAKING.lock().unwrap_or_else(|e| e.into_inner()); if load().enabled { make(&app, None, false).err() } else { None } };
            if let Some(e) = made { eprintln!("[web-chat] could not start Discord: {e}"); }
            if !load().enabled {
                for (label, w) in app.webview_windows() { if ours(&label) { let _ = w.destroy(); } }
            }
        });
    }

    fn forget_news(app: &AppHandle, id: Option<&str>) {
        let mut n = NEWS.lock().unwrap_or_else(|e| e.into_inner());
        let before = n.len();
        n.retain(|x| id.is_some_and(|id| x != id));
        let mut changed = n.len() != before;
        drop(n);
        if id.is_none() {
            let mut w = WAITING.lock().unwrap_or_else(|e| e.into_inner());
            changed |= !w.is_empty();
            w.clear();
        }
        if changed { let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ()); }
    }

    /// The person is looking at this window: its conversation is not news any more.
    fn looked_at(w: &WebviewWindow) {
        if let Some((id, _)) = shown(w) { forget_news(w.app_handle(), Some(&id)); }
    }

    /// The page of Discord's own window raised a notification.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn arrived(app: &AppHandle, title: String, body: String, note: String) {
        let c = load();
        if !c.enabled { return; }
        {
            let mut n = NOTED.lock().unwrap_or_else(|e| e.into_inner());
            n.retain(|(_, t)| t.elapsed().as_secs() < 60);
            n.push((clean_name(&title), std::time::Instant::now()));
        }
        let person = sender(&c.people, &title).cloned();
        if let Some(p) = &person {
            if reading(app, &p.id) { return; }
            let mut n = NEWS.lock().unwrap_or_else(|e| e.into_inner());
            if !n.contains(&p.id) { n.push(p.id.clone()); }
            drop(n);
            if c.people.first().is_some_and(|f| f.id != p.id) {
                let _ = change(|c| { to_front(&mut c.people, std::slice::from_ref(&p.id)); Ok(()) });
            }
            let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
        } else if wait_for(&mut WAITING.lock().unwrap_or_else(|e| e.into_inner()), &c, &title, &note) {
            let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
        }
        let name = person.as_ref().map_or(title, |p| p.name.clone());
        card(app, &name, &body, person.map_or(note, |p| p.id));
    }

    /// Is the person looking at this conversation right now?
    fn reading(app: &AppHandle, id: &str) -> bool {
        app.webview_windows().into_iter().any(|(l, w)| ours(&l) && w.is_visible().unwrap_or(false)
            && w.is_focused().unwrap_or(false) && shown(&w).is_some_and(|(i, _)| i == id))
    }

    /// Farder's pop-up; a click opens `target` (`open_web_chat`).
    fn card(app: &AppHandle, name: &str, body: &str, target: String) {
        static LAST: std::sync::Mutex<Vec<std::time::Instant>> = std::sync::Mutex::new(Vec::new());
        {
            // A page gone wild must not bury the screen: at most 6 cards in 10 seconds.
            let mut l = LAST.lock().unwrap_or_else(|e| e.into_inner());
            l.retain(|t| t.elapsed().as_secs() < 10);
            if l.len() >= 6 { return; }
            l.push(std::time::Instant::now());
        }
        let (t, b) = card_text(&crate::commands::notification_popup_content(), name, body);
        let web = crate::notify_popup::WebTarget { person: Some(target) };
        if let Err(e) = crate::commands::deliver_notification(app, t, b, None, None, Some(web)) { eprintln!("[web-chat] no pop-up: {e}"); }
    }

    #[cfg(windows)]
    thread_local! {
        /// The newest notifications, on the main thread, where they live. A click tells the page, which then goes to the message.
        static NOTES: std::cell::RefCell<Vec<(String, webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Notification)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    static LAST_NOTE: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

    /// Discord's own window, at the message of this notification. If the page has forgotten it: at whatever it shows.
    pub fn open_note(app: &AppHandle, note: &str) -> Result<(), String> {
        open(app, None)?;
        // The row stays: its conversation gives it a lasting one in a moment (`load` then leaves this one out).
        for w in WAITING.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().filter(|w| w.id == note) { w.news = false; }
        let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
        #[cfg(windows)]
        {
            let note = note.to_string();
            app.run_on_main_thread(move || {
                let found = NOTES.with(|n| { let n = n.borrow(); n.iter().find(|(i, _)| *i == note).map(|(_, n)| n.clone()) });
                if let Some(n) = found { if let Err(e) = unsafe { n.ReportClicked() } { eprintln!("[web-chat] the page did not take the click: {e}"); } }
            }).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Discord's total went up by a little. If the page raises no notification with it, its own switch for them is
    /// probably off, and only the person can turn it on: said once each time Farder runs.
    fn count_rose(app: &AppHandle) {
        static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            let heard = LAST_NOTE.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed().as_secs() < 8);
            if heard || !load().enabled || load().read || app.get_webview_window(LABEL).is_some_and(|w| w.is_focused().unwrap_or(false)) { return; }
            if SAID.swap(true, Ordering::Relaxed) { return; }
            let web = crate::notify_popup::WebTarget { person: None };
            let _ = crate::commands::deliver_notification(&app, "New message on Discord".into(),
                "To see who: click here, then the gear, Notifications, Enable Desktop Notifications.".into(), None, None, Some(web));
        });
    }

    /// Farder shows the page's notifications itself: the page's own would not appear at all, or once per window. The one
    /// permission given beforehand is this one, to Discord's address only; for the microphone and camera the browser asks.
    /// `then` is opened once the permission is there, because the page looks for it when it starts.
    #[cfg(windows)]
    fn hear(w: &WebviewWindow, main_one: bool, then: Url) {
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
                let app = win.app_handle().clone();
                let mut token = 0i64;
                core.cast::<ICoreWebView2_24>()?.add_NotificationReceived(&NotificationReceivedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetHandled(true)?;
                    // Every open Discord window is told of the same message; only the one that is always there counts.
                    if !main_one { return Ok(()); }
                    let mut from = PWSTR::null();
                    args.SenderOrigin(&mut from)?;
                    let from = take_pwstr(from);
                    if !Url::parse(&from).is_ok_and(|u| u.scheme() != "about" && allowed(&u, &home())) { return Ok(()); }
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
                    *LAST_NOTE.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
                    let app = app.clone();
                    // Not here: asking a window for its address waits for this thread.
                    tauri::async_runtime::spawn(async move { arrived(&app, t, b, note) });
                    Ok(())
                })), &mut token)?;
                let profile = core.cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile4>()?;
                let origin = HSTRING::from(home().origin().ascii_serialization());
                let go = go.clone();
                profile.SetPermissionState(COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS, &origin, COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                    &SetPermissionStateCompletedHandler::create(Box::new(move |_| { go(); Ok(()) })))
            } };
            // An older WebView2 without this: the page still opens, only without pop-ups.
            if let Err(e) = set() { eprintln!("[web-chat] no notifications from this WebView2: {e}"); go(); }
        });
        if let Err(e) = asked { eprintln!("[web-chat] could not reach the page: {e}"); late(); }
    }

    #[cfg(not(windows))]
    fn hear(w: &WebviewWindow, _main_one: bool, then: Url) {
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
    fn shown(w: &WebviewWindow) -> Option<(String, String)> {
        let id = conversation(&w.url().ok()?, &home())?;
        let name = read_title(&page_title(w)).1;
        Some((id, if name.is_empty() { "Discord chat".into() } else { name }))
    }

    fn redraw(w: &WebviewWindow) {
        if w.label() == LABEL {
            if let Some(i) = SIZES.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                let small = chat().is_some();
                let _ = i.set_text(if small { "Show full Discord" } else { "Small chat" });
                let _ = i.set_enabled(small || (load().small && shown(w).is_some()));
            }
        }
        let item = ITEMS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(l, _)| l == w.label()).map(|(_, i)| i.clone());
        let Some(item) = item else { return };
        let (text, on) = match shown(w) {
            None => ("Add to buddy list (open a direct message first)".to_string(), false),
            Some((id, name)) => match load().people.into_iter().find(|p| p.id == id) {
                Some(p) => (format!("Remove {} from buddy list", p.name.replace('&', "&&")), true),
                None => (format!("Add {} to buddy list", name.replace('&', "&&")), true),
            },
        };
        let _ = item.set_text(text);
        let _ = item.set_enabled(on);
    }

    /// A conversation that is on screen, and stays there, gets its row.
    async fn meet(w: WebviewWindow) {
        let named = |w: &WebviewWindow| {
            let id = conversation(&w.url().ok()?, &home())?;
            let name = read_title(&page_title(w)).1;
            (!name.is_empty() && w.is_visible().unwrap_or(false)).then_some((id, name))
        };
        let Some(first) = named(&w) else { return };
        // The address changes before the title does: for a moment the new conversation carries the old one's name.
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        if named(&w).as_ref() != Some(&first) { return; }
        let (id, name) = first;
        // Asked twice: most of the time nothing changes, and then nothing is written.
        if !load().enabled || !met(&mut load(), &id, &name) { return; }
        match change(|c| { met(c, &id, &name); Ok(()) }) {
            Ok(_) => super::told(w.app_handle()),
            Err(e) => eprintln!("[web-chat] could not save: {e}"),
        }
    }

    fn save_or_remove(w: &WebviewWindow) {
        let Some((id, name)) = shown(w) else { return };
        let done = change(|c| {
            let before = c.people.len();
            take_out(c, &id);
            if c.people.len() == before {
                c.removed.retain(|x| *x != id);
                c.removed_names.retain(|x| *x != name);
                if before >= MAX_PEOPLE { return Err(format!("The buddy list holds at most {MAX_PEOPLE} people from Discord.")); }
                c.people.push(WebPerson { id, discord_name: name.clone(), name, always: false });
            }
            Ok(())
        });
        if let Err(e) = done { eprintln!("[web-chat] could not save: {e}"); }
        super::told(w.app_handle());
    }

    fn outside(app: &AppHandle, url: &Url) {
        if matches!(url.scheme(), "https" | "http") {
            #[allow(deprecated)]
            let _ = app.shell().open(url.as_str(), None);
        }
    }

    pub fn open(app: &AppHandle, person: Option<WebPerson>) -> Result<(), String> {
        let _one = MAKING.lock().unwrap_or_else(|e| e.into_inner());
        let id = person.as_ref().map(|p| p.id.clone());
        let w = make(app, person, true)?;
        thrifty(&w, false);
        let _ = w.unminimize();
        w.show().map_err(|e| e.to_string())?;
        if let Some(id) = id { forget_news(app, Some(&id)); } else { looked_at(&w); }
        tauri::async_runtime::spawn(meet(w.clone()));
        crate::test_window::focus(&w)
    }

    /// The window, made if it is not there yet. It is not shown here.
    fn make(app: &AppHandle, person: Option<WebPerson>, soon_shown: bool) -> Result<WebviewWindow, String> {
        let label = person.as_ref().map_or(LABEL.to_string(), |p| format!("{LABEL}-{}", p.id));
        if let Some(w) = app.get_webview_window(&label) { return Ok(w); }
        let home = home();
        let path = person.as_ref().map_or("channels/@me".to_string(), |p| format!("channels/@me/{}", p.id));
        let url = home.join(&path).map_err(|e| e.to_string())?;
        let item = MenuItemBuilder::with_id(SAVE, "Add to buddy list (open a direct message first)").enabled(false).build(app).map_err(|e| e.to_string())?;
        let reload = MenuItemBuilder::with_id(RELOAD, "Reload").build(app).map_err(|e| e.to_string())?;
        let menu = if person.is_none() {
            let size = MenuItemBuilder::with_id(SIZE, "Small chat").enabled(false).build(app).map_err(|e| e.to_string())?;
            *SIZES.lock().unwrap_or_else(|e| e.into_inner()) = Some(size.clone());
            MenuBuilder::new(app).items(&[&item, &reload, &size]).build()
        } else {
            MenuBuilder::new(app).items(&[&item, &reload]).build()
        }.map_err(|e| e.to_string())?;
        {
            let mut items = ITEMS.lock().unwrap_or_else(|e| e.into_inner());
            items.retain(|(l, _)| *l != label);
            items.push((label.clone(), item));
        }
        let (h1, a1, a2) = (home.clone(), app.clone(), app.clone());
        let size = if person.is_some() { (820.0, 640.0) } else { WHOLE };
        let win = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(Url::parse("about:blank").map_err(|e| e.to_string())?))
            .title(person.as_ref().map_or("Discord".into(), |p| format!("{} (Discord)", p.name)))
            .inner_size(size.0, size.1)
            .min_inner_size(420.0, 360.0)
            // Its own cookies and storage, one login per Farder account, away from Farder's own pages.
            .data_directory(crate::commands::farder_data_dir().join("web-discord"))
            .menu(menu)
            .visible(false)
            .focused(false)
            .on_navigation(move |u| { let ok = allowed(u, &h1); if !ok { outside(&a1, u); } ok })
            .on_new_window(move |u, _| {
                // The page opens no windows of its own: links meant for a new one go to the normal browser.
                outside(&a2, &u);
                NewWindowResponse::Deny
            })
            .on_document_title_changed(|w, title| {
                if title.is_empty() || title == "about:blank" { return; }
                {
                    let mut t = TITLES.lock().unwrap_or_else(|e| e.into_inner());
                    t.retain(|(l, _)| l != w.label());
                    t.push((w.label().to_string(), title.clone()));
                }
                let small = if w.label() == LABEL { chat() } else { None };
                let _ = w.set_title(small.as_ref().map_or(title.as_str(), |p| p.name.as_str()));
                let n = read_title(&title).0;
                // Only the window that is always there counts: another one starts at 0 each time it is opened.
                let before = if w.label() == LABEL { UNREAD.swap(n, Ordering::Relaxed) } else { n };
                if before != n {
                    static SINCE: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
                    // Not the jump of a page that is only just loading.
                    let steady = SINCE.lock().unwrap_or_else(|e| e.into_inner()).replace(std::time::Instant::now()).is_some_and(|t| t.elapsed().as_secs() >= 5);
                    if steady && n > before && n - before <= 5 { count_rose(w.app_handle()); }
                    let _ = w.app_handle().emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
                    if n == 0 {
                        // All read, maybe on the phone. Not at once: a page that reloads says 0 for a moment too.
                        let app = w.app_handle().clone();
                        tauri::async_runtime::spawn(async move {
                            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                            if UNREAD.load(Ordering::Relaxed) == 0 { forget_news(&app, None); }
                        });
                    }
                }
                tauri::async_runtime::spawn(async move {
                    // After a reload the page has its own look again.
                    if small.is_some() && chat().is_some() { shape(&w, true, None).await; still_there(&w).await; }
                    redraw(&w);
                    if w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false) { looked_at(&w); }
                    meet(w).await;
                });
            })
            .build()
            .map_err(|e| e.to_string())?;
        win.on_menu_event({
            let w = win.clone();
            move |_, e| {
                let (w, id) = (w.clone(), e.id().0.clone());
                tauri::async_runtime::spawn(async move {
                    match id.as_str() { SAVE => save_or_remove(&w), RELOAD => { let _ = w.reload(); } SIZE => other_size(w).await, _ => {} }
                });
            }
        });
        win.on_window_event({
            let (app, label, win) = (app.clone(), label.clone(), win.clone());
            move |e| match e {
              // Discord's own window only hides, so that its messages are still noticed. Its switch in the settings ends it.
              WindowEvent::CloseRequested { api, .. } if label == LABEL => {
                api.prevent_close();
                let _ = win.hide();
                let w = win.clone();
                tauri::async_runtime::spawn(async move {
                    // Not left at the person's chat: Discord could take what they write next for read.
                    if chat().is_some() { whole(w.app_handle()).await; shape(&w, false, Some("/channels/@me")).await; }
                    if !w.is_visible().unwrap_or(true) { thrifty(&w, true); }
                });
              }
              WindowEvent::Focused(true) => { let w = win.clone(); tauri::async_runtime::spawn(async move { looked_at(&w) }); }
              WindowEvent::Destroyed => {
                TITLES.lock().unwrap_or_else(|e| e.into_inner()).retain(|(l, _)| *l != label);
                if label == LABEL { set_chat(None); }
                ITEMS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(l, _)| *l != label);
                // With that window gone nobody counts the unread messages any more: show none, not an old number.
                if label == LABEL {
                    UNREAD.store(0, Ordering::Relaxed);
                    NEWS.lock().unwrap_or_else(|e| e.into_inner()).clear();
                    let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
                }
              }
              _ => {}
            }
        });
        hear(&win, label == LABEL, url);
        if !soon_shown { thrifty(&win, true); }
        Ok(win)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url { Url::parse(s).unwrap() }
    fn d() -> Url { u("https://discord.com/") }

    #[test]
    fn only_discord_over_https_is_shown_inside() {
        for ok in ["https://discord.com/login", "https://discord.com/channels/@me/12", "https://ptb.discord.com/app", "about:blank"] {
            assert!(allowed(&u(ok), &d()), "{ok}");
        }
        for no in ["http://discord.com/", "https://discord.com.evil.example/", "https://evildiscord.com/", "https://discord.com:8443/",
            "https://discord.com@evil.example/", "https://example.com/discord.com", "http://127.0.0.1:1/", "javascript:alert(1)", "file:///c:/x", "tauri://localhost/", "http://tauri.localhost/"] {
            assert!(!allowed(&u(no), &d()), "{no}");
        }
    }

    #[test]
    fn a_conversation_is_only_a_direct_one_on_discord() {
        assert_eq!(conversation(&u("https://discord.com/channels/@me/1586241689083973735"), &d()).as_deref(), Some("1586241689083973735"));
        for no in ["https://discord.com/channels/@me", "https://discord.com/channels/@me/", "https://discord.com/channels/123/456", "https://discord.com/channels/@me/12a",
            "https://discord.com/channels/@me/123456789012345678901", "https://example.com/channels/@me/12", "https://discord.com/login"] {
            assert_eq!(conversation(&u(no), &d()), None, "{no}");
        }
    }

    #[test]
    fn the_title_gives_the_unread_number_and_the_name() {
        assert_eq!(read_title("(3) Discord | @ann"), (3, "ann".into()));
        assert_eq!(read_title("Discord | @ann"), (0, "ann".into()));
        assert_eq!(read_title("• Discord | Friends"), (0, "Friends".into()));
        assert_eq!(read_title("(99+) Discord | #general | My server"), (99, "#general".into()));
        assert_eq!(read_title("Discord"), (0, "".into()));
        assert_eq!(read_title("(ann) Discord"), (0, "".into()));
        assert_eq!(read_title(&format!("Discord | @{}\u{7}", "x".repeat(500))).1.len(), 60);
    }

    #[test]
    fn a_notification_finds_its_person_only_when_the_name_is_certain() {
        let p = |id: &str, name: &str, d: &str| WebPerson { id: id.into(), name: name.into(), discord_name: d.into(), always: false };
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
        assert_eq!((c.people[0].name.as_str(), c.people[1].name.as_str(), c.people[1].discord_name.as_str()), ("ann2", "Benny", "ben2"));
        take_out(&mut c, "1");
        take_out(&mut c, "77");
        assert_eq!(c.removed_names, ["ann2"]);
        assert!(!met(&mut c, "1", "ann"), "taken out: opening the chat does not bring them back");
        assert_eq!((c.people.len(), c.removed.clone()), (1, vec!["1".to_string()]));
        for i in 100..100 + MAX_PEOPLE { met(&mut c, &i.to_string(), "x"); }
        assert_eq!(c.people.len(), MAX_PEOPLE);
    }

    #[test]
    fn who_writes_without_a_row_waits_for_one() {
        let mut c = WebChats { removed_names: vec!["gone".into()], ..Default::default() };
        met(&mut c, "1", "ann");
        let mut l = Vec::new();
        assert!(wait_for(&mut l, &c, "bape", "n1") && wait_for(&mut l, &c, "carl", "n2") && wait_for(&mut l, &c, "bape", "n3"));
        assert_eq!(l.iter().map(|w| (w.id.as_str(), w.name.as_str())).collect::<Vec<_>>(), [("n2", "carl"), ("n3", "bape")], "one row each, with the newest message");
        for no in ["ann", "gone", "", "dave (#general, My server)"] { assert!(!wait_for(&mut l, &c, no, "n4"), "{no}"); }
    }

    #[test]
    fn what_the_page_answers_is_checked_and_compared() {
        assert_eq!(read_answer("null"), None);
        assert_eq!(read_answer(r#"{"a":1}"#), None);
        let now = read_answer(r#"[["1","ann",2,8],["../x","evil",1,1],["2","ben\n",0,7],["3"," ",4,9],["4","carl",5000,0]]"#).unwrap();
        let l = |id: &str, name: &str, unread, place| Line { id: id.into(), name: name.into(), unread, place };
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
    fn a_theme_gives_colours_and_nothing_else() {
        let l = look_of(":root { --xp-input-border: #1a2942; --xp-font: \"Segoe UI\", Arial; --xp-blue: red} body{x:url(http://e.example)}; --xp-window-bg: url(http://e.example); --xp-border:1; }");
        assert_eq!((l["line"].as_str(), l["font"].as_str(), l["name"].as_str()), (Some("#1a2942"), Some("\"Segoe UI\", Arial"), Some("red")));
        assert_eq!(l["paper"], "#ece9d8", "an address is not a colour");
        assert_eq!(look_of("")["ink"], "#111111");
        assert_eq!((is_dark("#2e1a45"), is_dark("#ECE9D8"), is_dark("red")), (Some(true), Some(false), None));
    }

    #[test]
    fn a_card_says_no_more_than_the_person_allows() {
        assert_eq!(card_text("full", "ann", "hi\nthere"), ("ann (Discord)".into(), "hi there".into()));
        assert_eq!(card_text("sender", "ann", "hi"), ("ann (Discord)".into(), "New message".into()));
        assert_eq!(card_text("hidden", "ann", "hi"), ("Discord".into(), "New message".into()));
        assert_eq!(card_text("full", "", &"x".repeat(900)).1.len(), 300);
    }

    #[test]
    fn a_saved_list_from_a_changed_file_is_checked() {
        assert!(is_id("1") && !is_id("") && !is_id("../x") && !is_id("１２"));
        let c: WebChats = serde_json::from_str(r#"{"enabled":true,"unread":7}"#).unwrap();
        assert_eq!((c.enabled, c.people.len(), c.unread), (true, 0, 0), "an unread number in the file is ignored");
        let p: WebPerson = serde_json::from_str(r#"{"id":"1","name":"ann"}"#).unwrap();
        assert_eq!(p.discord_name, "", "saved before Discord's own name was kept: load() uses the name");
    }
}

//! Discord's own website in a Farder window, and the people the user put in the buddy list from it.
//!
//! The page is a stranger: its windows are labelled `web-...`, which matches nothing in `capabilities/default.json`, and
//! Tauri refuses every command to a page that is not Farder's own. The other way round Farder runs no script in the page and
//! reads nothing from it but two things any browser shows: the address and the window title. A saved person is the address
//! of their conversation plus a name.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Url};

#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
const LABEL: &str = "web-discord";
const SETTINGS_KEY: &str = "web_chats";
/// Tells Farder's own windows that the list, or the unread number, changed.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
const CHANGED: &str = "web-chats:changed";
const MAX_PEOPLE: usize = 100;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WebPerson {
    /// Discord's number for the conversation. Text, because it does not fit a JavaScript number.
    pub id: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct WebChats {
    /// Show Discord in the buddy list. Off until the person turns it on.
    pub enabled: bool,
    pub people: Vec<WebPerson>,
    /// Unread, as the page's title counts it; 0 while no Discord window is open. Never saved.
    #[serde(skip_deserializing)]
    pub unread: u32,
}

static UNREAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Reading, changing and saving the list is one step: two windows may add somebody at once.
static SAVING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn load() -> WebChats {
    let mut c: WebChats = crate::commands::settings_get(SETTINGS_KEY).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    c.people.retain(|p| is_id(&p.id));
    c.unread = UNREAD.load(std::sync::atomic::Ordering::Relaxed);
    c
}

fn change(f: impl FnOnce(&mut WebChats) -> Result<(), String>) -> Result<WebChats, String> {
    let _one = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    let mut c = load();
    f(&mut c)?;
    let mut v = serde_json::to_value(&c).map_err(|e| e.to_string())?;
    if let Some(o) = v.as_object_mut() { o.remove("unread"); }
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
    Ok(c)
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
pub fn remove_web_person(app: AppHandle, id: String) -> Result<WebChats, String> {
    let c = change(|c| { c.people.retain(|p| p.id != id); Ok(()) })?;
    told(&app);
    Ok(c)
}

fn told(app: &AppHandle) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    window::told(app);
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
        let person = match id {
            None => None,
            Some(id) => Some(c.people.into_iter().find(|p| p.id == id).ok_or("That person is not in the list any more.")?),
        };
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

    const SAVE: &str = "web-save";
    const RELOAD: &str = "web-reload";

    /// The "Add to buddy list" item of each Discord window, so every one can be redrawn when the list changes.
    static ITEMS: std::sync::Mutex<Vec<(String, MenuItem<Wry>)>> = std::sync::Mutex::new(Vec::new());

    fn ours(label: &str) -> bool { label == LABEL || label.starts_with("web-discord-") }

    pub fn told(app: &AppHandle) {
        let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
        let app = app.clone();
        // Not from inside a window's own event: asking a window for its address waits for the main thread.
        tauri::async_runtime::spawn(async move {
            for (label, w) in app.webview_windows() { if ours(&label) { redraw(&w); } }
        });
    }

    /// The conversation on screen, and the name its title gives.
    fn shown(w: &WebviewWindow) -> Option<(String, String)> {
        let id = conversation(&w.url().ok()?, &home())?;
        let name = read_title(&w.title().unwrap_or_default()).1;
        Some((id, if name.is_empty() { "Discord chat".into() } else { name }))
    }

    fn redraw(w: &WebviewWindow) {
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

    fn save_or_remove(w: &WebviewWindow) {
        let Some((id, name)) = shown(w) else { return };
        let done = change(|c| {
            let before = c.people.len();
            c.people.retain(|p| p.id != id);
            if c.people.len() == before {
                if before >= MAX_PEOPLE { return Err(format!("The buddy list holds at most {MAX_PEOPLE} people from Discord.")); }
                c.people.push(WebPerson { id, name });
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
        let label = person.as_ref().map_or(LABEL.to_string(), |p| format!("{LABEL}-{}", p.id));
        if let Some(w) = app.get_webview_window(&label) {
            let _ = w.unminimize();
            let _ = w.show();
            return crate::test_window::focus(&w);
        }
        let home = home();
        let path = person.as_ref().map_or("channels/@me".to_string(), |p| format!("channels/@me/{}", p.id));
        let url = home.join(&path).map_err(|e| e.to_string())?;
        let item = MenuItemBuilder::with_id(SAVE, "Add to buddy list (open a direct message first)").enabled(false).build(app).map_err(|e| e.to_string())?;
        let reload = MenuItemBuilder::with_id(RELOAD, "Reload").build(app).map_err(|e| e.to_string())?;
        let menu = MenuBuilder::new(app).items(&[&item, &reload]).build().map_err(|e| e.to_string())?;
        {
            let mut items = ITEMS.lock().unwrap_or_else(|e| e.into_inner());
            items.retain(|(l, _)| *l != label);
            items.push((label.clone(), item));
        }
        let (h1, a1, a2) = (home.clone(), app.clone(), app.clone());
        let size = if person.is_some() { (820.0, 640.0) } else { (1100.0, 760.0) };
        let win = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url))
            .title(person.as_ref().map_or("Discord".into(), |p| format!("{} (Discord)", p.name)))
            .inner_size(size.0, size.1)
            .min_inner_size(420.0, 360.0)
            // Its own cookies and storage, one login per Farder account, away from Farder's own pages.
            .data_directory(crate::commands::farder_data_dir().join("web-discord"))
            .menu(menu)
            .visible(!crate::test_window::on())
            .focused(!crate::test_window::on())
            .on_navigation(move |u| { let ok = allowed(u, &h1); if !ok { outside(&a1, u); } ok })
            .on_new_window(move |u, _| {
                // The page opens no windows of its own: links meant for a new one go to the normal browser.
                outside(&a2, &u);
                NewWindowResponse::Deny
            })
            .on_document_title_changed(|w, title| {
                let _ = w.set_title(&title);
                if UNREAD.swap(read_title(&title).0, Ordering::Relaxed) != read_title(&title).0 {
                    let _ = w.app_handle().emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
                }
                tauri::async_runtime::spawn(async move { redraw(&w) });
            })
            .build()
            .map_err(|e| e.to_string())?;
        win.on_menu_event({
            let w = win.clone();
            move |_, e| {
                let (w, id) = (w.clone(), e.id().0.clone());
                tauri::async_runtime::spawn(async move {
                    match id.as_str() { SAVE => save_or_remove(&w), RELOAD => { let _ = w.reload(); } _ => {} }
                });
            }
        });
        win.on_window_event({
            let (app, label) = (app.clone(), label.clone());
            move |e| if let WindowEvent::Destroyed = e {
                ITEMS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(l, _)| *l != label);
                // With the last window gone nobody counts the unread messages any more: show none, not an old number.
                if !app.webview_windows().keys().any(|l| ours(l) && *l != label) && UNREAD.swap(0, Ordering::Relaxed) != 0 {
                    let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ());
                }
            }
        });
        if crate::test_window::on() { win.show().map_err(|e| e.to_string())?; }
        Ok(())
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
    fn a_saved_list_from_a_changed_file_is_checked() {
        assert!(is_id("1") && !is_id("") && !is_id("../x") && !is_id("１２"));
        let c: WebChats = serde_json::from_str(r#"{"enabled":true,"unread":7}"#).unwrap();
        assert_eq!((c.enabled, c.people.len(), c.unread), (true, 0, 0), "an unread number in the file is ignored");
    }
}

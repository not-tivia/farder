//! Several accounts on one computer, one at a time.
//!
//! Every account has its own data folder: the first one is the data folder itself (so nothing moves for people who
//! have one account), the others are `accounts/<id>/` inside it. `active-account` names the one to open.
//!
//! Switching starts Farder again. The key, connections, encrypted channels and loaded messages of one account live
//! all over the process; ending it is the only way to be sure that nothing of one account is left when the next one
//! opens. The new copy asks for that account's PIN, as every start does.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use tauri::{AppHandle, Manager};

const ACTIVE_FILE: &str = "active-account";
/// Set for the copy that takes over: it waits until the old one is gone.
const TAKEOVER: &str = "FARDER_TAKEOVER";
const WEBVIEW_DATA: &str = "WEBVIEW2_USER_DATA_FOLDER";

/// Does this copy hold the "one Farder per person" lock? Not a copy with its own FARDER_DATA, except the one the
/// self-test starts with FARDER_ONE_COPY to see an account switch hand the lock over.
#[cfg(any(windows, target_os = "linux"))]
pub fn one_copy_only() -> bool {
    std::env::var_os("FARDER_DATA").is_none() || std::env::var_os("FARDER_ONE_COPY").is_some()
}

/// The account this process opened, fixed at the start. "" = the first account.
static SELECTED: OnceLock<String> = OnceLock::new();
/// `WEBVIEW2_USER_DATA_FOLDER` as it was before `begin` changed it, for the copy that takes over.
static WEBVIEW_WAS: OnceLock<Option<std::ffi::OsString>> = OnceLock::new();

/// What a new account starts with instead of the defaults: choices about this COMPUTER, not about the person.
/// `update_mode` matters most: somebody who turned update requests off must not get them back with a new account.
const COMPUTER_SETTINGS: &[&str] = &[
    "update_mode", "close_to_tray", "start_minimized", "tray_hint_shown", "notification_popup_style", "theme",
    "audio_master_volume", "audio_max_db", "input_device", "output_device", "translation_enabled",
    "translation_default_target", "translation_seen_first_run", "translation_names",
    "video_encoder",
    "presence_games",
];

/// The folder of an account inside `base`. `None` for a name this app did not make (it becomes a path).
fn dir_of(base: &Path, id: &str) -> Option<PathBuf> {
    if id.is_empty() { return Some(base.to_path_buf()); }
    (id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())).then(|| base.join("accounts").join(id))
}

/// Which account the file asks for; the first one if it is missing, damaged, or names a folder that is gone.
fn read_active(base: &Path) -> String {
    let id = std::fs::read_to_string(base.join(ACTIVE_FILE)).unwrap_or_default().trim().to_string();
    match dir_of(base, &id) {
        Some(d) if d.is_dir() => id,
        _ => String::new(),
    }
}

fn write_active(base: &Path, id: &str) -> Result<(), String> {
    let tmp = base.join("active-account.tmp");
    std::fs::write(&tmp, id).and_then(|_| std::fs::rename(&tmp, base.join(ACTIVE_FILE))).map_err(|e| format!("could not save which account to open: {e}"))
}

fn has_key(dir: &Path) -> bool {
    dir.join("identity.key").is_file()
}

/// All accounts in `base`, the first one first, then by name.
fn ids(base: &Path) -> Vec<String> {
    let mut more: Vec<String> = std::fs::read_dir(base.join("accounts")).into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|id| !id.is_empty() && dir_of(base, id).is_some())
        .collect();
    more.sort();
    more.insert(0, String::new());
    more
}

/// A server hosted here got a new id (hex): every account's list, settings and pictures that name the old one follow.
/// Best effort: what cannot be written keeps the old link, which then has to be joined again.
pub(crate) fn server_id_changed(base: &Path, old: &str, new: &str) {
    for dir in ids(base).iter().filter_map(|id| dir_of(base, id)) {
        for file in ["servers.json", "settings.json", "notifications.json", "pushed_profiles.json"].map(|f| dir.join(f)) {
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            if !text.contains(old) { continue; }
            let tmp = file.with_extension("json.tmp");
            if let Err(e) = std::fs::write(&tmp, text.replace(old, new)).and_then(|_| std::fs::rename(&tmp, &file)) {
                eprintln!("[restart] could not move the settings in {} along: {e}", file.display());
            }
        }
        for picture in ["server_avatars", "profile_overrides"].iter().filter_map(|d| std::fs::read_dir(dir.join(d)).ok()).flatten().flatten() {
            let name = picture.file_name().to_string_lossy().into_owned();
            if name.contains(old) { let _ = std::fs::rename(picture.path(), picture.path().with_file_name(name.replace(old, new))); }
        }
    }
}

fn name_in(dir: &Path) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("profile.json")).ok()?).ok()?;
    v["display_name"].as_str().filter(|s| !s.trim().is_empty()).map(str::to_string)
}

/// The account a new person gets: one that was begun and never finished, or a new folder.
fn new_id(base: &Path, settings: serde_json::Value) -> Result<String, String> {
    if let Some(id) = ids(base).into_iter().find(|id| !has_key(&dir_of(base, id).unwrap())) { return Ok(id); }
    let id = hex::encode(rand::random::<[u8; 8]>());
    let dir = dir_of(base, &id).unwrap();
    std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join("settings.json"), settings.to_string())).map_err(|e| format!("could not make a folder for the account: {e}"))?;
    Ok(id)
}

/// First thing in `run`, before anything reads a file or opens a window.
pub fn begin() {
    if let Some(old) = std::env::var_os(TAKEOVER) {
        std::env::remove_var(TAKEOVER);
        // The old copy holds the other end of our stdin, and never writes to it: it closes when that process is gone.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(Duration::from_secs(20));
        #[cfg(windows)]
        if let Some(pid) = old.to_str().and_then(|s| s.parse().ok()) { wait_for_browser_of(pid); }
        #[cfg(not(windows))]
        let _ = old;
    }
    let _ = WEBVIEW_WAS.set(std::env::var_os(WEBVIEW_DATA));
    let base = crate::commands::shared_data_dir();
    let id = read_active(&base);
    // The page's own storage (last channel, dismissed notices) belongs to the account too.
    if !id.is_empty() {
        if let Some(d) = dir_of(&base, &id) { std::env::set_var(WEBVIEW_DATA, d.join("webview")); }
    }
    let _ = SELECTED.set(id);
}

/// The browser (WebView2) of a copy that ended takes up to a second to end too. Until then it holds its folder, and a
/// new one started on the same folder ("log out" opens the same account again) can come up without a window.
#[cfg(windows)]
fn wait_for_browser_of(pid: u32) {
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while browser_of(pid) && std::time::Instant::now() < end { std::thread::sleep(Duration::from_millis(50)); }
}

#[cfg(windows)]
fn browser_of(pid: u32) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    unsafe {
        let Ok(all) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut p = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        let mut more = Process32FirstW(all, &mut p).is_ok();
        while more && !found {
            let n = p.szExeFile.iter().position(|c| *c == 0).unwrap_or(p.szExeFile.len());
            found = p.th32ParentProcessID == pid && String::from_utf16_lossy(&p.szExeFile[..n]).eq_ignore_ascii_case("msedgewebview2.exe");
            more = Process32NextW(all, &mut p).is_ok();
        }
        let _ = CloseHandle(all);
        found
    }
}

/// Where Farder's pages keep what they remember (last channel, dismissed notices), if not in the usual place. On Windows
/// `WEBVIEW2_USER_DATA_FOLDER` says it for all windows; on Linux each window has to be told.
#[cfg(target_os = "linux")]
fn page_folder() -> Option<PathBuf> {
    let id = SELECTED.get().map(String::as_str).unwrap_or_default();
    if id.is_empty() && std::env::var_os("FARDER_DATA").is_none() { return None; }
    Some(current_dir(crate::commands::shared_data_dir()).join("webview"))
}

/// A window of Farder's own, made here: it remembers in the open account's folder.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn apart<'a, R: tauri::Runtime, M: Manager<R>>(w: tauri::WebviewWindowBuilder<'a, R, M>) -> tauri::WebviewWindowBuilder<'a, R, M> {
    #[cfg(target_os = "linux")]
    if let Some(d) = page_folder() { return w.data_directory(d); }
    w
}

/// The same for the main window. Tauri makes it from its own settings, which take only folders inside a fixed one: so it is made
/// in `make_main` instead.
pub fn main_apart(#[allow(unused_mut)] mut context: tauri::Context) -> tauri::Context {
    #[cfg(target_os = "linux")]
    if page_folder().is_some() { for w in &mut context.config_mut().app.windows { w.create = false; } }
    context
}

#[cfg(target_os = "linux")]
pub fn make_main(app: &tauri::App) -> tauri::Result<()> {
    if page_folder().is_none() { return Ok(()); }
    for w in app.config().app.windows.clone() { apart(tauri::WebviewWindowBuilder::from_config(app, &w)?).build()?; }
    Ok(())
}

/// The open account's folder. `base` when `begin` never ran (unit tests).
pub fn current_dir(base: PathBuf) -> PathBuf {
    match SELECTED.get() {
        Some(id) => dir_of(&base, id).unwrap_or(base),
        None => base,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AccountEntry {
    /// "" = the first account.
    pub id: String,
    /// `None` until the account has a name.
    pub name: Option<String>,
    pub current: bool,
}

#[derive(Debug, Serialize)]
pub struct Accounts {
    pub accounts: Vec<AccountEntry>,
    /// The open account hosts servers on this computer; they stop while another account is open.
    pub hosting: bool,
}

fn entries(base: &Path, current: &str) -> Vec<AccountEntry> {
    ids(base).into_iter()
        .filter_map(|id| {
            let dir = dir_of(base, &id)?;
            has_key(&dir).then(|| AccountEntry { name: name_in(&dir), current: id == current, id })
        })
        .collect()
}

#[tauri::command]
pub fn list_accounts() -> Accounts {
    let base = crate::commands::shared_data_dir();
    let current = SELECTED.get().map(String::as_str).unwrap_or("");
    Accounts { accounts: entries(&base, current), hosting: crate::commands::hosts_servers_here() }
}

/// Close Farder and open it again at the PIN screen of `id` (the open account's own id = log out), or with
/// `id: null` at "Set a PIN" for a new account.
#[tauri::command]
pub fn switch_account(app: AppHandle, id: Option<String>) -> Result<(), String> {
    let base = crate::commands::shared_data_dir();
    let before = SELECTED.get().cloned().unwrap_or_default();
    let next = match id {
        Some(id) => {
            let known = dir_of(&base, &id).is_some_and(|d| has_key(&d));
            if !known { return Err("that account is not on this computer any more".into()); }
            id
        }
        None => {
            let keep: serde_json::Map<_, _> = COMPUTER_SETTINGS.iter().filter_map(|k| Some((k.to_string(), crate::commands::settings_get(k)?))).collect();
            new_id(&base, keep.into())?
        }
    };
    write_active(&base, &next)?;
    if let Err(e) = take_over(&app) {
        let _ = write_active(&base, &before);
        return Err(e);
    }
    Ok(())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn take_over(_app: &AppHandle) -> Result<(), String> {
    Err("switching accounts is not possible on this device yet".into())
}

/// Start the next copy and end this one. Not `app.restart()`: that repeats our arguments (a `farder://` link would
/// be opened again, as the other account) and our environment.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn take_over(app: &AppHandle) -> Result<(), String> {
    #[cfg(not(target_os = "linux"))]
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // An AppImage is unpacked for as long as this copy runs: the next one has to come from the file itself.
    #[cfg(target_os = "linux")]
    let exe = crate::autostart::program()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.stdin(std::process::Stdio::piped()).env(TAKEOVER, std::process::id().to_string());
    match WEBVIEW_WAS.get().cloned().flatten() {
        Some(v) => cmd.env(WEBVIEW_DATA, v),
        None => cmd.env_remove(WEBVIEW_DATA),
    };
    // Else the next copy would find this one, hand over to it and end. (Only registered when `one_copy_only`.)
    #[cfg(target_os = "linux")]
    crate::linux::let_go();
    #[cfg(any(windows, target_os = "linux"))]
    if one_copy_only() { tauri_plugin_single_instance::destroy(app); }
    let child = cmd.spawn().map_err(|e| format!("could not open Farder again: {e}"))?;
    std::mem::forget(child); // its stdin must stay open until this process ends
    if let Some(procs) = app.try_state::<crate::server_manager::ServerProcesses>() { procs.stop_all(); }
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(base: &Path, id: &str, name: Option<&str>) {
        let d = dir_of(base, id).unwrap();
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("identity.key"), b"x").unwrap();
        if let Some(n) = name { std::fs::write(d.join("profile.json"), serde_json::json!({ "display_name": n }).to_string()).unwrap(); }
    }

    #[test]
    fn somebody_with_one_account_notices_nothing() {
        let t = tempfile::tempdir().unwrap();
        account(t.path(), "", Some("Ann"));
        assert_eq!(read_active(t.path()), "");
        assert_eq!(dir_of(t.path(), "").unwrap(), t.path());
        assert_eq!(entries(t.path(), ""), [AccountEntry { id: "".into(), name: Some("Ann".into()), current: true }]);
    }

    #[test]
    fn a_name_that_is_not_ours_never_becomes_a_path() {
        let t = tempfile::tempdir().unwrap();
        for bad in ["..", "../../x", "C:\\x", "0123456789abcdeF", "0123", "0123456789abcde/"] {
            assert!(dir_of(t.path(), bad).is_none(), "{bad}");
            std::fs::write(t.path().join(ACTIVE_FILE), bad).unwrap();
            assert_eq!(read_active(t.path()), "", "{bad}");
        }
    }

    #[test]
    fn the_chosen_account_opens_and_a_missing_one_falls_back_to_the_first() {
        let t = tempfile::tempdir().unwrap();
        account(t.path(), "", None);
        write_active(t.path(), "00000000000000aa").unwrap();
        assert_eq!(read_active(t.path()), "", "its folder is gone");
        account(t.path(), "00000000000000aa", Some("Work"));
        assert_eq!(read_active(t.path()), "00000000000000aa");
        let e = entries(t.path(), "00000000000000aa");
        assert_eq!((e.len(), e[0].current, e[1].current, e[1].name.as_deref()), (2, false, true, Some("Work")));
    }

    #[test]
    fn a_new_account_keeps_the_computers_choices_and_an_unfinished_one_is_used_again() {
        let t = tempfile::tempdir().unwrap();
        account(t.path(), "", None);
        let id = new_id(t.path(), serde_json::json!({ "update_mode": "off" })).unwrap();
        let dir = dir_of(t.path(), &id).unwrap();
        assert!(std::fs::read_to_string(dir.join("settings.json")).unwrap().contains("off"));
        assert_eq!(entries(t.path(), "").len(), 1, "not an account until it has a key");
        assert_eq!(new_id(t.path(), serde_json::json!({})).unwrap(), id);
        account(t.path(), &id, None);
        assert_ne!(new_id(t.path(), serde_json::json!({})).unwrap(), id, "never somebody's account");
    }

    #[test]
    fn a_new_server_id_moves_what_every_account_filed_under_the_old_one() {
        let base = std::env::temp_dir().join(format!("farder-new-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (old, new, other) = ("a1".repeat(32), "b2".repeat(32), "c3".repeat(32));
        let second = base.join("accounts/0123456789abcdef");
        for d in [&base, &second] {
            std::fs::create_dir_all(d.join("server_avatars")).unwrap();
            std::fs::write(d.join("servers.json"), format!(r#"[{{"id":"farder://relayd/{old}/"}},{{"id":"farder://relayd/{other}/"}}]"#)).unwrap();
            std::fs::write(d.join("server_avatars").join(format!("farder___relayd_{old}_.png")), b"x").unwrap();
        }
        server_id_changed(&base, &old, &new);
        for d in [&base, &second] {
            let list = std::fs::read_to_string(d.join("servers.json")).unwrap();
            assert!(list.contains(&new) && list.contains(&other) && !list.contains(&old), "{list}");
            assert!(d.join("server_avatars").join(format!("farder___relayd_{new}_.png")).exists());
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
}

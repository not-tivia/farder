//! New versions of Farder: finding them, and installing them only when it is all right to.
//!
//! Two lists live next to each other on farder.xyz (never GitHub, which would see every person's address):
//!  - `latest.json`, the PUSHED release. The app looks at it by itself, as the person's setting allows.
//!  - `optional.json`, a release that is NOT pushed. Only "Check now" in Settings looks at it, and only the
//!    person's own click installs it, whatever the setting is.
//!
//! What is trusted: the installer, and the version it was made for, are signed with a key that never leaves the
//! owner's computer (`requireSignedVersion` in tauri.conf.json). The two lists are NOT signed, so nothing in them
//! may make the app do more by itself: a list can at worst offer a genuine, newer Farder.
//!
//! Nothing here restarts the app by itself. "Automatic" downloads and checks in the background and installs when
//! the person quits, or when they click "Restart now".

use serde::Serialize;
use std::sync::Mutex;
use tauri::{AppHandle, Manager};

/// Told to every window when anything below changes.
pub const EVENT: &str = "update:status";
const SETTING: &str = "update_mode";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Download in the background; install at quit.
    Auto,
    /// Say there is one; download nothing until asked.
    Ask,
    /// Never look. No request leaves the computer until "Check now".
    Off,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "auto" => Some(Mode::Auto),
            "ask" => Some(Mode::Ask),
            "off" => Some(Mode::Off),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Pushed,
    Optional,
}

/// Which lists to look at. `asked` = the person clicked "Check now". Pure so it can be tested.
pub fn channels(mode: Mode, asked: bool) -> &'static [Channel] {
    match (asked, mode) {
        (true, _) => &[Channel::Pushed, Channel::Optional],
        (false, Mode::Off) => &[],
        (false, _) => &[Channel::Pushed],
    }
}

/// Whether a found release may be downloaded without a click.
pub fn may_download(mode: Mode, channel: Channel) -> bool {
    mode == Mode::Auto && channel == Channel::Pushed
}

/// Whether a downloaded release may be installed as the person quits, without a click.
pub fn may_install_at_quit(mode: Mode, channel: Channel) -> bool {
    may_download(mode, channel)
}

/// Where the optional list is: beside the pushed one.
pub fn optional_url(latest: &str) -> Option<String> {
    latest.strip_suffix("latest.json").map(|base| format!("{base}optional.json"))
}

/// Why this copy cannot update itself. Only an INSTALLED copy can: a development or test copy must never contact
/// the update site or run an installer.
fn unavailable_reason() -> Option<&'static str> {
    let installed = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("uninstall.exe").is_file())).unwrap_or(false);
    unavailable_for(cfg!(windows), cfg!(debug_assertions), installed)
}

fn unavailable_for(windows: bool, development: bool, installed: bool) -> Option<&'static str> {
    if !windows {
        Some("Farder can update itself only on Windows for now. On this computer, get the newest version from farder.xyz.")
    } else if development || !installed {
        Some("This copy of Farder was not installed with the installer, so it cannot update itself.")
    } else {
        None
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Offer {
    pub version: String,
    pub notes: String,
    /// Not pushed: shown only in Settings, installed only by a click.
    pub optional: bool,
    /// Downloaded and checked; a restart finishes it.
    pub ready: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateStatus {
    pub current: String,
    pub mode: Mode,
    /// Why this copy cannot update itself, if it cannot.
    pub unavailable: Option<String>,
    pub offers: Vec<Offer>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct Found {
    channel: Channel,
    update: tauri_plugin_updater::Update,
    bytes: Option<Vec<u8>>,
}

#[derive(Default)]
pub struct Updates {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    found: Mutex<Vec<Found>>,
    /// One check or download at a time.
    busy: tokio::sync::Mutex<()>,
}

fn mode() -> Mode {
    crate::commands::settings_get(SETTING).and_then(|v| v.as_str().and_then(Mode::parse)).unwrap_or(Mode::Auto)
}

fn status(app: &AppHandle) -> UpdateStatus {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let offers = app.state::<Updates>().found.lock().unwrap().iter().map(|f| Offer {
        version: f.update.version.clone(),
        notes: f.update.body.clone().unwrap_or_default(),
        optional: f.channel == Channel::Optional,
        ready: f.bytes.is_some(),
    }).collect();
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let offers = vec![];
    UpdateStatus {
        current: app.package_info().version.to_string(),
        mode: mode(),
        unavailable: unavailable_reason().map(str::to_string),
        offers,
    }
}

fn tell(app: &AppHandle) {
    let _ = tauri::Emitter::emit(app, EVENT, status(app));
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod desktop {
    use super::*;
    use std::time::Duration;
    use tauri_plugin_updater::UpdaterExt;

    /// Ask one list. `None` = nothing newer there.
    async fn look(app: &AppHandle, channel: Channel) -> Result<Option<Found>, String> {
        let latest = app.config().plugins.0.get("updater").and_then(|u| u["endpoints"][0].as_str()).ok_or("this copy has no update address")?.to_string();
        let url = match channel {
            Channel::Pushed => latest,
            Channel::Optional => optional_url(&latest).ok_or("this copy has no optional update address")?,
        };
        let stopper = app.clone();
        let updater = app
            .updater_builder()
            .endpoints(vec![url.parse().map_err(|e| format!("{e}"))?])
            .map_err(|e| e.to_string())?
            .timeout(Duration::from_secs(20))
            // The installer ends this process at once, without the normal exit: stop hosted servers first, or
            // their program file stays locked and cannot be replaced.
            .on_before_exit(move || {
                if let Some(procs) = stopper.try_state::<crate::server_manager::ServerProcesses>() {
                    procs.stop_all();
                }
            })
            .build()
            .map_err(|e| e.to_string())?;
        match updater.check().await {
            Ok(Some(mut update)) => {
                update.timeout = Some(Duration::from_secs(30 * 60)); // the download, not the check
                Ok(Some(Found { channel, update, bytes: None }))
            }
            Ok(None) => Ok(None),
            // There is usually no optional release at all.
            Err(tauri_plugin_updater::Error::ReleaseNotFound) if channel == Channel::Optional => Ok(None),
            Err(e) => Err(format!("could not reach the update site: {e}")),
        }
    }

    pub async fn check(app: &AppHandle, asked: bool) -> Result<(), String> {
        let updates = app.state::<Updates>();
        let _one = updates.busy.lock().await;
        // One list that cannot be read must not hide what the other one offers.
        let (mut failed, mut any) = (None, false);
        for &channel in channels(mode(), asked) {
            let new = match look(app, channel).await {
                Ok(n) => n,
                Err(e) => { failed.get_or_insert(e); continue; } // what was found before stays
            };
            any |= new.is_some();
            let mut found = updates.found.lock().unwrap();
            let same = |f: &Found| f.channel == channel && new.as_ref().is_some_and(|n| n.update.version == f.update.version && n.update.signature == f.update.signature);
            if found.iter().any(same) { continue; } // keep what is already downloaded
            found.retain(|f| f.channel != channel);
            found.extend(new);
        }
        tell(app);
        let next = updates.found.lock().unwrap().iter().find(|f| may_download(mode(), f.channel) && f.bytes.is_none()).map(|f| f.update.clone());
        if let Some(update) = next { fetch(app, &update).await?; }
        match failed {
            Some(e) if !any => Err(e),
            _ => Ok(()),
        }
    }

    /// Download and check the signature; nothing is installed. The caller holds `busy`.
    async fn fetch(app: &AppHandle, update: &tauri_plugin_updater::Update) -> Result<(), String> {
        let bytes = update.download(|_, _| {}, || {}).await.map_err(|e| format!("the download was refused or failed: {e}"))?;
        if let Some(f) = app.state::<Updates>().found.lock().unwrap().iter_mut().find(|f| f.update.version == update.version && f.update.signature == update.signature) {
            f.bytes = Some(bytes);
        }
        tell(app);
        Ok(())
    }

    fn take(app: &AppHandle, pick: impl Fn(&Found) -> bool) -> Option<(tauri_plugin_updater::Update, Option<Vec<u8>>)> {
        app.state::<Updates>().found.lock().unwrap().iter().find(|f| pick(f)).map(|f| (f.update.clone(), f.bytes.clone()))
    }

    /// The person's click: download if needed, then install and come back. Does not return when it works.
    pub async fn install(app: &AppHandle, version: &str) -> Result<(), String> {
        let updates = app.state::<Updates>();
        let _one = updates.busy.lock().await;
        let (update, bytes) = take(app, |f| f.update.version == version).ok_or("that version is no longer on offer; check again")?;
        if bytes.is_none() { fetch(app, &update).await?; }
        let (update, bytes) = take(app, |f| f.update.version == version).ok_or("that version is no longer on offer; check again")?;
        update.install(bytes.ok_or("the download is missing; check again")?).map_err(|e| format!("could not start the installer: {e}"))
    }

    /// At quit: put in what "automatic" already downloaded, without starting Farder again. Returns (and the app
    /// just quits) when there is nothing to do or the installer could not start.
    pub fn install_at_quit(app: &AppHandle) {
        let mode = mode();
        if let Some((update, Some(bytes))) = take(app, |f| f.bytes.is_some() && may_install_at_quit(mode, f.channel)) {
            if let Err(e) = update.restart_after_install(false).install(bytes) {
                eprintln!("[update] could not start the installer at quit: {e}");
            }
        }
    }

    /// Look a minute after the start and every six hours, as the setting allows.
    pub fn start(app: &AppHandle) {
        if unavailable_reason().is_some() { return; }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(if crate::test_window::on() { 3 } else { 60 })).await;
            loop {
                if let Err(e) = check(&app, false).await { eprintln!("[update] {e}"); }
                tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
            }
        });
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use desktop::{install_at_quit, start};

#[tauri::command]
pub fn get_update_status(app: AppHandle) -> UpdateStatus {
    status(&app)
}

/// `auto`, `ask` or `off`. Never installs anything itself.
#[tauri::command]
pub fn set_update_mode(app: AppHandle, mode: String) -> Result<UpdateStatus, String> {
    Mode::parse(&mode).ok_or("unknown update setting")?;
    crate::commands::settings_set(SETTING, serde_json::json!(mode))?;
    tell(&app);
    Ok(status(&app))
}

/// "Check now": looks at both lists, whatever the setting.
#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Result<UpdateStatus, String> {
    if let Some(why) = unavailable_reason() { return Err(why.to_string()); }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    desktop::check(&app, true).await?;
    Ok(status(&app))
}

/// Install the version the person clicked. Farder closes, and opens again by itself.
#[tauri::command]
pub async fn install_update(app: AppHandle, version: String) -> Result<(), String> {
    if let Some(why) = unavailable_reason() { return Err(why.to_string()); }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    desktop::install(&app, &version).await?;
    let _ = (app, version);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_makes_no_request_and_only_a_click_looks_at_optional_releases() {
        assert!(channels(Mode::Off, false).is_empty());
        assert_eq!(channels(Mode::Auto, false), [Channel::Pushed]);
        assert_eq!(channels(Mode::Ask, false), [Channel::Pushed]);
        for m in [Mode::Auto, Mode::Ask, Mode::Off] {
            assert_eq!(channels(m, true), [Channel::Pushed, Channel::Optional]);
        }
    }

    #[test]
    fn only_automatic_and_pushed_goes_without_a_click() {
        for m in [Mode::Auto, Mode::Ask, Mode::Off] {
            for c in [Channel::Pushed, Channel::Optional] {
                let alone = m == Mode::Auto && c == Channel::Pushed;
                assert_eq!(may_download(m, c), alone);
                assert_eq!(may_install_at_quit(m, c), alone);
            }
        }
    }

    #[test]
    fn a_copy_that_was_not_installed_never_updates() {
        assert!(unavailable_for(true, true, true).is_some(), "development build");
        assert!(unavailable_for(true, false, false).is_some(), "a loose release build");
        assert!(unavailable_for(false, false, true).is_some(), "not Windows");
        assert!(unavailable_for(true, false, true).is_none());
        assert!(unavailable_reason().is_some(), "this test is not an installed copy");
    }

    /// The committed settings, not a copy of them: https, a signed version, and no "dangerous" switch.
    #[test]
    fn the_real_update_settings_are_safe() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let u = &conf["plugins"]["updater"];
        assert_eq!(u["requireSignedVersion"], true);
        assert!(u["pubkey"].as_str().unwrap().len() > 80);
        let url = u["endpoints"][0].as_str().unwrap();
        assert!(url.starts_with("https://farder.xyz/") && !url.contains("{{"), "nothing about the person in the address");
        assert_eq!(optional_url(url).unwrap(), "https://farder.xyz/updates/optional.json");
        assert!(!u.to_string().to_lowercase().contains("dangerous") && u.get("allowDowngrades").is_none());
    }
}

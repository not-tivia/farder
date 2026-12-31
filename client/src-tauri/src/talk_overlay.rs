//! Who is talking, on top of a game (docs/modules/talk-overlay.md).
//!
//! A small see-through window that clicks go through and that never takes the keyboard. It is there only during a call:
//! `run` makes it when a call begins and destroys it afterwards, so it costs nothing the rest of the time. Its page
//! (`TalkOverlay.tsx`) says how much it has to show; when and where that is on the screen is decided here.

use crate::popup_place::Place;
use serde::{Deserialize, Serialize};

const KEY: &str = "talk_overlay";
pub const LABEL: &str = "talk";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum When {
    Off,
    /// While a game or video fills a screen.
    #[default]
    Game,
    /// During every call.
    Always,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
struct Saved {
    when: When,
    place: Option<Place>,
}

fn load() -> Saved {
    crate::commands::settings_get(KEY).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

fn save(s: &Saved) -> Result<(), String> {
    crate::commands::settings_set(KEY, serde_json::to_value(s).map_err(|e| e.to_string())?)
}

const SPOTS: [&str; 6] = ["top-left", "top-middle", "top-right", "bottom-left", "bottom-middle", "bottom-right"];

impl Saved {
    fn place(&self) -> Place {
        self.place.clone().or_else(|| Place::from_spot(SPOTS[0])).expect("a spot from the list")
    }
    fn spot(&self) -> &'static str {
        let p = self.place();
        SPOTS.into_iter().find(|s| Place::from_spot(s).as_ref() == Some(&p)).unwrap_or("dragged")
    }
    /// The names are narrower than the window: they keep to the side of the screen the window is on.
    fn side(&self) -> &'static str {
        match self.place().x { x if x < 0.35 => "left", x if x > 0.65 => "right", _ => "middle" }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct View {
    when: When,
    spot: &'static str,
    side: &'static str,
    /// The sample is being dragged into place.
    choosing: bool,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod desktop {
    use super::*;
    use crate::{notify_popup, popup_place::desktop as screens};
    use std::sync::{atomic::{AtomicBool, Ordering::Relaxed}, Arc, Mutex};
    use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

    const WIDTH: f64 = 260.0;
    const MAX_HEIGHT: f64 = 420.0;
    pub static CHOOSING: AtomicBool = AtomicBool::new(false);
    /// Rows and height of what the page has to show.
    static CONTENT: Mutex<(u32, f64)> = Mutex::new((0, 0.0));
    static POKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

    /// Something about it was changed: look again now.
    pub fn changed(app: &AppHandle) {
        let _ = app.emit("talk:changed", ());
        POKE.notify_one();
    }

    /// What the page showed is not what comes next: stay hidden until it says how big that is.
    fn empty() { *CONTENT.lock().unwrap_or_else(|e| e.into_inner()) = (0, 0.0); }

    pub fn content(app: &AppHandle, count: u32, height: f64) -> Result<(), String> {
        *CONTENT.lock().unwrap_or_else(|e| e.into_inner()) = (count, if height.is_finite() { height.clamp(1.0, MAX_HEIGHT) } else { 1.0 });
        match app.get_webview_window(LABEL) { Some(win) => refresh(app, &win), None => Ok(()) }
    }

    /// The only place that makes and destroys the window.
    pub async fn run(app: AppHandle, voice: Arc<crate::voice::VoiceController>) {
        let mut in_call = voice.in_call();
        loop {
            let talking = *in_call.borrow_and_update();
            let wanted = CHOOSING.load(Relaxed) || (talking && load().when != When::Off);
            let there = app.get_webview_window(LABEL);
            let r = match (wanted, there) {
                (true, Some(win)) => refresh(&app, &win),
                (true, None) => build(&app),
                (false, Some(win)) => win.destroy().map_err(|e| e.to_string()),
                (false, None) => Ok(()),
            };
            if let Err(e) = r { eprintln!("[talk] {e}"); }
            // Without a call there is nothing to look at until something changes.
            let pause = std::time::Duration::from_millis(if wanted { 700 } else { 3_600_000 });
            tokio::select! {
                r = in_call.changed() => if r.is_err() { return; },
                _ = POKE.notified() => {}
                _ = tokio::time::sleep(pause) => {}
            }
        }
    }

    fn build(app: &AppHandle) -> Result<(), String> {
        empty();
        let win = crate::accounts::apart(WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html?talk=1".into())))
            .title("Farder who is talking").inner_size(WIDTH, 40.0)
            .decorations(false).transparent(true).shadow(false).resizable(false)
            .always_on_top(true).skip_taskbar(true).focusable(false).focused(false).visible(false)
            .build().map_err(|e| e.to_string())?;
        #[cfg(windows)]
        notify_popup::hide_system_border(&win);
        // On Linux only once it shows (`show_through`).
        #[cfg(not(target_os = "linux"))]
        win.set_ignore_cursor_events(true).map_err(|e| e.to_string())?;
        #[cfg(target_os = "linux")]
        crate::linux::over_games(&win, !CHOOSING.load(Relaxed));
        Ok(())
    }

    /// The screen to show it on, or none while it has to stay away.
    fn screen(app: &AppHandle, s: &Saved, choosing: bool) -> Option<tauri::Monitor> {
        let place = s.place();
        if choosing || s.when == When::Always { return screens::monitor(app, Some(&place)).ok(); }
        let game = screens::filled(app)?;
        // Dragged somewhere: there, also when the game is on another screen. From the list: on the game's screen.
        if place.monitor.is_some() || crate::test_window::on() { screens::monitor(app, Some(&place)).ok() } else { Some(game) }
    }

    fn refresh(app: &AppHandle, win: &WebviewWindow) -> Result<(), String> {
        let e = |e: tauri::Error| e.to_string();
        let (count, height) = *CONTENT.lock().unwrap_or_else(|e| e.into_inner());
        let (s, choosing, visible) = (load(), CHOOSING.load(Relaxed), win.is_visible().unwrap_or(false));
        let Some(mon) = (count > 0).then(|| screen(app, &s, choosing)).flatten() else {
            return if visible { win.hide().map_err(e) } else { Ok(()) };
        };
        if choosing && visible { return Ok(()); } // somebody is dragging it
        let (w, h) = notify_popup::physical_size(WIDTH, height, mon.scale_factor());
        let (x, y) = s.place().corner(screens::rect(&mon), w as i32, h as i32);
        let stays = win.outer_position().is_ok_and(|p| p == PhysicalPosition::new(x, y)) && win.outer_size().is_ok_and(|z| (z.width, z.height) == (w, h));
        if !stays { notify_popup::place_window(win, x, y, WIDTH, height, mon.scale_factor())?; }
        #[cfg(target_os = "linux")]
        if visible { crate::linux::lift(win); }
        if visible { return Ok(()); }
        notify_popup::show_through(win, !choosing)
    }

    pub fn place_start(app: &AppHandle) {
        CHOOSING.store(true, Relaxed);
        empty();
        if let Some(win) = app.get_webview_window(LABEL) {
            let _ = win.hide(); // it comes back at the present place, with the sample in it
            #[cfg(target_os = "linux")]
            crate::linux::over_games(&win, false);
            focusable(&win);
        }
        changed(app);
    }

    /// Windows only shows a window moving under the mouse when it may take the focus.
    pub fn focusable(win: &WebviewWindow) {
        if !crate::test_window::on() { let _ = win.set_focusable(true); }
        let _ = win.set_ignore_cursor_events(false);
    }

    pub fn place_done(app: &AppHandle, keep: bool) -> Result<(), String> {
        let Some(win) = app.get_webview_window(LABEL) else { CHOOSING.store(false, Relaxed); return Ok(()) };
        if !CHOOSING.load(Relaxed) { return Ok(()); }
        let place = if keep { Some(screens::dropped(app, &win)) } else { None };
        CHOOSING.store(false, Relaxed);
        empty();
        let _ = win.set_focusable(false);
        #[cfg(not(target_os = "linux"))]
        let _ = win.set_ignore_cursor_events(true);
        let _ = win.hide();
        #[cfg(target_os = "linux")]
        crate::linux::over_games(&win, true);
        let r = place.map_or(Ok(()), |p| save(&Saved { place: Some(p?), ..load() }));
        changed(app);
        r
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use desktop::run;

/// When and where it appears, for the settings and for its own page.
#[tauri::command]
pub fn get_talk_overlay() -> View {
    let s = load();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let choosing = desktop::CHOOSING.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let choosing = false;
    View { when: s.when, spot: s.spot(), side: s.side(), choosing }
}

/// What is left out stays as it is.
#[tauri::command]
pub fn set_talk_overlay(app: tauri::AppHandle, when: Option<When>, spot: Option<String>) -> Result<(), String> {
    let mut s = load();
    if let Some(w) = when { s.when = w; }
    if let Some(p) = spot { s.place = Some(Place::from_spot(&p).ok_or("unknown place")?); }
    save(&s)?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    desktop::changed(&app);
    let _ = app;
    Ok(())
}

/// Its page: so many people to show, this high. Nobody hides the window.
#[tauri::command]
pub fn talk_layout(app: tauri::AppHandle, count: u32, height: f64) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    return desktop::content(&app, count, height);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    { let _ = (app, count, height); Ok(()) }
}

/// Show a sample to drag into place, also without a call.
#[tauri::command]
pub fn talk_place_start(app: tauri::AppHandle) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    desktop::place_start(&app);
    let _ = app;
}

/// Its page: the sample is up (`begin`), or the person is done with it (`keep`: stay where it is now).
#[tauri::command]
pub fn talk_place(app: tauri::AppHandle, begin: bool, keep: bool) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri::Manager;
        if !begin { return desktop::place_done(&app, keep); }
        if let Some(win) = app.get_webview_window(LABEL) { desktop::focusable(&win); }
    }
    let _ = (app, begin, keep);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_choice_it_is_at_the_top_left_and_only_in_games() {
        let s = Saved::default();
        assert_eq!((s.when, s.spot(), s.side()), (When::Game, "top-left", "left"));
        // An older or half-written setting keeps what it has.
        let s: Saved = serde_json::from_str(r#"{"when":"always"}"#).unwrap();
        assert_eq!((s.when, s.spot()), (When::Always, "top-left"));
        assert!(serde_json::from_str::<Saved>(r#"{"when":"sometimes"}"#).is_err(), "load() then falls back to the default");
    }

    #[test]
    fn the_names_keep_to_the_side_of_the_screen_they_are_on() {
        let at = |x| Saved { place: Some(Place { monitor: Some((0, 0)), x, y: 0.3, from_bottom: false }), ..Saved::default() };
        assert_eq!([0.05, 0.5, 0.95].map(|x| at(x).side()), ["left", "middle", "right"]);
        assert_eq!(at(0.05).spot(), "dragged");
        for spot in SPOTS {
            assert_eq!(Saved { place: Place::from_spot(spot), ..Saved::default() }.spot(), spot);
        }
    }
}

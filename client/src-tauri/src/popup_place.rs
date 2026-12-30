//! Where the pop-ups appear, and what they do while a game fills the screen.
//!
//! The place is chosen by dragging a sample card (`notify_place_start`) or from a list of spots (`set_popup_place`),
//! and kept as shares of a monitor, so it survives another resolution. Without a choice: the top middle of the main
//! monitor. In the lower half the pile is held at its BOTTOM edge, so it grows away from the screen's edge.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

const KEY: &str = "popup_place";
/// The sample card is being dragged: its window may be sized but not moved by us.
pub static CHOOSING: AtomicBool = AtomicBool::new(false);

/// Physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Place {
    /// The monitor's top left corner; nothing for a spot from the list, which is on the main monitor.
    pub monitor: Option<(i32, i32)>,
    /// Middle of the card, as a share of the monitor's width.
    pub x: f64,
    /// Distance from the top (or the bottom) edge, as a share of the monitor's height.
    pub y: f64,
    pub from_bottom: bool,
}

impl Place {
    pub fn from_drop(win: Rect, mon: Rect) -> Place {
        let (mw, mh) = (mon.w.max(1) as f64, mon.h.max(1) as f64);
        let from_bottom = win.y + win.h / 2 > mon.y + mon.h / 2;
        let gap = if from_bottom { mon.y + mon.h - (win.y + win.h) } else { win.y - mon.y };
        Place {
            monitor: Some((mon.x, mon.y)),
            x: ((win.x - mon.x) as f64 + win.w as f64 / 2.0) / mw,
            y: gap as f64 / mh,
            from_bottom,
        }
    }

    /// `top-left`, `top-middle`, `top-right`, `bottom-left`, ...
    pub fn from_spot(spot: &str) -> Option<Place> {
        let (edge, side) = spot.split_once('-')?;
        let from_bottom = match edge { "top" => false, "bottom" => true, _ => return None };
        let x = match side { "left" => 0.0, "middle" => 0.5, "right" => 1.0, _ => return None };
        // Above the taskbar at the bottom.
        Some(Place { monitor: None, x, y: if from_bottom { 0.05 } else { 0.01 }, from_bottom })
    }

    /// Top left corner for a window of this size; always wholly on the monitor when it fits there.
    pub fn corner(&self, mon: Rect, w: i32, h: i32) -> (i32, i32) {
        let share = |v: f64, d: f64| if v.is_finite() { v.clamp(0.0, 1.0) } else { d };
        let x = mon.x + (share(self.x, 0.5) * mon.w as f64).round() as i32 - w / 2;
        let gap = (share(self.y, 0.0) * mon.h as f64).round() as i32;
        let y = if self.from_bottom { mon.y + mon.h - gap - h } else { mon.y + gap };
        (x.min(mon.x + mon.w - w).max(mon.x), y.min(mon.y + mon.h - h).max(mon.y))
    }
}

pub fn load() -> Option<Place> {
    crate::commands::settings_get(KEY).and_then(|v| serde_json::from_value(v).ok())
}

/// What to do with a pop-up while a game (or anything else) fills the monitor it would appear on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InGame { Normal, Small, Nothing }

/// `popupInGame` in notifications.json; small unless chosen otherwise.
pub fn in_game_from(prefs: Option<&serde_json::Value>) -> InGame {
    match prefs.and_then(|v| v.get("popupInGame")).and_then(|v| v.as_str()) {
        Some("normal") => InGame::Normal,
        Some("nothing") => InGame::Nothing,
        _ => InGame::Small,
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub mod desktop {
    use super::*;
    use tauri::{AppHandle, Manager};

    pub fn rect(m: &tauri::Monitor) -> Rect {
        Rect { x: m.position().x, y: m.position().y, w: m.size().width as i32, h: m.size().height as i32 }
    }

    /// The monitor pop-ups belong on: the one they were dropped on while it is still there, otherwise the main one.
    pub fn monitor(app: &AppHandle, place: Option<&Place>) -> Result<tauri::Monitor, String> {
        if let (false, Some(at)) = (crate::test_window::on(), place.and_then(|p| p.monitor)) {
            if let Some(m) = crate::test_window::screens(app).ok().and_then(|(all, _)| all.into_iter().find(|m| (m.position().x, m.position().y) == at)) {
                return Ok(m);
            }
        }
        crate::test_window::overlay_monitor(app)
    }

    /// How the next pop-up may look, given what is on its monitor now.
    pub fn now(app: &AppHandle) -> InGame {
        let wish = in_game_from(crate::commands::notification_prefs().as_ref());
        if wish == InGame::Normal { return wish; }
        let filled = monitor(app, load().as_ref()).is_ok_and(|m| something_fills(rect(&m)));
        if filled { wish } else { InGame::Normal }
    }

    /// Does the program in front cover this whole monitor, without a title bar? True for games, full-screen or
    /// borderless, and full-screen video. Only the outline of its window is read, nothing inside the game.
    #[cfg(windows)]
    fn something_fills(mon: Rect) -> bool {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, GWL_STYLE, WS_CAPTION};
        unsafe {
            let win = GetForegroundWindow();
            if win.0.is_null() { return false; }
            let mut pid = 0u32;
            GetWindowThreadProcessId(win, Some(&mut pid));
            if pid == std::process::id() { return false; }
            // The empty desktop covers the screen too.
            let mut name = [0u16; 32];
            let n = GetClassNameW(win, &mut name).max(0) as usize;
            if matches!(String::from_utf16_lossy(&name[..n]).as_str(), "Progman" | "WorkerW") { return false; }
            let titled = GetWindowLongW(win, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
            let mut r = RECT::default();
            if GetWindowRect(win, &mut r).is_err() { return false; }
            !titled && covers(Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }, mon)
        }
    }
    /// The monitor that a game fills right now, whichever it is.
    pub fn filled(app: &AppHandle) -> Option<tauri::Monitor> {
        crate::test_window::screens(app).ok()?.0.into_iter().find(|m| something_fills(rect(m)))
    }

    /// Where somebody left a sample they dragged.
    pub fn dropped(app: &AppHandle, win: &tauri::WebviewWindow) -> Result<Place, String> {
        let (p, s) = (win.outer_position().map_err(|e| e.to_string())?, win.outer_size().map_err(|e| e.to_string())?);
        let at = Rect { x: p.x, y: p.y, w: s.width as i32, h: s.height as i32 };
        let (cx, cy) = (at.x + at.w / 2, at.y + at.h / 2);
        let all = crate::test_window::screens(app)?.0;
        let mon = all.iter().map(rect).find(|m| cx >= m.x && cx < m.x + m.w && cy >= m.y && cy < m.y + m.h)
            .ok_or("it is not on a screen")?;
        Ok(Place::from_drop(at, mon))
    }

    #[cfg(target_os = "linux")]
    fn something_fills(mon: Rect) -> bool {
        // A title bar belongs to the desktop here, so a window with one never covers the whole screen by itself.
        crate::x11::front_place().is_some_and(|(x, y, w, h)| covers(Rect { x, y, w: w as i32, h: h as i32 }, mon))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    fn something_fills(_mon: Rect) -> bool { false }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn covers(win: Rect, mon: Rect) -> bool {
    win.x <= mon.x && win.y <= mon.y && win.x + win.w >= mon.x + mon.w && win.y + win.h >= mon.y + mon.h
}

/// Pop-ups are small or left out now: a hint that is given only once has to wait.
pub fn in_a_game(app: &tauri::AppHandle) -> bool {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    return desktop::now(app) != InGame::Normal;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    { let _ = app; false }
}

/// The spot chosen from the list; pop-ups go there from the next one on.
#[tauri::command]
pub fn set_popup_place(spot: String) -> Result<(), String> {
    let place = Place::from_spot(&spot).ok_or("unknown place")?;
    crate::commands::settings_set(KEY, serde_json::to_value(place).map_err(|e| e.to_string())?)
}

/// `top-left` and so on, or `dragged`.
#[tauri::command]
pub fn get_popup_place() -> String {
    let Some(p) = load() else { return "top-middle".into() };
    ["top-left", "top-middle", "top-right", "bottom-left", "bottom-middle", "bottom-right"].into_iter()
        .find(|s| Place::from_spot(s).as_ref() == Some(&p)).unwrap_or("dragged").into()
}

/// Show the sample card, to be dragged to where pop-ups should appear.
#[tauri::command]
pub async fn notify_place_start(app: tauri::AppHandle) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        crate::notify_popup::emit_when_ready(&app, "notify:place", ())?;
    }
    let _ = app;
    Ok(())
}

/// The sample card is on screen (`begin`), or the person is done with it (`save`: keep where it is now).
#[tauri::command]
pub fn notify_place(app: tauri::AppHandle, begin: bool, save: bool) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri::Manager;
        let win = app.get_webview_window(crate::notify_popup::LABEL).ok_or("notification window is not running")?;
        if begin {
            // Windows only shows a window moving under the mouse when it may take the focus.
            if !crate::test_window::on() { win.set_focusable(true).map_err(|e| e.to_string())?; }
            let _ = win.hide(); // it comes back at the present place with the sample in it
            CHOOSING.store(true, Relaxed);
            return Ok(());
        }
        if !CHOOSING.swap(false, Relaxed) { return Ok(()); }
        let _ = win.set_focusable(false);
        if save {
            let place = desktop::dropped(&app, &win)?;
            crate::commands::settings_set(KEY, serde_json::to_value(place).map_err(|e| e.to_string())?)?;
        }
        use tauri::Emitter;
        let _ = app.emit("popup-place-changed", ());
    }
    let _ = (app, begin, save);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAIN: Rect = Rect { x: 0, y: 0, w: 2560, h: 1440 };
    const LEFT: Rect = Rect { x: -1920, y: 200, w: 1920, h: 1080 };

    #[test]
    fn it_comes_back_exactly_where_it_was_dropped() {
        for mon in [MAIN, LEFT] {
            for (dx, dy) in [(0, 0), (30, 700), (1500, 40), (1500, 900)] {
                let win = Rect { x: mon.x + dx, y: mon.y + dy, w: 396, h: 92 };
                let (x, y) = Place::from_drop(win, mon).corner(mon, 396, 92);
                assert!((x - win.x).abs() <= 1 && (y - win.y).abs() <= 1, "{win:?} -> {x},{y}");
            }
        }
    }

    #[test]
    fn at_the_bottom_the_pile_grows_upwards_and_never_leaves_the_screen() {
        let p = Place::from_drop(Rect { x: 2100, y: 1300, w: 396, h: 92 }, MAIN);
        assert!(p.from_bottom);
        let (_, one) = p.corner(MAIN, 396, 92);
        let (_, two) = p.corner(MAIN, 396, 176);
        assert_eq!(one + 92, two + 176, "the bottom edge stays");
        for spot in ["top-left", "top-middle", "top-right", "bottom-left", "bottom-middle", "bottom-right"] {
            let (x, y) = Place::from_spot(spot).unwrap().corner(LEFT, 396, 500);
            assert!(x >= LEFT.x && x + 396 <= LEFT.x + LEFT.w && y >= LEFT.y && y + 500 <= LEFT.y + LEFT.h, "{spot}");
        }
        assert!(Place::from_spot("middle").is_none());
        // A damaged setting is no reason to lose the pop-ups.
        let odd = Place { monitor: None, x: f64::NAN, y: 7.0, from_bottom: false };
        let (x, y) = odd.corner(MAIN, 396, 92);
        assert!(x >= 0 && x + 396 <= 2560 && y >= 0 && y + 92 <= 1440);
    }

    #[test]
    fn a_game_is_what_covers_the_whole_monitor() {
        assert!(covers(MAIN, MAIN));
        assert!(!covers(Rect { h: 1400, ..MAIN }, MAIN), "the taskbar shows");
        assert!(!covers(MAIN, LEFT), "a game on the other monitor");
        assert_eq!(in_game_from(None), InGame::Small);
        assert_eq!(in_game_from(Some(&serde_json::json!({"popupInGame": "nothing"}))), InGame::Nothing);
        assert_eq!(in_game_from(Some(&serde_json::json!({"popupInGame": "normal"}))), InGame::Normal);
    }
}

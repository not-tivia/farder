//! The skinned notification window.
//!
//! A small always-on-top, transparent, never-focused window, at the top-centre of
//! the primary monitor unless the person put it elsewhere (`popup_place.rs`). It renders the app's own React view (`?notify=1`, see
//! `NotifyPopup.tsx`) with the ACTIVE THEME's CSS, so a pop-up looks like the
//! app whichever theme is running, and it shows even when Farder is minimised or
//! another program has focus.
//!
//! Why not the OS toast: a Windows toast lands in the notification-centre
//! history, which means the plaintext of an end-to-end encrypted message would
//! be copied out of the app into a store Farder does not control. This window is
//! drawn locally, holds the text only in memory, and makes no network request.
//!
//! The window is created once at startup, hidden, so its JavaScript is loaded by
//! the time the first message arrives. The page tells us how many cards it is
//! showing (`notify_layout`) and we size/position/show/hide the window to fit,
//! which also means the empty transparent area never sits over other programs
//! and eats their clicks.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};

pub const LABEL: &str = "notify";

/// Logical pixels. Must match the card size in the theme CSS (`.notify-popup-card`).
/// A plain card is exactly `CARD_H` tall; one with a media preview is taller, so
/// the page MEASURES its content and reports the height (`notify_layout`).
pub const CARD_W: f64 = 380.0;
pub const CARD_H: f64 = 76.0;
pub const GAP: f64 = 8.0;
/// The tallest the window will ever be (logical px). The page caps its cards so
/// the content fits; this is the backstop if it ever does not.
pub const MAX_HEIGHT: f64 = 900.0;
/// Space between the top of the screen and the first card.
pub const TOP_MARGIN: f64 = 12.0;

/// Where the window goes and how big it is, for `count` cards on a monitor.
#[derive(Debug, PartialEq)]
pub struct Layout {
    /// Physical pixels.
    pub x: i32,
    pub y: i32,
    /// Logical pixels.
    pub width: f64,
    pub height: f64,
}

/// Pure so it can be tested without a display. `content_h` is the logical height
/// of what the page is showing; `monitor_x`/`monitor_w` are the monitor's
/// PHYSICAL origin and width; `scale` is its device scale factor.
pub fn layout_for(content_h: f64, monitor_x: i32, monitor_y: i32, monitor_w: u32, scale: f64) -> Layout {
    let width = CARD_W + 2.0 * GAP;
    // Never smaller than one card (a zero/NaN report must not make a sliver),
    // never taller than the backstop.
    let min_h = CARD_H + 2.0 * GAP;
    let height = if content_h.is_finite() { content_h.clamp(min_h, MAX_HEIGHT) } else { min_h };
    let win_w_phys = (width * scale).round() as i32;
    let x = monitor_x + (monitor_w as i32 - win_w_phys) / 2;
    let y = monitor_y + (TOP_MARGIN * scale).round() as i32;
    Layout { x, y, width, height }
}

/// Logical size to physical pixels at `scale`, never zero. Used so a window is sized in
/// the exact pixels it will occupy on the monitor it is placed on.
pub fn physical_size(width: f64, height: f64, scale: f64) -> (u32, u32) {
    let s = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    (((width * s).round().max(1.0)) as u32, ((height * s).round().max(1.0)) as u32)
}

/// Put a small window at `(x, y)` (physical pixels) with a LOGICAL size on the monitor
/// whose scale factor is `scale`.
///
/// Order matters on Windows. The window is created on whichever monitor it opens on and
/// is then moved to the primary one. Setting a logical size BEFORE the move converts it
/// with the scale of the monitor the window is still on; on a 125% primary monitor the
/// window then ended up about 80% of the size its content needs, so the bottom of the
/// card was cut off and the window's outline showed. So: move first, then set the size
/// in exact physical pixels, then settle the position again.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn place_window(
    win: &tauri::WebviewWindow,
    x: i32,
    y: i32,
    width: f64,
    height: f64,
    scale: f64,
) -> Result<(), String> {
    win.set_position(PhysicalPosition::new(x, y)).map_err(|e| e.to_string())?;
    let (w, h) = physical_size(width, height, scale);
    win.set_size(tauri::PhysicalSize::new(w, h)).map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    crate::linux::size(win, width, height);
    win.set_position(PhysicalPosition::new(x, y)).map_err(|e| e.to_string())
}

/// Where a reply typed into the pop-up should go. Set by the client ONLY when the
/// person allows replying from pop-ups and the pop-up is showing who it is from.
/// The pop-up merely carries it back; the main window re-checks it before sending.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ReplyTarget {
    pub server_id: String,
    pub channel_id: u64,
}

/// The card is about a message on a chat service's website (`web_chats/mod.rs`): a click opens that window, not Farder's.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct WebTarget {
    /// Which service (`discord`).
    pub service: String,
    /// The saved person, or none for the service's own window.
    pub person: Option<String>,
}

#[derive(Serialize, Clone)]
struct PushPayload {
    title: String,
    body: String,
    /// A direct video/image link the page may preview (only ever set for a
    /// sender the person trusts -- decided in the client, not here).
    media_url: Option<String>,
    reply: Option<ReplyTarget>,
    web: Option<WebTarget>,
    /// A game fills the screen: one line, and clicks go through it.
    small: bool,
    /// Most cards at once (`popupMost`).
    most: u32,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// Build the window if it does not exist. Hidden and unfocusable from birth so
/// it can never steal a keystroke from whatever the person is typing into.
pub fn ensure_window(app: &AppHandle) -> Result<bool, String> {
    if app.get_webview_window(LABEL).is_some() {
        return Ok(false);
    }
    let win = crate::accounts::apart(WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html?notify=1".into())))
        .title("Farder notification")
        .inner_size(CARD_W + 2.0 * GAP, CARD_H + 2.0 * GAP)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focusable(false)
        .focused(false)
        .visible(false)
        .build()
        .map_err(|e| e.to_string())?;
    #[cfg(windows)]
    hide_system_border(&win);
    let _ = &win;
    Ok(true)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn ensure_window(app: &AppHandle) -> Result<bool, String> {
    Ok(false)
}

/// Windows 11 draws a 1px accent-coloured line around even a borderless window,
/// which showed up as a pink rectangle 8px outside the card (the window is the
/// card plus transparent padding). Ask DWM for "no border". Best-effort: Windows
/// 10 does not know the setting and ignores it, which is fine.
#[cfg(windows)]
pub(crate) fn hide_system_border(win: &tauri::WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR};
    let Ok(h) = win.hwnd() else { return };
    // DWMWA_COLOR_NONE
    let none: u32 = 0xFFFF_FFFE;
    unsafe {
        let _ = DwmSetWindowAttribute(
            HWND(h.0 as _),
            DWMWA_BORDER_COLOR,
            &none as *const u32 as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// Destroy the pop-up window, freeing its browser process. Safe if it is not there.
pub fn close_window(app: &AppHandle) {
    crate::popup_place::CHOOSING.store(false, std::sync::atomic::Ordering::Relaxed);
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.destroy();
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn close_window(app: &AppHandle) {
    
}

/// Hand a notification to the pop-up window.
pub fn push(
    app: &AppHandle,
    title: String,
    body: String,
    media_url: Option<String>,
    reply: Option<ReplyTarget>,
    web: Option<WebTarget>,
) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let small = crate::popup_place::desktop::now(app) == crate::popup_place::InGame::Small;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let small = false;
    let most = crate::commands::notification_prefs().and_then(|p| p.get("popupMost")?.as_u64()).unwrap_or(2).clamp(1, 4) as u32;
    let payload = if small {
        // Only who: nobody reads a message in the middle of a fight.
        PushPayload { title, body: String::new(), media_url: None, reply: None, web: None, small, most }
    } else {
        PushPayload { title, body, media_url, reply, web, small, most }
    };
    emit_when_ready(app, "notify:push", payload)
}

/// Tell the pop-up page something, building its window first when it is not there.
pub(crate) fn emit_when_ready<P: Serialize + Clone + Send + 'static>(app: &AppHandle, event: &'static str, payload: P) -> Result<(), String> {
    let freshly_built = ensure_window(app)?;
    let app = app.clone();
    if freshly_built {
        // Its page has not loaded yet; an event sent now would be lost. Only
        // happens if startup creation failed, so a short wait is enough.
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(900));
            let _ = app.emit_to(LABEL, event, payload);
        });
        Ok(())
    } else {
        app.emit_to(LABEL, event, payload).map_err(|e| e.to_string())
    }
}

/// Shows a small window; `through`: clicks reach what is behind it. On Linux a window that has never been shown has nothing to set that on:
/// asking for it earlier ends the whole program (tao unwraps a missing window), so there it comes after.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn show_through(win: &tauri::WebviewWindow, through: bool) -> Result<(), String> {
    let e = |e: tauri::Error| e.to_string();
    if cfg!(target_os = "linux") { win.show().map_err(e)?; return win.set_ignore_cursor_events(through).map_err(e); }
    win.set_ignore_cursor_events(through).map_err(e)?;
    win.show().map_err(e)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// Called by the pop-up page whenever what it shows changes: `count` cards taking
/// `height` logical pixels in total (0 cards hides the window).
#[tauri::command]
pub fn notify_layout(app: AppHandle, count: u32, height: f64) -> Result<(), String> {
    let win = app
        .get_webview_window(LABEL)
        .ok_or_else(|| "notification window is not running".to_string())?;
    if count == 0 {
        // Nothing left to show: also drop back to never taking focus, so a reply
        // box that was open cannot leave the window grabbing keystrokes later.
        let _ = win.set_focusable(false);
        return win.hide().map_err(|e| e.to_string());
    }
    use crate::popup_place::{desktop, load, InGame, CHOOSING};
    let place = load();
    let monitor = desktop::monitor(&app, place.as_ref())?;
    let mut l = layout_for(
        height,
        monitor.position().x,
        monitor.position().y,
        monitor.size().width,
        monitor.scale_factor(),
    );
    if CHOOSING.load(std::sync::atomic::Ordering::Relaxed) && win.is_visible().unwrap_or(false) {
        return Ok(()); // somebody is dragging it
    }
    if let Some(p) = &place {
        let (w, h) = physical_size(l.width, l.height, monitor.scale_factor());
        (l.x, l.y) = p.corner(desktop::rect(&monitor), w as i32, h as i32);
    }
    place_window(&win, l.x, l.y, l.width, l.height, monitor.scale_factor())?;
    // In a game a click meant for the game must reach it.
    let through = !CHOOSING.load(std::sync::atomic::Ordering::Relaxed) && desktop::now(&app) == InGame::Small;
    // `focusable(false)` means this shows without activating.
    show_through(&win, through)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
pub fn notify_layout(app: AppHandle, count: u32, height: f64) -> Result<(), String> {
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// The pop-up normally NEVER takes focus (it must not steal keystrokes from
/// whatever you are typing into). Typing a reply is the one time it must: the
/// page asks for focus when a reply box opens and gives it up again when it
/// closes, so the window is focusable only for as long as you are writing.
#[tauri::command]
pub fn notify_focus(app: AppHandle, focusable: bool) -> Result<(), String> {
    let win = app
        .get_webview_window(LABEL)
        .ok_or_else(|| "notification window is not running".to_string())?;
    win.set_focusable(focusable).map_err(|e| e.to_string())?;
    if focusable {
        crate::test_window::focus(&win)?;
    }
    Ok(())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
pub fn notify_focus(app: AppHandle, focusable: bool) -> Result<(), String> {
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// A card was clicked: bring the real app forward. In messenger mode that is the chat window of that conversation,
/// or the buddy list when the card is about something else.
#[tauri::command]
pub async fn notify_activate(app: AppHandle, server_id: Option<String>, channel_id: Option<u64>, title: Option<String>) -> Result<(), String> {
    if let (true, Some(server), Some(channel)) = (crate::buddy::is_the_app(), server_id, channel_id) {
        return crate::buddy::chat_open(app, server, channel, title.unwrap_or_default()).await;
    }
    crate::buddy::open_app(&app);
    Ok(())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
pub async fn notify_activate(app: AppHandle, server_id: Option<String>, channel_id: Option<u64>, title: Option<String>) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::physical_size;

    #[test]
    fn a_window_is_sized_in_the_pixels_it_will_occupy() {
        // 396 x 92 logical on a 125% monitor is 495 x 115 physical; the bug was sizing
        // with the OTHER monitor's scale and getting about 80% of that.
        assert_eq!(physical_size(396.0, 92.0, 1.25), (495, 115));
        assert_eq!(physical_size(396.0, 92.0, 1.0), (396, 92));
        assert_eq!(physical_size(396.0, 92.0, 1.5), (594, 138));
        // A zero or broken scale never produces a zero-sized window.
        assert_eq!(physical_size(396.0, 92.0, 0.0), (396, 92));
        assert_eq!(physical_size(396.0, 92.0, f64::NAN), (396, 92));
        assert_eq!(physical_size(0.0, 0.0, 1.25), (1, 1));
    }

    use super::*;

    const ONE: f64 = CARD_H + 2.0 * GAP;

    #[test]
    fn a_reply_target_round_trips_the_shape_the_page_sends() {
        // The client sends snake_case keys; a rename on either side would silently
        // drop the Reply button, so pin the wire shape.
        let t: ReplyTarget = serde_json::from_str(r#"{"server_id":"s1","channel_id":7}"#).unwrap();
        assert_eq!(t, ReplyTarget { server_id: "s1".into(), channel_id: 7 });
        assert_eq!(serde_json::to_value(&t).unwrap(), serde_json::json!({"server_id":"s1","channel_id":7}));
        // A channel id cannot be negative or fractional.
        assert!(serde_json::from_str::<ReplyTarget>(r#"{"server_id":"s","channel_id":-1}"#).is_err());
        assert!(serde_json::from_str::<ReplyTarget>(r#"{"server_id":"s","channel_id":1.5}"#).is_err());
    }

    #[test]
    fn centres_on_the_monitor_at_scale_one() {
        let l = layout_for(ONE, 0, 0, 1920, 1.0);
        let w = (CARD_W + 2.0 * GAP) as i32;
        assert_eq!(l.x, (1920 - w) / 2);
        assert_eq!(l.y, TOP_MARGIN as i32);
    }

    #[test]
    fn centres_on_a_monitor_that_does_not_start_at_zero() {
        // Primary monitor placed to the right of another one.
        let l = layout_for(ONE, 2560, 0, 2560, 1.0);
        let w = (CARD_W + 2.0 * GAP) as i32;
        assert_eq!(l.x, 2560 + (2560 - w) / 2);
    }

    #[test]
    fn a_125_percent_display_still_centres_in_physical_pixels() {
        // The 125% display-scale gotcha: size is logical, position is physical.
        let l = layout_for(ONE, 0, 0, 2400, 1.25);
        let w_phys = ((CARD_W + 2.0 * GAP) * 1.25).round() as i32;
        assert_eq!(l.x, (2400 - w_phys) / 2);
        assert_eq!(l.y, (TOP_MARGIN * 1.25).round() as i32);
    }

    #[test]
    fn ultrawide_screens_centre_on_the_whole_width() {
        let l = layout_for(ONE, 0, 0, 5120, 1.0);
        let w = (CARD_W + 2.0 * GAP) as i32;
        assert_eq!(l.x, (5120 - w) / 2);
    }

    #[test]
    fn the_window_is_as_tall_as_the_page_says_within_limits() {
        // A page showing a media card reports a taller height and gets it.
        assert_eq!(layout_for(300.0, 0, 0, 1920, 1.0).height, 300.0);
        // Too small or nonsense never makes a sliver...
        assert_eq!(layout_for(0.0, 0, 0, 1920, 1.0).height, ONE);
        assert_eq!(layout_for(f64::NAN, 0, 0, 1920, 1.0).height, ONE);
        assert_eq!(layout_for(-50.0, 0, 0, 1920, 1.0).height, ONE);
        // ...and a runaway report is capped.
        assert_eq!(layout_for(1.0e9, 0, 0, 1920, 1.0).height, MAX_HEIGHT);
        assert_eq!(layout_for(f64::INFINITY, 0, 0, 1920, 1.0).height, ONE);
    }
}

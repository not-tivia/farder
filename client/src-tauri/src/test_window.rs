//! Keeps the self-test's windows off the main monitor.
//!
//! The self-test runs on a PC somebody is using. With `FARDER_TEST_MONITOR=second`
//! (set only by `scripts/selftest/start-pair.ps1`) every window this app opens goes
//! to the monitor that is not the main one, and none of them takes the keyboard.
//! With `only` the one screen that is on is the test screen (`test-screen.ps1`
//! checked which one it is), so the windows go there; the rest is the same.
//! Without it nothing here does anything: the pop-up and the strip use the main
//! monitor and windows come forward as usual.

use tauri::{AppHandle, Runtime};

pub const ENV: &str = "FARDER_TEST_MONITOR";

fn wants_test_screen(value: Option<&str>) -> bool {
    matches!(value, Some("second" | "only"))
}

/// Is this app running under the self-test?
pub fn on() -> bool {
    wants_test_screen(std::env::var(ENV).ok().as_deref())
}

/// Which monitor (by its top-left corner) is the second one: the first that is not
/// the primary, the same rule as `place-pair.ps1`. With `only`, the single one there
/// is, and none if there are more. Pure so it can be tested.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
fn second_of(all: &[(i32, i32)], primary: Option<(i32, i32)>, only: bool) -> Option<usize> {
    if only {
        return (all.len() == 1).then_some(0);
    }
    let primary = primary?;
    all.iter().position(|m| *m != primary)
}

/// All monitors, and the main one. Ask here and not the app itself: it asks the desktop from whatever thread it is called on, and
/// only the main thread may do that on Linux. With the X11 library of Ubuntu 22.04 it ended Farder in the middle of a call.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn screens<R: Runtime>(app: &AppHandle<R>) -> Result<(Vec<tauri::Monitor>, Option<tauri::Monitor>), String> {
    let ask = |app: &AppHandle<R>| Ok((app.available_monitors().map_err(|e| e.to_string())?, app.primary_monitor().map_err(|e| e.to_string())?));
    if cfg!(windows) { return ask(app); }
    let (tx, rx) = std::sync::mpsc::channel();
    let main = app.clone();
    // On the main thread itself this runs at once.
    app.run_on_main_thread(move || { let _ = tx.send(ask(&main)); }).map_err(|e| e.to_string())?;
    rx.recv().map_err(|e| e.to_string())?
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn second_monitor<R: Runtime>(app: &AppHandle<R>) -> Option<tauri::Monitor> {
    let corner = |m: &tauri::Monitor| (m.position().x, m.position().y);
    let (mut all, primary) = screens(app).ok()?;
    let only = std::env::var(ENV).as_deref() == Ok("only");
    let i = second_of(&all.iter().map(corner).collect::<Vec<_>>(), primary.as_ref().map(corner), only)?;
    Some(all.swap_remove(i))
}

/// The monitor the pop-up and the edge strip belong on: the main one, except in the
/// self-test.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn overlay_monitor<R: Runtime>(app: &AppHandle<R>) -> Result<tauri::Monitor, String> {
    if on() {
        return second_monitor(app).ok_or_else(|| "self-test: no second monitor".to_string());
    }
    screens(app)?.1.ok_or_else(|| "no primary monitor".to_string())
}

/// Give a window the keyboard, except in the self-test.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn focus<R: Runtime>(win: &tauri::WebviewWindow<R>) -> Result<(), String> {
    if on() {
        return Ok(());
    }
    win.set_focus().map_err(|e| e.to_string())
}

/// The windows listed in `tauri.conf.json` (the main one) must be CREATED unfocused: on Windows that is the only
/// thing that makes the first `show()` leave the keyboard where it is; making them unfocusable afterwards does not.
pub fn quiet<R: Runtime>(mut context: tauri::Context<R>) -> tauri::Context<R> {
    if on() {
        for w in &mut context.config_mut().app.windows {
            w.focus = false;
        }
    }
    context
}

/// Called for EVERY window the app creates, also ones the page opens itself, so a
/// new kind of window is covered without anyone remembering to.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn plugin<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
    use tauri::Manager;
    tauri::plugin::Builder::new("test-window")
        .on_window_ready(|win| {
            if !on() {
                return;
            }
            let _ = win.set_focusable(false);
            match second_monitor(win.app_handle()) {
                Some(m) => {
                    let area = m.work_area();
                    let _ = win.set_position(tauri::PhysicalPosition::new(area.position.x + 40, area.position.y + 40));
                }
                None => eprintln!("[test-window] no second monitor for {}", win.label()),
            }
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_switch_turns_it_on() {
        assert!(wants_test_screen(Some("second")));
        assert!(wants_test_screen(Some("only")));
        assert!(!wants_test_screen(None), "a normal run is never affected");
        assert!(!wants_test_screen(Some("")));
        assert!(!wants_test_screen(Some("primary")));
    }

    #[test]
    fn the_second_monitor_is_the_one_that_is_not_primary() {
        // Windows may list either one first, and it may sit to the left.
        assert_eq!(second_of(&[(5120, 0), (0, 0)], Some((0, 0)), false), Some(0));
        assert_eq!(second_of(&[(0, 0), (-2560, 0)], Some((0, 0)), false), Some(1));
        assert_eq!(second_of(&[(0, 0)], Some((0, 0)), false), None, "one monitor: never fall back to the main one");
        assert_eq!(second_of(&[(0, 0), (5120, 0)], None, false), None, "unknown primary: do not guess");
        assert_eq!(second_of(&[(0, 0)], Some((0, 0)), true), Some(0), "the test screen is the only one on");
        assert_eq!(second_of(&[(0, 0), (5120, 0)], Some((0, 0)), true), None, "a screen came on: do not guess");
    }
}

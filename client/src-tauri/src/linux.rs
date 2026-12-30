//! What has to be right before the first window opens on Linux, and one Farder for each person. See docs/modules/linux.md.

use std::fs::File;
use std::os::fd::AsRawFd;
use std::sync::Mutex;

/// Before any other thread runs: these are read once, by the parts that draw.
pub fn prepare() {
    let unset = |k: &str| std::env::var_os(k).is_none();
    // Under Wayland no program may say where its windows go or keep one on top. The pop-ups, the buddy list, the edge strip and
    // the talk overlay do exactly that, so Farder runs as an X11 program there, which every Wayland desktop can show.
    if crate::x11::wayland() && !unset("DISPLAY") && unset("GDK_BACKEND") { std::env::set_var("GDK_BACKEND", "x11,*"); }
    // With NVIDIA's own driver the fast way to draw pages leaves windows empty.
    if std::path::Path::new("/proc/driver/nvidia/version").exists() && unset("WEBKIT_DISABLE_DMABUF_RENDERER") { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1"); }
}

/// Desktops keep a full-screen game above the windows that ask to stay on top. One that the desktop does not manage at all stays
/// where it is put. It cannot be dragged or typed in then: `on` false gives it back. Only while it is hidden.
pub fn over_games(win: &tauri::WebviewWindow, on: bool) {
    use gtk::prelude::*;
    let w = win.clone();
    let _ = win.run_on_main_thread(move || {
        let Ok(g) = w.gtk_window() else { return };
        g.realize();
        if let Some(d) = g.window() { d.set_override_redirect(on); }
    });
}

/// GTK does not resize a window that people may not resize: it stays 200 high, and the empty part would swallow clicks. The size it is
/// asked to have at least does count for it. Logical pixels.
pub fn size(win: &tauri::WebviewWindow, width: f64, height: f64) {
    use gtk::prelude::*;
    let w = win.clone();
    let _ = win.run_on_main_thread(move || {
        let Ok(g) = w.gtk_window() else { return };
        g.set_size_request(width.round().max(1.0) as i32, height.round().max(1.0) as i32);
        g.resize(width.round().max(1.0) as i32, height.round().max(1.0) as i32);
    });
}

/// Unmanaged windows are in the order in which they were shown or lifted.
pub fn lift(win: &tauri::WebviewWindow) {
    use gtk::prelude::*;
    let w = win.clone();
    let _ = win.run_on_main_thread(move || { if let Some(d) = w.gtk_window().ok().and_then(|g| g.window()) { d.raise(); } });
}

/// The part that draws the tray icon is found while Farder runs; without it the tray's code would end the program.
pub fn tray_library() -> bool {
    ["libayatana-appindicator3.so.1", "libappindicator3.so.1", "libayatana-appindicator3.so", "libappindicator3.so"].iter().any(|n| unsafe { libloading::Library::new(n) }.is_ok())
}

/// Whether this desktop shows tray icons at all. GNOME does not by itself: a window that hides there could not be found again.
/// Asked each time, because at sign-in Farder can be there before the panel.
pub fn tray_shown() -> bool {
    // A thread of its own: the callers may be on one that carries async work, where the blocking bus must not run.
    std::thread::spawn(|| {
        let bus = zbus::blocking::Connection::session().ok().and_then(|c| zbus::blocking::fdo::DBusProxy::new(&c).ok()?.name_has_owner("org.kde.StatusNotifierWatcher".try_into().ok()?).ok());
        bus == Some(true) || crate::x11::old_tray()
    }).join().unwrap_or(false)
}

static HELD: Mutex<Option<File>> = Mutex::new(None);

/// A second start is handed over by the single-instance plugin; that needs the session bus. Without one, two copies would write
/// into the same data, so the data folder itself is held as well.
pub fn first_copy() -> bool {
    let dir = crate::commands::shared_data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let Ok(f) = File::create(dir.join("running.lock")) else { return true };
    let first = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0
        || std::io::Error::last_os_error().raw_os_error() != Some(libc::EWOULDBLOCK);
    if first { *HELD.lock().unwrap() = Some(f); }
    first
}

/// For the copy that takes over (another account).
pub fn let_go() { HELD.lock().unwrap().take(); }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_folder_is_held_by_one() {
        let dir = tempfile::tempdir().unwrap();
        let hold = || { let f = File::create(dir.path().join("running.lock")).unwrap(); (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0, f) };
        let (one, file) = hold();
        assert!(one && !hold().0);
        drop(file);
        assert!(hold().0);
    }
}

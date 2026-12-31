//! What Farder asks of an X11 desktop (Linux): which screens and windows there are and how they look, for sharing; whether one
//! of the chosen keys is down, during a call; how long nobody touched the computer; and what fills the screen.
//! Only questions: nothing is grabbed, nothing is sent to other programs. On Wayland a program cannot ask any of this; see `real`.
//! See docs/modules/linux.md.

use crate::display::{fit_dims, DisplayBackend, DisplayFormat, DisplaySource, DisplaySourceKind, VideoFrame};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::composite::ConnectionExt as _;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::res::ConnectionExt as _;
use x11rb::protocol::screensaver::ConnectionExt as _;
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xproto::*;
use x11rb::protocol::{composite, res, shm};
use x11rb::rust_connection::RustConnection;

pub fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) || std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland")
}
/// A desktop that answers. On Wayland there is an X11 for older programs too, but it knows only those.
pub fn real() -> bool { !wayland() && std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()) }

struct Desk {
    c: RustConnection,
    root: Window,
    client_list: Atom,
    active: Atom,
    name: Atom,
    utf8: Atom,
    pid: Atom,
    kind: Atom,
    kind_desktop: Atom,
    kind_dock: Atom,
}

impl Desk {
    fn new() -> Result<Desk, String> {
        let (c, screen) = x11rb::connect(None).map_err(|e| format!("the desktop does not answer: {e}"))?;
        let root = c.setup().roots[screen].root;
        let atom = |n: &str| c.intern_atom(false, n.as_bytes()).map_err(|e| e.to_string())?.reply().map(|r| r.atom).map_err(|e| e.to_string());
        let (client_list, active, name, utf8, pid) = (atom("_NET_CLIENT_LIST")?, atom("_NET_ACTIVE_WINDOW")?, atom("_NET_WM_NAME")?, atom("UTF8_STRING")?, atom("_NET_WM_PID")?);
        let (kind, kind_desktop, kind_dock) = (atom("_NET_WM_WINDOW_TYPE")?, atom("_NET_WM_WINDOW_TYPE_DESKTOP")?, atom("_NET_WM_WINDOW_TYPE_DOCK")?);
        // These have to be greeted before they answer.
        let _ = c.xfixes_query_version(5, 0).map(|r| r.reply());
        let _ = c.xinput_xi_query_version(2, 2).map(|r| r.reply());
        let _ = c.composite_query_version(0, 4).map(|r| r.reply());
        let _ = c.res_query_version(1, 2).map(|r| r.reply());
        Ok(Desk { root, client_list, active, name, utf8, pid, kind, kind_desktop, kind_dock, c })
    }

    fn numbers(&self, w: Window, what: Atom) -> Vec<u32> {
        let r = self.c.get_property(false, w, what, AtomEnum::ANY, 0, 4096).ok().and_then(|r| r.reply().ok());
        r.and_then(|r| r.value32().map(|v| v.collect())).unwrap_or_default()
    }

    /// Windows of programs, without the desktop itself and its bars.
    fn windows(&self) -> Vec<Window> {
        self.numbers(self.root, self.client_list).into_iter()
            .filter(|w| !self.numbers(*w, self.kind).iter().any(|k| *k == self.kind_desktop || *k == self.kind_dock)).collect()
    }

    fn title(&self, w: Window) -> String {
        let text = |what: Atom, kind: Atom| self.c.get_property(false, w, what, kind, 0, 1024).ok().and_then(|r| r.reply().ok()).map(|r| String::from_utf8_lossy(&r.value).trim().to_string());
        text(self.name, self.utf8).filter(|t| !t.is_empty()).or_else(|| text(AtomEnum::WM_NAME.into(), AtomEnum::ANY.into())).unwrap_or_default()
    }

    /// The server knows it; what the window itself says is a number of its own inside a sandbox.
    fn program(&self, w: Window) -> Option<u32> {
        let ask = [res::ClientIdSpec { client: w, mask: res::ClientIdMask::LOCAL_CLIENT_PID }];
        let known = self.c.res_query_client_ids(&ask).ok().and_then(|r| r.reply().ok()).and_then(|r| r.ids.iter().find_map(|i| i.value.first().copied()));
        known.or_else(|| self.numbers(w, self.pid).first().copied()).filter(|p| *p > 0)
    }

    fn front(&self) -> Option<Window> { self.numbers(self.root, self.active).first().copied().filter(|w| *w != 0) }

    /// Where a window is on the whole desktop, and how big.
    fn place(&self, w: Window) -> Option<(i32, i32, u32, u32)> {
        let g = self.c.get_geometry(w).ok()?.reply().ok()?;
        let at = self.c.translate_coordinates(w, self.root, 0, 0).ok()?.reply().ok()?;
        Some((at.dst_x as i32, at.dst_y as i32, g.width as u32, g.height as u32))
    }

    /// Name, x, y, width, height.
    fn screens(&self) -> Result<Vec<(String, i32, i32, u32, u32)>, String> {
        let all = self.c.randr_get_monitors(self.root, true).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
        Ok(all.monitors.iter().map(|m| {
            let name = self.c.get_atom_name(m.name).ok().and_then(|r| r.reply().ok()).map(|r| String::from_utf8_lossy(&r.name).into_owned()).unwrap_or_default();
            (name, m.x as i32, m.y as i32, m.width as u32, m.height as u32)
        }).collect())
    }
}

/// One connection for all small questions. If the desktop goes away, so does every window of Farder.
fn desk() -> Option<&'static Desk> {
    static DESK: OnceLock<Option<Desk>> = OnceLock::new();
    DESK.get_or_init(|| if real() { Desk::new().map_err(|e| eprintln!("[x11] {e}")).ok() } else { None }).as_ref()
}

// ---- keys --------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Down { at: Instant, keys: [u8; 32], buttons: u32 }

/// `code`: the number the kernel gives a key. X11 counts from 8.
pub fn key_down(code: u8) -> bool { down().is_some_and(|d| { let k = code as usize + 8; d.keys.get(k / 8).is_some_and(|b| b & (1 << (k % 8)) != 0) }) }
pub fn button_down(button: u32) -> bool { down().is_some_and(|d| d.buttons & (1 << button) != 0) }

fn down() -> Option<Down> {
    static LAST: Mutex<Option<Down>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    // Asked for several keys in one go: one look is enough for all of them.
    if let Some(d) = last.filter(|d| d.at.elapsed() < Duration::from_millis(5)) { return Some(d); }
    let d = desk()?;
    let keys = d.c.query_keymap().ok()?.reply().ok()?.keys;
    let pointer = d.c.xinput_xi_get_client_pointer(x11rb::NONE).ok()?.reply().ok()?.deviceid;
    let buttons = d.c.xinput_xi_query_pointer(d.root, pointer).ok().and_then(|r| r.reply().ok()).and_then(|r| r.buttons.first().copied()).unwrap_or(0);
    *last = Some(Down { at: Instant::now(), keys, buttons });
    *last
}

// ---- small questions ------------------------------------------------------------

pub fn idle() -> Option<Duration> {
    let d = desk()?;
    let r = d.c.screensaver_query_info(d.root).ok()?.reply().ok()?;
    Some(Duration::from_millis(r.ms_since_user_input as u64))
}

/// Whether a panel takes tray icons in the way from before D-Bus.
pub fn old_tray() -> bool {
    (|| {
        let (c, n) = x11rb::connect(None).ok()?;
        let a = c.intern_atom(false, format!("_NET_SYSTEM_TRAY_S{n}").as_bytes()).ok()?.reply().ok()?.atom;
        let owner = c.get_selection_owner(a).ok()?.reply().ok()?.owner;
        Some(owner != x11rb::NONE)
    })().unwrap_or(false)
}

pub fn program_in_front() -> Option<u32> { let d = desk()?; d.program(d.front()?) }

/// Where the window in front is, if it is not one of Farder's.
pub fn front_place() -> Option<(i32, i32, u32, u32)> {
    let d = desk()?;
    let w = d.front()?;
    if d.program(w) == Some(std::process::id()) || !d.windows().contains(&w) { return None; }
    d.place(w)
}

/// The programs that have a window: process, and whether it is in front.
pub fn programs() -> Vec<(u32, bool)> {
    let Some(d) = desk() else { return vec![] };
    let front = d.front();
    let mut all: Vec<(u32, bool)> = Vec::new();
    for w in d.windows() {
        let Some(p) = d.program(w) else { continue };
        match all.iter_mut().find(|a| a.0 == p) { Some(a) => a.1 |= Some(w) == front, None => all.push((p, Some(w) == front)) }
    }
    all
}

// ---- pictures -------------------------------------------------------------------

pub struct X11DisplayBackend { capture: Mutex<Option<(Arc<AtomicBool>, JoinHandle<()>)>> }
impl X11DisplayBackend { pub fn new() -> Self { Self { capture: Mutex::new(None) } } }

const GONE: &str = "That window is not open any more. Choose again.";

fn window_of(id: &str) -> Option<Window> { id.strip_prefix("window:")?.parse().ok() }

impl DisplayBackend for X11DisplayBackend {
    fn enumerate_sources(&self) -> Result<Vec<DisplaySource>, String> {
        let d = desk().ok_or("The desktop of this computer does not answer.")?;
        let mut out: Vec<DisplaySource> = d.screens()?.into_iter().enumerate().map(|(i, (name, _, _, width, height))| DisplaySource {
            id: format!("monitor:{}", i + 1), kind: DisplaySourceKind::Screen, label: format!("Display {}: {name}", i + 1), width, height,
        }).collect();
        for w in d.windows() {
            let (label, size) = (d.title(w), d.c.get_geometry(w).ok().and_then(|r| r.reply().ok()));
            let Some(size) = size.filter(|s| s.width >= 100 && s.height >= 100 && !label.is_empty()) else { continue };
            if d.program(w) == Some(std::process::id()) { continue; }
            out.push(DisplaySource { id: format!("window:{w}"), kind: DisplaySourceKind::Window, label, width: size.width as u32, height: size.height as u32 });
        }
        Ok(out)
    }

    fn start_capture(&self, source_id: &str, format: DisplayFormat) -> Result<mpsc::Receiver<VideoFrame>, String> {
        if format.fps == 0 || format.max_width == 0 || format.max_height == 0 { return Err(format!("invalid DisplayFormat: {format:?}")); }
        let mut slot = self.capture.lock().map_err(|e| e.to_string())?;
        if slot.is_some() { return Err("capture already active".into()); }
        let of = match (source_id.strip_prefix("monitor:").and_then(|n| n.parse::<usize>().ok()).filter(|n| *n > 0), window_of(source_id)) {
            (Some(n), _) => Of::Screen(n - 1),
            (_, Some(w)) => Of::Window { w, pixmap: 0, size: (0, 0) },
            _ => return Err(format!("bad source_id: {source_id}")),
        };
        // A line of its own: a picture is big, and a held key must not wait for it.
        let mut camera = Camera { d: Desk::new()?, of, shared: None };
        // The first picture now, so that what does not work is said to the person instead of sharing nothing.
        let started = Instant::now();
        let first = camera.picture(&format, 0)?;
        let (tx, rx) = mpsc::sync_channel::<VideoFrame>(4);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new().name("x11-capture".into()).spawn(move || {
            let mut last = Vec::new();
            let mut next = first;
            let each = Duration::from_nanos(1_000_000_000 / format.fps as u64);
            let mut due = Instant::now();
            while !stopped.load(Ordering::Relaxed) {
                // Like on Windows: a picture comes when something changed. The encode loop repeats a still one by itself.
                if let Some(f) = next.take().filter(|f| f.pixels != last) {
                    let copy = f.pixels.clone();
                    match tx.try_send(f) {
                        Ok(()) => last = copy,
                        Err(mpsc::TrySendError::Full(_)) => {}
                        Err(mpsc::TrySendError::Disconnected(_)) => return,
                    }
                }
                due = (due + each).max(Instant::now());
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
                next = match camera.picture(&format, started.elapsed().as_millis() as u64) {
                    Ok(f) => f,
                    // The window is closed or the screen is gone. Letting go of the line tells the encode loop.
                    Err(e) => { eprintln!("[x11] sharing ended: {e}"); return; }
                };
            }
        }).map_err(|e| e.to_string())?;
        *slot = Some((stop, thread));
        Ok(rx)
    }

    fn program_of(&self, source_id: &str) -> Option<u32> { desk()?.program(window_of(source_id)?) }

    fn stop_capture(&self) -> Result<(), String> {
        if let Some((stop, thread)) = self.capture.lock().map_err(|e| e.to_string())?.take() {
            stop.store(true, Ordering::Relaxed);
            let _ = thread.join();
        }
        Ok(())
    }

    fn backend_name(&self) -> &'static str { "x11" }
}

enum Of { Screen(usize), Window { w: Window, pixmap: Pixmap, size: (u16, u16) } }

/// Memory that the desktop writes pictures into, so that they need not come through the line.
struct Shared { seg: shm::Seg, at: *mut u8, len: usize }
// Only the capture thread touches it.
unsafe impl Send for Shared {}
impl Drop for Shared { fn drop(&mut self) { unsafe { libc::munmap(self.at.cast(), self.len); } } }

struct Camera { d: Desk, of: Of, shared: Option<Shared> }

impl Camera {
    /// None: there is nothing to see now (the window is minimised), later perhaps.
    fn picture(&mut self, format: &DisplayFormat, timestamp_ms: u64) -> Result<Option<VideoFrame>, String> {
        let c = &self.d.c;
        // What to copy: from where, which part, and where that part is on the whole desktop (for the mouse arrow).
        let (from, x, y, w, h, at) = match &mut self.of {
            Of::Screen(n) => {
                let all = self.d.screens()?;
                let (_, x, y, w, h) = all.get(*n).ok_or("this screen is not there any more")?;
                (self.d.root, *x as i16, *y as i16, *w as u16, *h as u16, Some((*x, *y)))
            }
            Of::Window { w: win, pixmap, size } => {
                let gone = |_| GONE.to_string();
                let look = c.get_window_attributes(*win).map_err(|e| e.to_string())?.reply().map_err(gone)?;
                if look.map_state != MapState::VIEWABLE {
                    // Its picture is thrown away while it is hidden.
                    if *pixmap != 0 { let _ = c.free_pixmap(*pixmap); *pixmap = 0; }
                    return Ok(None);
                }
                let g = c.get_geometry(*win).map_err(|e| e.to_string())?.reply().map_err(gone)?;
                if *pixmap == 0 || *size != (g.width, g.height) {
                    if *pixmap != 0 { let _ = c.free_pixmap(*pixmap); } else {
                        // The desktop keeps the whole window from now on, also the parts that others cover.
                        c.composite_redirect_window(*win, composite::Redirect::AUTOMATIC).map_err(|e| e.to_string())?.check()
                            .map_err(|_| "This desktop does not let single windows be shared. Choose the whole screen.")?;
                    }
                    let id = c.generate_id().map_err(|e| e.to_string())?;
                    c.composite_name_window_pixmap(*win, id).map_err(|e| e.to_string())?.check().map_err(gone)?;
                    (*pixmap, *size) = (id, (g.width, g.height));
                }
                let border = g.border_width as i16;
                let place = if self.d.front() == Some(*win) { self.d.place(*win).map(|p| (p.0, p.1)) } else { None };
                (*pixmap, border, border, g.width, g.height, place)
            }
        };
        let raw = match grab(c, &mut self.shared, from, x, y, w, h) {
            Ok(r) => r,
            // Its size changed at this very moment: the next one fits.
            Err(_) if matches!(self.of, Of::Window { .. }) => { if let Of::Window { size, .. } = &mut self.of { *size = (0, 0); } return Ok(None); }
            Err(e) => return Err(e),
        };
        let (sw, sh) = (w as u32, h as u32);
        let (dw, dh) = fit_dims(sw, sh, format.max_width, format.max_height);
        let mut pixels = shrink(raw.bytes(), sw, sh, dw, dh);
        if let Some((px, py)) = at {
            if let Some(m) = c.xfixes_get_cursor_image().ok().and_then(|r| r.reply().ok()) {
                let (mx, my) = (m.x as i32 - m.xhot as i32 - px, m.y as i32 - m.yhot as i32 - py);
                draw_arrow(&mut pixels, (dw, dh), dw as f32 / sw as f32, &m.cursor_image, m.width as usize, m.height as usize, mx, my);
            }
        }
        Ok(Some(VideoFrame { width: dw, height: dh, stride: dw as usize * 4, pixels, timestamp_ms, gpu: None }))
    }
}

enum Raw<'a> { Shared(&'a [u8]), Own(Vec<u8>) }
impl Raw<'_> { fn bytes(&self) -> &[u8] { match self { Raw::Shared(b) => b, Raw::Own(b) => b } } }

/// Four bytes for each point: blue, green, red, nothing.
fn grab<'a>(c: &RustConnection, shared: &'a mut Option<Shared>, from: Drawable, x: i16, y: i16, w: u16, h: u16) -> Result<Raw<'a>, String> {
    let len = w as usize * h as usize * 4;
    if shared.as_ref().is_none_or(|s| s.len < len) {
        if let Some(old) = shared.take() { let _ = c.shm_detach(old.seg); }
        *shared = share_memory(c, len);
    }
    if let Some(s) = shared {
        let r = c.shm_get_image(from, x, y, w, h, !0, ImageFormat::Z_PIXMAP.into(), s.seg, 0).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
        if (r.size as usize) < len { return Err("this screen has fewer colours than Farder can share".into()); }
        return Ok(Raw::Shared(unsafe { std::slice::from_raw_parts(s.at, len) }));
    }
    let r = c.get_image(ImageFormat::Z_PIXMAP, from, x, y, w, h, !0).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
    if r.data.len() < len { return Err("this screen has fewer colours than Farder can share".into()); }
    Ok(Raw::Own(r.data))
}

/// None: a desktop on another computer, or an old one.
fn share_memory(c: &RustConnection, len: usize) -> Option<Shared> {
    use std::os::fd::AsRawFd;
    c.extension_information(shm::X11_EXTENSION_NAME).ok()??;
    let v = c.shm_query_version().ok()?.reply().ok()?;
    if (v.major_version, v.minor_version) < (1, 2) { return None; }
    let seg = c.generate_id().ok()?;
    let r = c.shm_create_segment(seg, len as u32, false).ok()?.reply().ok()?;
    let at = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, r.shm_fd.as_raw_fd(), 0) };
    if at == libc::MAP_FAILED { let _ = c.shm_detach(seg); return None; }
    Some(Shared { seg, at: at.cast(), len })
}

/// To the size that is sent, and into red, green, blue, solid.
fn shrink(raw: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut out = vec![0u8; dw as usize * dh as usize * 4];
    let from: Vec<usize> = (0..dw as u64).map(|x| (x * sw as u64 / dw as u64) as usize * 4).collect();
    for (y, line) in out.chunks_exact_mut(dw as usize * 4).enumerate() {
        let sy = (y as u64 * sh as u64 / dh as u64) as usize * sw as usize * 4;
        let row = &raw[sy..sy + sw as usize * 4];
        for (p, x) in line.chunks_exact_mut(4).zip(&from) { p.copy_from_slice(&[row[x + 2], row[x + 1], row[*x], 255]); }
    }
    out
}

/// `x`, `y`: its corner in the unshrunk picture. Its colours are already multiplied with how solid they are.
#[allow(clippy::too_many_arguments)]
fn draw_arrow(out: &mut [u8], (w, h): (u32, u32), scale: f32, arrow: &[u32], aw: usize, ah: usize, x: i32, y: i32) {
    let (x0, y0) = ((x as f32 * scale).round() as i32, (y as f32 * scale).round() as i32);
    let (tw, th) = ((aw as f32 * scale).ceil() as i32, (ah as f32 * scale).ceil() as i32);
    for ty in 0..th {
        for tx in 0..tw {
            let (px, py) = (x0 + tx, y0 + ty);
            if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 { continue; }
            let (ax, ay) = ((tx as f32 / scale) as usize, (ty as f32 / scale) as usize);
            let Some(c) = (ax < aw).then(|| arrow.get(ay * aw + ax)).flatten() else { continue };
            let solid = c >> 24;
            let at = (py as usize * w as usize + px as usize) * 4;
            for (i, shift) in [16, 8, 0].into_iter().enumerate() {
                let under = out[at + i] as u32 * (255 - solid) / 255;
                out[at + i] = (under + (c >> shift & 255)).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_keeps_its_colours_when_it_is_shrunk() {
        // Two by two: red, green / blue, white, as the desktop gives them.
        let raw = [0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
        assert_eq!(shrink(&raw, 2, 2, 2, 2), [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255]);
        assert_eq!(shrink(&raw, 2, 2, 1, 1), [255, 0, 0, 255]);
    }

    #[test]
    fn the_arrow_is_drawn_where_it_is_and_never_outside() {
        let arrow = [0xFF00_00FFu32, 0, 0x8000_0080, 0xFFFF_FFFF];
        let mut out = [0u8; 4 * 4 * 4];
        draw_arrow(&mut out, (4, 4), 1.0, &arrow, 2, 2, 1, 1);
        assert_eq!(out[(4 + 1) * 4..][..3], [0, 0, 255]);
        assert_eq!(out[(4 + 2) * 4..][..3], [0, 0, 0], "see-through");
        assert_eq!(out[(2 * 4 + 1) * 4..][..3], [0, 0, 128], "half");
        for (x, y) in [(-1, -1), (3, 3), (-9, 0), (99, 99)] { draw_arrow(&mut out, (4, 4), 0.5, &arrow, 2, 2, x, y); }
    }
}

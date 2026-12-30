//! The little that a Wayland desktop tells a program (Linux). See docs/modules/linux.md.

use std::time::{Duration, Instant};
use zbus::blocking::Proxy;

/// How long nobody touched the computer. Under Wayland only GNOME says it (KDE answers "not supported").
pub fn idle() -> Option<Duration> {
    if !crate::x11::wayland() { return None; }
    // Waiting for an answer is not allowed on the thread that asks.
    std::thread::spawn(|| {
        let bus = zbus::blocking::connection::Builder::session().ok()?.method_timeout(Duration::from_secs(1)).build().ok()?;
        // In thousandths of a second.
        let ms = Proxy::new(&bus, "org.gnome.Mutter.IdleMonitor", "/org/gnome/Mutter/IdleMonitor/Core", "org.gnome.Mutter.IdleMonitor").ok()?.call::<_, _, u64>("GetIdletime", &()).ok()?;
        Some(Duration::from_millis(ms))
    }).join().ok().flatten()
}

// ---- sharing a screen ---------------------------------------------------------------------------------------------------------------------
// A program cannot look at the screen by itself. It asks, the desktop shows its own window ("which screen or window?"), and what the
// person chose there comes as a PipeWire stream, read here with GStreamer.

use crate::display::{downscale_nearest, fit_dims, DisplayBackend, DisplayFormat, DisplaySource, DisplaySourceKind, Pace, VideoFrame};
use ashpd::desktop::{screencast::{CursorMode, Screencast, SourceType}, PersistMode, ResponseError};
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread::JoinHandle;


const ASK: &str = "wayland:ask";
/// The AppImage brings its own GStreamer, which cannot load the computer's part for this.
const ONE_FILE: &str = "The one-file version of Farder (AppImage) cannot share the screen on this kind of desktop (Wayland). The .deb and .rpm packages can; or sign in to your desktop with \"X11\" or \"Xorg\" chosen.";
const PLUGIN: &str = "This computer lacks the part that brings the picture of the screen. Install the package gstreamer1.0-pipewire (on Fedora and Arch: pipewire-gstreamer or gst-plugin-pipewire), then start Farder again.";

pub struct WaylandDisplayBackend { capture: Mutex<Option<(Arc<AtomicBool>, JoinHandle<()>)>> }
impl WaylandDisplayBackend { pub fn new() -> Self { Self { capture: Mutex::new(None) } } }

impl DisplayBackend for WaylandDisplayBackend {
    fn enumerate_sources(&self) -> Result<Vec<DisplaySource>, String> {
        Ok(vec![DisplaySource { id: ASK.into(), kind: DisplaySourceKind::Screen, label: "Your computer asks which screen or window".into(), width: 0, height: 0 }])
    }

    /// Waits until the person has chosen in the desktop's window, so not on a thread that carries the call.
    fn start_capture(&self, source_id: &str, format: DisplayFormat) -> Result<mpsc::Receiver<VideoFrame>, String> {
        if source_id != ASK { return Err(format!("bad source_id: {source_id}")); }
        if format.fps == 0 || format.max_width == 0 || format.max_height == 0 { return Err(format!("invalid DisplayFormat: {format:?}")); }
        let mut slot = self.capture.lock().map_err(|e| e.to_string())?;
        if slot.is_some() { return Err("capture already active".into()); }
        // Two of the desktop's windows at once would only confuse.
        static ASKING: AtomicBool = AtomicBool::new(false);
        if ASKING.swap(true, Ordering::Relaxed) { return Err("Your computer is already asking which screen or window to share.".into()); }
        let (tx, rx) = mpsc::sync_channel::<VideoFrame>(4);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let (began, told) = mpsc::channel::<Result<(), String>>();
        let thread = std::thread::Builder::new().name("wayland-capture".into()).spawn(move || {
            if let Err(e) = futures_lite::future::block_on(share(format, &tx, &stopped, &began)) {
                eprintln!("[wayland] sharing ended: {e}");
                let _ = began.send(Err(e));
            }
        }).map_err(|e| { ASKING.store(false, Ordering::Relaxed); e.to_string() })?;
        let answer = told.recv();
        ASKING.store(false, Ordering::Relaxed);
        match answer {
            Ok(Ok(())) => { *slot = Some((stop, thread)); Ok(rx) }
            Ok(Err(e)) => Err(e),
            Err(_) => Err("the desktop did not answer".into()),
        }
    }

    fn stop_capture(&self) -> Result<(), String> {
        if let Some((stop, thread)) = self.capture.lock().map_err(|e| e.to_string())?.take() {
            stop.store(true, Ordering::Relaxed);
            let _ = thread.join();
        }
        Ok(())
    }

    fn backend_name(&self) -> &'static str { "wayland" }
}

fn refused(e: ashpd::Error) -> String {
    match e {
        ashpd::Error::Response(ResponseError::Cancelled) => "nothing was chosen".into(),
        ashpd::Error::PortalNotFound(_) => "this desktop has no window for choosing what to share (xdg-desktop-portal)".into(),
        e => format!("the desktop refused: {e}"),
    }
}

async fn share(format: DisplayFormat, tx: &mpsc::SyncSender<VideoFrame>, stop: &AtomicBool, began: &mpsc::Sender<Result<(), String>>) -> Result<(), String> {
    // Before anybody is asked anything.
    let gst = Gst::get()?;
    let portal = Screencast::new().await.map_err(refused)?;
    let session = portal.create_session().await.map_err(refused)?;
    let cursor = portal.available_cursor_modes().await.is_ok_and(|m| m.contains(CursorMode::Embedded));
    portal.select_sources(&session, if cursor { CursorMode::Embedded } else { CursorMode::Hidden }, SourceType::Monitor | SourceType::Window, false, None, PersistMode::DoNot).await.map_err(refused)?;
    let chosen = portal.start(&session, None).await.and_then(|r| r.response()).map_err(refused)?;
    let node = chosen.streams().first().ok_or("nothing was chosen")?.pipe_wire_node_id();
    let line = portal.open_pipe_wire_remote(&session).await.map_err(refused)?;
    // "Stop sharing" in the desktop's own bar ends the session.
    let mut closed = Box::pin(session.receive_closed().await.map_err(refused)?);
    let mut ended = || futures_lite::future::block_on(futures_lite::future::poll_once(futures_lite::StreamExt::next(&mut closed))).is_some();
    let r = gst.play(line, node, format, tx, stop, &mut ended, began);
    // The desktop's sign "your screen is being shared" goes out with it.
    let _ = session.close().await;
    r
}

type Thing = *mut c_void;

/// The few functions of GStreamer that are needed.
struct Gst {
    parse: unsafe extern "C" fn(*const c_char, *mut Thing) -> Thing,
    by_name: unsafe extern "C" fn(Thing, *const c_char) -> Thing,
    set_state: unsafe extern "C" fn(Thing, c_int) -> c_int,
    bus: unsafe extern "C" fn(Thing) -> Thing,
    pop: unsafe extern "C" fn(Thing, c_int) -> Thing,
    unref: unsafe extern "C" fn(Thing),
    unref_mini: unsafe extern "C" fn(Thing),
    pull: unsafe extern "C" fn(Thing, u64) -> Thing,
    caps: unsafe extern "C" fn(Thing) -> Thing,
    buffer: unsafe extern "C" fn(Thing) -> Thing,
    structure: unsafe extern "C" fn(Thing, c_uint) -> Thing,
    int: unsafe extern "C" fn(Thing, *const c_char, *mut c_int) -> c_int,
    extract: unsafe extern "C" fn(Thing, usize, Thing, usize) -> usize,
}

impl Gst {
    fn get() -> Result<&'static Gst, String> {
        static GST: OnceLock<Result<Gst, String>> = OnceLock::new();
        GST.get_or_init(|| unsafe { Gst::open() }.map_err(|e| { eprintln!("[wayland] GStreamer: {e}"); if std::env::var_os("APPDIR").is_some() { ONE_FILE } else { PLUGIN }.to_string() })).as_ref().map_err(Clone::clone)
    }

    unsafe fn open() -> Result<Gst, libloading::Error> {
        // For the life of the program: what was handed out must stay valid.
        let core: &'static libloading::Library = Box::leak(Box::new(libloading::Library::new("libgstreamer-1.0.so.0")?));
        let app: &'static libloading::Library = Box::leak(Box::new(libloading::Library::new("libgstapp-1.0.so.0")?));
        let start: libloading::Symbol<unsafe extern "C" fn(Thing, Thing)> = core.get(b"gst_init")?;
        start(std::ptr::null_mut(), std::ptr::null_mut());
        Ok(Gst {
            parse: *core.get(b"gst_parse_launch")?, by_name: *core.get(b"gst_bin_get_by_name")?, set_state: *core.get(b"gst_element_set_state")?,
            bus: *core.get(b"gst_element_get_bus")?, pop: *core.get(b"gst_bus_pop_filtered")?, unref: *core.get(b"gst_object_unref")?, unref_mini: *core.get(b"gst_mini_object_unref")?,
            pull: *app.get(b"gst_app_sink_try_pull_sample")?, caps: *core.get(b"gst_sample_get_caps")?, buffer: *core.get(b"gst_sample_get_buffer")?,
            structure: *core.get(b"gst_caps_get_structure")?, int: *core.get(b"gst_structure_get_int")?, extract: *core.get(b"gst_buffer_extract")?,
        })
    }

    fn play(&self, line: OwnedFd, node: u32, format: DisplayFormat, tx: &mpsc::SyncSender<VideoFrame>, stop: &AtomicBool, ended: &mut dyn FnMut() -> bool, began: &mpsc::Sender<Result<(), String>>) -> Result<(), String> {
        let what = format!("pipewiresrc fd={} path={node} do-timestamp=true stream-properties=\"props,node.dont-reconnect=true\" ! videoconvert ! video/x-raw,format=RGBA ! appsink name=out max-buffers=2 drop=true sync=false", line.as_raw_fd());
        let what = CString::new(what).map_err(|e| e.to_string())?;
        let mut wrong: Thing = std::ptr::null_mut();
        let all = unsafe { (self.parse)(what.as_ptr(), &mut wrong) };
        if all.is_null() || !wrong.is_null() { return Err(PLUGIN.into()); }
        let r = unsafe { self.watch(all, format, tx, stop, ended, began) };
        unsafe {
            (self.set_state)(all, 1); // off
            (self.unref)(all);
        }
        drop(line);
        r
    }

    unsafe fn watch(&self, all: Thing, format: DisplayFormat, tx: &mpsc::SyncSender<VideoFrame>, stop: &AtomicBool, ended: &mut dyn FnMut() -> bool, began: &mpsc::Sender<Result<(), String>>) -> Result<(), String> {
        let (out, bus) = ((self.by_name)(all, c"out".as_ptr()), (self.bus)(all));
        let r = (|| {
            if (self.set_state)(all, 4) == 0 { return Err("the picture of the screen did not start".to_string()); }
            let (started, mut pace, mut last) = (Instant::now(), Pace::new(format.fps), None::<VideoFrame>);
            while !stop.load(Ordering::Relaxed) && !ended() {
                // 1: the end, 2: an error. Either way the desktop or the person ended it.
                let news = (self.pop)(bus, 3);
                if !news.is_null() { (self.unref_mini)(news); return if last.is_some() { Ok(()) } else { Err("the picture of the screen did not start".into()) }; }
                let one = (self.pull)(out, 200_000_000);
                if one.is_null() {
                    // A screen on which nothing moves sends nothing. Who starts to watch now still has to see it.
                    let Some(f) = &last else {
                        if started.elapsed() > Duration::from_secs(10) { return Err("no picture of the screen came".into()); }
                        continue;
                    };
                    let again = VideoFrame { timestamp_ms: started.elapsed().as_millis() as u64, pixels: f.pixels.clone(), gpu: None, ..*f };
                    if matches!(tx.try_send(again), Err(mpsc::TrySendError::Disconnected(_))) { return Ok(()); }
                    continue;
                }
                let picture = if pace.due(Instant::now()) { self.picture(one, started) } else { None };
                (self.unref_mini)(one);
                let Some(f) = picture else { continue };
                if last.is_none() { let _ = began.send(Ok(())); }
                let (w, h) = fit_dims(f.width, f.height, format.max_width, format.max_height);
                let f = if (w, h) == (f.width, f.height) { f } else { downscale_nearest(&f, w, h) };
                last = Some(VideoFrame { pixels: f.pixels.clone(), gpu: None, ..f });
                if matches!(tx.try_send(f), Err(mpsc::TrySendError::Disconnected(_))) { return Ok(()); }
            }
            Ok(())
        })();
        (self.unref)(bus);
        (self.unref)(out);
        r
    }

    unsafe fn picture(&self, sample: Thing, started: Instant) -> Option<VideoFrame> {
        let about = (self.structure)((self.caps)(sample), 0);
        let number = |k: &CStr| { let mut n = 0; ((self.int)(about, k.as_ptr(), &mut n) != 0 && n > 0).then_some(n as u32) };
        let (width, height) = (number(c"width")?, number(c"height")?);
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let got = (self.extract)((self.buffer)(sample), 0, pixels.as_mut_ptr().cast(), pixels.len());
        (got == pixels.len()).then(|| VideoFrame { width, height, stride: width as usize * 4, pixels, timestamp_ms: started.elapsed().as_millis() as u64, gpu: None })
    }
}

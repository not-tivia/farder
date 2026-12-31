//! Real screen capture via Windows Graphics Capture (`windows-capture`).
//! Implements the DisplayBackend seam; delivers packed RGBA VideoFrames.
//! Windows-only — the mock backend covers every other host (incl. Linux CI).
#![cfg(windows)]

use crate::display::{DisplayBackend, DisplayFormat, DisplaySource, DisplaySourceKind, GpuFrame, Pace, VideoFrame};
use crate::gpu_video::Shrinker;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use windows_capture::capture::{CaptureControl, Context, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::monitor::Monitor;
use windows_capture::window::Window;
use windows_capture::settings::{
    ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
    MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
};

/// Flags handed to the capture handler: the frame sink + a stop flag + the
/// capture start instant (for monotonic timestamps).
struct CaptureFlags {
    sink: SyncSender<VideoFrame>,
    stop: Arc<AtomicBool>,
    started: Instant,
    format: DisplayFormat,
}

struct FrameHandler {
    /// None once what was shared is gone.
    sink: Option<SyncSender<VideoFrame>>,
    stop: Arc<AtomicBool>,
    started: Instant,
    format: DisplayFormat,
    pace: Pace,
    /// Pictures stay on the graphics card until this is set.
    refused: Arc<AtomicBool>,
    shrinker: Option<Shrinker>,
}

impl FrameHandler {
    fn on_card(&mut self, frame: &Frame) -> Result<Option<GpuFrame>, String> {
        let from = (frame.width(), frame.height());
        let (w, h) = crate::display::fit_dims(from.0, from.1, self.format.max_width.min(crate::gpu_video::LARGEST), self.format.max_height.min(crate::gpu_video::LARGEST));
        let to = (w & !1, h & !1);
        if !self.shrinker.as_ref().is_some_and(|s| s.from == from && s.to == to) {
            self.shrinker = None;
            self.shrinker = Some(Shrinker::new(frame.device(), frame.device_context(), from, to, self.format.fps)?);
        }
        self.shrinker.as_mut().expect("just made").shrink(frame.as_raw_texture(), &self.refused)
    }
}

impl GraphicsCaptureApiHandler for FrameHandler {
    type Flags = CaptureFlags;
    type Error = Box<dyn std::error::Error + Send + Sync>;

    fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
        let f = ctx.flags;
        Ok(Self { sink: Some(f.sink), stop: f.stop, started: f.started, format: f.format, pace: Pace::new(f.format.fps), refused: Arc::new(AtomicBool::new(!f.format.gpu)), shrinker: None })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        capture_control: InternalCaptureControl,
    ) -> Result<(), Self::Error> {
        // Belt-and-braces stop check: WGC may still deliver one or two frames
        // after stop_capture returns (in-flight delivery). The primary stop
        // mechanism is CaptureControl::stop() called from outside; this flag
        // catch handles any such stragglers.
        if self.stop.load(Ordering::Relaxed) {
            capture_control.stop();
            return Ok(());
        }
        // Before anything is done with it: a screen can be four times as fast as what is shared.
        if !self.pace.due(Instant::now()) { return Ok(()); }
        let timestamp_ms = self.started.elapsed().as_millis() as u64;
        if !self.refused.load(Ordering::Relaxed) {
            match self.on_card(frame) {
                Ok(None) => return Ok(()), // the encoder is behind
                Ok(Some(g)) => {
                    if let Some(sink) = &self.sink { let _ = sink.try_send(VideoFrame { width: g.width, height: g.height, stride: 0, pixels: Vec::new(), timestamp_ms, gpu: Some(g) }); }
                    return Ok(());
                }
                Err(e) => {
                    eprintln!("[screenshare] not on the graphics card: {e}");
                    *crate::video_encoder::REFUSED.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                    self.refused.store(true, Ordering::Relaxed);
                }
            }
        }
        self.shrinker = None;
        let width = frame.width();
        let height = frame.height();
        // We need PACKED RGBA (stride == width*4). windows-capture 2.0.0's
        // `as_nopadding_buffer(&mut Vec<u8>) -> &[u8]` gives exactly that: it
        // returns the frame's internal slice when already unpadded, otherwise
        // de-pads row-by-row into the scratch Vec we pass. Either way `raw` is
        // packed RGBA. (NOTE: a fresh scratch per frame; reuse via a field on
        // self is a possible later optimization.)
        let buffer = frame.buffer()?;
        let mut nopad: Vec<u8> = Vec::new();
        let raw: &[u8] = buffer.as_nopadding_buffer(&mut nopad);
        let packed_len = (width * height * 4) as usize;
        if raw.len() < packed_len {
            return Ok(()); // short buffer — skip this frame defensively
        }
        let vf = VideoFrame {
            width,
            height,
            stride: (width * 4) as usize,
            pixels: raw[..packed_len].to_vec(),
            timestamp_ms,
            gpu: None,
        };
        // Non-blocking: if the encoder is behind, drop the frame (live policy).
        if let Some(sink) = &self.sink { let _ = sink.try_send(vf); }
        Ok(())
    }

    /// The window was closed (or the screen unplugged). The library keeps this handler until sharing is stopped, so it must let go
    /// of its end here: that is how the encode loop learns that nothing comes any more, and tells everybody.
    fn on_closed(&mut self) -> Result<(), Self::Error> {
        self.sink = None;
        Ok(())
    }
}

/// Captures at the monitor's native resolution. On the graphics card the picture is shrunk to
/// DisplayFormat.max_width/max_height right away; a picture in normal memory is shrunk by the encode loop.
//
// DESIGN NOTE — why start_free_threaded (external CaptureControl) rather than
// a flag-in-frame pattern:
//
// WGC only delivers on_frame_arrived callbacks when the screen content changes.
// On a static/idle screen no frames are delivered, so a stop flag checked
// inside on_frame_arrived is NEVER seen — stop_capture would block forever on
// join(), and the WGC session would keep running (privacy bug: "stop" doesn't
// stop). start_free_threaded returns a CaptureControl handle that can tear down
// the session from OUTSIDE the frame callback, eliminating the static-screen
// hang entirely. The AtomicBool flag is kept only as belt-and-braces for
// in-flight frames that arrive after control.stop() is called.
//
// OWNER-CONFIRM (Windows only — cannot verify on Linux):
//   - CaptureControl<FrameHandler, <FrameHandler as GraphicsCaptureApiHandler>::Error>
//     is the concrete type; check windows-capture 2.0.0 for exact generics.
//   - FrameHandler::start_free_threaded(settings) -> Result<CaptureControl<...>, Error>
//   - CaptureControl::stop() -> Result<(), Error>  (stops session + joins thread)
//   - frame.buffer() / buffer.as_nopadding_buffer(&mut Vec<u8>) accessor names
//   - Monitor::enumerate(), Monitor::from_index(usize) (1-based, see below)
//   - Monitor::name(), Monitor::width(), Monitor::height()
pub struct WgcDisplayBackend {
    stop: Mutex<Option<Arc<AtomicBool>>>,
    /// External capture control returned by start_free_threaded. Stored so
    /// stop_capture can tear down the WGC session without relying on frame
    /// delivery (which WGC halts on a static screen — see DESIGN NOTE above).
    ///
    // OWNER-CONFIRM: exact generic params of CaptureControl on Windows.
    control: Mutex<Option<CaptureControl<FrameHandler, <FrameHandler as GraphicsCaptureApiHandler>::Error>>>,
    started: Mutex<Option<Instant>>,
}

impl WgcDisplayBackend {
    pub fn new() -> Self {
        Self {
            stop: Mutex::new(None),
            control: Mutex::new(None),
            started: Mutex::new(None),
        }
    }
}

impl Default for WgcDisplayBackend {
    fn default() -> Self {
        Self::new()
    }
}

/// Why recording did not start, for the person who chose it.
fn cannot_capture<E: std::fmt::Debug>(e: windows_capture::capture::GraphicsCaptureApiError<E>) -> String {
    match e {
        windows_capture::capture::GraphicsCaptureApiError::ItemConvertFailed => "Windows does not let this window be shared. Choose another one, or the whole screen.".into(),
        e => format!("start capture: {e:?}"),
    }
}

/// The window behind an id of `enumerate_sources`, if it is still there.
fn window_of(source_id: &str) -> Option<Window> {
    let raw: usize = source_id.strip_prefix("window:")?.parse().ok()?;
    let w = Window::from_raw_hwnd(raw as *mut std::ffi::c_void);
    w.is_valid().then_some(w)
}

/// A Store app stands in a frame that belongs to Windows; the sound comes from the program of the window inside.
fn program_of(w: Window) -> Option<u32> {
    use windows::Win32::{Foundation::{BOOL, HWND, LPARAM}, UI::WindowsAndMessaging::{EnumChildWindows, GetWindowThreadProcessId}};
    let frame = w.process_id().ok()?;
    if !w.process_name().is_ok_and(|n| n.eq_ignore_ascii_case("ApplicationFrameHost.exe")) { return Some(frame); }
    unsafe extern "system" fn look(h: HWND, found: LPARAM) -> BOOL {
        let found = &mut *(found.0 as *mut (u32, Option<u32>));
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid != 0 && pid != found.0 { found.1 = Some(pid); }
        BOOL::from(found.1.is_none())
    }
    let mut found = (frame, None::<u32>);
    unsafe { let _ = EnumChildWindows(HWND(w.as_raw_hwnd()), Some(look), LPARAM(&mut found as *mut _ as isize)); }
    found.1
}

impl DisplayBackend for WgcDisplayBackend {
    fn enumerate_sources(&self) -> Result<Vec<DisplaySource>, String> {
        let monitors = Monitor::enumerate().map_err(|e| format!("enumerate monitors: {e}"))?;
        let mut out = Vec::new();
        for (i, m) in monitors.into_iter().enumerate() {
            let label = m
                .name()
                .map(|n| format!("Display {}: {}", i + 1, n))
                .unwrap_or_else(|_| format!("Display {}", i + 1));
            let width = m.width().unwrap_or(0);
            let height = m.height().unwrap_or(0);
            out.push(DisplaySource {
                // 1-based: windows-capture Monitor::from_index expects a 1-based index (confirm on Windows).
                id: format!("monitor:{}", i + 1),
                kind: DisplaySourceKind::Screen,
                label,
                width,
                height,
            });
        }
        // Windows (single-window capture). Skip empty-title + tiny/tray windows
        // (the probe showed explorer.exe "" and 160x28 entries — junk).
        if let Ok(windows) = Window::enumerate() {
            for w in windows {
                let title = match w.title() {
                    Ok(t) if !t.trim().is_empty() => t,
                    _ => continue,
                };
                let width = w.width().unwrap_or(0).max(0) as u32;
                let height = w.height().unwrap_or(0).max(0) as u32;
                if width < 100 || height < 100 {
                    continue; // tray/hidden window, not shareable
                }
                out.push(DisplaySource {
                    // The window itself, not its place in the list: that changes with every window that comes to the front, and
                    // then another window would be shared than the one chosen.
                    id: format!("window:{}", w.as_raw_hwnd() as usize),
                    kind: DisplaySourceKind::Window,
                    label: title,
                    width,
                    height,
                });
            }
        }
        Ok(out)
    }

    fn start_capture(
        &self,
        source_id: &str,
        format: DisplayFormat,
    ) -> Result<mpsc::Receiver<VideoFrame>, String> {
        // Validate format fields — fps=0 or zero dims are caller bugs.
        if format.fps == 0 || format.max_width == 0 || format.max_height == 0 {
            return Err(format!("invalid DisplayFormat: {:?}", format));
        }

        let mut control_slot = self.control.lock().map_err(|e| e.to_string())?;
        if control_slot.is_some() {
            return Err("capture already active".into());
        }

        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel::<VideoFrame>(4); // 4 frames of slack
        let now = Instant::now();
        let flags = CaptureFlags { sink: tx, stop: stop.clone(), started: now, format };

        // start_free_threaded spawns the WGC capture thread and returns a
        // CaptureControl handle immediately. This lets stop_capture call
        // control.stop() from outside the frame callback — the only reliable
        // way to halt WGC when the screen is static (no frames → flag never
        // seen → join blocks forever). See DESIGN NOTE on the struct.
        //
        // OWNER-CONFIRM: FrameHandler::start_free_threaded exists in
        // windows-capture 2.0.0 and has this signature. Monitor::from_index is
        // 1-based; Window satisfies the same capture-item trait as Monitor.
        let control = if let Some(idx) = source_id.strip_prefix("monitor:") {
            let idx: u32 = idx.parse().map_err(|_| format!("bad source_id: {source_id}"))?;
            if idx == 0 { return Err("monitor index must be >= 1".into()); }
            let monitor = Monitor::from_index(idx as usize).map_err(|e| format!("monitor {idx}: {e}"))?;
            let settings = Settings::new(
                monitor,
                CursorCaptureSettings::Default, DrawBorderSettings::Default,
                SecondaryWindowSettings::Default, MinimumUpdateIntervalSettings::Default,
                DirtyRegionSettings::Default, ColorFormat::Rgba8, flags,
            );
            FrameHandler::start_free_threaded(settings).map_err(cannot_capture)?
        } else if source_id.starts_with("window:") {
            let window = window_of(source_id).ok_or("That window is not open any more. Choose again.")?;
            let settings = Settings::new(
                window,
                CursorCaptureSettings::Default, DrawBorderSettings::Default,
                SecondaryWindowSettings::Default, MinimumUpdateIntervalSettings::Default,
                DirtyRegionSettings::Default, ColorFormat::Rgba8, flags,
            );
            FrameHandler::start_free_threaded(settings).map_err(cannot_capture)?
        } else {
            return Err(format!("bad source_id: {source_id}"));
        };

        *control_slot = Some(control);
        *self.stop.lock().map_err(|e| e.to_string())? = Some(stop);
        *self.started.lock().map_err(|e| e.to_string())? = Some(now);
        Ok(rx)
    }

    fn program_of(&self, source_id: &str) -> Option<u32> { program_of(window_of(source_id)?) }

    fn is_gone(&self, source_id: &str) -> bool {
        use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::IsWindow};
        source_id.strip_prefix("window:").and_then(|w| w.parse::<usize>().ok()).is_some_and(|w| !unsafe { IsWindow(HWND(w as *mut std::ffi::c_void)) }.as_bool())
    }

    fn stop_capture(&self) -> Result<(), String> {
        // Set the belt-and-braces flag first so any in-flight on_frame_arrived
        // callbacks also bail quickly once they see it.
        if let Some(stop) = self.stop.lock().map_err(|e| e.to_string())?.take() {
            stop.store(true, Ordering::Relaxed);
        }
        // Primary stop: tell WGC to end the session and join its thread.
        // This works even when the screen is static (no frames delivered).
        // OWNER-CONFIRM: CaptureControl::stop() stops the session and joins.
        if let Some(control) = self.control.lock().map_err(|e| e.to_string())?.take() {
            control.stop().map_err(|e| format!("stop capture: {e:?}"))?;
        }
        *self.started.lock().map_err(|e| e.to_string())? = None;
        Ok(())
    }

    fn backend_name(&self) -> &'static str {
        "wgc"
    }
}

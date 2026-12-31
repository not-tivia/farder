// client/src-tauri/src/display.rs
//
// DisplayBackend trait, and a mock that is used only when somebody asks for it (FARDER_DISPLAY_BACKEND=mock) and in tests: it must
// never be offered to a person as something to share. The real ones: display_wgc.rs (Windows), x11.rs and wayland.rs (Linux).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub enum DisplaySourceKind {
    Screen,
    Window,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DisplaySource {
    pub id: String,
    pub kind: DisplaySourceKind,
    pub label: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct DisplayFormat {
    pub fps: u32,
    pub max_width: u32,
    pub max_height: u32,
    /// Leave the pictures on the graphics card, shrunk to fit (`VideoFrame::gpu`), as long as it takes them.
    pub gpu: bool,
}

/// Largest (even) `WxH` that fits `(sw, sh)` within `(max_w, max_h)` keeping the
/// aspect ratio. NEVER upscales (returns the source dims unchanged when it
/// already fits). Downscaled dims are forced even (H.264 / YUV420 requires it).
/// The larger of the two limits is for the longer side: an upright window keeps as much detail as a wide one.
pub fn fit_dims(sw: u32, sh: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let (max_w, max_h) = if (sh > sw) == (max_h > max_w) { (max_w, max_h) } else { (max_h, max_w) };
    if sw == 0 || sh == 0 || (sw <= max_w && sh <= max_h) {
        return (sw, sh);
    }
    let scale = f32::min(max_w as f32 / sw as f32, max_h as f32 / sh as f32);
    let dw = (((sw as f32 * scale).round() as u32).max(2)) & !1;
    let dh = (((sh as f32 * scale).round() as u32).max(2)) & !1;
    (dw, dh)
}

/// Downscale of a packed-RGBA `VideoFrame` to `dw x dh`: each pixel is the middle of four spread over the area it stands for.
/// Taking only one of them would drop whole strokes of small letters.
pub fn downscale(frame: &VideoFrame, dw: u32, dh: u32) -> VideoFrame {
    let (sw, sh) = (frame.width, frame.height);
    let mut pixels = vec![0u8; dw as usize * dh as usize * 4];
    // A quarter and three quarters of the way through what pixel `i` stands for.
    let two = |i: u32, from: u32, to: u32| [1u64, 3].map(|q| (((4 * i as u64 + q) * from as u64 / (4 * to as u64)) as usize).min(from.saturating_sub(1) as usize));
    let columns: Vec<[usize; 2]> = (0..dw).map(|x| two(x, sw, dw).map(|x| x * 4)).collect();
    for (dy, line) in pixels.chunks_exact_mut((dw as usize * 4).max(1)).enumerate() {
        let [a, b] = two(dy as u32, sh, dh).map(|y| &frame.pixels[y * frame.stride..][..sw as usize * 4]);
        for (out, [l, r]) in line.chunks_exact_mut(4).zip(&columns) {
            for c in 0..4 {
                out[c] = ((a[l + c] as u16 + a[r + c] as u16 + b[l + c] as u16 + b[r + c] as u16 + 2) / 4) as u8;
            }
        }
    }
    VideoFrame { width: dw, height: dh, stride: dw as usize * 4, pixels, timestamp_ms: frame.timestamp_ms, gpu: None }
}

/// Which of the pictures that come in are used, so that there are `fps` a second however fast the screen is.
pub struct Pace {
    each: Duration,
    next: Option<Instant>,
}

impl Pace {
    pub fn new(fps: u32) -> Self {
        Self { each: Duration::from_nanos(1_000_000_000 / fps.max(1) as u64), next: None }
    }

    pub fn due(&mut self, now: Instant) -> bool {
        // A little early counts: 30 of 60 a second means every other one, also when that one comes a moment too soon.
        if self.next.is_some_and(|n| now + self.each / 4 < n) { return false; }
        // In step with before, unless there was nothing for a while.
        let from = self.next.filter(|n| *n + self.each > now).unwrap_or(now);
        self.next = Some(from + self.each);
        true
    }
}

#[cfg(windows)]
pub use crate::gpu_video::GpuFrame;
/// Only Windows has one.
#[cfg(not(windows))]
pub enum GpuFrame {}
#[cfg(not(windows))]
impl GpuFrame {
    pub fn refuse(&self) { match *self {} }
    pub fn again(&self) -> GpuFrame { match *self {} }
}

/// A captured frame in RGBA8888, row-major, packed (stride = width * 4).
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    /// Empty when it is on the graphics card.
    pub pixels: Vec<u8>,
    pub timestamp_ms: u64,
    pub gpu: Option<GpuFrame>,
}

pub trait DisplayBackend: Send + Sync {
    fn enumerate_sources(&self) -> Result<Vec<DisplaySource>, String>;
    fn start_capture(
        &self,
        source_id: &str,
        format: DisplayFormat,
    ) -> Result<mpsc::Receiver<VideoFrame>, String>;
    /// The program a shared window belongs to; None for a screen, or when it is not known.
    fn program_of(&self, _source_id: &str) -> Option<u32> { None }
    /// The shared window does not exist any more (minimised or hidden is not gone). False when this cannot be told.
    fn is_gone(&self, _source_id: &str) -> bool { false }
    fn stop_capture(&self) -> Result<(), String>;
    fn backend_name(&self) -> &'static str;
}

// ---------------------------------------------------------------------------
// 5×7 bitmap font for digits 0–9. Each row is a u8 where the low 5 bits map
// to pixels left-to-right (bit 4 = leftmost). Used by the mock display to
// render a frame counter overlay; that's all — no full font system.
// ---------------------------------------------------------------------------
const DIGIT_FONT: [[u8; 7]; 10] = [
    // 0
    [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
    // 1
    [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
    // 2
    [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
    // 3
    [0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110],
    // 4
    [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
    // 5
    [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
    // 6
    [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
    // 7
    [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
    // 8
    [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
    // 9
    [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
];

/// HSV→RGB conversion. h in [0, 360), s+v in [0, 1]. Returns (r, g, b) as u8.
fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let c = v * s;
    let h_prime = (h.rem_euclid(360.0)) / 60.0;
    let x = c * (1.0 - (h_prime % 2.0 - 1.0).abs());
    let (r1, g1, b1) = match h_prime as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let to_u8 = |f: f32| ((f + m) * 255.0).clamp(0.0, 255.0) as u8;
    (to_u8(r1), to_u8(g1), to_u8(b1))
}

/// Draw `digit` (0..=9) at position (x, y) into a packed RGBA8888 buffer of
/// `stride` bytes per row. Each lit pixel becomes black on white background
/// (digit is 5×7 with a 1px white margin on all sides → 7×9 footprint).
fn draw_digit(buf: &mut [u8], stride: usize, x: usize, y: usize, digit: u32) {
    let glyph_idx = (digit % 10) as usize;
    let glyph = &DIGIT_FONT[glyph_idx];
    // 7x9 white background.
    for dy in 0..9 {
        for dx in 0..7 {
            let px = (y + dy) * stride + (x + dx) * 4;
            if px + 3 < buf.len() {
                buf[px] = 255;
                buf[px + 1] = 255;
                buf[px + 2] = 255;
                buf[px + 3] = 255;
            }
        }
    }
    // 5x7 glyph in the inner area (offset by 1, 1).
    for (row_idx, row_bits) in glyph.iter().enumerate() {
        for col_idx in 0..5 {
            let lit = (row_bits >> (4 - col_idx)) & 1 == 1;
            if lit {
                let px = (y + 1 + row_idx) * stride + (x + 1 + col_idx) * 4;
                if px + 3 < buf.len() {
                    buf[px] = 0;
                    buf[px + 1] = 0;
                    buf[px + 2] = 0;
                    buf[px + 3] = 255;
                }
            }
        }
    }
}

pub struct MockDisplayBackend {
    capture: Mutex<Option<JoinHandle<()>>>,
    capture_stop: Mutex<Option<Arc<AtomicBool>>>,
}

impl MockDisplayBackend {
    pub fn new() -> Self {
        Self {
            capture: Mutex::new(None),
            capture_stop: Mutex::new(None),
        }
    }
}

impl Default for MockDisplayBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl DisplayBackend for MockDisplayBackend {
    fn enumerate_sources(&self) -> Result<Vec<DisplaySource>, String> {
        Ok(vec![DisplaySource {
            id: "mock-display".into(),
            kind: DisplaySourceKind::Screen,
            label: "Mock Display 1280×720".into(),
            width: 1280,
            height: 720,
        }])
    }
    fn start_capture(
        &self,
        _source_id: &str,
        format: DisplayFormat,
    ) -> Result<mpsc::Receiver<VideoFrame>, String> {
        let mut capture_slot = self.capture.lock().map_err(|e| e.to_string())?;
        if capture_slot.is_some() {
            return Err("capture already active".into());
        }
        if format.fps == 0 || format.max_width == 0 || format.max_height == 0 {
            return Err(format!("invalid DisplayFormat: {:?}", format));
        }

        let width = format.max_width.min(1280) as usize;
        let height = format.max_height.min(720) as usize;
        let stride = width * 4;
        let frame_period = Duration::from_secs_f32(1.0 / format.fps as f32);

        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = stop.clone();
        // Bounded channel — 4 frames of slack.
        let (tx, rx) = mpsc::sync_channel::<VideoFrame>(4);

        let started = Instant::now();
        let handle = std::thread::spawn(move || {
            // Reusable pixel buffer, cloned per frame for the channel.
            let mut buf = vec![0u8; height * stride];
            let mut frame_count: u32 = 0;
            while !stop_clone.load(Ordering::Relaxed) {
                let frame_start = Instant::now();

                // HSV gradient: hue rotates with frame_count; saturation 1.0;
                // value gradient diagonally across the frame.
                let hue_base = (frame_count as f32 * 2.0) % 360.0;
                for y in 0..height {
                    for x in 0..width {
                        let h = (hue_base + (x as f32 / width as f32) * 60.0) % 360.0;
                        let v = (x as f32 + y as f32) / (width as f32 + height as f32);
                        let (r, g, b) = hsv_to_rgb(h, 1.0, v);
                        let px = y * stride + x * 4;
                        buf[px] = r;
                        buf[px + 1] = g;
                        buf[px + 2] = b;
                        buf[px + 3] = 255;
                    }
                }

                // Render frame counter in top-left corner. Each digit is 7px
                // wide (font 5px + 1px margin each side); space them with 1
                // additional pixel of gap.
                let digits: Vec<u32> = {
                    let mut n = frame_count;
                    if n == 0 {
                        vec![0]
                    } else {
                        let mut d = Vec::new();
                        while n > 0 {
                            d.push(n % 10);
                            n /= 10;
                        }
                        d.reverse();
                        d
                    }
                };
                let mut text_x = 4usize;
                for digit in digits {
                    draw_digit(&mut buf, stride, text_x, 4, digit);
                    text_x += 8;
                    if text_x + 8 >= width {
                        break;
                    }
                }

                let frame = VideoFrame {
                    width: width as u32,
                    height: height as u32,
                    stride,
                    pixels: buf.clone(),
                    timestamp_ms: started.elapsed().as_millis() as u64,
                    gpu: None,
                };
                if tx.send(frame).is_err() {
                    break;
                }
                frame_count = frame_count.wrapping_add(1);

                let elapsed = frame_start.elapsed();
                if elapsed < frame_period {
                    std::thread::sleep(frame_period - elapsed);
                }
            }
        });

        *capture_slot = Some(handle);
        *self.capture_stop.lock().map_err(|e| e.to_string())? = Some(stop);
        Ok(rx)
    }

    fn stop_capture(&self) -> Result<(), String> {
        if let Some(stop) = self.capture_stop.lock().map_err(|e| e.to_string())?.take() {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(handle) = self.capture.lock().map_err(|e| e.to_string())?.take() {
            let (done_tx, done_rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = handle.join();
                let _ = done_tx.send(());
            });
            match done_rx.recv_timeout(Duration::from_millis(200)) {
                Ok(()) => {}
                Err(_) => eprintln!("[display] mock capture thread did not join within 200ms"),
            }
        }
        Ok(())
    }
    fn backend_name(&self) -> &'static str {
        "mock"
    }
}

/// Construct a DisplayBackend based on the FARDER_DISPLAY_BACKEND env var.
/// - "mock" → MockDisplayBackend
/// - anything else (or unset) → the real one of this computer, or one that says that there is none
pub fn make_display_backend() -> Box<dyn DisplayBackend> {
    match std::env::var("FARDER_DISPLAY_BACKEND").as_deref() {
        Ok("mock") => Box::new(MockDisplayBackend::new()),
        _ => {
            #[cfg(windows)]
            {
                return Box::new(crate::display_wgc::WgcDisplayBackend::new());
            }
            #[cfg(target_os = "linux")]
            if crate::x11::real() { return Box::new(crate::x11::X11DisplayBackend::new()); }
            #[cfg(target_os = "linux")]
            if crate::x11::wayland() { return Box::new(crate::wayland::WaylandDisplayBackend::new()); }
            #[allow(unreachable_code)]
            { Box::new(NoDisplay("Farder cannot share a screen on this computer yet.")) }
        }
    }
}

/// Says why nothing can be shared.
#[cfg_attr(windows, allow(dead_code))]
struct NoDisplay(&'static str);
impl DisplayBackend for NoDisplay {
    fn enumerate_sources(&self) -> Result<Vec<DisplaySource>, String> { Err(self.0.into()) }
    fn start_capture(&self, _: &str, _: DisplayFormat) -> Result<mpsc::Receiver<VideoFrame>, String> { Err(self.0.into()) }
    fn stop_capture(&self) -> Result<(), String> { Ok(()) }
    fn backend_name(&self) -> &'static str { "none" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fast_screen_is_thinned_out_to_what_was_asked_for() {
        let start = Instant::now();
        // How many of the pictures of ten seconds are used, each up to `off` microseconds late.
        let used = |screen: u64, fps: u32, off: u64| {
            let mut p = Pace::new(fps);
            (0..screen * 10).filter(|n| p.due(start + Duration::from_micros(n * 1_000_000 / screen + n * 7919 % (off + 1)))).count()
        };
        for (screen, fps) in [(60, 30), (144, 30), (144, 60), (165, 60), (240, 120), (60, 60), (30, 60)] {
            let want = fps.min(screen as u32) as usize * 10;
            for off in [0, 1500] {
                let n = used(screen, fps, off);
                assert!(n.abs_diff(want) <= want / 20, "{fps} of {screen}, {off}: {n} instead of {want}");
            }
        }
        // After a pause it goes on at once, and does not catch up.
        let mut p = Pace::new(30);
        assert!(p.due(start) && p.due(start + Duration::from_secs(5)) && !p.due(start + Duration::from_millis(5010)));
    }

    #[test]
    fn mock_enumerate_returns_one_source() {
        let backend = MockDisplayBackend::new();
        let sources = backend.enumerate_sources().unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].id, "mock-display");
        assert_eq!(sources[0].width, 1280);
        assert_eq!(sources[0].height, 720);
        assert!(matches!(sources[0].kind, DisplaySourceKind::Screen));
    }

    #[test]
    fn mock_capture_emits_frames_at_expected_fps() {
        let backend = MockDisplayBackend::new();
        let format = DisplayFormat {
            fps: 30,
            max_width: 1280,
            max_height: 720,
            gpu: false,
        };
        let rx = backend.start_capture("mock-display", format).unwrap();

        // Behaviour, not tight timing: frames keep arriving, and never faster
        // than the configured rate (the mock sleeps out each frame period, and
        // a sleep never returns early, so the lower bound holds on any machine).
        // The per-frame wait and total cap are generous so a loaded machine
        // that merely runs slowly still passes; only a stalled stream fails.
        let start = Instant::now();
        for i in 0..5 {
            rx.recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|e| panic!("frame {i} never arrived: {e:?}"));
        }
        let elapsed = start.elapsed();
        backend.stop_capture().unwrap();

        // 5 frames @30fps = 4 full periods (~133ms) after the immediate first.
        assert!(
            elapsed >= Duration::from_millis(100),
            "5 frames @30fps should take at least ~100ms, got {elapsed:?}",
        );
        assert!(
            elapsed <= Duration::from_secs(10),
            "5 frames @30fps took {elapsed:?}; stream is stalling",
        );
    }

    #[test]
    fn mock_capture_frames_are_correct_size() {
        let backend = MockDisplayBackend::new();
        let format = DisplayFormat {
            fps: 30,
            max_width: 640,
            max_height: 360,
            gpu: false,
        };
        let rx = backend.start_capture("mock-display", format).unwrap();
        let frame = rx.recv_timeout(Duration::from_millis(500)).unwrap();
        backend.stop_capture().unwrap();

        assert_eq!(frame.width, 640);
        assert_eq!(frame.height, 360);
        assert_eq!(frame.stride, 640 * 4);
        assert_eq!(frame.pixels.len(), 640 * 360 * 4);
    }

    #[test]
    fn mock_capture_frames_have_visible_gradient() {
        let backend = MockDisplayBackend::new();
        let format = DisplayFormat {
            fps: 30,
            max_width: 1280,
            max_height: 720,
            gpu: false,
        };
        let rx = backend.start_capture("mock-display", format).unwrap();
        let frame = rx.recv_timeout(Duration::from_millis(500)).unwrap();
        backend.stop_capture().unwrap();

        // Sample 100 evenly-spaced pixels. Compute variance of R values; if
        // the frame is uniform black/white the variance is ~0. A gradient
        // produces variance well above 100 (R values span 0..255 ranges).
        let stride = frame.stride;
        let mut r_values: Vec<u8> = Vec::with_capacity(100);
        for i in 0..100 {
            let x = (i * frame.width as usize / 100).min(frame.width as usize - 1);
            let y = (i * frame.height as usize / 100).min(frame.height as usize - 1);
            r_values.push(frame.pixels[y * stride + x * 4]);
        }
        let mean = r_values.iter().map(|&v| v as f32).sum::<f32>() / 100.0;
        let variance = r_values
            .iter()
            .map(|&v| (v as f32 - mean).powi(2))
            .sum::<f32>()
            / 100.0;
        assert!(
            variance > 100.0,
            "expected gradient variance > 100; got {variance}",
        );
    }

    #[test]
    fn mock_stop_display_capture_terminates_promptly() {
        let backend = MockDisplayBackend::new();
        let format = DisplayFormat {
            fps: 30,
            max_width: 1280,
            max_height: 720,
            gpu: false,
        };
        let _rx = backend.start_capture("mock-display", format).unwrap();
        std::thread::sleep(Duration::from_millis(50));

        let stop_start = Instant::now();
        backend.stop_capture().unwrap();
        let stop_elapsed = stop_start.elapsed();
        assert!(
            // Generous: proves stop doesn't hang, not that it is fast.
            stop_elapsed < Duration::from_secs(3),
            "stop_capture took {stop_elapsed:?}",
        );
    }

    #[test]
    fn mock_double_start_display_capture_returns_err() {
        let backend = MockDisplayBackend::new();
        let format = DisplayFormat {
            fps: 30,
            max_width: 1280,
            max_height: 720,
            gpu: false,
        };
        let _rx = backend.start_capture("mock-display", format).unwrap();
        let result = backend.start_capture("mock-display", format);
        backend.stop_capture().unwrap();
        assert!(result.is_err(), "second start_capture should be Err");
    }
}

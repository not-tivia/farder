//! Local screenshare PREVIEW (Phase B loopback): capture → H.264 encode →
//! emit each encoded frame to the webview, which decodes it via WebCodecs and
//! paints a canvas. No networking — this proves the capture/codec/decode path
//! end to end on one machine.

use crate::display::{downscale, fit_dims, make_display_backend, DisplayBackend, DisplayFormat, Pace, VideoFrame};
use crate::video_encoder::{Choice, EncodedFrame, Running, VideoEncoder};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

/// The person's choice: the graphics card unless they said otherwise.
pub fn choice() -> Choice {
    crate::commands::settings_get("video_encoder").and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

/// The choice, and what the sharing that goes on now really uses.
#[tauri::command]
pub fn get_video_encoder() -> (Choice, Option<Running>) { (choice(), crate::video_encoder::running()) }

/// For the next time something is shared.
#[tauri::command]
pub fn set_video_encoder(by: Choice) -> Result<(), String> {
    crate::commands::settings_set("video_encoder", serde_json::to_value(by).map_err(|e| e.to_string())?)
}

/// The capture→encode loop. Factored to take a sink callback so it's testable
/// without a Tauri runtime, and to construct the encoder ON THIS THREAD (an
/// encoder is !Send and must never cross a thread boundary). Forces a
/// keyframe first; pictures from the graphics card come in the right size, others are downscaled here
/// to fit `(max_width, max_height)`; caps the encode rate to ~`target_fps`. Encode errors drop that
/// frame (live policy).
#[allow(clippy::too_many_arguments)]
pub fn run_encode_loop(
    rx: Receiver<VideoFrame>,
    mut encoder: VideoEncoder,
    stop: Arc<AtomicBool>,
    force_keyframe: Arc<AtomicBool>,
    target_fps: u32,
    max_width: u32,
    max_height: u32,
    mut sink: impl FnMut(EncodedFrame),
) {
    let mut pace = Pace::new(target_fps);
    // The first one is always a keyframe.
    let mut want_keyframe = true;
    let mut last: Option<(VideoFrame, Instant)> = None;
    let mut settled = true;
    let mut whole = Instant::now(); // when the last keyframe went out
    while !stop.load(Ordering::Relaxed) {
        let next = rx.recv_timeout(STILL);
        // A viewer joined mid-stream: emit a fresh IDR so they can start.
        want_keyframe |= force_keyframe.swap(false, Ordering::AcqRel);
        let frame = match next {
            Ok(f) => {
                // Whoever lost a part of the way to this picture can go on from here. The processor makes none by itself.
                want_keyframe |= whole.elapsed() >= WHOLE;
                if !pace.due(Instant::now()) && !want_keyframe { continue; }
                // Downscale to the target before encoding (native res is too heavy). H.264 needs even sides.
                let (dw, dh) = fit_dims(f.width, f.height, max_width, max_height);
                let (dw, dh) = (dw & !1, dh & !1);
                settled = false;
                if f.gpu.is_some() || (dw, dh) == (f.width, f.height) { f } else { downscale(&f, dw, dh) }
            }
            // Nothing moves on the shared screen, so no picture comes. Send the last one again: once, because some encoders
            // hold on to it until the next; for a viewer who has just come; and a whole one every two seconds as while things
            // move, because a viewer who missed a part of the last one would see nothing until something moves.
            Err(RecvTimeoutError::Timeout) => match last.take() {
                Some((mut f, at)) if want_keyframe || !settled || whole.elapsed() >= WHOLE => {
                    want_keyframe |= whole.elapsed() >= WHOLE;
                    settled = true;
                    f.timestamp_ms += at.elapsed().as_millis() as u64;
                    f
                }
                kept => { last = kept; continue; }
            },
            Err(RecvTimeoutError::Disconnected) => break, // capture ended
        };
        match encoder.encode(&frame, want_keyframe) {
            Ok(all) => {
                // A keyframe that was asked for but not made is asked for again.
                if all.iter().any(|e| e.is_keyframe) { want_keyframe = false; whole = Instant::now(); }
                all.into_iter().for_each(&mut sink);
            }
            Err(e) => eprintln!("[screenshare] encode dropped a frame: {e}"),
        }
        last = Some((frame, Instant::now()));
    }
}

/// So long without a new picture means that nothing moves.
const STILL: Duration = Duration::from_millis(200);
const WHOLE: Duration = Duration::from_secs(2);

// --- live preview state (one at a time) -------------------------------------

struct ActivePreview {
    stop: Arc<AtomicBool>,
    backend: Box<dyn DisplayBackend>,
}

fn active() -> &'static Mutex<Option<ActivePreview>> {
    static ACTIVE: OnceLock<Mutex<Option<ActivePreview>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(None))
}

#[tauri::command]
pub async fn start_screenshare_preview(
    app: AppHandle,
    fps: u32,
    max_width: u32,
    max_height: u32,
) -> Result<(), String> {
    {
        let guard = active().lock().map_err(|e| e.to_string())?;
        if guard.is_some() {
            return Err("a screenshare preview is already running".into());
        }
    }
    let backend = make_display_backend();
    let sources = backend.enumerate_sources()?;
    let source_id = sources.first().map(|s| s.id.clone()).ok_or("no capture source")?;
    let format = DisplayFormat { fps, max_width, max_height, gpu: choice() == Choice::Gpu };
    let rx = backend.start_capture(&source_id, format)?;
    let stop = Arc::new(AtomicBool::new(false));

    {
        let mut guard = active().lock().map_err(|e| e.to_string())?;
        *guard = Some(ActivePreview { stop: stop.clone(), backend });
    }

    let app_for_loop = app.clone();
    std::thread::spawn(move || {
        // Encoder built HERE (never crosses a thread boundary — !Send).
        let encoder = VideoEncoder::new(fps, 3_000_000);
        run_encode_loop(rx, encoder, stop, Arc::new(AtomicBool::new(false)), fps, max_width, max_height, move |enc| {
            use base64::Engine;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&enc.data);
            let _ = app_for_loop.emit(
                "screenshare:frame",
                serde_json::json!({ "data": b64, "key": enc.is_keyframe, "ts": enc.timestamp_ms }),
            );
        });
    });
    Ok(())
}

#[tauri::command]
pub async fn stop_screenshare_preview() -> Result<(), String> {
    let preview = {
        let mut guard = active().lock().map_err(|e| e.to_string())?;
        guard.take()
    };
    if let Some(p) = preview {
        p.stop.store(true, Ordering::Relaxed);
        p.backend.stop_capture()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::MockDisplayBackend;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn mock_capture_through_encoder_yields_decodable_keyframe_first() {
        use openh264::decoder::Decoder;
        use openh264::nal_units;

        // Mock backend → real encoder → collect encoded frames via the sink.
        let backend = MockDisplayBackend::new();
        let rx = backend
            .start_capture("mock-display", DisplayFormat { fps: 30, max_width: 320, max_height: 240, gpu: false })
            .unwrap();
        let encoder = VideoEncoder::new(30, 3_000_000);
        let stop = Arc::new(AtomicBool::new(false));

        let count = Arc::new(AtomicUsize::new(0));
        let collected = Arc::new(Mutex::new(Vec::<EncodedFrame>::new()));
        let stop_for_sink = stop.clone();
        let count_for_sink = count.clone();
        let collected_for_sink = collected.clone();
        run_encode_loop(rx, encoder, stop.clone(), Arc::new(AtomicBool::new(false)), 100000, 9999, 9999, move |enc| {
            collected_for_sink.lock().unwrap().push(enc);
            if count_for_sink.fetch_add(1, Ordering::Relaxed) + 1 >= 5 {
                stop_for_sink.store(true, Ordering::Relaxed);
            }
        });
        backend.stop_capture().unwrap();

        let frames = collected.lock().unwrap();
        assert!(frames.len() >= 5, "expected >=5 encoded frames, got {}", frames.len());
        assert!(frames[0].is_keyframe, "first frame must be a keyframe");

        let mut dec = Decoder::new().unwrap();
        let mut decoded_any = false;
        for f in frames.iter() {
            for nal in nal_units(&f.data) {
                if let Ok(Some(_)) = dec.decode(nal) {
                    decoded_any = true;
                }
            }
        }
        assert!(decoded_any, "encoded preview frames must decode");
    }

    #[test]
    fn force_keyframe_flag_injects_a_midstream_keyframe() {
        let backend = MockDisplayBackend::new();
        let rx = backend
            .start_capture("mock-display", DisplayFormat { fps: 30, max_width: 160, max_height: 120, gpu: false })
            .unwrap();
        let encoder = VideoEncoder::new(30, 3_000_000);
        let stop = Arc::new(AtomicBool::new(false));
        let force = Arc::new(AtomicBool::new(false));

        let count = Arc::new(AtomicUsize::new(0));
        let keyframe_after_force = Arc::new(AtomicBool::new(false));
        let stop_s = stop.clone();
        let force_s = force.clone();
        let count_s = count.clone();
        let kaf = keyframe_after_force.clone();
        run_encode_loop(rx, encoder, stop.clone(), force.clone(), 100000, 9999, 9999, move |enc| {
            let n = count_s.fetch_add(1, Ordering::Relaxed);
            // After a few frames, request a keyframe; the NEXT frame must be one.
            if n == 3 { force_s.store(true, Ordering::Relaxed); }
            if n == 4 && enc.is_keyframe { kaf.store(true, Ordering::Relaxed); }
            if n + 1 >= 6 { stop_s.store(true, Ordering::Relaxed); }
        });
        backend.stop_capture().unwrap();
        assert!(keyframe_after_force.load(Ordering::Relaxed), "frame after force flag must be a keyframe");
    }

    #[test]
    fn no_force_flag_keeps_midstream_frames_as_deltas() {
        let backend = MockDisplayBackend::new();
        let rx = backend
            .start_capture("mock-display", DisplayFormat { fps: 30, max_width: 160, max_height: 120, gpu: false })
            .unwrap();
        let encoder = VideoEncoder::new(30, 3_000_000);
        let stop = Arc::new(AtomicBool::new(false));
        let force = Arc::new(AtomicBool::new(false)); // never set

        let count = Arc::new(AtomicUsize::new(0));
        let midstream_was_key = Arc::new(AtomicBool::new(false));
        let stop_s = stop.clone();
        let count_s = count.clone();
        let mwk = midstream_was_key.clone();
        run_encode_loop(rx, encoder, stop.clone(), force.clone(), 100000, 9999, 9999, move |enc| {
            let n = count_s.fetch_add(1, Ordering::Relaxed);
            if n == 4 && enc.is_keyframe { mwk.store(true, Ordering::Relaxed); }
            if n + 1 >= 6 { stop_s.store(true, Ordering::Relaxed); }
        });
        backend.stop_capture().unwrap();
        assert!(!midstream_was_key.load(Ordering::Relaxed), "without the force flag, frame 4 must be a delta, not a keyframe");
    }

    /// Nothing moves on the shared screen, and somebody comes to watch: they must get a picture.
    #[test]
    fn a_still_picture_is_sent_again_for_a_new_viewer_and_odd_sizes_work() {
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        tx.send(VideoFrame { width: 161, height: 121, stride: 161 * 4, pixels: vec![90; 161 * 121 * 4], timestamp_ms: 0, gpu: None }).unwrap();
        let (stop, force) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (stop_s, force_s) = (stop.clone(), force.clone());
        let mut got = Vec::new();
        run_encode_loop(rx, VideoEncoder::new(30, 1_000_000), stop, force, 30, 1280, 720, |e| {
            got.push((e.is_keyframe, e.timestamp_ms));
            // The first, the same once more, and then nothing until somebody asks.
            if got.len() == 2 { let f = force_s.clone(); std::thread::spawn(move || { std::thread::sleep(STILL * 4); f.store(true, Ordering::Relaxed); }); }
            if got.len() == 3 { stop_s.store(true, Ordering::Relaxed); }
        });
        drop(tx);
        assert_eq!(got.iter().map(|g| g.0).collect::<Vec<_>>(), [true, false, true]);
        assert!(got[2].1 >= got[1].1 + 700, "nothing in between, and the time goes on: {got:?}");
    }

    /// A lost part of the first picture must not leave a viewer without one for as long as nothing moves.
    #[test]
    fn a_still_picture_is_sent_whole_every_two_seconds() {
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        tx.send(VideoFrame { width: 160, height: 120, stride: 640, pixels: vec![90; 160 * 120 * 4], timestamp_ms: 0, gpu: None }).unwrap();
        let (stop, from, mut whole) = (Arc::new(AtomicBool::new(false)), Instant::now(), Vec::new());
        let stop_s = stop.clone();
        run_encode_loop(rx, VideoEncoder::new(30, 1_000_000), stop, Arc::new(AtomicBool::new(false)), 30, 1280, 720, |e| {
            if e.is_keyframe { whole.push(from.elapsed()); }
            if whole.len() == 3 { stop_s.store(true, Ordering::Relaxed); }
        });
        drop(tx);
        assert!(whole[2] >= WHOLE * 2 && whole[2] < WHOLE * 3, "{whole:?}");
    }

    #[test]
    fn a_moving_picture_is_sent_whole_every_two_seconds_too() {
        let backend = MockDisplayBackend::new();
        let rx = backend.start_capture("mock-display", DisplayFormat { fps: 30, max_width: 160, max_height: 120, gpu: false }).unwrap();
        let (stop, from, mut whole) = (Arc::new(AtomicBool::new(false)), Instant::now(), Vec::new());
        let stop_s = stop.clone();
        run_encode_loop(rx, VideoEncoder::new(30, 1_000_000), stop, Arc::new(AtomicBool::new(false)), 30, 1280, 720, |e| {
            if e.is_keyframe { whole.push(from.elapsed()); }
            if whole.len() == 3 || from.elapsed() > WHOLE * 4 { stop_s.store(true, Ordering::Relaxed); }
        });
        backend.stop_capture().unwrap();
        assert!(whole.len() == 3 && whole[2] >= WHOLE * 2 && whole[2] < WHOLE * 3, "{whole:?}");
    }

    /// When too much moves for the bitrate the processor's encoder skips pictures. Sent as empty ones they stop a viewer's decoder.
    #[test]
    fn a_skipped_picture_is_not_sent() {
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        let (stop, mut got) = (Arc::new(AtomicBool::new(false)), Vec::new());
        let mut x = 1u32;
        for t in 0..40u64 {
            let pixels = (0..320 * 240 * 4).map(|_| { x ^= x << 13; x ^= x >> 17; x ^= x << 5; x as u8 }).collect();
            tx.send(VideoFrame { width: 320, height: 240, stride: 1280, pixels, timestamp_ms: t * 33, gpu: None }).unwrap();
        }
        drop(tx);
        run_encode_loop(rx, VideoEncoder::new(30, 200_000), stop, Arc::new(AtomicBool::new(false)), 100_000, 1280, 720, |e| got.push((e.is_keyframe, e.data.len())));
        assert!(got.len() < 40, "the encoder skipped none, so this shows nothing: {got:?}");
        assert!(got[0].0 && got.iter().all(|g| g.1 > 0), "{got:?}");
    }

    #[test]
    fn fit_dims_caps_oversize_and_passes_through_small() {
        // Already within bounds → unchanged.
        assert_eq!(fit_dims(1280, 720, 1920, 1080), (1280, 720));
        // 1440p capped to a 720p box, 16:9 preserved, even dims.
        assert_eq!(fit_dims(2560, 1440, 1280, 720), (1280, 720));
        // 4K capped to 1080p.
        assert_eq!(fit_dims(3840, 2160, 1920, 1080), (1920, 1080));
        // An upright window: the larger limit is for its longer side.
        assert_eq!(fit_dims(1080, 1920, 1280, 720), (720, 1280));
        // A very wide screen keeps its height when the width may be more.
        assert_eq!(fit_dims(5120, 1440, 4096, 1080), (3840, 1080));
        assert_eq!(fit_dims(5120, 1440, 1280, 720), (1280, 360));
    }

    #[test]
    fn downscale_produces_a_packed_target_frame() {
        // 4x4 solid red → 2x2; output is packed RGBA at the target size.
        let pixels = [255u8, 0, 0, 255].repeat(4 * 4);
        let frame = VideoFrame { width: 4, height: 4, stride: 16, pixels, timestamp_ms: 7, gpu: None };
        let out = downscale(&frame, 2, 2);
        assert_eq!((out.width, out.height), (2, 2));
        assert_eq!(out.stride, 8);
        assert_eq!(out.pixels.len(), 2 * 2 * 4);
        assert_eq!(out.timestamp_ms, 7);
        assert_eq!(&out.pixels[..4], &[255, 0, 0, 255], "sampled pixel stays red");
    }

    /// Black lines one pixel wide on white, as in small letters: every one of them leaves something behind.
    #[test]
    fn thin_lines_do_not_disappear_when_a_picture_shrinks() {
        let pixels = (0..12 * 12).flat_map(|i| if i % 12 % 2 == 1 { [0u8, 0, 0, 255] } else { [255; 4] }).collect();
        let out = downscale(&VideoFrame { width: 12, height: 12, stride: 48, pixels, timestamp_ms: 0, gpu: None }, 6, 6);
        assert!(out.pixels.chunks(4).all(|p| p[0] == 128 && p[3] == 255), "{:?}", &out.pixels[..24]);
    }
}

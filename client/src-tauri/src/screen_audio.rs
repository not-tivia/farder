//! Screen-audio (game audio) capture seam. The real implementation is WASAPI
//! loopback on Windows (screen_audio_wasapi.rs), of one program, of everything but
//! Farder (so the people in the call do not hear themselves), or of a whole output
//! device; on Linux the same through PulseAudio (screen_audio_pulse.rs). A mock tone only
//! with FARDER_DISPLAY_BACKEND=mock and in tests. Produces 48 kHz MONO PcmChunks
//! (exactly OPUS_FRAME_SAMPLES_MONO per chunk) on an mpsc channel, matching the
//! voice send path's contract.

use crate::audio::PcmChunk;
use std::sync::mpsc;

/// A selectable system output (render) device for loopback capture.
#[derive(Clone, Debug, serde::Serialize)]
pub struct OutputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// A running loopback capture. Dropping/`stop()`-ing it ends the capture thread.
pub trait ScreenAudioCapture: Send {
    /// Stop capturing (idempotent).
    fn stop(&self);
}

/// What goes along with a shared screen or window.
#[derive(Clone, Debug, PartialEq)]
pub enum Sound {
    Nothing,
    /// One program and what it started.
    Program(u32),
    /// All that plays, except Farder with its calls and chat windows.
    NotFarder,
    /// One output with all that plays on it, the call too.
    Device(String),
}

/// From what the person chose: `null` (the usual: the sound of the shared window, or all but Farder with a screen), "none",
/// "others", "window:<n>" (only the program of that window), or the id of an output device. `program`: which one the shared window, or
/// that one, belongs to.
pub fn choose(choice: Option<&str>, window: bool, program: Option<u32>) -> Sound {
    match choice {
        Some("none") => Sound::Nothing,
        Some(id) if id.starts_with("window:") => Sound::Program(program.unwrap_or(0)),
        // Not known whose window it is: 0 is no program and gives an error for the person. Never more sound than was asked for.
        None if window => Sound::Program(program.unwrap_or(0)),
        None | Some("others") => Sound::NotFarder,
        Some(id) => Sound::Device(id.to_string()),
    }
}

/// One sound out of the channels of a frame (up to 7.1, in the order of Windows: front left and right, centre, deep, back, sides).
/// Asking Windows for two channels of an eight-channel output makes everything much quieter.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn to_mono(frame: &[f32]) -> f32 {
    let at = |i: usize| frame.get(i).copied().unwrap_or(0.0);
    let around = 0.707 * (at(4) + at(5) + at(6) + at(7));
    (0.5 * (at(0) + at(1) + around) + 0.707 * at(2)).clamp(-1.0, 1.0)
}

/// Never what a person gets: a tone instead of their sound.
fn mock() -> bool { cfg!(test) || std::env::var("FARDER_DISPLAY_BACKEND").as_deref() == Ok("mock") }

/// List output devices available for loopback capture (for the picker).
pub fn list_output_devices() -> Result<Vec<OutputDevice>, String> {
    #[cfg(windows)]
    if !cfg!(test) { return crate::screen_audio_wasapi::list_output_devices(); }
    if mock() { return Ok(vec![OutputDevice { id: "mock".into(), name: "Mock Output".into(), is_default: true }]); }
    #[cfg(target_os = "linux")]
    { crate::screen_audio_pulse::list_output_devices() }
    #[cfg(not(target_os = "linux"))]
    { Ok(vec![]) }
}

/// Start capturing. An error here is one of the start itself, for the person to see: the sound is never replaced by another one.
/// Delivers 48 kHz mono PcmChunks of OPUS_FRAME_SAMPLES_MONO samples each.
pub fn start_capture(sound: Sound) -> Result<(Box<dyn ScreenAudioCapture>, mpsc::Receiver<PcmChunk>), String> {
    #[cfg(windows)]
    if !cfg!(test) { return crate::screen_audio_wasapi::start_capture(sound); }
    if mock() { return start_mock_capture(); }
    #[cfg(target_os = "linux")]
    { crate::screen_audio_pulse::start_capture(sound) }
    #[cfg(not(target_os = "linux"))]
    { let _ = sound; Err("sound cannot be shared on this computer yet".into()) }
}

fn start_mock_capture() -> Result<(Box<dyn ScreenAudioCapture>, mpsc::Receiver<PcmChunk>), String> {
    use crate::opus_codec::{OPUS_FRAME_SAMPLES_MONO, OPUS_SAMPLE_RATE};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    struct MockCap { stop: Arc<AtomicBool> }
    impl ScreenAudioCapture for MockCap { fn stop(&self) { self.stop.store(true, Ordering::Relaxed); } }

    let (tx, rx) = mpsc::channel::<PcmChunk>();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_t = stop.clone();
    std::thread::spawn(move || {
        let mut phase = 0.0f32;
        while !stop_t.load(Ordering::Relaxed) {
            let mut samples = Vec::with_capacity(OPUS_FRAME_SAMPLES_MONO);
            for _ in 0..OPUS_FRAME_SAMPLES_MONO {
                samples.push((phase).sin() * 0.3);
                phase += 2.0 * std::f32::consts::PI * 440.0 / OPUS_SAMPLE_RATE as f32;
            }
            if tx.send(PcmChunk { samples, timestamp_ms: 0 }).is_err() { break; }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    });
    Ok((Box::new(MockCap { stop }), rx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opus_codec::OPUS_FRAME_SAMPLES_MONO;
    use std::time::Duration;

    #[test]
    fn capture_delivers_mono_frames_of_the_right_size() {
        let (cap, rx) = start_capture(Sound::NotFarder).expect("capture starts");
        let chunk = rx.recv_timeout(Duration::from_secs(2)).expect("a chunk arrives");
        assert_eq!(chunk.samples.len(), OPUS_FRAME_SAMPLES_MONO, "must be one 20ms mono frame");
        cap.stop();
    }

    #[test]
    fn the_sound_that_goes_along() {
        assert_eq!(choose(None, true, Some(7)), Sound::Program(7), "a window: its own sound");
        assert_eq!(choose(None, false, None), Sound::NotFarder, "a screen: all but the call");
        assert_eq!(choose(Some("others"), true, Some(7)), Sound::NotFarder);
        assert_eq!(choose(None, true, None), Sound::Program(0), "never more than was asked for");
        assert_eq!(choose(Some("window:5"), false, Some(9)), Sound::Program(9), "a screen, with the sound of one program");
        assert_eq!(choose(Some("window:5"), false, None), Sound::Program(0), "its window is gone: never everything instead");
        assert_eq!(choose(Some("none"), true, Some(7)), Sound::Nothing);
        assert_eq!(choose(Some("{0.0.0}.{x}"), true, Some(7)), Sound::Device("{0.0.0}.{x}".into()));
    }

    #[test]
    fn stereo_and_eight_channels_are_as_loud_in_one() {
        assert_eq!(to_mono(&[0.4, 0.4]), 0.4);
        assert_eq!(to_mono(&[0.4, 0.4, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]), 0.4);
        assert!(to_mono(&[0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0]) > 0.3, "speech in the centre is there");
        assert_eq!(to_mono(&[1.0; 8]), 1.0);
    }

    #[test]
    fn lists_at_least_one_output_device() {
        let devices = list_output_devices().expect("enumerate");
        assert!(!devices.is_empty(), "must list at least one output device");
    }
}

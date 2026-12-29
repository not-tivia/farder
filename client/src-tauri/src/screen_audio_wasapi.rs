//! Windows WASAPI loopback capture for screen/game audio: of a program, of everything
//! but Farder ("process loopback", Windows 10 from 2004), or of an output device.
//! 48 kHz f32, then to mono in chunks of OPUS_FRAME_SAMPLES_MONO. Tried for real by
//! scripts/selftest/game-sound.

use crate::audio::PcmChunk;
use crate::opus_codec::{OPUS_FRAME_SAMPLES_MONO, OPUS_SAMPLE_RATE};
use crate::screen_audio::{to_mono, OutputDevice, ScreenAudioCapture, Sound};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;
use wasapi::*;

/// The eight speakers of 7.1: front left and right, centre, deep, back left and right, side left and right.
const SURROUND: u32 = 0x63F;

pub fn list_output_devices() -> Result<Vec<OutputDevice>, String> {
    initialize_mta().ok().map_err(|e| format!("COM init: {e}"))?;
    let enumerator = DeviceEnumerator::new().map_err(|e| e.to_string())?;
    let default_id = enumerator
        .get_default_device(&Direction::Render)
        .ok()
        .and_then(|d| d.get_id().ok());
    let collection = enumerator
        .get_device_collection(&Direction::Render)
        .map_err(|e| e.to_string())?;
    let n = collection.get_nbr_devices().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for i in 0..n {
        if let Ok(device) = collection.get_device_at_index(i) {
            let name = device.get_friendlyname().unwrap_or_else(|_| "<unknown>".into());
            if let Ok(id) = device.get_id() {
                let is_default = Some(&id) == default_id.as_ref();
                out.push(OutputDevice { id, name, is_default });
            }
        }
    }
    Ok(out)
}

struct WasapiCapture { stop: Arc<AtomicBool> }
impl ScreenAudioCapture for WasapiCapture {
    fn stop(&self) { self.stop.store(true, Ordering::Relaxed); }
}

pub fn start_capture(sound: Sound) -> Result<(Box<dyn ScreenAudioCapture>, mpsc::Receiver<PcmChunk>), String> {
    let (tx, rx) = mpsc::channel::<PcmChunk>();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_t = stop.clone();
    // Whether it began is known before the share goes on: the person has to hear about it.
    let (began, told) = mpsc::channel::<Result<(), String>>();
    std::thread::spawn(move || {
        let r = capture_loop(sound, &tx, &stop_t, &began);
        if let Err(e) = &r { eprintln!("[screen_audio] capture loop ended: {e}"); }
        let _ = began.send(r);
    });
    match told.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => Ok((Box::new(WasapiCapture { stop }), rx)),
        Ok(Err(e)) => Err(e),
        Err(_) => { stop.store(true, Ordering::Relaxed); Err("Windows did not answer".into()) }
    }
}

fn output(id: &str) -> Result<Device, String> {
    let collection = DeviceEnumerator::new().and_then(|e| e.get_device_collection(&Direction::Render)).map_err(|e| e.to_string())?;
    (0..collection.get_nbr_devices().map_err(|e| e.to_string())?).filter_map(|i| collection.get_device_at_index(i).ok())
        .find(|d| d.get_id().ok().as_deref() == Some(id)).ok_or_else(|| "that output is no longer there".into())
}

fn capture_loop(sound: Sound, tx: &mpsc::Sender<PcmChunk>, stop: &AtomicBool, began: &mpsc::Sender<Result<(), String>>) -> Result<(), String> {
    let e = |e: WasapiError| e.to_string();
    initialize_mta().ok().map_err(|e| format!("COM init: {e}"))?;
    let (mut client, channels, mask) = match &sound {
        Sound::Program(0) => return Err("Farder could not tell which program that window belongs to".into()),
        Sound::Program(pid) if *pid == std::process::id() => return Err("that is Farder itself, and your friends would hear their own voices".into()),
        Sound::Nothing => return Err("no sound chosen".into()),
        Sound::Program(pid) => (AudioClient::new_application_loopback_client(*pid, true).map_err(e)?, 8, Some(SURROUND)),
        // Farder with all it started: its calls, its pages, and the chat windows of other services.
        Sound::NotFarder => (AudioClient::new_application_loopback_client(std::process::id(), false).map_err(e)?, 8, Some(SURROUND)),
        Sound::Device(id) => {
            let c = output(id)?.get_iaudioclient().map_err(e)?;
            let mix = c.get_mixformat().map_err(e)?;
            let n = mix.get_nchannels() as usize;
            (c, n, if n <= 2 { None } else { Some(mix.get_dwchannelmask()) })
        }
    };
    let format = WaveFormat::new(32, 32, &SampleType::Float, OPUS_SAMPLE_RATE as usize, channels, mask);
    client.initialize_client(&format, &Direction::Capture, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 }).map_err(e)?;
    let event = client.set_get_eventhandle().map_err(e)?;
    let capture = client.get_audiocaptureclient().map_err(e)?;
    client.start_stream().map_err(e)?;
    let _ = began.send(Ok(()));

    let mut bytes: VecDeque<u8> = VecDeque::new();
    let mut mono: Vec<f32> = Vec::with_capacity(OPUS_FRAME_SAMPLES_MONO);
    let mut frame = vec![0f32; channels];
    while !stop.load(Ordering::Relaxed) {
        // With nothing playing no event comes: the time (ms) is how soon `stop` is seen.
        let _ = event.wait_for_event(200);
        while capture.get_next_packet_size().map_err(e)?.unwrap_or(0) > 0 {
            capture.read_from_device_to_deque(&mut bytes).map_err(e)?;
        }
        while bytes.len() >= channels * 4 {
            for x in frame.iter_mut() { *x = f32::from_le_bytes([(); 4].map(|_| bytes.pop_front().unwrap_or(0))); }
            mono.push(to_mono(&frame));
            if mono.len() == OPUS_FRAME_SAMPLES_MONO {
                let samples = std::mem::replace(&mut mono, Vec::with_capacity(OPUS_FRAME_SAMPLES_MONO));
                if tx.send(PcmChunk { samples, timestamp_ms: 0 }).is_err() { return Ok(()); }
            }
        }
    }
    let _ = client.stop_stream();
    Ok(())
}

//! Farder's own capture of a shared screen's sound, tried with real programs and real outputs of this computer. Windows only.
//! It plays very quiet tones: 440 Hz itself (as Farder does with a call), 660 Hz from a child (as a page of Farder does), and 880 Hz
//! from a program that is not Farder's (the game). Then it listens the way Farder does, and says which of them are in there.
//!   cargo run        on every output
#![allow(dead_code)]
#[path = "../../../../client/src-tauri/src/screen_audio.rs"]
mod screen_audio;
#[path = "../../../../client/src-tauri/src/screen_audio_wasapi.rs"]
mod screen_audio_wasapi;
mod audio { pub struct PcmChunk { pub samples: Vec<f32>, pub timestamp_ms: u64 } }
mod opus_codec { pub const OPUS_SAMPLE_RATE: u32 = 48_000; pub const OPUS_FRAME_SAMPLES_MONO: usize = 960; }

use screen_audio::Sound;
use std::{collections::VecDeque, process::Command, time::{Duration, Instant}};
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};
type R<T> = Result<T, Box<dyn std::error::Error>>;
const LEVEL: f32 = 0.003;
const SECS: f32 = 1.0;

fn play(device: &str, hz: f32, secs: u64) -> R<()> {
    let _ = wasapi::initialize_mta();
    let all = DeviceEnumerator::new()?.get_device_collection(&Direction::Render)?;
    let mut found = None;
    for i in 0..all.get_nbr_devices()? { let d = all.get_device_at_index(i)?; if d.get_id()? == device { found = Some(d); } }
    let mut c = found.ok_or("no such output")?.get_iaudioclient()?;
    let mix = c.get_mixformat()?;
    let ch = mix.get_nchannels() as usize;
    c.initialize_client(&WaveFormat::new(32, 32, &SampleType::Float, 48000, ch, if ch <= 2 { None } else { Some(mix.get_dwchannelmask()) }), &Direction::Render, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 200_000 })?;
    let (ev, r) = (c.set_get_eventhandle()?, c.get_audiorenderclient()?);
    c.start_stream()?;
    let (t0, mut n) = (Instant::now(), 0u64);
    while t0.elapsed() < Duration::from_secs(secs) {
        let free = c.get_available_space_in_frames()? as usize;
        let mut q = VecDeque::new();
        for _ in 0..free { let s = (n as f64 * hz as f64 * std::f64::consts::TAU / 48000.0).sin() as f32 * LEVEL; n += 1; for k in 0..ch { q.extend(if k < 2 { s } else { 0.0 }.to_le_bytes()); } }
        if free > 0 { r.write_to_device_from_deque(free, &mut q, None)?; }
        let _ = ev.wait_for_event(200);
    }
    Ok(())
}

/// How loud each of the three tones is in what is captured, as a part of what was played.
fn listen(sound: Sound) -> Result<[f32; 3], String> {
    let (cap, rx) = screen_audio::start_capture(sound)?;
    let (mut n, mut sums) = (0u64, [(0f64, 0f64); 3]);
    let t0 = Instant::now();
    while n < (48000.0 * SECS) as u64 && t0.elapsed() < Duration::from_secs(4) {
        let Ok(c) = rx.recv_timeout(Duration::from_millis(500)) else { continue };
        for x in c.samples {
            for (k, hz) in [440.0, 660.0, 880.0].iter().enumerate() { let w = n as f64 * hz * std::f64::consts::TAU / 48000.0; sums[k].0 += x as f64 * w.sin(); sums[k].1 += x as f64 * w.cos(); }
            n += 1;
        }
    }
    cap.stop();
    Ok(sums.map(|(a, b)| (2.0 * (a * a + b * b).sqrt() / n.max(1) as f64) as f32 / LEVEL))
}

fn main() -> R<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let me = std::env::current_exe()?;
    match a.first().map(String::as_str) {
        Some("play") => return play(&a[1], a[2].parse()?, 9),
        // Starts the "game" and ends at once, so that it is nobody's child any more.
        Some("game") => { println!("{}", Command::new(&me).args(["play", &a[1], "880"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()?.id()); return Ok(()); }
        _ => {}
    }
    // Somebody listening to something meanwhile: "all but Farder" catches that too, as it should, and then the faint tones prove nothing.
    let rest = listen(Sound::NotFarder)?;
    let busy = rest.iter().any(|x| *x > 0.05);
    println!("before any tone, at the three pitches: {:.2} {:.2} {:.2}{}", rest[0], rest[1], rest[2], if busy { "  (another program is playing: \"all but Farder\" cannot be judged now)" } else { "" });
    let mut bad = 0;
    for d in screen_audio::list_output_devices()? {
        // One line and not all of it: the game inherits the pipe, which ends when the tone does.
        let mut starter = Command::new(&me).args(["game", &d.id]).stdout(std::process::Stdio::piped()).spawn()?;
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(starter.stdout.take().ok_or("no pipe")?), &mut line)?;
        let _ = starter.wait();
        let game: u32 = line.trim().parse()?;
        let mut page = Command::new(&me).args(["play", &d.id, "660"]).spawn()?;
        let id = d.id.clone();
        let own = std::thread::spawn(move || { if let Err(e) = play(&id, 440.0, 9) { eprintln!("{e}"); } });
        std::thread::sleep(Duration::from_millis(800));
        for (what, sound, want) in [("all but Farder", Sound::NotFarder, [0., 0., 1.]), ("only the game", Sound::Program(game), [0., 0., 1.]), ("the whole output", Sound::Device(d.id.clone()), [1., 1., 1.])] {
            match listen(sound) {
                Ok(got) => {
                    // A whole output comes after its own volume and effects, so there only: is everything in it?
                    let whole = what == "the whole output";
                    let ok = got.iter().zip(want).all(|(g, w): (&f32, f32)| if whole { *g > 0.02 } else { (g - w).abs() < 0.2 });
                    let unsure = !ok && busy && what == "all but Farder";
                    if !ok && !unsure { bad += 1; }
                    println!("{} {what}: call {:.2}, page {:.2}, game {:.2}  {}", if ok { "PASS" } else if unsure { "UNSURE" } else { "FAIL" }, got[0], got[1], got[2], d.name);
                }
                Err(e) => { bad += 1; println!("FAIL {what}: {e}  {}", d.name); }
            }
        }
        let _ = own.join(); let _ = page.wait();
        std::thread::sleep(Duration::from_millis(600));
    }
    // A program that is gone, or none: said at once, or silent. Never another sound.
    println!("{} no program: {}", if screen_audio::start_capture(Sound::Program(0)).is_err() { "PASS" } else { bad += 1; "FAIL" }, "an error for the person");
    std::process::exit(bad);
}

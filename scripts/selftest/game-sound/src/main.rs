//! Farder's own capture of a shared screen's sound, tried with real programs and real outputs of this computer. Windows only.
//! It plays very quiet tones: 457 Hz itself (as Farder does with a call), 673 Hz from a child (as a page of Farder does), and 911 Hz
//! from a program that is not Farder's (the game). Then it listens the way Farder does, and says which of them are in there.
//! The pitches lie between the notes of music, for somebody listening to something meanwhile.
//!   cargo run        on every output
//!   cargo run old    how loud two channels of a whole output are, the way Farder caught it until 2026-12-27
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
            for (k, hz) in [457.0, 673.0, 911.0].iter().enumerate() { let w = n as f64 * hz * std::f64::consts::TAU / 48000.0; sums[k].0 += x as f64 * w.sin(); sums[k].1 += x as f64 * w.cos(); }
            n += 1;
        }
    }
    cap.stop();
    Ok(sums.map(|(a, b)| (2.0 * (a * a + b * b).sqrt() / n.max(1) as f64) as f32 / LEVEL))
}

fn old(me: &std::path::Path) -> R<()> {
    let _ = wasapi::initialize_mta();
    let all = DeviceEnumerator::new()?.get_device_collection(&Direction::Render)?;
    for i in 0..all.get_nbr_devices()? {
        let d = all.get_device_at_index(i)?;
        let mut game = Command::new(me).args(["play", &d.get_id()?, "911"]).spawn()?;
        std::thread::sleep(Duration::from_millis(700));
        let mut c = d.get_iaudioclient()?;
        let ch = c.get_mixformat()?.get_nchannels();
        let (_, period) = c.get_device_period()?;
        c.initialize_client(&WaveFormat::new(32, 32, &SampleType::Float, 48000, 2, None), &Direction::Capture, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: period })?;
        let (ev, cap) = (c.set_get_eventhandle()?, c.get_audiocaptureclient()?);
        c.start_stream()?;
        let (mut q, mut n, mut a, mut b) = (VecDeque::<u8>::new(), 0u64, 0f64, 0f64);
        while n < 48000 {
            let _ = ev.wait_for_event(200);
            while cap.get_next_packet_size()?.unwrap_or(0) > 0 { cap.read_from_device_to_deque(&mut q)?; }
            for f in q.drain(..).collect::<Vec<u8>>().chunks_exact(8) { let x = f32::from_le_bytes([f[0], f[1], f[2], f[3]]) as f64; let w = n as f64 * 911.0 * std::f64::consts::TAU / 48000.0; a += x * w.sin(); b += x * w.cos(); n += 1; }
        }
        let _ = game.kill(); let _ = game.wait();
        println!("the old way: {:.2} of what was played, {ch} channels  {}", 2.0 * (a * a + b * b).sqrt() / n as f64 / LEVEL as f64, d.get_friendlyname()?);
    }
    Ok(())
}

fn main() -> R<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let me = std::env::current_exe()?;
    match a.first().map(String::as_str) {
        Some("play") => return play(&a[1], a[2].parse()?, 9),
        // Starts the "game" and ends at once, so that it is nobody's child any more.
        Some("game") => { println!("{}", Command::new(&me).args(["play", &a[1], "911"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()?.id()); return Ok(()); }
        Some("old") => return old(&me),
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
        let mut page = Command::new(&me).args(["play", &d.id, "673"]).spawn()?;
        let id = d.id.clone();
        let own = std::thread::spawn(move || { if let Err(e) = play(&id, 457.0, 9) { eprintln!("{e}"); } });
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

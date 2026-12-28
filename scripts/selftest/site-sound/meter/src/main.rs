//! Looks at Windows from outside, for ../ways-to-end.ps1. Nothing of Farder is used here on purpose.
//!   list            every WebView2 and Farder sound session and its mixer volume
//!   peak <pid>      how loud that program is over 4 seconds
//!   outputs         a very quiet tone on every output: is the caught copy as loud as what was played?
//!   play <device>   (used by `outputs` and `again`)
//!   again           plays that tone on every output, and listens to everything EXCEPT the program that plays it: heard all the
//!                   same means that another program (a mixer such as SteelSeries Sonar) plays what it gets a second time
use std::{collections::VecDeque, time::{Duration, Instant}};
use wasapi::{AudioClient, DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};
use windows::{core::Interface, Win32::{Media::Audio::*, System::Com::*}};
type R<T> = Result<T, Box<dyn std::error::Error>>;

fn peak(pid: u32, mix: &WaveFormat, secs: f32) -> R<(f32, f32)> {
    let mut c = AudioClient::new_application_loopback_client(pid, true)?;
    // As the output has it: a change of the rate alone would make peaks that were never played.
    let ch = mix.get_nchannels() as usize;
    let f = WaveFormat::new(32, 32, &SampleType::Float, mix.get_samplespersec() as usize, ch, if ch <= 2 { None } else { Some(mix.get_dwchannelmask()) });
    c.initialize_client(&f, &Direction::Capture, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 })?;
    let ev = c.set_get_eventhandle()?;
    let cap = c.get_audiocaptureclient()?;
    c.start_stream()?;
    let (t0, mut q, mut p, mut sum, mut n) = (Instant::now(), VecDeque::new(), 0f32, 0f64, 0u64);
    while t0.elapsed() < Duration::from_secs_f32(secs) {
        let _ = ev.wait_for_event(100);
        while cap.get_next_packet_size()?.unwrap_or(0) > 0 { cap.read_from_device_to_deque(&mut q)?; }
        let b: Vec<u8> = q.drain(..).collect();
        for s in b.chunks_exact(4 * ch) { let x = f32::from_le_bytes([s[0], s[1], s[2], s[3]]); p = p.max(x.abs()); sum += (x * x) as f64; n += 1; }
    }
    Ok((p, (sum / n.max(1) as f64).sqrt() as f32))
}

/// How loud 440 Hz is in what a program (`with`) or everything but that program plays, over some seconds.
fn tone(pid: u32, with: bool, secs: f32) -> R<f32> {
    let mut c = AudioClient::new_application_loopback_client(pid, with)?;
    c.initialize_client(&WaveFormat::new(32, 32, &SampleType::Float, 48000, 2, None), &Direction::Capture, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 })?;
    let ev = c.set_get_eventhandle()?;
    let cap = c.get_audiocaptureclient()?;
    c.start_stream()?;
    let (t0, mut q, mut a, mut b, mut n) = (Instant::now(), VecDeque::new(), 0f64, 0f64, 0u64);
    while t0.elapsed() < Duration::from_secs_f32(secs) {
        let _ = ev.wait_for_event(100);
        while cap.get_next_packet_size()?.unwrap_or(0) > 0 { cap.read_from_device_to_deque(&mut q)?; }
        let bytes: Vec<u8> = q.drain(..).collect();
        for s in bytes.chunks_exact(8) {
            let (x, w) = (f32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64, n as f64 * 440.0 * std::f64::consts::TAU / 48000.0);
            a += x * w.sin(); b += x * w.cos(); n += 1;
        }
    }
    Ok((2.0 * (a * a + b * b).sqrt() / n.max(1) as f64) as f32)
}

fn play(device: &str) -> R<()> {
    let all = DeviceEnumerator::new()?.get_device_collection(&Direction::Render)?;
    let mut found = None;
    for i in 0..all.get_nbr_devices()? { let d = all.get_device_at_index(i)?; if d.get_id()? == device { found = Some(d); } }
    let mut c = found.ok_or("no such output")?.get_iaudioclient()?;
    let mix = c.get_mixformat()?;
    let ch = mix.get_nchannels() as usize;
    let f = WaveFormat::new(32, 32, &SampleType::Float, 48000, ch, if ch <= 2 { None } else { Some(mix.get_dwchannelmask()) });
    c.initialize_client(&f, &Direction::Render, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 200_000 })?;
    let ev = c.set_get_eventhandle()?;
    let r = c.get_audiorenderclient()?;
    c.start_stream()?;
    let (t0, mut n) = (Instant::now(), 0u64);
    while t0.elapsed() < Duration::from_secs(4) {
        let free = c.get_available_space_in_frames()? as usize;
        let mut q = VecDeque::new();
        for _ in 0..free { let s = (n as f32 * 440.0 * std::f32::consts::TAU / 48000.0).sin() * 0.003; n += 1; for k in 0..ch { q.extend(if k < 2 { s } else { 0.0 }.to_le_bytes()); } }
        if free > 0 { r.write_to_device_from_deque(free, &mut q, None)?; }
        let _ = ev.wait_for_event(200);
    }
    Ok(())
}

fn main() -> R<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    wasapi::initialize_mta().ok()?;
    match a.first().map(String::as_str) {
        Some("play") => play(&a[1])?,
        Some("peak") => { let (p, r) = peak(a[1].parse()?, &DeviceEnumerator::new()?.get_default_device(&Direction::Render)?.get_iaudioclient()?.get_mixformat()?, 4.0)?; println!("peak {p:.6} rms {r:.6}"); }
        Some("again") => {
            let all = DeviceEnumerator::new()?.get_device_collection(&Direction::Render)?;
            for i in 0..all.get_nbr_devices()? {
                let d = all.get_device_at_index(i)?;
                let mut c = std::process::Command::new(std::env::current_exe()?).args(["play", &d.get_id()?]).spawn()?;
                std::thread::sleep(Duration::from_millis(700));
                let (own, rest) = (tone(c.id(), true, 1.0), tone(c.id(), false, 1.5));
                let _ = c.kill(); let _ = c.wait();
                println!("the program {:.6}, everything else {:.6}  {}", own?, rest?, d.get_friendlyname()?);
            }
        }
        Some("outputs") => {
            let all = DeviceEnumerator::new()?.get_device_collection(&Direction::Render)?;
            for i in 0..all.get_nbr_devices()? {
                let d = all.get_device_at_index(i)?;
                let (name, id, mix) = (d.get_friendlyname()?, d.get_id()?, d.get_iaudioclient()?.get_mixformat()?);
                let ch = mix.get_nchannels() as usize;
                let mut c = std::process::Command::new(std::env::current_exe()?).args(["play", &id]).spawn()?;
                std::thread::sleep(Duration::from_millis(700));
                let p = peak(c.id(), &mix, 2.0);
                let _ = c.kill(); let _ = c.wait();
                match p { Ok((p, _)) => println!("{} {ch} channels, {} Hz: played 0.003000, caught {p:.6}  {name}", if (p - 0.003).abs() < 0.0001 { "PASS" } else { "FAIL" }, mix.get_samplespersec()), Err(e) => println!("FAIL {name}: {e}") }
            }
        }
        _ => unsafe {
            let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let ds = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for d in 0..ds.GetCount()? {
                let l = ds.Item(d)?.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?.GetSessionEnumerator()?;
                for i in 0..l.GetCount()? {
                    let s: IAudioSessionControl2 = l.GetSession(i)?.cast()?;
                    let id = s.GetSessionIdentifier()?.to_string().unwrap_or_default();
                    let kind = if id.contains("msedgewebview2") { "webview" } else if id.contains("farder-client") { "farder" } else { continue };
                    println!("{kind} {} {:.3} {}", s.GetProcessId().unwrap_or(0), s.cast::<ISimpleAudioVolume>()?.GetMasterVolume()?, s.GetState()?.0);
                }
            }
        },
    }
    Ok(())
}

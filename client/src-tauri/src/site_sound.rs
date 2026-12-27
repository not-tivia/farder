//! Farder's volume and loudness limit for the windows of other services (a Discord call): docs/modules/audio-limit.md.
//!
//! The page is never touched. Windows gives a program's sound to whoever asks for it (process loopback), AFTER that
//! program's volume in the Windows mixer. So: that volume goes down to 0.1%, the copy is made 1000 times louder again, goes
//! through the same limiter as a voice call, and is played on the same output. What is heard is the limited copy.
//!
//! The trap: Windows remembers the mixer volume per program FILE, and every app built on WebView2 is the same file. Left at
//! 0.1%, other apps would start silent, also after a crash of Farder. So right after turning a window down, the normal volume
//! is written once more through a session of Farder's own window: the last one written is the one remembered.
#![cfg_attr(not(windows), allow(dead_code))]

/// The mixer volume of a window while its limited copy is played.
/// So little that even a scream at full scale is out of earshot; the copy loses nothing by it (it is caught as floats).
const HUSH: f32 = 0.001;

/// Turns the caught sound back into what the page played at the volume the person chose (`was`).
/// Louder than a hushed window can be: the volume is not down yet (or was just moved in the mixer), and the real sound is
/// still heard. Made 1000 times louder that would be a bang, so it is left out.
fn undo_hush(packet: &mut [f32], was: f32) {
    if packet.iter().any(|s| !s.is_finite() || s.abs() > HUSH * 1.6) {
        packet.fill(0.0);
        return;
    }
    let gain = was / HUSH;
    for s in packet.iter_mut() { *s *= gain; }
}

/// The volume to go back to. One that is as good as nothing is what an interrupted run left behind, not somebody's choice.
fn chosen(volume: f32) -> f32 {
    if volume.is_finite() && volume > 0.0101 { volume.min(1.0) } else { 1.0 }
}

fn wanted((master, ceiling): (f32, Option<f32>)) -> bool { master != 1.0 || ceiling.is_some() }

/// Is `pid` one of `roots`, or started by one of them (`parents`: child, parent)?
fn root_of(pid: u32, roots: &[u32], parents: &[(u32, u32)]) -> Option<u32> {
    let mut p = pid;
    for _ in 0..8 {
        if roots.contains(&p) { return Some(p); }
        p = parents.iter().find(|(c, _)| *c == p)?.1;
    }
    None
}

#[cfg(not(windows))]
pub fn start(_app: &tauri::AppHandle) {}
#[cfg(not(windows))]
pub fn problem() -> Option<String> { None }
#[cfg(windows)]
pub use win::{problem, site_opened, start};

#[cfg(windows)]
mod win {
    use super::*;
    use std::collections::{HashMap, VecDeque};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tauri::{AppHandle, Manager};
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{
        eRender, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32First, Process32Next, PROCESSENTRY32, TH32CS_SNAPPROCESS};

    /// The browser processes of the services' windows, and of Farder's own.
    static SITES: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    static OWN: AtomicU32 = AtomicU32::new(0);
    static PROBLEM: Mutex<Option<String>> = Mutex::new(None);

    /// Something for the settings to say: the limit is on, but a window plays without it.
    pub fn problem() -> Option<String> { PROBLEM.lock().unwrap_or_else(|e| e.into_inner()).clone() }
    fn set_problem(p: Option<String>) { *PROBLEM.lock().unwrap_or_else(|e| e.into_inner()) = p; }

    pub fn site_opened(browser: u32) {
        let mut s = SITES.lock().unwrap_or_else(|e| e.into_inner());
        if !s.contains(&browser) { s.push(browser); }
    }

    struct Session { pid: u32, device: String, active: bool, volume: ISimpleAudioVolume }

    /// Everything that plays or lately played, on every output.
    fn sessions() -> windows::core::Result<Vec<Session>> {
        let mut out = Vec::new();
        unsafe {
            let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let all = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for d in 0..all.GetCount()? {
                let dev = all.Item(d)?;
                let id = dev.GetId()?;
                let device = id.to_string().unwrap_or_default();
                CoTaskMemFree(Some(id.0 as *const _));
                // One output that cannot be asked must not hide the others.
                let Ok(list) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None).and_then(|m| m.GetSessionEnumerator()) else { continue };
                for i in 0..list.GetCount().unwrap_or(0) {
                    let Ok(s) = list.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
                    let (Ok(pid), Ok(volume)) = (s.GetProcessId(), s.cast()) else { continue };
                    out.push(Session { pid, device: device.clone(), active: s.GetState().is_ok_and(|x| x == AudioSessionStateActive), volume });
                }
            }
        }
        Ok(out)
    }

    fn parents() -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
            let mut p = PROCESSENTRY32 { dwSize: std::mem::size_of::<PROCESSENTRY32>() as u32, ..Default::default() };
            let mut more = Process32First(snap, &mut p).is_ok();
            while more { out.push((p.th32ProcessID, p.th32ParentProcessID)); more = Process32Next(snap, &mut p).is_ok(); }
            let _ = windows::Win32::Foundation::CloseHandle(snap);
        }
        out
    }

    struct Bridge { device: String, stop: Arc<AtomicBool>, thread: std::thread::JoinHandle<()>, began: Instant }

    pub fn start(app: &AppHandle) {
        let app = app.clone();
        let _ = std::thread::Builder::new().name("site-sound".into()).spawn(move || {
            if wasapi::initialize_mta().ok().is_err() { return; }
            let mut bridges: HashMap<u32, Bridge> = HashMap::new();
            loop {
                std::thread::sleep(Duration::from_millis(250));
                let roots = SITES.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let on = wanted(crate::audio_limit::current()) && !roots.is_empty();
                if !on && bridges.is_empty() { set_problem(None); continue; }
                if OWN.load(Ordering::Relaxed) == 0 { find_own(&app); }
                let Ok(all) = sessions() else { continue };
                let up = parents();
                // Numbers of programs are used again: only one that this Farder started is one of its windows.
                let roots: Vec<u32> = roots.into_iter().filter(|r| *r != OWN.load(Ordering::Relaxed) && up.contains(&(*r, std::process::id()))).collect();
                let mine: Vec<&Session> = all.iter().filter(|s| root_of(s.pid, &roots, &up).is_some()).collect();
                bridges.retain(|pid, b| {
                    let here = mine.iter().any(|s| s.pid == *pid && s.device == b.device);
                    let moved = !mine.iter().any(|s| s.pid == *pid && s.device == b.device && s.active) && mine.iter().any(|s| s.pid == *pid && s.active);
                    if !on || !here || moved { b.stop.store(true, Ordering::Relaxed); }
                    // One that failed at once waits a little before the next try.
                    !b.thread.is_finished() || (!b.stop.load(Ordering::Relaxed) && b.began.elapsed() < Duration::from_secs(10))
                });
                if !on { continue; }
                if !mine.iter().any(|s| s.active) { set_problem(None); }
                for s in mine.iter().filter(|s| s.active) {
                    if bridges.contains_key(&s.pid) { continue; }
                    let stop = Arc::new(AtomicBool::new(false));
                    let (pid, device, stop2, app) = (s.pid, s.device.clone(), stop.clone(), app.clone());
                    let t = std::thread::Builder::new().name("site-sound-copy".into()).spawn(move || {
                        match copy(&app, pid, &device, &stop2) {
                            Ok(()) => {}
                            Err(e) => { eprintln!("[site-sound] {e}"); set_problem(Some(e)); }
                        }
                    });
                    if let Ok(thread) = t { bridges.insert(s.pid, Bridge { device: s.device.clone(), stop, thread, began: Instant::now() }); }
                }
            }
        });
    }

    fn find_own(app: &AppHandle) {
        let Some(w) = app.get_webview_window("main") else { return };
        let _ = w.with_webview(|v| unsafe {
            let mut pid = 0u32;
            if v.controller().CoreWebView2().and_then(|c| c.BrowserProcessId(&mut pid)).is_ok() { OWN.store(pid, Ordering::Relaxed); }
        });
    }

    /// Farder's own window plays next to nothing (far below what can be heard) for some seconds, so that it has a session.
    const FAINT: &str = "(()=>{try{const c=new AudioContext(),s=c.createConstantSource(),g=c.createGain();g.gain.value=1e-6;s.connect(g).connect(c.destination);s.start();setTimeout(()=>c.close(),5000)}catch(e){console.warn('[site-sound]',e)}})()";

    /// Down to nearly nothing, without Windows remembering it (see the top). Err: not possible here, and then nothing was turned down.
    fn hush(app: &AppHandle, volume: &ISimpleAudioVolume, device: &str) -> Result<(), String> {
        let own = OWN.load(Ordering::Relaxed);
        if let Some(w) = app.get_webview_window("main") { let _ = w.eval(FAINT); }
        let from = Instant::now();
        let other = loop {
            let found = sessions().ok().and_then(|l| { let up = parents(); l.into_iter().find(|s| s.device == device && root_of(s.pid, &[own], &up).is_some()) });
            if let (Some(s), true) = (found, own != 0) { break s.volume; }
            if from.elapsed() > Duration::from_secs(4) {
                return Err("One of your chat apps plays on another output than Farder, so its loudness is not limited. Let both use the same output.".into());
            }
            std::thread::sleep(Duration::from_millis(60));
        };
        unsafe {
            let normal = chosen(other.GetMasterVolume().map_err(|e| e.to_string())?);
            volume.SetMasterVolume(HUSH, std::ptr::null()).map_err(|e| e.to_string())?;
            // It has to change, or nothing is written.
            let written = other.SetMasterVolume(normal - 0.01, std::ptr::null()).and_then(|_| other.SetMasterVolume(normal, std::ptr::null()));
            if let Err(e) = written { let _ = volume.SetMasterVolume(normal, std::ptr::null()); return Err(e.to_string()); }
        }
        Ok(())
    }

    /// Goes back to the volume it had, whatever ends the copy.
    struct Hushed { volume: ISimpleAudioVolume, was: f32 }
    impl Drop for Hushed {
        fn drop(&mut self) { unsafe { let _ = self.volume.SetMasterVolume(self.was, std::ptr::null()); } }
    }

    /// Catch, limit, play, until `stop` or an error.
    fn copy(app: &AppHandle, pid: u32, device: &str, stop: &AtomicBool) -> Result<(), String> {
        use wasapi::*;
        let e = |e: WasapiError| e.to_string();
        initialize_mta().ok().map_err(|e| e.to_string())?;
        let volume = sessions().map_err(|e| e.to_string())?.into_iter().find(|s| s.pid == pid && s.device == device).ok_or("the sound stopped")?.volume;
        let out_dev = DeviceEnumerator::new().map_err(e)?.get_device(device).map_err(e)?;
        let mut play = out_dev.get_iaudioclient().map_err(e)?;
        // The layout of the output itself: asking for two channels of an eight-channel one gives a quieter copy.
        let mix = play.get_mixformat().map_err(e)?;
        let (ch, rate) = (mix.get_nchannels() as usize, 48_000usize);
        let mask = if ch <= 2 { None } else { Some(mix.get_dwchannelmask()) };
        let format = WaveFormat::new(32, 32, &SampleType::Float, rate, ch, mask);
        play.initialize_client(&format, &Direction::Render, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 200_000 }).map_err(e)?;
        let _play_event = play.set_get_eventhandle().map_err(e)?;
        let speaker = play.get_audiorenderclient().map_err(e)?;
        let mut catch = AudioClient::new_application_loopback_client(pid, true).map_err(e)?;
        catch.initialize_client(&format, &Direction::Capture, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 }).map_err(e)?;
        let caught = catch.set_get_eventhandle().map_err(e)?;
        let mic = catch.get_audiocaptureclient().map_err(e)?;
        catch.start_stream().map_err(e)?;
        play.start_stream().map_err(e)?;

        let was = chosen(unsafe { volume.GetMasterVolume() }.map_err(|e| e.to_string())?);
        hush(app, &volume, device)?;
        let mut hushed = Hushed { volume, was };
        set_problem(None);
        println!("[site-sound] a window's sound goes through the limiter ({ch} channels)");

        let mut limiter = crate::audio_limit::Limiter::new((rate * ch) as u32, 150.0);
        let (mut raw, mut ready): (VecDeque<u8>, VecDeque<u8>) = Default::default();
        let mut looked = Instant::now();
        // 20 ms wait before it starts, so that a late packet is not heard as a crackle; never more than 80 ms behind.
        let (frame, mut filling) = (ch * 4, true);
        let (least, most) = (rate / 50 * frame, rate / 1000 * 80 * frame);
        while !stop.load(Ordering::Relaxed) {
            let _ = caught.wait_for_event(20);
            while mic.get_next_packet_size().map_err(e)?.unwrap_or(0) > 0 {
                mic.read_from_device_to_deque(&mut raw).map_err(e)?;
                let mut packet: Vec<f32> = raw.make_contiguous().chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
                raw.clear();
                undo_hush(&mut packet, hushed.was);
                let (master, ceiling) = crate::audio_limit::current();
                limiter.process(&mut packet, master, ceiling);
                ready.extend(packet.iter().flat_map(|s| s.to_le_bytes()));
            }
            if ready.len() > most { let extra = ready.len() - least; ready.drain(..extra - extra % frame); }
            if filling && ready.len() >= least { filling = false; }
            if !filling {
                let n = (play.get_available_space_in_frames().map_err(e)? as usize).min(ready.len() / frame);
                if n > 0 { speaker.write_to_device_from_deque(n, &mut ready, None).map_err(e)?; } else if ready.is_empty() { filling = true; }
            }
            // Moved in the Windows mixer: that is the volume the person wants, so the copy takes it over.
            if looked.elapsed() > Duration::from_millis(200) {
                looked = Instant::now();
                let now = unsafe { hushed.volume.GetMasterVolume() }.map_err(|e| e.to_string())?;
                if (now - HUSH).abs() > 0.002 && now > HUSH { hushed.was = now; hush(app, &hushed.volume, device)?; }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hushed_window_sounds_as_before_and_a_scream_stops_at_the_ceiling() {
        let mut l = crate::audio_limit::Limiter::new(96_000, 150.0);
        let page: Vec<f32> = (0..9600).map(|i| (i as f32 * 0.06).sin() * if i > 4000 { 1.0 } else { 0.05 }).collect();
        let mut p: Vec<f32> = page.iter().map(|s| s * HUSH).collect();
        undo_hush(&mut p, 1.0);
        for (a, b) in p.iter().zip(&page) { assert!((a - b).abs() < 1e-4); }
        l.process(&mut p, 1.0, Some(0.1));
        assert!(p.iter().all(|s| s.abs() <= 0.1), "nothing louder than the ceiling, from the first sample of the scream on");
        assert!(p[..4000].iter().zip(&page).all(|(a, b)| (a - b).abs() < 1e-4), "quiet sound is left alone");
    }

    #[test]
    fn sound_that_is_not_hushed_yet_is_never_made_louder() {
        for bad in [0.5, 1.0, 0.002, f32::NAN, f32::INFINITY] {
            let mut p = [0.0001, bad, -0.0001];
            undo_hush(&mut p, 1.0);
            assert_eq!(p, [0.0; 3]);
        }
    }

    #[test]
    fn the_volume_to_go_back_to_is_never_the_hushed_one() {
        assert_eq!([HUSH, 0.0, f32::NAN, 1.0, 0.5].map(chosen), [1.0, 1.0, 1.0, 1.0, 0.5]);
        assert!(!wanted((1.0, None)) && wanted((0.5, None)) && wanted((1.0, Some(0.1))));
    }

    #[test]
    fn a_sound_belongs_to_the_window_that_started_its_process() {
        let parents = [(5, 4), (4, 3), (3, 1), (9, 8), (7, 7)];
        assert_eq!(root_of(5, &[3], &parents), Some(3));
        assert_eq!(root_of(3, &[3], &parents), Some(3));
        assert_eq!((root_of(9, &[3], &parents), root_of(7, &[3], &parents)), (None, None));
    }
}

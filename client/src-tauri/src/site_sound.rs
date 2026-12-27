//! Farder's volume and loudness limit for the windows of other services (a Discord call): docs/modules/audio-limit.md.
//!
//! The page is never touched. Windows gives a program's sound to whoever asks for it (process loopback), AFTER that
//! program's volume in the Windows mixer. So: that volume goes down to 0.1%, the copy is made 1000 times louder again, goes
//! through the same limiter as a voice call, and is played on the same output. What is heard is the limited copy.
//!
//! The trap: Windows remembers the mixer volume per program FILE, and every app built on WebView2 is the same file. Left at
//! 0.1%, other apps would start silent, also after a crash of Farder. So right after turning a window down, the normal volume
//! is written once more through a session of Farder's own window: the last one written is the one remembered. And Windows writes the
//! volume AGAIN when a program ends, so it must be back before that:
//! - Farder ends or the limit goes off: `Hushed` puts it back (`stop` waits for that).
//! - The window ends first (its service is switched off, it crashed): Farder writes the normal volume again afterwards.
//! - Farder is killed: a second small process (`guard`) waits for exactly that and puts it back at once. If the window was
//!   gone already it opens a WebView2 of its own, out of sight, whose session does it.
//! - All of that was impossible (power cut, everything killed): `MARK` is still there, and the next start does it.
#![cfg_attr(not(windows), allow(dead_code))]

/// The mixer volume of a window while its limited copy is played.
/// So little that even a scream at full scale is out of earshot; the copy loses nothing by it (it is caught as floats).
const HUSH: f32 = 0.001;

/// Turns the caught sound back into what the page played at the volume the person chose (`was`).
/// Louder than a hushed window can be (a page may go somewhat over full scale): the volume is not down yet (or was just moved in the mixer), and the real sound is
/// still heard. Made 1000 times louder that would be a bang, so it is left out.
fn undo_hush(packet: &mut [f32], was: f32) {
    if packet.iter().any(|s| !s.is_finite() || s.abs() > HUSH * 4.0) {
        packet.fill(0.0);
        return;
    }
    let gain = was / HUSH;
    for s in packet.iter_mut() { *s *= gain; }
}

/// As good as silent: nobody chose that, an interrupted run left it behind.
const LEFT_BEHIND: f32 = 0.0101;

/// The volume to go back to. One that is as good as nothing is what an interrupted run left behind, not somebody's choice.
fn chosen(volume: f32) -> f32 {
    if volume.is_finite() && volume > LEFT_BEHIND { volume.min(1.0) } else { 1.0 }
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
#[cfg(not(windows))]
pub fn stop() {}
#[cfg(not(windows))]
pub fn guard() -> bool { false }
#[cfg(windows)]
pub use win::{guard, problem, site_opened, start, stop};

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
    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{OpenProcess, WaitForMultipleObjects, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE};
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
            let _ = CloseHandle(snap);
        }
        out
    }

    struct Bridge { device: String, stop: Arc<AtomicBool>, thread: std::thread::JoinHandle<()>, began: Instant }

    /// There from the first volume turned down until all are back.
    fn mark() -> std::path::PathBuf { crate::commands::shared_data_dir().join("sound-hushed") }
    /// The volume to go back to.
    fn marked() -> f32 { std::fs::read_to_string(mark()).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(1.0) }
    fn scratch() -> std::path::PathBuf { std::env::temp_dir().join("farder-sound-repair") }
    static GUARDED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    static HUSHED: AtomicU32 = AtomicU32::new(0);
    static ENDING: AtomicBool = AtomicBool::new(false);

    /// Farder ends: every volume back first.
    pub fn stop() {
        ENDING.store(true, Ordering::Relaxed);
        let from = Instant::now();
        while HUSHED.load(Ordering::Relaxed) > 0 && from.elapsed() < Duration::from_secs(1) { std::thread::sleep(Duration::from_millis(5)); }
    }

    pub fn start(app: &AppHandle) {
        let app = app.clone();
        let _ = std::thread::Builder::new().name("site-sound".into()).spawn(move || {
            if wasapi::initialize_mta().ok().is_err() { return; }
            let _ = std::fs::remove_dir_all(scratch());
            // An earlier run could not put everything back.
            if mark().exists() {
                for _ in 0..5 {
                    std::thread::sleep(Duration::from_secs(3));
                    if let Ok(s) = own_session(&app, None) { put_back(&s.volume, marked()); let _ = std::fs::remove_file(mark()); break; }
                }
            }
            let mut bridges: HashMap<u32, Bridge> = HashMap::new();
            loop {
                std::thread::sleep(Duration::from_millis(250));
                let roots = SITES.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let on = wanted(crate::audio_limit::current()) && !roots.is_empty() && !ENDING.load(Ordering::Relaxed);
                if !on && bridges.is_empty() { set_problem(None); continue; }
                // Before that is known, Farder's own sound could be taken for a service's.
                if OWN.load(Ordering::Relaxed) == 0 { find_own(&app); continue; }
                let Ok(all) = sessions() else { continue };
                let up = parents();
                if roots.contains(&OWN.load(Ordering::Relaxed)) { set_problem(Some("The sound of your chat apps cannot be told apart from Farder's here, so it is not limited.".into())); }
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
                if !roots.is_empty() && !mine.iter().any(|s| s.active) { set_problem(None); }
                for s in mine.iter().filter(|s| s.active) {
                    if bridges.contains_key(&s.pid) { continue; }
                    let stop = Arc::new(AtomicBool::new(false));
                    let (pid, device, stop2, app) = (s.pid, s.device.clone(), stop.clone(), app.clone());
                    let t = std::thread::Builder::new().name("site-sound-copy".into()).spawn(move || {
                        if let Err(e) = copy(&app, pid, &device, &stop2) { eprintln!("[site-sound] {e}"); set_problem(Some(e)); }
                        // It ended with its volume down, and Windows took that down.
                        if mark().exists() && !alive(pid) {
                            if let Ok(s) = own_session(&app, Some(&device)) { rewrite(&s.volume); }
                        }
                        if HUSHED.load(Ordering::Relaxed) == 0 { let _ = std::fs::remove_file(mark()); }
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

    fn open(pid: u32) -> Option<HANDLE> { unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok() } }
    fn ended(h: HANDLE, ms: u32) -> bool { unsafe { WaitForSingleObject(h, ms) == WAIT_OBJECT_0 } }
    fn alive(pid: u32) -> bool { open(pid).is_some_and(|h| { let e = ended(h, 0); unsafe { let _ = CloseHandle(h); } !e }) }

    /// A session of Farder's own window, on this output (or any).
    fn own_session(app: &AppHandle, device: Option<&str>) -> Result<Session, String> {
        if OWN.load(Ordering::Relaxed) == 0 { find_own(app); }
        if let Some(w) = app.get_webview_window("main") { let _ = w.eval(FAINT); }
        let from = Instant::now();
        while from.elapsed() < Duration::from_secs(4) {
            let own = OWN.load(Ordering::Relaxed);
            if own != 0 {
                let up = parents();
                let found = sessions().ok().and_then(|l| l.into_iter().find(|s| device.is_none_or(|d| s.device == d) && root_of(s.pid, &[own], &up).is_some()));
                if let Some(s) = found { return Ok(s); }
            }
            std::thread::sleep(Duration::from_millis(60));
        }
        Err("One of your chat apps plays on another output than Farder, so its loudness is not limited. Let both use the same output.".into())
    }

    /// Makes Windows remember the normal volume. It has to change, or nothing is written.
    fn rewrite(own: &ISimpleAudioVolume) -> bool {
        unsafe {
            let normal = chosen(own.GetMasterVolume().unwrap_or(1.0));
            own.SetMasterVolume(normal - 0.01, std::ptr::null()).and_then(|_| own.SetMasterVolume(normal, std::ptr::null())).is_ok()
        }
    }

    /// Only a volume that was left behind is changed.
    fn put_back(v: &ISimpleAudioVolume, was: f32) {
        unsafe { if v.GetMasterVolume().is_ok_and(|x| x <= LEFT_BEHIND) { let _ = v.SetMasterVolume(chosen(was), std::ptr::null()); } }
    }

    const GUARD: &str = "--sound-guard";

    /// Starts the process that puts things back when this one is killed. Through a second one that ends at once, so that it is
    /// not among this one's children: those are often ended together.
    fn set_guard(pid: u32, device: &str) -> Result<(), String> {
        use std::os::windows::process::CommandExt;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let null = std::process::Stdio::null;
        std::process::Command::new(exe).args([GUARD, "start", &std::process::id().to_string(), &pid.to_string(), device])
            .stdin(null()).stdout(null()).stderr(null()).creation_flags(0x0800_0000).status().map_err(|e| e.to_string())
            .and_then(|s| if s.success() { Ok(()) } else { Err("the guard did not start".into()) })
    }

    /// In `main`, before anything else: true when this process is the guard (or starts it), and is done.
    pub fn guard() -> bool {
        use std::os::windows::process::CommandExt;
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.first().map(String::as_str) != Some(GUARD) { return false; }
        if args.get(1).map(String::as_str) == Some("start") {
            let null = std::process::Stdio::null;
            let ok = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg(GUARD).args(&args[2..])
                .stdin(null()).stdout(null()).stderr(null()).creation_flags(0x0800_0000).spawn());
            std::process::exit(if ok.is_ok() { 0 } else { 1 });
        }
        let (Some(farder), Some(pid), Some(device)) = (args.get(1).and_then(|a| a.parse().ok()), args.get(2).and_then(|a| a.parse::<u32>().ok()), args.get(3)) else { return true };
        // On a thread of its own: this one must stay as it is for the window `repair` may need (COM is set up per thread).
        let device = device.clone();
        let wrong = std::thread::spawn(move || watch(farder, pid, &device)).join().unwrap_or(true);
        if wrong && mark().exists() && repair(marked()) { let _ = std::fs::remove_file(mark()); }
        true
    }

    /// Waits for the end of Farder and puts the volume back. True: too late for that, `repair` has to do it.
    fn watch(farder: u32, pid: u32, device: &str) -> bool {
        // Not found: ended already.
        let (parent, window) = (open(farder), open(pid));
        let _ = wasapi::initialize_mta();
        let volume = sessions().ok().and_then(|l| l.into_iter().find(|s| s.pid == pid && s.device == device)).map(|s| s.volume);
        if let (Some(p), Some(w)) = (parent, window) {
            unsafe { WaitForMultipleObjects(&[p, w], false, INFINITE); }
            // The window alone: Farder is there to see to it.
            if !ended(p, 3000) { return false; }
        } else if parent.is_some_and(|p| !ended(p, 3000)) { return false; }
        if window.is_none_or(|w| ended(w, 0)) { return true; }
        // First the one that is known, it is a race; then any other output the window has moved to.
        if let Some(v) = &volume { put_back(v, marked()); }
        for s in sessions().unwrap_or_default().iter().filter(|s| s.pid == pid) { put_back(&s.volume, marked()); }
        // In time: when the window ends, Windows writes the volume it has then, the normal one.
        let back = volume.as_ref().is_some_and(|v| unsafe { v.GetMasterVolume() }.is_ok_and(|x| x > LEFT_BEHIND));
        if back { let _ = std::fs::remove_file(mark()); }
        !back
    }

    /// A WebView2 of its own, out of sight, for some seconds: a new session starts with the remembered volume, so it shows
    /// whether that is wrong, and can write the right one.
    // (Its folder is in use until this process is gone: the next start of Farder deletes it.)
    fn repair(was: f32) -> bool {
        for k in ["WEBVIEW2_USER_DATA_FOLDER", "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] { std::env::remove_var(k); }
        let data = scratch();
        let done = Arc::new(AtomicBool::new(false));
        let told = done.clone();
        let mut context = crate::context();
        context.config_mut().app.windows.clear();
        let built = tauri::Builder::default().setup(move |app| {
            tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::External("about:blank".parse()?)).data_directory(data).visible(false).focused(false).skip_taskbar(true).build()?;
            let app = app.handle().clone();
            std::thread::spawn(move || {
                let _ = wasapi::initialize_mta();
                for _ in 0..3 {
                    std::thread::sleep(Duration::from_secs(1));
                    if let Ok(s) = own_session(&app, None) { put_back(&s.volume, was); told.store(rewrite(&s.volume), Ordering::Relaxed); std::thread::sleep(Duration::from_millis(300)); break; }
                }
                app.exit(0);
            });
            Ok(())
        }).build(context);
        if let Ok(app) = built { app.run_return(|_, _| {}); }
        done.load(Ordering::Relaxed)
    }

    /// Down to nearly nothing, without Windows remembering it (see the top). Err: not possible here, and then nothing was turned down.
    fn hush(app: &AppHandle, volume: &ISimpleAudioVolume, device: &str) -> Result<(), String> {
        let own = own_session(app, Some(device))?.volume;
        unsafe { volume.SetMasterVolume(HUSH, std::ptr::null()).map_err(|e| e.to_string())?; }
        if rewrite(&own) { Ok(()) } else { Err("Windows did not take the volume".into()) }
    }

    /// Goes back to the volume it had, whatever ends the copy.
    struct Hushed { volume: ISimpleAudioVolume, was: f32 }
    impl Drop for Hushed {
        fn drop(&mut self) {
            unsafe { let _ = self.volume.SetMasterVolume(self.was, std::ptr::null()); }
            HUSHED.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// Not `DeviceEnumerator::get_device`: in wasapi 0.23 it gives Windows the name after freeing it.
    fn output(id: &str) -> Result<wasapi::Device, String> {
        let all = wasapi::DeviceEnumerator::new().and_then(|d| d.get_device_collection(&wasapi::Direction::Render)).map_err(|e| e.to_string())?;
        for i in 0..all.get_nbr_devices().map_err(|e| e.to_string())? {
            if let Ok(d) = all.get_device_at_index(i) { if d.get_id().is_ok_and(|x| x == id) { return Ok(d); } }
        }
        Err("the output is gone".into())
    }

    /// Catch, limit, play, until `stop` or an error.
    fn copy(app: &AppHandle, pid: u32, device: &str, stop: &AtomicBool) -> Result<(), String> {
        use wasapi::*;
        let e = |e: WasapiError| e.to_string();
        initialize_mta().ok().map_err(|e| e.to_string())?;
        let volume = sessions().map_err(|e| e.to_string())?.into_iter().find(|s| s.pid == pid && s.device == device).ok_or("the sound stopped")?.volume;
        let out_dev = output(device)?;
        let mut play = out_dev.get_iaudioclient().map_err(e)?;
        // The layout of the output itself: asking for two channels of an eight-channel one gives a quieter copy.
        let mix = play.get_mixformat().map_err(e)?;
        // And its own rate: turned into another one after the limiter, the sound can end up a little over the ceiling.
        let (ch, rate) = (mix.get_nchannels() as usize, mix.get_samplespersec() as usize);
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
        // In this order: the way back is there before anything is turned down. And no guard where it is not possible at all.
        own_session(app, Some(device))?;
        std::fs::write(mark(), was.to_string()).map_err(|e| e.to_string())?;
        {
            // One for as long as that process plays, however often the limit goes on and off.
            let mut g = GUARDED.lock().unwrap_or_else(|e| e.into_inner());
            g.retain(|p| alive(*p));
            if !g.contains(&pid) { set_guard(pid, device)?; g.push(pid); }
        }
        HUSHED.fetch_add(1, Ordering::Relaxed);
        let mut hushed = Hushed { volume, was };
        hush(app, &hushed.volume, device)?;
        set_problem(None);
        println!("[site-sound] a window's sound goes through the limiter ({ch} channels, {rate} Hz)");

        let mut limiter = crate::audio_limit::Limiter::new((rate * ch) as u32, 150.0);
        let (mut raw, mut ready): (VecDeque<u8>, VecDeque<u8>) = Default::default();
        // What was caught before the volume was down is not for playing.
        let mut from = Instant::now() + Duration::from_millis(60);
        let mut faint = Instant::now();
        // 20 ms wait before it starts, so that a late packet is not heard as a crackle; never more than 80 ms behind.
        let (frame, mut filling) = (ch * 4, true);
        let (least, most) = (rate / 50 * frame, rate / 1000 * 80 * frame);
        while !stop.load(Ordering::Relaxed) && !ENDING.load(Ordering::Relaxed) {
            let _ = caught.wait_for_event(20);
            // Moved in the Windows mixer: that is the volume the person wants, so the copy takes it over. Looked at every time:
            // sound that is not turned down must not be made louder.
            {
                let now = unsafe { hushed.volume.GetMasterVolume() }.map_err(|e| e.to_string())?;
                if (now - HUSH).abs() > 0.002 && now > HUSH { hushed.was = now; let _ = std::fs::write(mark(), now.to_string()); hush(app, &hushed.volume, device)?; from = Instant::now() + Duration::from_millis(60); }
            }
            while mic.get_next_packet_size().map_err(e)?.unwrap_or(0) > 0 {
                mic.read_from_device_to_deque(&mut raw).map_err(e)?;
                let mut packet: Vec<f32> = raw.make_contiguous().chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
                raw.clear();
                if Instant::now() < from { packet.fill(0.0); }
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
            // Farder's own session stays open all the while: when it ends, Windows may remember the turned-down one after all.
            if faint.elapsed() > Duration::from_secs(3) {
                faint = Instant::now();
                if let Some(w) = app.get_webview_window("main") { let _ = w.eval(FAINT); }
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
        for bad in [0.5, 1.0, 0.005, f32::NAN, f32::INFINITY] {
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

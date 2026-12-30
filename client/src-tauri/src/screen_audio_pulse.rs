//! The sound of programs on Linux, through PulseAudio (PipeWire answers to the same questions): of one program, of everything but
//! Farder, or of a whole output. Each playing sound is listened to by itself and mixed here, so what was not chosen never comes in.
//! 48 kHz, one channel, in chunks of OPUS_FRAME_SAMPLES_MONO. See docs/modules/linux.md.

use crate::audio::PcmChunk;
use crate::opus_codec::{OPUS_FRAME_SAMPLES_MONO, OPUS_SAMPLE_RATE};
use crate::screen_audio::{OutputDevice, ScreenAudioCapture, Sound};
use libpulse_binding as pulse;
use pulse::callbacks::ListResult;
use pulse::context::{subscribe::InterestMaskSet, Context, FlagSet, State};
use pulse::def::BufferAttr;
use pulse::mainloop::standard::{IterateResult, Mainloop};
use pulse::operation::{Operation, State as Asked};
use pulse::proplist::{properties::{APPLICATION_NAME, APPLICATION_PROCESS_ID}, Proplist};
use pulse::sample::{Format, Spec};
use pulse::stream::{FlagSet as How, PeekResult, State as Line, Stream};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const CHUNK: Duration = Duration::from_millis((OPUS_FRAME_SAMPLES_MONO as u64) * 1000 / OPUS_SAMPLE_RATE as u64);
/// More than this waiting (100 ms) is thrown away: late sound does not fit the picture.
const MOST: usize = OPUS_FRAME_SAMPLES_MONO * 5;

struct Pulse { main: Mainloop, ctx: Context }

impl Pulse {
    fn open() -> Result<Pulse, String> {
        const NO: &str = "the sound system (PulseAudio or PipeWire) does not answer";
        let mut about = Proplist::new().ok_or("no memory")?;
        let _ = about.set_str(APPLICATION_NAME, "Farder");
        let main = Mainloop::new().ok_or("no memory")?;
        let mut ctx = Context::new_with_proplist(&main, "Farder", &about).ok_or("no memory")?;
        ctx.connect(None, FlagSet::NOFLAGS, None).map_err(|_| NO)?;
        let mut p = Pulse { main, ctx };
        p.until(|p| match p.ctx.get_state() { State::Ready => Some(true), State::Failed | State::Terminated => Some(false), _ => None })
            .filter(|ok| *ok).ok_or(NO)?;
        Ok(p)
    }

    fn turn(&mut self) -> bool {
        loop {
            match self.main.iterate(false) {
                IterateResult::Success(0) => return true,
                IterateResult::Success(_) => {}
                _ => return false,
            }
        }
    }

    fn until<T>(&mut self, mut ready: impl FnMut(&mut Self) -> Option<T>) -> Option<T> {
        let end = Instant::now() + Duration::from_secs(4);
        while Instant::now() < end {
            if !self.turn() { return None; }
            if let Some(t) = ready(self) { return Some(t); }
            std::thread::sleep(Duration::from_millis(2));
        }
        None
    }

    fn answered<C: ?Sized>(&mut self, op: Operation<C>) -> Result<(), String> {
        self.until(|_| (op.get_state() != Asked::Running).then_some(())).ok_or_else(|| "the sound system does not answer".into())
    }

    /// Number, name, description, and the name under which it can be listened to.
    fn outputs(&mut self) -> Result<Vec<(u32, String, String, String)>, String> {
        let all = Rc::new(RefCell::new(Vec::new()));
        let to = all.clone();
        let op = self.ctx.introspect().get_sink_info_list(move |r| if let ListResult::Item(s) = r {
            let t = |x: &Option<std::borrow::Cow<str>>| x.as_deref().unwrap_or_default().to_string();
            to.borrow_mut().push((s.index, t(&s.name), t(&s.description), t(&s.monitor_source_name)));
        });
        self.answered(op)?;
        let all = all.borrow().clone();
        Ok(all)
    }

    /// What is playing now: number, output, process.
    fn playing(&mut self) -> Result<Vec<(u32, u32, Option<u32>)>, String> {
        let number = |p: &Proplist, key: &str| p.get_str(key).and_then(|v| v.parse::<u32>().ok());
        let (clients, sounds) = (Rc::new(RefCell::new(HashMap::new())), Rc::new(RefCell::new(Vec::new())));
        let to = clients.clone();
        // What PipeWire found out by itself counts first: a program in a sandbox does not know its real number.
        let op = self.ctx.introspect().get_client_info_list(move |r| if let ListResult::Item(c) = r {
            if let Some(p) = number(&c.proplist, "pipewire.sec.pid").or_else(|| number(&c.proplist, APPLICATION_PROCESS_ID)) { to.borrow_mut().insert(c.index, p); }
        });
        self.answered(op)?;
        let to = sounds.clone();
        let op = self.ctx.introspect().get_sink_input_info_list(move |r| if let ListResult::Item(s) = r {
            to.borrow_mut().push((s.index, s.sink, s.client, number(&s.proplist, APPLICATION_PROCESS_ID)));
        });
        self.answered(op)?;
        let clients = clients.borrow();
        let all = sounds.borrow().iter().map(|(n, sink, client, own)| (*n, *sink, client.and_then(|c| clients.get(&c).copied()).or(*own))).collect();
        Ok(all)
    }
}

impl Drop for Pulse { fn drop(&mut self) { self.ctx.disconnect(); } }

pub fn list_output_devices() -> Result<Vec<OutputDevice>, String> {
    let mut p = Pulse::open()?;
    let usual = Rc::new(RefCell::new(None));
    let to = usual.clone();
    let op = p.ctx.introspect().get_server_info(move |s| *to.borrow_mut() = s.default_sink_name.as_deref().map(str::to_string));
    p.answered(op)?;
    let usual = usual.borrow().clone();
    Ok(p.outputs()?.into_iter().map(|(_, id, name, _)| OutputDevice { is_default: usual.as_deref() == Some(&id), id, name }).collect())
}

struct Ear { stop: Arc<AtomicBool> }
impl ScreenAudioCapture for Ear { fn stop(&self) { self.stop.store(true, Ordering::Relaxed); } }

pub fn start_capture(sound: Sound) -> Result<(Box<dyn ScreenAudioCapture>, mpsc::Receiver<PcmChunk>), String> {
    match sound {
        Sound::Nothing => return Err("no sound chosen".into()),
        Sound::Program(0) => return Err("Farder could not tell which program that window belongs to".into()),
        Sound::Program(p) if ours(p) => return Err("that is Farder itself, and your friends would hear their own voices".into()),
        _ => {}
    }
    let (tx, rx) = mpsc::channel::<PcmChunk>();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let (began, told) = mpsc::channel::<Result<(), String>>();
    std::thread::spawn(move || {
        let r = listen(sound, &tx, &stopped, &began);
        if let Err(e) = &r { eprintln!("[screen_audio] capture ended: {e}"); }
        let _ = began.send(r);
    });
    match told.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(())) => Ok((Box::new(Ear { stop }), rx)),
        Ok(Err(e)) => Err(e),
        Err(_) => { stop.store(true, Ordering::Relaxed); Err("the sound system does not answer".into()) }
    }
}

struct One { line: Stream, waiting: VecDeque<f32> }

/// `only`: one playing sound; without it all that plays on `from`.
fn hear(p: &mut Pulse, from: &str, only: Option<u32>) -> Result<One, String> {
    let spec = Spec { format: Format::FLOAT32NE, channels: 1, rate: OPUS_SAMPLE_RATE as u32 };
    let mut line = Stream::new(&mut p.ctx, "Sharing sound", &spec, None).ok_or("the sound system refused")?;
    if let Some(n) = only { line.set_monitor_stream(n).map_err(|e| e.to_string().unwrap_or_default())?; }
    let bytes = (OPUS_FRAME_SAMPLES_MONO * 4) as u32;
    let size = BufferAttr { maxlength: u32::MAX, tlength: u32::MAX, prebuf: u32::MAX, minreq: u32::MAX, fragsize: bytes };
    line.connect_record(Some(from), Some(&size), How::ADJUST_LATENCY | How::DONT_INHIBIT_AUTO_SUSPEND).map_err(|e| e.to_string().unwrap_or_default())?;
    Ok(One { line, waiting: VecDeque::new() })
}

impl One {
    fn take_in(&mut self) {
        while let Ok(piece) = self.line.peek() {
            match piece {
                PeekResult::Empty => break,
                PeekResult::Hole(n) => self.waiting.extend(std::iter::repeat_n(0.0, (n / 4).min(MOST))),
                PeekResult::Data(d) => self.waiting.extend(d.chunks_exact(4).map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]]))),
            }
            if self.line.discard().is_err() { break; }
        }
        let late = self.waiting.len().saturating_sub(MOST);
        self.waiting.drain(..late);
    }
}

fn listen(sound: Sound, tx: &mpsc::Sender<PcmChunk>, stop: &AtomicBool, began: &mpsc::Sender<Result<(), String>>) -> Result<(), String> {
    let mut p = Pulse::open()?;
    let mut ears: HashMap<u32, One> = HashMap::new();
    let changed = Rc::new(Cell::new(true));
    if let Sound::Device(id) = &sound {
        let from = p.outputs()?.into_iter().find(|o| o.1 == *id).ok_or("that output is no longer there")?.3;
        ears.insert(0, hear(&mut p, &from, None)?);
    } else {
        let c = changed.clone();
        p.ctx.set_subscribe_callback(Some(Box::new(move |_, _, _| c.set(true))));
        let op = p.ctx.subscribe(InterestMaskSet::SINK_INPUT, |_| {});
        p.answered(op)?;
    }
    let _ = began.send(Ok(()));
    let mut due = Instant::now() + CHUNK;
    while !stop.load(Ordering::Relaxed) {
        if !p.turn() || !matches!(p.ctx.get_state(), State::Ready) { return Err("the sound system went away".into()); }
        if !matches!(sound, Sound::Device(_)) && changed.replace(false) {
            let playing = p.playing()?;
            ears.retain(|n, _| playing.iter().any(|s| s.0 == *n));
            let new: Vec<_> = playing.into_iter().filter(|s| !ears.contains_key(&s.0) && wanted(&sound, s.2)).collect();
            if !new.is_empty() {
                let outputs = p.outputs()?;
                for (n, sink, _) in new {
                    let Some(from) = outputs.iter().find(|o| o.0 == sink).map(|o| o.3.clone()) else { continue };
                    // It may have stopped playing meanwhile.
                    match hear(&mut p, &from, Some(n)) { Ok(e) => { ears.insert(n, e); } Err(e) => eprintln!("[screen_audio] {e}") }
                }
            }
        }
        for e in ears.values_mut() { e.take_in(); }
        if ears.values().any(|e| e.line.get_state() == Line::Failed) {
            if matches!(sound, Sound::Device(_)) { return Err("that output is no longer there".into()); }
            ears.retain(|_, e| e.line.get_state() != Line::Failed);
        }
        while Instant::now() >= due {
            due += CHUNK;
            let mut samples = vec![0f32; OPUS_FRAME_SAMPLES_MONO];
            for e in ears.values_mut() {
                let n = e.waiting.len().min(OPUS_FRAME_SAMPLES_MONO);
                for (to, x) in samples.iter_mut().zip(e.waiting.drain(..n)) { *to += x; }
            }
            for x in &mut samples { *x = x.clamp(-1.0, 1.0); }
            if tx.send(PcmChunk { samples, timestamp_ms: 0 }).is_err() { return Ok(()); }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

/// `None`: the sound system does not know whose it is. That is not Farder: its own sounds say so.
fn wanted(sound: &Sound, whose: Option<u32>) -> bool {
    match (sound, whose) {
        (Sound::NotFarder, None) => true,
        (Sound::NotFarder, Some(p)) => !ours(p),
        (Sound::Program(root), Some(p)) => !ours(p) && above(p).any(|a| a == *root),
        _ => false,
    }
}

/// A process and those that started it, up to the first.
fn above(pid: u32) -> impl Iterator<Item = u32> {
    std::iter::successors(Some(pid), |p| parent(*p)).take_while(|p| *p > 1).take(64)
}

fn parent(pid: u32) -> Option<u32> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name can hold anything, brackets too: what follows the last one is plain.
    s.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok()
}

/// Farder and its pages. Not everything it started: a browser opened by a click on a link is not Farder.
fn ours(pid: u32) -> bool {
    let me = std::process::id();
    let page = |p: u32| std::fs::read_to_string(format!("/proc/{p}/comm")).is_ok_and(|n| n.starts_with("WebKit") || n.starts_with("farder"));
    above(pid).take_while(|p| *p == me || page(*p)).any(|p| p == me)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_and_what_it_started_and_nothing_else() {
        let me = std::process::id();
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        assert!(above(child.id()).any(|p| p == me));
        assert!(!above(me).any(|p| p == child.id()));
        assert!(wanted(&Sound::Program(child.id()), Some(child.id())));
        assert!(!wanted(&Sound::Program(child.id()), Some(me)));
        assert!(!wanted(&Sound::Program(child.id()), None), "never more than was asked for");
        assert!(ours(me) && !ours(child.id()), "what Farder opened is not Farder");
        assert!(!wanted(&Sound::NotFarder, Some(me)) && wanted(&Sound::NotFarder, Some(child.id())) && wanted(&Sound::NotFarder, None));
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn farder_itself_and_an_unknown_program_are_refused() {
        assert!(start_capture(Sound::Program(std::process::id())).is_err());
        assert!(start_capture(Sound::Program(0)).is_err());
    }
}

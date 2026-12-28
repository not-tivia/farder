//! Cleaning up a voice, both ways.
//!
//! The own microphone ([`Cleaner`]): echo removal (WebRTC's AEC3, crate `sonora`), noise removal (RNNoise, crate
//! `nnnoiseless`), then automatic volume (WebRTC's AGC2). The order matters: automatic volume before noise removal
//! would first make the noise louder. Between the last two, [`Detector`] decides whether somebody is talking: that is
//! the noise gate, and the speaking ring. See docs/modules/voice-cleaning.md.
//!
//! What others send ([`Incoming`]): noise removal and the same gate, for people whose own app does not do it.

use crate::opus_codec::OPUS_FRAME_SAMPLES_MONO;
use nnnoiseless::DenoiseState;
use serde::{Deserialize, Serialize};
use sonora::config::{AdaptiveDigital, EchoCanceller, GainController2, HighPassFilter, MaxProcessingRate, Pipeline, TransparentModeType};
use sonora::{AudioProcessing, Config, StreamConfig};
use std::sync::RwLock;

/// Both libraries work on 10 ms at 48 kHz: half of one of our frames.
const TEN_MS: usize = 480;

/// When the microphone's sound is sent in Open Mic. Push-to-talk ignores this: there the key decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendWhen {
    /// When it sounds like a voice.
    Auto,
    /// When it is louder than the sensitivity slider.
    Level,
    Always,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cleaning {
    pub noise: bool,
    pub echo: bool,
    pub auto_volume: bool,
    pub send_when: SendWhen,
    /// Clean what the others send too.
    pub incoming: bool,
}

impl Cleaning {
    pub const DEFAULT: Self = Self { noise: true, echo: true, auto_volume: true, send_when: SendWhen::Auto, incoming: false };
    #[cfg(test)]
    pub const OFF: Self = Self { noise: false, echo: false, auto_volume: false, send_when: SendWhen::Always, incoming: false };
}

impl Default for Cleaning {
    fn default() -> Self {
        Self::DEFAULT
    }
}

static NOW: RwLock<Cleaning> = RwLock::new(Cleaning::DEFAULT);

/// Applies at once, also in a call.
pub fn set(c: Cleaning) {
    *NOW.write().unwrap_or_else(|e| e.into_inner()) = c;
}

pub fn current() -> Cleaning {
    *NOW.read().unwrap_or_else(|e| e.into_inner())
}

pub fn rms(pcm: &[f32]) -> f32 {
    (pcm.iter().map(|x| x * x).sum::<f32>() / pcm.len().max(1) as f32).sqrt()
}

fn engine(config: Config) -> AudioProcessing {
    let mono = StreamConfig::new(48_000, 1);
    // The default works at 32 kHz inside, which cuts everything above 16 kHz.
    let pipeline = Pipeline { maximum_internal_processing_rate: MaxProcessingRate::Rate48kHz, ..Default::default() };
    AudioProcessing::builder().config(Config { pipeline, ..config }).capture_config(mono).render_config(mono).build()
}

fn echo_remover() -> AudioProcessing {
    engine(Config {
        high_pass_filter: Some(HighPassFilter::default()),
        // Hmm: the better of the two ways to notice headphones, where there is nothing to remove (voice-cleaning.md, Limits).
        echo_canceller: Some(EchoCanceller { transparent_mode: TransparentModeType::Hmm, ..Default::default() }),
        ..Default::default()
    })
}

fn volume_control() -> AudioProcessing {
    let adaptive = AdaptiveDigital { initial_gain_db: 8.0, max_gain_db: 30.0, ..Default::default() };
    engine(Config { gain_controller2: Some(GainController2 { adaptive_digital: Some(adaptive), ..Default::default() }), ..Default::default() })
}

fn through(e: &mut AudioProcessing, half: &mut [f32]) {
    let mut out = [0.0f32; TEN_MS];
    if e.process_capture_f32(&[&*half], &mut [&mut out[..]]).is_ok() {
        half.copy_from_slice(&out);
    }
}

/// RNNoise. Returns how sure it is (0 to 1) that this is a voice; `pcm` is replaced only when `apply`.
struct Denoiser(Box<DenoiseState<'static>>);

impl Denoiser {
    fn new() -> Self {
        Self(DenoiseState::new())
    }

    fn run(&mut self, pcm: &mut [f32], apply: bool) -> f32 {
        let mut voice = 0.0f32;
        for half in pcm.chunks_exact_mut(TEN_MS) {
            let mut input = [0.0f32; TEN_MS];
            // It wants the numbers a 16-bit recording has.
            for (i, s) in input.iter_mut().zip(half.iter()) { *i = *s * 32768.0; }
            let mut out = [0.0f32; TEN_MS];
            voice = voice.max(self.0.process_frame(&mut out, &input));
            if apply {
                for (s, o) in half.iter_mut().zip(out) { *s = (o / 32768.0).clamp(-1.0, 1.0); }
            }
        }
        voice
    }
}

/// What the gate needs to know about one frame, measured after noise removal and before automatic volume.
#[derive(Clone, Copy, Debug)]
pub struct Heard {
    pub level: f32,
    pub voice: f32,
    /// How many times louder than the quietest moment of the last seconds, before noise removal.
    pub above: f32,
}

/// The quietest 20 ms of the last ten seconds: what a room sounds like when nobody talks.
struct Floor {
    /// The quietest of each second; the last one is being filled.
    seconds: [f32; 10],
    frames: u32,
}

impl Floor {
    fn new() -> Self { Self { seconds: [f32::MAX; 10], frames: 0 } }

    fn above(&mut self, level: f32) -> f32 {
        if self.frames == 50 { self.seconds.rotate_left(1); self.seconds[9] = f32::MAX; self.frames = 0; }
        self.frames += 1;
        self.seconds[9] = self.seconds[9].min(level);
        level / self.seconds.iter().copied().fold(f32::MAX, f32::min).max(1e-6)
    }
}

/// Cleans the own microphone, 20 ms at a time.
pub struct Cleaner {
    echo: Option<AudioProcessing>,
    denoiser: Denoiser,
    volume: Option<AudioProcessing>,
    played: Vec<f32>,
    /// Before and after echo removal, which turns a steady noise down while somebody else talks and lets it back afterwards.
    raw_floor: Floor,
    floor: Floor,
}

impl Cleaner {
    pub fn new() -> Self {
        Self { echo: None, denoiser: Denoiser::new(), volume: None, played: Vec::new(), raw_floor: Floor::new(), floor: Floor::new() }
    }

    /// `played` is everything that went to the speakers since the last call, in order and without gaps.
    pub fn process(&mut self, frame: &mut [f32], played: &[f32], now: Cleaning) -> Heard {
        debug_assert_eq!(frame.len(), OPUS_FRAME_SAMPLES_MONO);
        let above = self.raw_floor.above(rms(frame));
        if now.echo {
            let e = self.echo.get_or_insert_with(echo_remover);
            self.played.extend_from_slice(played);
            let whole = self.played.len() / TEN_MS * TEN_MS;
            let mut unused = [0.0f32; TEN_MS];
            for ten in self.played[..whole].chunks_exact(TEN_MS) {
                let _ = e.process_render_f32(&[ten], &mut [&mut unused[..]]);
            }
            self.played.drain(..whole);
            for half in frame.chunks_exact_mut(TEN_MS) { through(e, half); }
        } else {
            self.echo = None;
            self.played.clear();
        }
        let above = above.min(self.floor.above(rms(frame)));
        // Also with noise removal off: the automatic gate listens to its verdict.
        let voice = self.denoiser.run(frame, now.noise);
        let heard = Heard { level: rms(frame), voice, above };
        if now.auto_volume {
            let v = self.volume.get_or_insert_with(volume_control);
            for half in frame.chunks_exact_mut(TEN_MS) { through(v, half); }
        } else {
            self.volume = None;
        }
        heard
    }
}

impl Default for Cleaner {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether somebody is talking. Stays "yes" for a moment after the last sound, so that words are not chopped.
#[derive(Default)]
pub struct Detector {
    left: u32,
}

impl Detector {
    /// 300 ms at 20 ms a frame.
    const HOLD: u32 = 15;
    /// How sure noise removal must be that this is a voice. Measured with made speech: 0.4 let typing through, 0.8 cut words over a loud fan.
    const SURE: f32 = 0.6;
    /// -65 dB: below this there is nothing worth sending, whatever it is.
    const SILENT: f32 = 0.000_56;
    /// 3 dB over the quietest moment. Noise removal alone takes a loud, steady hiss for a voice now and then (one hiss in four);
    /// a voice goes up and down, and a hiss does not.
    const RISES: f32 = 1.41;

    pub fn step(&mut self, h: Heard, when: SendWhen, threshold: f32) -> bool {
        let yes = match when {
            SendWhen::Level => h.level > threshold,
            // "Always" sends everything; the ring still shows who talks.
            SendWhen::Auto | SendWhen::Always => h.voice > Self::SURE && h.level > Self::SILENT && h.above > Self::RISES,
        };
        self.left = if yes { Self::HOLD + 1 } else { self.left.saturating_sub(1) };
        self.left > 0
    }

    /// The frame just judged is the last one before silence.
    pub fn closing(&self) -> bool {
        self.left == 1
    }
}

/// Cleans what one other person sends.
pub struct Incoming {
    denoiser: Denoiser,
    detector: Detector,
    floor: Floor,
    gain: f32,
}

impl Incoming {
    /// Between words the sound goes down by 20 dB, not away: a soft first letter the detector misses can still be heard.
    const CLOSED: f32 = 0.1;

    pub fn new() -> Self {
        Self { denoiser: Denoiser::new(), detector: Detector::default(), floor: Floor::new(), gain: Self::CLOSED }
    }

    pub fn process(&mut self, pcm: &mut [f32]) {
        let above = self.floor.above(rms(pcm));
        let voice = self.denoiser.run(pcm, true);
        let open = self.detector.step(Heard { level: rms(pcm), voice, above }, SendWhen::Auto, 0.0);
        let to = if open { 1.0 } else { Self::CLOSED };
        ramp(pcm, self.gain, to);
        self.gain = to;
    }
}

impl Default for Incoming {
    fn default() -> Self {
        Self::new()
    }
}

/// Multiplies by a gain that moves evenly from `from` to `to`: a jump would click.
pub fn ramp(pcm: &mut [f32], from: f32, to: f32) {
    if from == 1.0 && to == 1.0 { return; }
    let n = pcm.len().max(1) as f32;
    for (i, s) in pcm.iter_mut().enumerate() { *s *= from + (to - from) * (i as f32 + 1.0) / n; }
}

/// A finished recording (mono, 48 kHz) as the others would hear it. For the microphone test; there is no echo in it.
pub fn clean_recording(pcm: &mut Vec<f32>, now: Cleaning, push_to_talk: bool, threshold: f32) {
    pcm.truncate(pcm.len() / OPUS_FRAME_SAMPLES_MONO * OPUS_FRAME_SAMPLES_MONO);
    let (mut cleaner, mut detector, mut was) = (Cleaner::new(), Detector::default(), false);
    let gated = !push_to_talk && now.send_when != SendWhen::Always;
    for frame in pcm.chunks_exact_mut(OPUS_FRAME_SAMPLES_MONO) {
        let heard = cleaner.process(frame, &[], Cleaning { echo: false, ..now });
        let open = detector.step(heard, now.send_when, threshold) || !gated;
        ramp(frame, if was { 1.0 } else { 0.0 }, if open { 1.0 } else { 0.0 });
        was = open;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    const F: usize = OPUS_FRAME_SAMPLES_MONO;

    /// Something with the shape of speech, from numbers only: a buzzing voice whose vowels change four times a second,
    /// with a pause of 0.6 s after every 1.8 s. Noise removal takes it for a voice. The breath in it matters: a buzz alone
    /// repeats so exactly that echo removal cannot tell one moment from the next, which no real voice does.
    pub fn speech(seconds: f32, pitch: f32) -> Vec<f32> {
        let vowels = [[730.0f32, 1090.0, 2440.0], [270.0, 2290.0, 3010.0], [570.0, 840.0, 2410.0], [530.0, 1840.0, 2480.0], [300.0, 870.0, 2240.0]];
        let breath = hiss((seconds * 48_000.0) as usize, 0.12);
        let mut phase = 0.0f32;
        let mut state = [[0.0f32; 2]; 3];
        let mut out: Vec<f32> = (0..(seconds * 48_000.0) as usize).map(|i| {
            let t = i as f32 / 48_000.0;
            let part = t * 4.0;
            let vowel = vowels[part as usize % vowels.len()];
            phase += pitch * (1.0 + 0.12 * (t * 5.0).sin()) / 48_000.0;
            let buzz = breath[i] + if phase >= 1.0 { phase -= 1.0; 1.0 } else { 0.0 };
            let mut s = 0.0;
            for (k, st) in state.iter_mut().enumerate() {
                let r = (-std::f32::consts::PI * (60.0 + 40.0 * k as f32) / 48_000.0).exp();
                let y = buzz + 2.0 * r * (std::f32::consts::TAU * vowel[k] / 48_000.0).cos() * st[0] - r * r * st[1];
                *st = [y, st[0]];
                s += y / (1.0 + k as f32);
            }
            let pause = t % 2.4 > 1.8;
            if pause { 0.0 } else { s * (part.fract() * std::f32::consts::PI).sin().max(0.15) }
        }).collect();
        let peak = out.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        for s in &mut out { *s *= 0.4 / peak; }
        out
    }

    /// Hiss, the same every time.
    pub fn hiss(n: usize, loud: f32) -> Vec<f32> {
        hiss_of(0, n, loud)
    }

    fn hiss_of(seed: u64, n: usize, loud: f32) -> Vec<f32> {
        let mut x = 88_172_645_463_325_252u64 ^ seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; ((x >> 40) as f32 / 8_388_608.0 - 1.0) * loud }).collect()
    }

    fn db(pcm: &[f32]) -> f32 { 20.0 * (rms(pcm) + 1e-9).log10() }

    fn clean(mic: &[f32], far: &[f32], now: Cleaning) -> (Vec<f32>, Vec<bool>) {
        let (mut c, mut d) = (Cleaner::new(), Detector::default());
        let (mut out, mut open) = (Vec::new(), Vec::new());
        for (k, f) in mic.chunks_exact(F).enumerate() {
            let mut f = f.to_vec();
            let h = c.process(&mut f, far.get(k * F..(k + 1) * F).unwrap_or(&[]), now);
            open.push(d.step(h, now.send_when, 0.008));
            out.extend(f);
        }
        (out, open)
    }

    #[test]
    fn everything_off_changes_nothing() {
        let mic = speech(1.0, 120.0);
        let (out, _) = clean(&mic, &[], Cleaning::OFF);
        assert_eq!(out, mic);
    }

    #[test]
    fn hiss_goes_down_and_the_voice_stays() {
        let voice = speech(9.6, 120.0);
        let mic: Vec<f32> = voice.iter().zip(hiss(voice.len(), 0.03)).map(|(a, b)| a + b).collect();
        let (out, _) = clean(&mic, &[], Cleaning { noise: true, ..Cleaning::OFF });
        // The last pause (9.0 to 9.6 s) and the words before it (7.2 to 9.0 s).
        let part = |v: &[f32], a: f32, b: f32| db(&v[(a * 48_000.0) as usize..(b * 48_000.0) as usize]);
        assert!(part(&out, 9.2, 9.5) < part(&mic, 9.2, 9.5) - 15.0, "{} -> {}", part(&mic, 9.2, 9.5), part(&out, 9.2, 9.5));
        assert!(part(&out, 7.3, 8.9) > part(&voice, 7.3, 8.9) - 4.0, "{} -> {}", part(&voice, 7.3, 8.9), part(&out, 7.3, 8.9));
    }

    #[test]
    fn the_automatic_gate_opens_for_a_voice_and_not_for_hiss() {
        let (_, open) = clean(&hiss(48_000 * 4, 0.05), &[], Cleaning::DEFAULT);
        assert!(open[50..].iter().filter(|o| **o).count() < 5, "hiss opened it");
        // One hiss proves little: about one in four opened it before `Detector::RISES`.
        for seed in 1..=40 {
            for loud in [0.01, 0.046, 0.15] {
                let (_, open) = clean(&hiss_of(seed, F * 300, loud), &[], Cleaning::DEFAULT);
                assert!(open.iter().all(|o| !*o), "hiss {seed} at {loud} opened it at {:?}", open.iter().position(|o| *o));
            }
        }
        let (_, open) = clean(&speech(4.8, 120.0), &[], Cleaning::DEFAULT);
        assert!(open[50..90].iter().all(|o| *o), "shut during speech");
        assert!(!open[115], "still open 0.5 s after the last word");
    }

    /// Echo removal turns the hiss down while the other one talks and lets it back afterwards: that is not somebody talking.
    #[test]
    fn hiss_stays_out_while_the_other_one_talks() {
        let mut bad = Vec::new();
        for seed in 1..=15 {
            for loud in [0.01, 0.046, 0.15] {
                let far = speech(12.0, 100.0 + seed as f32 * 3.0);
                let (_, open) = clean(&hiss_of(seed, F * 600, loud), &far, Cleaning::DEFAULT);
                let n = open.iter().filter(|o| **o).count();
                if n > 0 { bad.push((seed, loud, n)); }
            }
        }
        assert!(bad.is_empty(), "{} of 45 opened it: {bad:?}", bad.len());
    }

    /// What the rule costs in words, over a noise from none to as loud as the voice: hardly anything.
    #[test]
    fn a_voice_over_hiss_still_opens_the_gate() {
        for (noise, may_lose) in [(0.0, 0.03), (0.01, 0.03), (0.03, 0.05), (0.06, 0.1)] {
            let (mut with, mut without) = (0, 0);
            for (seed, pitch) in [100.0, 120.0, 170.0, 220.0].into_iter().enumerate() {
                let voice = speech(9.6, pitch);
                let mic: Vec<f32> = voice.iter().zip(hiss_of(seed as u64 + 1, voice.len(), noise)).map(|(a, b)| a + b).collect();
                let (mut c, mut new, mut old) = (Cleaner::new(), Detector::default(), Detector::default());
                for f in mic.chunks_exact(F) {
                    let h = c.process(&mut f.to_vec(), &[], Cleaning::DEFAULT);
                    with += new.step(h, SendWhen::Auto, 0.0) as u32;
                    without += old.step(Heard { above: 99.0, ..h }, SendWhen::Auto, 0.0) as u32;
                }
            }
            println!("noise {noise}: open for {with} frames, {without} without the rule");
            assert!(without > 800 && with as f32 >= without as f32 * (1.0 - may_lose), "noise {noise}: {with} of {without}");
        }
    }

    #[test]
    fn the_slider_decides_when_it_is_asked_to() {
        let level = Cleaning { send_when: SendWhen::Level, ..Cleaning::OFF };
        assert!(clean(&hiss(48_000, 0.05), &[], level).1.iter().all(|o| *o), "louder than the slider");
        assert!(clean(&hiss(48_000, 0.005), &[], level).1.iter().all(|o| !*o), "quieter than the slider");
    }

    #[test]
    fn a_quiet_voice_gets_louder_and_a_loud_one_never_passes_full_scale() {
        let v = Cleaning { auto_volume: true, ..Cleaning::OFF };
        let quiet: Vec<f32> = speech(12.0, 120.0).iter().map(|s| s * 0.1).collect();
        let (out, _) = clean(&quiet, &[], v);
        let last = 48_000 * 10..48_000 * 11;
        assert!(db(&out[last.clone()]) > db(&quiet[last.clone()]) + 8.0, "{} -> {}", db(&quiet[last.clone()]), db(&out[last]));
        let (out, _) = clean(&speech(6.0, 120.0).iter().map(|s| s * 2.4).collect::<Vec<_>>(), &[], v);
        assert!(out.iter().all(|s| s.abs() <= 1.0));
    }

    #[test]
    fn others_noise_is_turned_down_and_their_voice_is_not() {
        let voice = speech(9.6, 200.0);
        let mut got: Vec<f32> = voice.iter().zip(hiss(voice.len(), 0.02)).map(|(a, b)| a + b).collect();
        let before = db(&got[48_000 * 92 / 10..48_000 * 95 / 10]);
        let mut i = Incoming::new();
        for f in got.chunks_exact_mut(F) { i.process(f); }
        assert!(db(&got[48_000 * 92 / 10..48_000 * 95 / 10]) < before - 25.0);
        let words = 48_000 * 73 / 10..48_000 * 89 / 10;
        assert!(db(&got[words.clone()]) > db(&voice[words]) - 4.0);
    }

    #[test]
    fn a_recording_is_silent_between_words() {
        let mut r: Vec<f32> = speech(4.8, 120.0).iter().zip(hiss(48_000 * 5, 0.03)).map(|(a, b)| a + b).collect();
        clean_recording(&mut r, Cleaning::DEFAULT, false, 0.008);
        assert!(r[48_000 * 46 / 10..48_000 * 475 / 100].iter().all(|s| *s == 0.0));
        assert!(db(&r[48_000 * 25 / 10..48_000 * 4]) > -40.0);
    }

    /// Echo removal is on for everyone, so it must not take away the voice of somebody with headphones. (The friend is
    /// 0.8 s ahead: two made voices saying the same vowels together are taken for an echo. Real ones say different things.)
    #[test]
    fn with_headphones_the_gate_opens_while_a_friend_talks() {
        let (_, open) = clean(&speech(9.6, 120.0), &speech(10.4, 210.0)[48_000 * 8 / 10..], Cleaning::DEFAULT);
        // The words from 7.2 to 9.0 s.
        let yes = open[365..445].iter().filter(|o| **o).count();
        assert!(yes >= 76, "{yes} of 80 frames");
    }

    /// How much of a processor core it costs in this kind of build: `cargo test --lib -- --ignored --nocapture cost`.
    #[test]
    #[ignore]
    fn cost() {
        let (mic, far) = (speech(10.0, 120.0), speech(10.0, 210.0));
        let t = std::time::Instant::now();
        clean(&mic, &far, Cleaning::DEFAULT);
        println!("own microphone: {:.1}% of a core", t.elapsed().as_secs_f32() * 10.0);
        let t = std::time::Instant::now();
        let mut i = Incoming::new();
        for f in far.clone().chunks_exact_mut(F) { i.process(f); }
        println!("one other person: {:.1}% of a core", t.elapsed().as_secs_f32() * 10.0);
    }

    /// The real mixer and send task with a room in between: what a friend says comes out of the speakers and 90 ms later
    /// into the microphone. Real time, because the queue to the speakers (delay!) is part of what is tested.
    #[test]
    fn a_friend_does_not_hear_themselves_back() {
        use crate::audio::{AudioBackend, AudioFormat, MockAudioBackend, PcmChunk, Played};
        use crate::voice::{gate::GateMode, mixer, recv::PeerPcmRing, send};
        use std::sync::{atomic::{AtomicBool, AtomicU32}, mpsc, Arc, Mutex};
        let sent_with = |now: Cleaning| -> (usize, f32) {
            const SECONDS: usize = 8;
            let friend = speech(SECONDS as f32, 210.0);
            let ring = Arc::new(PeerPcmRing::new(SECONDS * 50 + 10));
            for f in friend.chunks_exact(F) { ring.push_frame(f); }
            let rings: mixer::PeerRings = Default::default();
            rings.lock().unwrap().insert([1; 16], (ring, Arc::new(AtomicU32::new(1.0f32.to_bits()))));
            let (speakers, played, room) = (MockAudioBackend::new(), Arc::new(Played::default()), Arc::new(Played::default()));
            let format = AudioFormat { sample_rate: 48_000, channels: 1, samples_per_chunk: F };
            // Two listeners at the speakers: echo removal, and the air in the room.
            let card = speakers.start_playback(None, format, room.clone()).unwrap();
            let mix = std::thread::spawn({ let r = rings.clone(); move || mixer::run(mixer::MixerTaskConfig { peer_rings: r, clip: Default::default(), screen_audio_rings: Default::default(), playback_tx: card }) });
            let (mic, pcm_rx) = mpsc::channel();
            let sent = Arc::new(Mutex::new(0usize));
            let (level_tx, level_rx) = tokio::sync::watch::channel((0.0, false));
            let task = std::thread::spawn({
                let (played, sent) = (played.clone(), sent.clone());
                move || send::run(send::SendTaskConfig { clip: Default::default(),
                    pcm_rx, cleaning: Box::new(move || now), gate: GateMode::Open, session_id: [7; 16], stream_key: [1; 32], speaker_pk: [2; 32],
                    played, speak_threshold: Arc::new(AtomicU32::new(0.008f32.to_bits())), input_level_tx: level_tx,
                    datagram_sink: Box::new(move |_| *sent.lock().unwrap() += 1),
                }, Arc::new(AtomicBool::new(false)), tokio::sync::watch::channel(false).0)
            });
            let mut air: std::collections::VecDeque<f32> = std::iter::repeat(0.0).take(48 * 90).collect();
            // The microphone keeps the pace of the speakers, as in a room, however late this computer is.
            let (mut loudest, mut at_half, mut k) = (0.0f32, 0, 0);
            while k < SECONDS * 50 {
                std::thread::sleep(std::time::Duration::from_millis(5));
                let now_playing = room.take();
                played.push(now_playing.iter().copied());
                let frames = now_playing.len() / F;
                air.extend(now_playing);
                for _ in 0..frames {
                    let samples = air.drain(..F).map(|s| s * 0.5).collect();
                    mic.send(PcmChunk { samples, timestamp_ms: 0 }).unwrap();
                    k += 1;
                    if k == SECONDS * 25 { at_half = *sent.lock().unwrap(); }
                }
                if k > SECONDS * 25 { loudest = loudest.max(level_rx.borrow().0); }
            }
            drop(mic);
            task.join().unwrap();
            speakers.stop_playback().unwrap();
            mix.join().unwrap();
            let total = *sent.lock().unwrap();
            (total - at_half, loudest)
        };
        // Without echo removal the friend's voice opens the microphone, so the check can fail.
        let (heard, loud) = sent_with(Cleaning { echo: false, ..Cleaning::DEFAULT });
        assert!(heard > 80 && loud > 0.01, "the echo is not in the test: {heard} frames, {loud}");
        let (heard, loud) = sent_with(Cleaning::DEFAULT);
        assert!(heard == 0 && loud < 0.002, "in the last 4 seconds {heard} frames of echo were sent, loudest {loud}");
    }
}

// client/src-tauri/src/voice/send.rs
//
// Send-path pipeline: capture -> clean up -> gate -> encode -> seal -> datagram.
// Runs as a sync function inside spawn_blocking. PcmChunks arrive on a
// std::mpsc channel from AudioBackend::start_capture.
//
// Local speaking indicator emits via a tokio::sync::watch sender.
//
// See docs/superpowers/specs/2026-05-26-voice-client-pipeline-design.md.

use crate::opus_codec::{OpusEncoder, OPUS_DEFAULT_BITRATE_BPS, OPUS_FRAME_SAMPLES_MONO, OPUS_SAMPLE_RATE};
use crate::audio::Played;
use crate::voice::apm::{ramp, Cleaner, Cleaning, Detector, SendWhen};
use crate::voice::gate::GateMode;
use crate::voice::SessionId;
use bytes::Bytes;
use farder_crypto::media::seal_audio_packet_to_wire;
use farder_protocol::media_datagram::{fragment, DEFAULT_MAX_DGRAM_PAYLOAD};
use farder_protocol::server::TrackKind;
use std::collections::VecDeque;
use std::sync::{atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering}, mpsc, Arc};
use tokio::sync::watch;

pub struct SendTaskConfig {
    pub pcm_rx: mpsc::Receiver<crate::audio::PcmChunk>,
    /// Read for every frame, so the settings apply mid-call.
    pub cleaning: Box<dyn Fn() -> Cleaning + Send>,
    pub gate: GateMode,
    /// A sound from the soundboard goes out whatever the gates say; the microphone does not come along through them.
    pub clip: Arc<crate::soundboard::Clip>,
    pub session_id: SessionId,
    pub stream_key: [u8; 32],
    pub speaker_pk: [u8; 32],
    /// What the speakers played, for echo removal.
    pub played: Arc<Played>,
    /// Live speaking RMS threshold (`f32::to_bits`), driven by the mic
    /// sensitivity slider. Read each frame so changes apply mid-call.
    pub speak_threshold: Arc<AtomicU32>,
    /// Mic level (RMS, after noise removal: what the threshold is compared with) and whether it is being sent, ~10x/sec,
    /// for the settings meter.
    pub input_level_tx: watch::Sender<(f32, bool)>,
    /// Datagram sink. Implementations: a closure that calls
    /// `quinn::Connection::send_datagram` or a test-friendly sink for unit tests.
    pub datagram_sink: Box<dyn Fn(Bytes) + Send + Sync + 'static>,
}

static MADE: AtomicU64 = AtomicU64::new(0);
static SENT: AtomicU64 = AtomicU64::new(0);
/// Pieces of sound from the microphone, and pieces sent, since Farder started (`VoiceState::frames_made`, `frames_sent`).
pub fn frames() -> (u64, u64) { (MADE.load(Ordering::Relaxed), SENT.load(Ordering::Relaxed)) }

/// Run the send task. Blocks until the PcmChunk channel is closed.
pub fn run(
    cfg: SendTaskConfig,
    muted: Arc<AtomicBool>,
    local_speaking_tx: watch::Sender<bool>,
) {
    let (mut cleaner, mut detector) = (Cleaner::new(), Detector::default());
    // The last frames the noise gate held back: sent first when it opens, so that a word keeps its first letter.
    let mut held: VecDeque<Vec<f32>> = VecDeque::with_capacity(LEAD_IN);
    let mut sending = false;
    let mut encoder = match OpusEncoder::new(OPUS_SAMPLE_RATE, 1, OPUS_DEFAULT_BITRATE_BPS) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("[voice::send] encoder init: {e}");
            return;
        }
    };
    let mut seq: u64 = 0;
    let mut frame_id: u32 = 0;
    let mut speaking = false;
    let mut frame_count: u64 = 0;

    while let Ok(chunk) = cfg.pcm_rx.recv() {
        let mut frame = chunk.samples;
        if frame.len() != OPUS_FRAME_SAMPLES_MONO {
            // The backend is supposed to deliver exact 20 ms frames; if it
            // didn't, skip rather than mis-encode.
            continue;
        }

        MADE.fetch_add(1, Ordering::Relaxed);
        let now = (cfg.cleaning)();
        let heard = cleaner.process(&mut frame, &cfg.played.take(), now);

        // Muted, deafened (which mutes) or without the push-to-talk key: nobody hears it, so it neither lights the ring
        // nor is kept for later.
        let open = cfg.gate.pass() && !muted.load(Ordering::Acquire);
        let threshold = f32::from_bits(cfg.speak_threshold.load(Ordering::Acquire));
        let talking = detector.step(heard, now.send_when, threshold) && open;
        if talking != speaking {
            speaking = talking;
            let _ = local_speaking_tx.send(speaking);
        }
        let gated = !cfg.gate.by_key() && now.send_when != SendWhen::Always;
        let send = open && (talking || !gated);
        frame_count = frame_count.wrapping_add(1);
        if frame_count % 5 == 0 {
            let _ = cfg.input_level_tx.send((heard.level, send));
        }
        let clip = cfg.clip.next_sent();
        let mut out = Vec::new();
        if send {
            held.push_back(frame);
            if gated && !sending {
                if let Some(first) = held.front_mut() { ramp(first, 0.0, 1.0); }
            }
            if gated && detector.closing() {
                if let Some(last) = held.back_mut() { ramp(last, 1.0, 0.0); }
            }
            out.extend(held.drain(..));
            if let (Some(c), Some(last)) = (&clip, out.last_mut()) {
                last.iter_mut().zip(c).for_each(|(m, c)| *m = (*m + c).clamp(-1.0, 1.0));
            }
        } else {
            if !open {
                held.clear();
            } else {
                if held.len() == LEAD_IN { held.pop_front(); }
                held.push_back(frame);
            }
            out.extend(clip);
        }
        sending = send;

        for frame in out {
            // `seq` counts what is sent, not time: a jump in it makes the listener's app play 40 ms of filler first.
            let sealed = encoder.encode(&frame).map_err(|e| format!("encode: {e}")).and_then(|pkt| {
                seal_audio_packet_to_wire(&cfg.stream_key, seq, &cfg.session_id, &cfg.speaker_pk, &pkt).map_err(|e| format!("seal: {e}"))
            });
            seq = seq.saturating_add(1);
            let bytes = match sealed {
                Ok(b) => b,
                Err(e) => { eprintln!("[voice::send] {e}"); continue; }
            };
            for dgram in fragment(TrackKind::Audio, &cfg.session_id, frame_id, &bytes, DEFAULT_MAX_DGRAM_PAYLOAD) {
                (cfg.datagram_sink)(Bytes::from(dgram));
            }
            frame_id = frame_id.wrapping_add(1);
            SENT.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// 40 ms.
const LEAD_IN: usize = 2;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::PcmChunk;
    use std::sync::Mutex as StdMutex;

    fn make_sine_chunk(hz: f32, samples: usize) -> PcmChunk {
        let pcm: Vec<f32> = (0..samples)
            .map(|i| (2.0 * std::f32::consts::PI * hz * i as f32 / OPUS_SAMPLE_RATE as f32).sin() * 0.5)
            .collect();
        PcmChunk { samples: pcm, timestamp_ms: 0 }
    }

    fn build_cfg() -> (SendTaskConfig, mpsc::Sender<PcmChunk>, Arc<StdMutex<Vec<Bytes>>>) {
        let (tx, rx) = mpsc::channel::<PcmChunk>();
        let sink: Arc<StdMutex<Vec<Bytes>>> = Arc::new(StdMutex::new(Vec::new()));
        let sink_clone = sink.clone();
        let (level_tx, _level_rx) = watch::channel((0.0f32, false));
        std::mem::forget(_level_rx); // keep the sender live for the test
        let cfg = SendTaskConfig {
            pcm_rx: rx,
            cleaning: Box::new(|| Cleaning::OFF),
            gate: GateMode::Open,
            clip: Default::default(),
            session_id: [7u8; 16],
            stream_key: [0xAA; 32],
            speaker_pk: [0xBB; 32],
            played: Default::default(),
            speak_threshold: Arc::new(AtomicU32::new(0.008f32.to_bits())),
            input_level_tx: level_tx,
            datagram_sink: Box::new(move |b: Bytes| {
                sink_clone.lock().unwrap().push(b);
            }),
        };
        (cfg, tx, sink)
    }

    #[test]
    fn open_mic_emits_one_datagram_per_chunk() {
        let (cfg, tx, sink) = build_cfg();
        let muted = Arc::new(AtomicBool::new(false));
        let (speak_tx, _speak_rx) = watch::channel(false);

        for _ in 0..5 {
            tx.send(make_sine_chunk(440.0, OPUS_FRAME_SAMPLES_MONO)).unwrap();
        }
        drop(tx);
        run(cfg, muted, speak_tx);

        let emitted = sink.lock().unwrap().len();
        assert_eq!(emitted, 5, "expected 5 datagrams, got {emitted}");
    }

    #[test]
    fn muted_drops_all_frames() {
        let (cfg, tx, sink) = build_cfg();
        let muted = Arc::new(AtomicBool::new(true));
        let (speak_tx, _speak_rx) = watch::channel(false);

        for _ in 0..5 {
            tx.send(make_sine_chunk(440.0, OPUS_FRAME_SAMPLES_MONO)).unwrap();
        }
        drop(tx);
        run(cfg, muted, speak_tx);

        assert_eq!(sink.lock().unwrap().len(), 0, "muted send must emit nothing");
    }

    /// What went out, opened and decoded again.
    fn heard(sent: &[Bytes]) -> Vec<f32> {
        use farder_protocol::media_datagram::OuterHeader;
        let mut dec = crate::opus_codec::OpusDecoder::new(OPUS_SAMPLE_RATE, 1).unwrap();
        sent.iter().flat_map(|d| {
            let (_, sealed) = OuterHeader::parse(d).unwrap();
            let pkt = farder_crypto::media::open_audio_wire_frame(&[0xAA; 32], sealed).unwrap();
            dec.decode(&pkt.2).unwrap()
        }).collect()
    }
    fn strength(pcm: &[f32], hz: f32) -> f32 {
        let (s, c) = pcm.iter().enumerate().fold((0.0, 0.0), |(s, c), (i, x)| { let a = 2.0 * std::f32::consts::PI * hz * i as f32 / OPUS_SAMPLE_RATE as f32; (s + x * a.sin(), c + x * a.cos()) });
        2.0 * (s * s + c * c).sqrt() / pcm.len() as f32
    }

    /// Muted, and without the push-to-talk key: the sound goes out, the microphone (440 Hz) does not. Open: both.
    #[test]
    fn a_sound_goes_out_without_the_microphone_unless_that_is_open() {
        for (is_muted, key, mic) in [(true, true, false), (false, false, false), (false, true, true)] {
            let (mut cfg, tx, sink) = build_cfg();
            cfg.gate = GateMode::Live { push_to_talk: Arc::new(AtomicBool::new(true)), talking: Arc::new(AtomicBool::new(key)) };
            let frames = 40;
            cfg.clip.play(make_sine_chunk(1500.0, OPUS_FRAME_SAMPLES_MONO * frames).samples);
            let pcm = make_sine_chunk(440.0, OPUS_FRAME_SAMPLES_MONO * (frames + 10)).samples;
            for c in pcm.chunks(OPUS_FRAME_SAMPLES_MONO) { tx.send(PcmChunk { samples: c.to_vec(), timestamp_ms: 0 }).unwrap(); }
            drop(tx);
            run(cfg, Arc::new(AtomicBool::new(is_muted)), watch::channel(false).0);
            let sent = sink.lock().unwrap();
            assert_eq!(sent.len(), if mic { frames + 10 } else { frames });
            let pcm = heard(&sent);
            let during = &pcm[OPUS_FRAME_SAMPLES_MONO * 10..OPUS_FRAME_SAMPLES_MONO * 35];
            assert!(strength(during, 1500.0) > 0.2, "the sound: {}", strength(during, 1500.0));
            assert_eq!(strength(during, 440.0) > 0.05, mic, "the microphone: {}", strength(during, 440.0));
        }
    }

    #[test]
    fn ptt_closed_drops_all_frames() {
        let (mut cfg, tx, sink) = build_cfg();
        let ptt = Arc::new(AtomicBool::new(false));
        cfg.gate = GateMode::Live { push_to_talk: Arc::new(AtomicBool::new(true)), talking: ptt };
        let muted = Arc::new(AtomicBool::new(false));
        let (speak_tx, _speak_rx) = watch::channel(false);

        for _ in 0..5 {
            tx.send(make_sine_chunk(440.0, OPUS_FRAME_SAMPLES_MONO)).unwrap();
        }
        drop(tx);
        run(cfg, muted, speak_tx);

        assert_eq!(sink.lock().unwrap().len(), 0, "Ptt(false) must block all frames");
    }

    #[test]
    fn emitted_datagrams_have_the_outer_header_and_route_to_session() {
        use farder_protocol::media_datagram::OuterHeader;
        use farder_protocol::server::TrackKind;
        let (cfg, tx, sink) = build_cfg();
        let session = cfg.session_id;
        let muted = Arc::new(AtomicBool::new(false));
        let (speak_tx, _speak_rx) = watch::channel(false);

        tx.send(make_sine_chunk(440.0, OPUS_FRAME_SAMPLES_MONO)).unwrap();
        drop(tx);
        run(cfg, muted, speak_tx);

        let emitted = sink.lock().unwrap();
        assert_eq!(emitted.len(), 1, "one chunk -> one datagram (audio is single-fragment)");
        let (header, _payload) = OuterHeader::parse(&emitted[0]).expect("valid outer header");
        assert_eq!(header.track_kind, TrackKind::Audio);
        assert_eq!(header.session_id, session);
        assert_eq!(header.frag_count, 1);
    }

    /// Silence, then speech, then silence again, with the settings a new user has.
    #[test]
    fn the_gate_sends_the_words_with_a_lead_in_and_nothing_of_the_silence() {
        let (mut cfg, tx, sink) = build_cfg();
        cfg.cleaning = Box::new(|| Cleaning::DEFAULT);
        let words = crate::voice::apm::tests::speech(1.8, 120.0);
        let mut pcm = vec![0.0f32; 48_000];
        pcm.extend(&words);
        pcm.extend(vec![0.0f32; 48_000]);
        for c in pcm.chunks_exact(OPUS_FRAME_SAMPLES_MONO) { tx.send(PcmChunk { samples: c.to_vec(), timestamp_ms: 0 }).unwrap(); }
        drop(tx);
        run(cfg, Arc::new(AtomicBool::new(false)), watch::channel(false).0);
        let sent = sink.lock().unwrap().len();
        // 90 frames of words, 2 before, 15 after.
        assert!((85..=112).contains(&sent), "{sent} frames sent");
    }

    #[test]
    fn what_was_said_while_muted_is_not_sent_on_unmuting() {
        let (mut cfg, tx, sink) = build_cfg();
        cfg.cleaning = Box::new(|| Cleaning { send_when: SendWhen::Level, ..Cleaning::OFF });
        let muted = Arc::new(AtomicBool::new(true));
        let (level_tx, mut level) = watch::channel((0.0, false));
        cfg.input_level_tx = level_tx;
        let task = std::thread::spawn({ let m = muted.clone(); move || run(cfg, m, watch::channel(false).0) });
        for _ in 0..5 { tx.send(make_sine_chunk(440.0, OPUS_FRAME_SAMPLES_MONO)).unwrap(); }
        while !level.has_changed().unwrap() { std::thread::sleep(std::time::Duration::from_millis(1)); }
        assert!(!level.borrow_and_update().1);
        muted.store(false, Ordering::Release);
        tx.send(make_sine_chunk(440.0, OPUS_FRAME_SAMPLES_MONO)).unwrap();
        drop(tx);
        task.join().unwrap();
        assert_eq!(sink.lock().unwrap().len(), 1);
    }

    /// With push-to-talk the key decides: a whisper goes through too.
    #[test]
    fn the_noise_gate_stays_out_of_the_way_of_push_to_talk() {
        let (mut cfg, tx, sink) = build_cfg();
        cfg.cleaning = Box::new(|| Cleaning::DEFAULT);
        cfg.gate = GateMode::Live { push_to_talk: Arc::new(AtomicBool::new(true)), talking: Arc::new(AtomicBool::new(true)) };
        for _ in 0..5 { tx.send(PcmChunk { samples: vec![0.0; OPUS_FRAME_SAMPLES_MONO], timestamp_ms: 0 }).unwrap(); }
        drop(tx);
        run(cfg, Arc::new(AtomicBool::new(false)), watch::channel(false).0);
        assert_eq!(sink.lock().unwrap().len(), 5);
    }
}

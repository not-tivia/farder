// client/src-tauri/src/voice/recv.rs
//
// Recv-path pipeline (one task per remote peer's audio session):
// inbound datagram -> open_audio_wire_frame -> jitter buffer -> opus decode (or PLC)
// -> per-peer PCM ring. The mixer drains the ring on its own cadence.
//
// See docs/superpowers/specs/2026-05-26-voice-client-pipeline-design.md.

use crate::opus_codec::{has_spare, OpusDecoder, OPUS_FRAME_SAMPLES_MONO, OPUS_SAMPLE_RATE};
use crate::voice::jitter::JitterBuffer;
use crate::voice::SessionId;
use bytes::Bytes;
use farder_crypto::media::open_audio_wire_frame;
use farder_protocol::media_datagram::{OuterHeader, Reassembler};
use std::collections::VecDeque;
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex};
use std::time::Instant;
use tokio::sync::mpsc;

/// Frames from each peer's call session that were decrypted AND decoded (not loss concealment): the one
/// observation that sound from that person really arrived. Read by `VoiceController::state` (`frames_heard`).
pub static HEARD: std::sync::LazyLock<Mutex<std::collections::HashMap<SessionId, u64>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

/// Pieces that got lost on the way and were played from the spare copy in the piece after them (`VoicePeer::frames_repaired`).
static REPAIRED: std::sync::LazyLock<Mutex<std::collections::HashMap<SessionId, u64>>> = std::sync::LazyLock::new(Default::default);

pub fn frames_repaired(session: &SessionId) -> u64 {
    REPAIRED.lock().unwrap().get(session).copied().unwrap_or(0)
}

/// The same for shared sound (of a screen, a program, or an account that a program runs), whoever it is from, but only the frames
/// that were not silence.
static SHARED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn shared_heard() -> u64 { SHARED.load(Ordering::Relaxed) }

/// How many frames from `session` were decrypted and decoded so far.
pub fn frames_heard(session: &SessionId) -> u64 {
    HEARD.lock().unwrap().get(session).copied().unwrap_or(0)
}

/// When each session's voice was last heard loud enough to be somebody talking. Farder tells the screen from this
/// itself (`VoiceController::notice_talking`): servers do not say who talks, and it is the sound that really arrived.
static TALKED: std::sync::LazyLock<Mutex<std::collections::HashMap<SessionId, Instant>>> = std::sync::LazyLock::new(Default::default);
/// About -46 dB: below any voice, above what is left of a room after noise removal.
const TALKING: f32 = 0.005;

pub fn talked_at(session: &SessionId) -> Option<Instant> {
    TALKED.lock().unwrap().get(session).copied()
}

pub fn forget_talked() {
    TALKED.lock().unwrap().clear();
}

/// Per-peer PCM ring. Mixer drains one frame's worth on each tick.
pub struct PeerPcmRing {
    inner: Mutex<VecDeque<f32>>,
    capacity: usize,
}

impl PeerPcmRing {
    pub fn new(capacity_frames: usize) -> Self {
        Self {
            inner: Mutex::new(VecDeque::with_capacity(
                capacity_frames * OPUS_FRAME_SAMPLES_MONO,
            )),
            capacity: capacity_frames * OPUS_FRAME_SAMPLES_MONO,
        }
    }

    pub fn push_frame(&self, samples: &[f32]) {
        let mut q = self.inner.lock().expect("ring poisoned");
        for s in samples {
            if q.len() >= self.capacity {
                q.pop_front();
            }
            q.push_back(*s);
        }
    }

    /// Pop one 20 ms frame. Pads with silence if the ring underflowed.
    pub fn pop_frame(&self) -> Vec<f32> {
        let mut q = self.inner.lock().expect("ring poisoned");
        let mut out = Vec::with_capacity(OPUS_FRAME_SAMPLES_MONO);
        for _ in 0..OPUS_FRAME_SAMPLES_MONO {
            out.push(q.pop_front().unwrap_or(0.0));
        }
        out
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.inner.lock().unwrap().len()
    }
}

pub struct RecvTaskConfig {
    pub session_id: SessionId,
    pub stream_key: [u8; 32],
    pub deafened: Arc<AtomicBool>,
    pub datagram_rx: mpsc::UnboundedReceiver<Bytes>,
    pub pcm_ring: Arc<PeerPcmRing>,
    /// Clean up this sound? Asked for every frame. Always no for shared screen sound: noise removal keeps only voices.
    pub clean: fn() -> bool,
    /// Somebody's microphone, not the sound of their shared screen.
    pub voice: bool,
}

/// Run the recv task. Returns when the datagram channel is closed.
pub async fn run(cfg: RecvTaskConfig) {
    let mut decoder = match OpusDecoder::new(OPUS_SAMPLE_RATE, 1) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("[voice::recv] decoder init: {e}");
            return;
        }
    };
    let mut jitter = JitterBuffer::new();
    let mut reassembler = Reassembler::new();
    let mut datagram_rx = cfg.datagram_rx;
    let mut cleaner: Option<crate::voice::apm::Incoming> = None;
    let mut tidy = |pcm: &mut Vec<f32>| {
        if (cfg.clean)() { cleaner.get_or_insert_with(Default::default).process(pcm) } else { cleaner = None }
    };

    while let Some(bytes) = datagram_rx.recv().await {
        if cfg.deafened.load(Ordering::Acquire) {
            continue;
        }
        let (header, payload) = match OuterHeader::parse(&bytes) {
            Ok(t) => t,
            Err(_) => continue,
        };
        let sealed = match reassembler.accept(&header, payload) {
            Some(s) => s,
            None => continue, // fragment buffered; frame not complete yet
        };
        let (seq, _speaker_pk, opus_pkt) = match open_audio_wire_frame(&cfg.stream_key, &sealed) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("[voice::recv] open: {e}");
                continue;
            }
        };
        // One slot is played per frame that comes; the mixer's own cadence smooths out timing. What `seq` pushes out goes first.
        // Twice, or too late to be played: taking a slot for it would run ahead of the sender, and everything after it would be too late as well.
        let mut due = jitter.make_room(seq);
        if !jitter.insert(seq, opus_pkt) { continue; }
        due.push(jitter.pop());
        for i in 0..due.len() {
            // Lost, but the piece after it is here: that one carries a copy.
            let spare = if due[i].is_some() { None } else { due.get(i + 1).map_or_else(|| jitter.next(), Option::as_ref).filter(|p| has_spare(p)) };
            if let Some(Ok(mut pcm)) = spare.map(|p| decoder.decode_spare(p)) {
                tidy(&mut pcm);
                cfg.pcm_ring.push_frame(&pcm);
                *REPAIRED.lock().unwrap().entry(cfg.session_id).or_default() += 1;
                continue;
            }
            match &due[i] {
                Some(pkt) => match decoder.decode(pkt) {
                    Ok(mut pcm) => {
                        tidy(&mut pcm);
                        if crate::voice::apm::rms(&pcm) >= TALKING {
                            if cfg.voice { TALKED.lock().unwrap().insert(cfg.session_id, Instant::now()); }
                            else { SHARED.fetch_add(1, Ordering::Relaxed); }
                        }
                        cfg.pcm_ring.push_frame(&pcm);
                        *HEARD.lock().unwrap().entry(cfg.session_id).or_default() += 1;
                    }
                    Err(e) => eprintln!("[voice::recv] decode: {e}"),
                },
                None => {
                    if let Ok(mut pcm) = decoder.decode_plc() {
                        tidy(&mut pcm);
                        cfg.pcm_ring.push_frame(&pcm);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::opus_codec::OpusEncoder;
    use farder_crypto::media::seal_audio_packet_to_wire;

    fn make_wire_frame(stream_key: &[u8; 32], session_id: &SessionId, seq: u64) -> Bytes {
        tone_frame(stream_key, session_id, seq, 0.5)
    }
    pub fn tone_frame(stream_key: &[u8; 32], session_id: &SessionId, seq: u64, loud: f32) -> Bytes {
        let mut enc = OpusEncoder::new(OPUS_SAMPLE_RATE, 1, 24_000).unwrap();
        let pcm: Vec<f32> = (0..OPUS_FRAME_SAMPLES_MONO)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / OPUS_SAMPLE_RATE as f32).sin() * loud)
            .collect();
        let pkt = enc.encode(&pcm).unwrap();
        let speaker_pk = [0xCCu8; 32];
        let wire = seal_audio_packet_to_wire(stream_key, seq, session_id, &speaker_pk, &pkt).unwrap();
        use farder_protocol::media_datagram::OuterHeader;
        use farder_protocol::server::TrackKind;
        let mut dgram = Vec::new();
        OuterHeader {
            track_kind: TrackKind::Audio,
            session_id: *session_id,
            frame_id: seq as u32,
            frag_index: 0,
            frag_count: 1,
        }
        .write_to(&mut dgram);
        dgram.extend_from_slice(&wire);
        Bytes::from(dgram)
    }

    #[tokio::test]
    async fn in_order_datagrams_populate_ring() {
        let stream_key = [0x11u8; 32];
        let session_id: SessionId = [0x22u8; 16];
        let ring = Arc::new(PeerPcmRing::new(10));
        let (tx, rx) = mpsc::unbounded_channel();

        for seq in 0..3 {
            tx.send(make_wire_frame(&stream_key, &session_id, seq)).unwrap();
        }
        drop(tx);

        run(RecvTaskConfig {
            session_id,
            stream_key,
            deafened: Arc::new(AtomicBool::new(false)),
            datagram_rx: rx,
            pcm_ring: ring.clone(),
            clean: || false,
            voice: true,
        })
        .await;

        // At least one frame's worth of samples should be in the ring.
        assert!(ring.len() >= OPUS_FRAME_SAMPLES_MONO,
                "ring should have >= 1 frame; got {}", ring.len());
    }

    #[tokio::test]
    async fn deafened_drops_everything() {
        let stream_key = [0x11u8; 32];
        let session_id: SessionId = [0x22u8; 16];
        let ring = Arc::new(PeerPcmRing::new(10));
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(make_wire_frame(&stream_key, &session_id, 0)).unwrap();
        tx.send(make_wire_frame(&stream_key, &session_id, 1)).unwrap();
        drop(tx);

        run(RecvTaskConfig {
            session_id,
            stream_key,
            deafened: Arc::new(AtomicBool::new(true)),
            datagram_rx: rx,
            pcm_ring: ring.clone(),
            clean: || false,
            voice: true,
        })
        .await;

        assert_eq!(ring.len(), 0, "deafened recv must leave the ring empty");
    }

    #[tokio::test]
    async fn only_a_voice_that_can_be_heard_counts_as_talking() {
        for (sid, loud, voice, talks) in [([0x71u8; 16], 0.2, true, true), ([0x72; 16], 0.001, true, false), ([0x73; 16], 0.2, false, false)] {
            let (tx, rx) = mpsc::unbounded_channel();
            for seq in 0..10 { tx.send(tone_frame(&[1; 32], &sid, seq, loud)).unwrap(); }
            drop(tx);
            run(RecvTaskConfig { session_id: sid, stream_key: [1; 32], deafened: Default::default(), datagram_rx: rx, pcm_ring: Arc::new(PeerPcmRing::new(10)), clean: || false, voice }).await;
            assert_eq!(talked_at(&sid).is_some(), talks, "loudness {loud}, a microphone: {voice}");
            assert!(frames_heard(&sid) > 0);
        }
    }

    /// One that overtakes three others used to leave that person silent for the rest of the call.
    #[tokio::test]
    async fn a_voice_goes_on_after_pieces_came_twice_or_in_the_wrong_order() {
        for (sid, first) in [([0x81u8; 16], vec![0, 1, 5, 2, 3, 4]), ([0x82; 16], vec![0, 1, 2, 2, 2, 3, 4, 5])] {
            let (tx, rx) = mpsc::unbounded_channel();
            for seq in first.into_iter().chain(6..106) { tx.send(tone_frame(&[1; 32], &sid, seq, 0.2)).unwrap(); }
            drop(tx);
            run(RecvTaskConfig { session_id: sid, stream_key: [1; 32], deafened: Default::default(), datagram_rx: rx, pcm_ring: Arc::new(PeerPcmRing::new(10)), clean: || false, voice: true }).await;
            assert!(frames_heard(&sid) >= 100, "heard {} of 106", frames_heard(&sid));
        }
    }

    /// One piece missing here and there, two in a row, and one whose successor pushes it out of the buffer: what the piece after a gap
    /// carries is played, everything keeps its place, and what really arrived is counted apart from it.
    #[tokio::test]
    async fn a_lost_piece_is_played_from_the_copy_in_the_next_one() {
        let (key, sid) = ([1u8; 32], [0x91u8; 16]);
        let mut enc = OpusEncoder::new(OPUS_SAMPLE_RATE, 1, 24_000).unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let gone = [20u64, 30, 40, 41, 50, 51, 52, 53];
        let mut copies = 0;
        for (seq, f) in crate::voice::apm::tests::speech(2.0, 120.0).chunks_exact(OPUS_FRAME_SAMPLES_MONO).enumerate() {
            let (seq, pkt) = (seq as u64, enc.encode(f).unwrap());
            if gone.contains(&seq) { continue; }
            if gone.contains(&(seq.wrapping_sub(1))) { copies += has_spare(&pkt) as u64; }
            let wire = seal_audio_packet_to_wire(&key, seq, &sid, &[0xCC; 32], &pkt).unwrap();
            let kind = farder_protocol::server::TrackKind::Audio;
            for d in farder_protocol::media_datagram::fragment(kind, &sid, seq as u32, &wire, farder_protocol::media_datagram::DEFAULT_MAX_DGRAM_PAYLOAD) {
                tx.send(Bytes::from(d)).unwrap();
            }
        }
        drop(tx);
        let ring = Arc::new(PeerPcmRing::new(200));
        run(RecvTaskConfig { session_id: sid, stream_key: key, deafened: Default::default(), datagram_rx: rx, pcm_ring: ring.clone(), clean: || false, voice: true }).await;
        assert!(copies >= 3, "only {copies} of the four pieces after a gap carry a copy: the test proves nothing");
        // 100 made, 8 lost; the last two still wait in the buffer, as nothing after them pushes them out.
        assert_eq!((frames_heard(&sid), frames_repaired(&sid)), (90, copies));
        // And no filler for two of the four lost in a row (`make_room`).
        assert_eq!(ring.len() / OPUS_FRAME_SAMPLES_MONO, 96);
    }

    #[tokio::test]
    async fn corrupted_frame_is_ignored() {
        let ring = Arc::new(PeerPcmRing::new(10));
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(Bytes::from(vec![0u8; 30])).unwrap(); // wrong version byte / garbage
        drop(tx);

        run(RecvTaskConfig {
            session_id: [0; 16],
            stream_key: [0; 32],
            deafened: Arc::new(AtomicBool::new(false)),
            datagram_rx: rx,
            pcm_ring: ring.clone(),
            clean: || false,
            voice: true,
        })
        .await; // must not panic

        assert_eq!(ring.len(), 0, "garbage frame must not populate the ring");
    }
}

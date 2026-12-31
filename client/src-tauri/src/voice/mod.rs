// client/src-tauri/src/voice/mod.rs
//
// Voice call orchestration. Coordinates capture, encode, transport,
// receive, decode, mix, playback. See
// docs/superpowers/specs/2026-05-26-voice-client-pipeline-design.md.

pub mod apm;
pub mod gate;
pub mod keys;
pub mod jitter;
pub mod mixer;
pub mod recv;
pub mod recv_video;
pub mod send;
pub mod send_screen_audio;
pub mod send_video;

use farder_crypto::identity::PublicKey;
use serde::{Deserialize, Serialize};

pub type ChannelId = [u8; 16];
pub type SessionId = [u8; 16];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VoicePeer {
    pub pubkey: PublicKey,
    pub speaking: bool,
    pub muted: bool,
    pub deafened: bool,
    /// Audio frames from this person that were decrypted and decoded (filled by `state()`): proof that
    /// their sound actually arrives, which the roster alone does not show.
    #[serde(default)]
    pub frames_heard: u64,
    /// Pieces that got lost on the way and were played from the spare copy in the piece after them. Not in `frames_heard`.
    #[serde(default)]
    pub frames_repaired: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VoiceState {
    pub channel_id: Option<ChannelId>,
    pub muted: bool,
    pub deafened: bool,
    pub transmitting: bool,
    /// This call is in push-to-talk.
    #[serde(default)]
    pub push_to_talk: bool,
    /// A program that hides the keys from Farder (it runs as administrator): its name, for the voice bar.
    #[serde(default)]
    pub keys_blocked: Option<String>,
    /// The microphone or loudspeaker is missing or stopped working: a sentence for the voice bar.
    #[serde(default)]
    pub sound_problem: Option<String>,
    /// This person shares their screen: every window of Farder can show and stop it.
    #[serde(default)]
    pub sharing: bool,
    /// The server lets this person listen in this channel, not talk: they stay muted.
    #[serde(default)]
    pub may_not_speak: bool,
    /// What is shared is only sound: there is no picture to look at.
    #[serde(default)]
    pub sound_only: bool,
    /// This person's camera is on.
    #[serde(default)]
    pub camera: bool,
    /// 20 ms pieces of sound the microphone gave since Farder started, and how many went out (filled by `state()`). Next to a
    /// listener's `frames_heard` they tell sound that got lost on the way from sound that was never made.
    #[serde(default)]
    pub frames_made: u64,
    #[serde(default)]
    pub frames_sent: u64,
    /// Pieces of shared sound that arrived since Farder started and were not silence, whoever they are from (filled by `state()`).
    #[serde(default)]
    pub shared_heard: u64,
    pub peers: Vec<VoicePeer>,
}

/// Mic transmission mode, read from settings at join time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceMode {
    OpenMic,
    PushToTalk,
}

impl Default for VoiceMode {
    fn default() -> Self {
        VoiceMode::OpenMic
    }
}

/// Default speaking RMS threshold (sensitivity ~85%). Used until a join reads
/// the persisted mic-sensitivity setting via `set_speak_threshold`.
pub const DEFAULT_SPEAK_THRESHOLD: f32 = 0.008;

/// Map a mic-sensitivity slider value (0-100, higher = more sensitive) to the
/// speaking RMS threshold (lower = easier to trigger).
pub fn sensitivity_to_threshold(sensitivity: u32) -> f32 {
    let s = (sensitivity.min(100) as f32) / 100.0;
    (0.05 - 0.049 * s).max(0.0005)
}

/// Lets this thread go before others until the value is dropped (it goes back to a shared pool): a game that uses the whole
/// processor would otherwise make holes in the sound.
fn ahead_of_games() -> impl Drop {
    struct Back;
    fn set(_first: bool) {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_NORMAL};
            let _ = SetThreadPriority(GetCurrentThread(), if _first { THREAD_PRIORITY_HIGHEST } else { THREAD_PRIORITY_NORMAL });
        }
    }
    impl Drop for Back {
        fn drop(&mut self) { set(false); }
    }
    set(true);
    Back
}

/// The whole app goes a little ahead of others while it is in a call: what sends and receives runs in shared threads, which `ahead_of_games`
/// does not reach. One count for all calls; the last one to end puts it back.
struct InCall;
static IN_CALL: std::sync::Mutex<usize> = std::sync::Mutex::new(0);
impl InCall {
    fn begin() -> Self { Self::change(|n| n + 1); InCall }
    fn change(f: impl Fn(usize) -> usize) {
        let mut n = IN_CALL.lock().unwrap_or_else(|e| e.into_inner());
        let before = *n;
        *n = f(before);
        if (before == 0) == (*n == 0) { return; }
        #[cfg(windows)]
        unsafe {
            use windows::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass, ABOVE_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS};
            let _ = SetPriorityClass(GetCurrentProcess(), if *n == 0 { NORMAL_PRIORITY_CLASS } else { ABOVE_NORMAL_PRIORITY_CLASS });
        }
    }
}
impl Drop for InCall {
    fn drop(&mut self) { Self::change(|n| n.saturating_sub(1)); }
}

/// Convert raw QUIC path stats into (rtt_ms, loss_pct). Cumulative estimate;
/// loss = lost / max(1, sent) * 100. Display-only. Pure so it is unit-testable
/// without a live connection.
pub fn quality_from_stats(rtt: std::time::Duration, lost: u64, sent: u64) -> (f64, f64) {
    let rtt_ms = rtt.as_secs_f64() * 1000.0;
    let loss_pct = (lost as f64 / sent.max(1) as f64) * 100.0;
    (rtt_ms, loss_pct)
}

/// Per-join configuration resolved from settings by the command layer.
/// Kept separate from `join`'s args so tests can inject it directly.
#[derive(Clone, Default)]
pub struct JoinConfig {
    pub mode: VoiceMode,
    /// pubkey hex -> gain (1.0 = 100%). Absent peer = 1.0.
    pub peer_volumes: std::collections::HashMap<String, f32>,
    /// QUIC connection for the connection-quality poller. `None` (e.g. in
    /// tests) means no poller is spawned. Cheaply clonable.
    pub connection: Option<quinn::Connection>,
    /// Saved input device name (None = system default).
    pub input_device: Option<String>,
    /// Saved output device name (None = system default).
    pub output_device: Option<String>,
}

// ────────────────────────────────────────────────────────────────────────────
// MediaInboundDispatcher — re-keyed by (session_id, track_kind) in Phase C1.
// ────────────────────────────────────────────────────────────────────────────

use bytes::Bytes;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex};

/// Routes inbound media datagrams to the right RecvTask by (session_id, track_kind).
/// A peer's session carries BOTH audio and video frame streams (distinguished by
/// the cleartext outer header's track_kind); each track gets its own recv task.
#[derive(Default)]
pub struct MediaInboundDispatcher {
    routes: Mutex<HashMap<(SessionId, TrackKind), mpsc::UnboundedSender<Bytes>>>,
}

impl MediaInboundDispatcher {
    pub async fn register(&self, session_id: SessionId, kind: TrackKind, tx: mpsc::UnboundedSender<Bytes>) {
        self.routes.lock().await.insert((session_id, kind), tx);
    }

    pub async fn unregister(&self, session_id: &SessionId, kind: TrackKind) {
        self.routes.lock().await.remove(&(*session_id, kind));
    }

    pub async fn dispatch(&self, bytes: Bytes) {
        use farder_protocol::media_datagram::OuterHeader;
        let (session_id, track_kind) = match OuterHeader::parse(&bytes) {
            Ok((header, _payload)) => (header.session_id, header.track_kind),
            Err(_) => return, // not a valid media datagram
        };
        let routes = self.routes.lock().await;
        if let Some(tx) = routes.get(&(session_id, track_kind)) {
            let _ = tx.send(bytes);
        }
    }
}

#[cfg(test)]
mod dispatcher_tests {
    use super::*;

    fn outer_audio_dgram(session: &SessionId) -> Bytes {
        use farder_protocol::media_datagram::OuterHeader;
        use farder_protocol::server::TrackKind;
        let mut v = Vec::new();
        OuterHeader {
            track_kind: TrackKind::Audio,
            session_id: *session,
            frame_id: 0,
            frag_index: 0,
            frag_count: 1,
        }
        .write_to(&mut v);
        v.extend_from_slice(b"opaque-sealed-frame-bytes");
        Bytes::from(v)
    }

    #[tokio::test]
    async fn dispatch_routes_to_registered_session() {
        let dispatcher = MediaInboundDispatcher::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let sid: SessionId = [7u8; 16];
        dispatcher.register(sid, TrackKind::Audio, tx).await;

        let frame = outer_audio_dgram(&sid);
        dispatcher.dispatch(frame.clone()).await;

        let received = rx.try_recv().expect("dispatched frame must arrive");
        assert_eq!(received.len(), frame.len());
    }

    #[tokio::test]
    async fn dispatch_drops_unknown_session() {
        let dispatcher = MediaInboundDispatcher::default();
        dispatcher.dispatch(outer_audio_dgram(&[9u8; 16])).await; // must not panic
    }

    #[tokio::test]
    async fn dispatch_drops_too_short_frames() {
        let dispatcher = MediaInboundDispatcher::default();
        dispatcher.dispatch(Bytes::from(vec![0u8; 20])).await; // must not panic
    }

    #[tokio::test]
    async fn unregister_removes_route() {
        let dispatcher = MediaInboundDispatcher::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let sid: SessionId = [3u8; 16];
        dispatcher.register(sid, TrackKind::Audio, tx).await;
        dispatcher.unregister(&sid, TrackKind::Audio).await;

        dispatcher.dispatch(outer_audio_dgram(&sid)).await;
        assert!(rx.try_recv().is_err(), "unregistered session must not receive");
    }

    #[tokio::test]
    async fn dispatch_separates_audio_and_video_for_same_session() {
        use farder_protocol::media_datagram::OuterHeader;
        use farder_protocol::server::TrackKind;
        let dispatcher = MediaInboundDispatcher::default();
        let sid: SessionId = [5u8; 16];
        let (atx, mut arx) = mpsc::unbounded_channel();
        let (vtx, mut vrx) = mpsc::unbounded_channel();
        dispatcher.register(sid, TrackKind::Audio, atx).await;
        dispatcher.register(sid, TrackKind::Video, vtx).await;

        fn dgram(sid: &SessionId, kind: TrackKind) -> Bytes {
            let mut v = Vec::new();
            OuterHeader { track_kind: kind, session_id: *sid, frame_id: 0, frag_index: 0, frag_count: 1 }
                .write_to(&mut v);
            v.extend_from_slice(b"payload");
            Bytes::from(v)
        }
        dispatcher.dispatch(dgram(&sid, TrackKind::Video)).await;
        dispatcher.dispatch(dgram(&sid, TrackKind::Audio)).await;
        assert!(arx.try_recv().is_ok(), "audio route gets the audio datagram");
        assert!(vrx.try_recv().is_ok(), "video route gets the video datagram");
        assert!(arx.try_recv().is_err(), "audio route does NOT get the video datagram");
    }
}

// ────────────────────────────────────────────────────────────────────────────
// ServerSession — the slice of server I/O the VoiceController needs.
//
// The concrete impl lives in bridge.rs / server_manager.rs (Task 11);
// VoiceController tests use FakeServerSession. The trait is intentionally
// minimal: only methods the controller actually invokes.
// ────────────────────────────────────────────────────────────────────────────

use async_trait::async_trait;
use farder_crypto::identity::Keypair;
use farder_protocol::server::{TrackKind, VoiceMember, MAY_NOT_SHARE, MAY_NOT_SHOW_CAMERA, MAY_NOT_SPEAK};

#[async_trait]
pub trait ServerSession: Send + Sync {
    /// Issue `JoinStream { channel_id }` and return the assigned session_id.
    async fn join_stream(&self, channel_id: u64) -> Result<SessionId, String>;
    async fn leave_stream(&self) -> Result<(), String>;
    /// Return the current participants in the voice channel (used to wrap
    /// the stream key for each peer).
    async fn get_media_state(&self, channel_id: u64) -> Result<Vec<VoiceMember>, String>;
    async fn offer_stream_key(
        &self,
        kind: TrackKind,
        wrapped_keys: Vec<(PublicKey, Vec<u8>)>,
    ) -> Result<(), String>;
    async fn enable_track(&self, kind: TrackKind) -> Result<(), String>;
    async fn disable_track(&self, kind: TrackKind) -> Result<(), String>;
    /// Whether the server knows cameras. An older one drops the connection that asks with an unknown kind of track.
    fn knows_cameras(&self) -> bool;
    /// Tell the server we (un)muted, so it can relay the state to peers.
    async fn set_mute(&self, muted: bool) -> Result<(), String>;
    /// Tell the server we (un)deafened (relayed to peers + suppresses fanout to us).
    async fn set_deafen(&self, deafened: bool) -> Result<(), String>;
    /// Send one wire-format media datagram on the QUIC connection.
    fn send_datagram(&self, bytes: Bytes) -> Result<(), String>;
    /// How many bytes given to `send_datagram` have not left yet.
    fn waiting(&self) -> usize { 0 }
    /// Our long-lived signing keypair (used to wrap stream keys for peers).
    fn my_keypair(&self) -> Arc<Keypair>;
    /// The shared inbound media dispatcher (per-connection).
    fn dispatcher(&self) -> Arc<MediaInboundDispatcher>;
}

/// Shorter than this between two words is still talking.
const PAUSE: std::time::Duration = std::time::Duration::from_millis(300);

/// Runs as long as the app and sleeps between calls: tells the screen who of the others is talking.
pub async fn watch_talking(voice: Arc<VoiceController>) {
    let mut in_call = voice.in_call();
    loop {
        if in_call.wait_for(|on| *on).await.is_err() { return; }
        while *in_call.borrow() {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            voice.notice_talking(std::time::Instant::now()).await;
        }
        recv::forget_talked();
    }
}

// ────────────────────────────────────────────────────────────────────────────
// VoiceEventEmitter — thin wrapper around tauri::AppHandle so tests can
// capture emissions without constructing a real Tauri runtime.
// ────────────────────────────────────────────────────────────────────────────

pub trait VoiceEventEmitter: Send + Sync {
    fn emit(&self, event: &str, payload: serde_json::Value);
}

/// Production impl wrapping tauri::AppHandle.
pub struct TauriEmitter {
    app: tauri::AppHandle,
}

impl TauriEmitter {
    pub fn new(app: tauri::AppHandle) -> Self {
        Self { app }
    }
}

impl VoiceEventEmitter for TauriEmitter {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        use tauri::Emitter;
        let _ = self.app.emit(event, payload);
    }
}

// ────────────────────────────────────────────────────────────────────────────
// VoicePipeline — encapsulates the live send + mixer + audio I/O tasks.
//
// Production impl spawns send.rs + mixer.rs against a real AudioBackend.
// Tests use a no-op pipeline so the controller's state machine can be
// exercised without bringing up actual audio threads.
// ────────────────────────────────────────────────────────────────────────────

pub struct PipelineParams {
    pub session_id: SessionId,
    pub stream_key: [u8; 32],
    pub speaker_pk: [u8; 32],
    pub peer_rings: crate::voice::mixer::PeerRings,
    /// Screen/game audio rings, mixed alongside `peer_rings` with independent gain.
    pub screen_audio_rings: crate::voice::mixer::PeerRings,
    pub muted: Arc<std::sync::atomic::AtomicBool>,
    pub gate: crate::voice::gate::GateMode,
    pub clip: Arc<crate::soundboard::Clip>,
    pub speak_threshold: Arc<std::sync::atomic::AtomicU32>,
    pub local_speaking_tx: tokio::sync::watch::Sender<bool>,
    pub input_level_tx: tokio::sync::watch::Sender<(f32, bool)>,
    pub datagram_sink: Box<dyn Fn(Bytes) + Send + Sync + 'static>,
    /// Saved input device name (None = system default). Passed to `start_capture`.
    pub input_device: Option<String>,
    /// Saved output device name (None = system default). Passed to `start_playback`.
    pub output_device: Option<String>,
}

/// A live audio pipeline. Dropping (or calling stop) must terminate the
/// send + mixer + audio I/O it spawned.
pub trait VoicePipelineHandle: Send + Sync {
    fn stop(self: Box<Self>);
}

pub trait VoicePipelineFactory: Send + Sync {
    fn spawn(&self, params: PipelineParams) -> Result<Box<dyn VoicePipelineHandle>, String>;
}

/// Production pipeline factory: builds a cpal/mock audio backend, spawns
/// send + mixer as `spawn_blocking` tasks, and stops them on drop by closing
/// the audio channels.
pub struct AudioPipelineFactory;

struct AudioPipelineHandle {
    backend: Box<dyn crate::audio::AudioBackend>,
    _first: InCall,
}

impl VoicePipelineHandle for AudioPipelineHandle {
    fn stop(self: Box<Self>) {
        // Explicit teardown. Drop impl provides the same safety net for
        // non-explicit paths (window close, panic).
        drop(self);
    }
}

impl Drop for AudioPipelineHandle {
    fn drop(&mut self) {
        let _ = self.backend.stop_capture();
        let _ = self.backend.stop_playback();
        // Send + mixer threads observe their channel closure and exit.
    }
}

impl VoicePipelineFactory for AudioPipelineFactory {
    fn spawn(&self, params: PipelineParams) -> Result<Box<dyn VoicePipelineHandle>, String> {
        use crate::audio::AudioFormat;
        use crate::opus_codec::OPUS_FRAME_SAMPLES_MONO;
        let backend = crate::audio::make_audio_backend();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
            samples_per_chunk: OPUS_FRAME_SAMPLES_MONO,
        };
        // Use the saved device name if one was set; fall back to None (system default).
        let pcm_rx = backend.start_capture(params.input_device.as_deref(), format)?;
        let played = Arc::new(crate::audio::Played::default());
        let playback_tx = backend.start_playback(params.output_device.as_deref(), format, played.clone())?;

        // Mixer.
        let mixer_rings = params.peer_rings.clone();
        let mixer_screen_rings = params.screen_audio_rings.clone();
        let (clip, mixer_clip) = (params.clip.clone(), params.clip);
        tokio::task::spawn_blocking(move || {
            let _first = crate::voice::ahead_of_games();
            crate::voice::mixer::run(crate::voice::mixer::MixerTaskConfig {
                peer_rings: mixer_rings,
                screen_audio_rings: mixer_screen_rings,
                clip: mixer_clip,
                playback_tx,
            });
        });

        // Send.
        let session_id = params.session_id;
        let stream_key = params.stream_key;
        let speaker_pk = params.speaker_pk;
        let muted = params.muted;
        let gate = params.gate;
        let speak_threshold = params.speak_threshold;
        let speak_tx = params.local_speaking_tx;
        let input_level_tx = params.input_level_tx;
        let datagram_sink = params.datagram_sink;
        tokio::task::spawn_blocking(move || {
            let _first = crate::voice::ahead_of_games();
            crate::voice::send::run(
                crate::voice::send::SendTaskConfig {
                    pcm_rx,
                    cleaning: Box::new(crate::voice::apm::current),
                    gate,
                    clip,
                    session_id,
                    stream_key,
                    speaker_pk,
                    played,
                    speak_threshold,
                    input_level_tx,
                    datagram_sink,
                },
                muted,
                speak_tx,
            );
        });

        Ok(Box::new(AudioPipelineHandle { backend, _first: InCall::begin() }))
    }
}

// ────────────────────────────────────────────────────────────────────────────
// VoiceController
// ────────────────────────────────────────────────────────────────────────────

use crate::voice::recv::PeerPcmRing;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::task::JoinHandle;

pub struct VoiceController {
    inner: Arc<Mutex<Inner>>,
    emitter: Arc<dyn VoiceEventEmitter>,
    pipeline_factory: Arc<dyn VoicePipelineFactory>,
    /// Live speaking RMS threshold (`f32::to_bits`), shared with the active
    /// send task. Updated by the mic-sensitivity slider; read each frame.
    speak_threshold: Arc<std::sync::atomic::AtomicU32>,
    /// Push-to-talk (not Open Mic), and whether its key is held; the send task reads both for every frame.
    ptt: Arc<AtomicBool>,
    transmit: Arc<AtomicBool>,
    /// The sound of the soundboard that is playing.
    clip: Arc<crate::soundboard::Clip>,
    in_call: tokio::sync::watch::Sender<bool>,
}

struct Inner {
    state: VoiceState,
    muted: Arc<AtomicBool>,
    deafened: Arc<AtomicBool>,
    pre_deafen_muted: bool,
    /// Set while a call is active.
    active: Option<ActiveCall>,
    /// Key offers and "track enabled" notices that arrived while our own join was still setting up (no
    /// `active` call yet). They are replayed once the call is up; dropping them meant the person who joined
    /// second never got the earlier people's audio keys and heard nobody. Cleared at the start of each join.
    early: Vec<EarlyEvent>,
    /// "Track enabled" notices whose key has not come yet (the server's TrackEnabled carries only the
    /// session; the sender comes with the key offer). Each is started as soon as its own key arrives.
    pending_tracks: Vec<(SessionId, TrackKind)>,
}

/// A peer event that arrived before our call was set up (see `Inner::early`).
enum EarlyEvent {
    KeyOffer { session_id: SessionId, kind: TrackKind, sender: PublicKey, wrapped: Vec<u8> },
    /// They need our key again: the one we sent on joining may have come before they were ready for it.
    Joined { session_id: SessionId, muted: bool, deafened: bool },
}

/// At most this many early events are held (a join takes well under a second).
const EARLY_EVENTS_MAX: usize = 256;

struct ActiveCall {
    server: Arc<dyn ServerSession>,
    pipeline: Option<Box<dyn VoicePipelineHandle>>,
    peer_rings: crate::voice::mixer::PeerRings,
    /// Per-(peer-session) screen/game audio rings, each with its OWN gain
    /// (independent of that peer's voice gain). Summed by the mixer alongside
    /// `peer_rings`.
    screen_audio_rings: crate::voice::mixer::PeerRings,
    peers: HashMap<SessionId, PeerEntry>,
    /// Per-(peer-session, track) stream keys delivered via StreamKeyOffer events.
    /// A peer's session has independent audio + video keys.
    peer_keys: HashMap<(SessionId, TrackKind), [u8; 32]>,
    /// Per-session peer public key (set on the first key offer for the session).
    peer_pubkeys: HashMap<SessionId, PublicKey>,
    /// Per-session video recv tasks (independent of the audio `peers` map).
    video_peers: HashMap<SessionId, VideoPeerEntry>,
    /// Per-session camera recv tasks.
    camera_peers: HashMap<SessionId, VideoPeerEntry>,
    /// Per-session screen-audio recv tasks (independent of the `peers` map).
    screen_audio_peers: HashMap<SessionId, ScreenAudioPeerEntry>,
    /// session_id → (muted, deafened) learned from StreamJoined / StreamStateChanged.
    /// Seeds VoicePeer when the matching TrackEnabled registers the peer.
    peer_status: HashMap<SessionId, (bool, bool)>,
    /// pubkey hex -> gain, snapshotted from settings at join. Seeds new peers.
    peer_volumes: HashMap<String, f32>,
    /// Our own stream session id (from JoinStream). Video share seals frames
    /// under this session, same as audio.
    my_session_id: SessionId,
    /// The channel we're in (for re-querying members on a late-joiner re-offer).
    channel_id: u64,
    /// Our own AUDIO stream key, kept for the call so a late joiner gets it too (see `on_peer_stream_joined`).
    audio_key: [u8; 32],
    /// Connection-quality poller task; aborted on leave. `None` when no
    /// QUIC connection was supplied (e.g. tests).
    quality_poller: Option<JoinHandle<()>>,
    /// Active outbound screen share (None = not sharing). One per call.
    video_share: Option<VideoShareState>,
    /// Our own camera (None = off). The page records and compresses it (`lib/camera.ts`); here it is locked and sent.
    camera: Option<CameraState>,
}

struct CameraState {
    /// For re-offering to somebody who comes later.
    key: [u8; 32],
    sender: crate::voice::send_video::VideoSender,
}

struct PeerEntry {
    pubkey: PublicKey,
    recv_handle: JoinHandle<()>,
    /// Held so the dispatcher's route stays valid for this peer.
    #[allow(dead_code)]
    datagram_tx: mpsc::UnboundedSender<Bytes>,
}

struct VideoPeerEntry {
    recv_handle: JoinHandle<()>,
    #[allow(dead_code)]
    datagram_tx: mpsc::UnboundedSender<Bytes>,
}

struct ScreenAudioPeerEntry {
    recv_handle: JoinHandle<()>,
    /// Held so the dispatcher's route stays valid for this peer.
    #[allow(dead_code)]
    datagram_tx: mpsc::UnboundedSender<Bytes>,
}

struct VideoShareState {
    /// None: only the sound is shared.
    picture: Option<SharedPicture>,
    /// The window whose program is heard, if it is the sound of one program.
    heard: Option<String>,
    /// Screen-audio stream key (for late-joiner re-offer). None if capture failed.
    screen_audio_key: Option<[u8; 32]>,
    /// Stop flag for the screen-audio send loop.
    screen_audio_stop: Arc<AtomicBool>,
    /// Running WASAPI loopback capture (dropping/stopping it ends the capture thread).
    #[allow(dead_code)]
    screen_audio_capture: Option<Box<dyn crate::screen_audio::ScreenAudioCapture>>,
}

struct SharedPicture {
    stop: Arc<AtomicBool>,
    force_keyframe: Arc<AtomicBool>,
    backend: Box<dyn crate::display::DisplayBackend>,
    /// The video stream key (for re-offering to late joiners).
    video_key: [u8; 32],
    #[allow(dead_code)]
    thread: std::thread::JoinHandle<()>,
}

impl SharedPicture {
    /// Both are needed: dropping it stops nothing on its own (see `shutdown_video_share`).
    fn end(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.backend.stop_capture();
    }
}

/// Map a u64 channel_id (server-side identifier) into the controller's
/// fixed-size ChannelId byte array.
fn channel_id_bytes(channel_id: u64) -> ChannelId {
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&channel_id.to_be_bytes());
    out
}

impl VoiceController {
    /// Production constructor: wraps a tauri::AppHandle and uses the real
    /// audio pipeline factory.
    pub fn new(app: tauri::AppHandle) -> Self {
        Self::with_runtime(
            Arc::new(TauriEmitter::new(app)),
            Arc::new(AudioPipelineFactory),
        )
    }

    /// Test/DI constructor: inject any emitter + pipeline factory.
    pub fn with_runtime(
        emitter: Arc<dyn VoiceEventEmitter>,
        pipeline_factory: Arc<dyn VoicePipelineFactory>,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                state: VoiceState {
                    channel_id: None,
                    muted: false,
                    deafened: false,
                    transmitting: false,
                    push_to_talk: false,
                    keys_blocked: None,
                    sound_problem: None,
                    sharing: false,
                    sound_only: false,
                    may_not_speak: false,
                    camera: false,
                frames_made: 0,
                frames_sent: 0,
                shared_heard: 0,
                    peers: vec![],
                },
                muted: Arc::new(AtomicBool::new(false)),
                deafened: Arc::new(AtomicBool::new(false)),
                pre_deafen_muted: false,
                active: None,
                early: Vec::new(),
                pending_tracks: Vec::new(),
            })),
            emitter,
            pipeline_factory,
            speak_threshold: Arc::new(std::sync::atomic::AtomicU32::new(
                DEFAULT_SPEAK_THRESHOLD.to_bits(),
            )),
            ptt: Arc::new(AtomicBool::new(false)),
            transmit: Arc::new(AtomicBool::new(false)),
            clip: Default::default(),
            in_call: tokio::sync::watch::channel(false).0,
        }
    }

    /// Set the live speaking-detection threshold (the mic-sensitivity slider).
    /// Takes effect immediately for the active call's send task.
    pub fn set_speak_threshold(&self, threshold: f32) {
        self.speak_threshold
            .store(threshold.to_bits(), std::sync::atomic::Ordering::Release);
    }

    pub async fn state(&self) -> VoiceState {
        let inner = self.inner.lock().await;
        let mut st = inner.state.clone();
        (st.frames_made, st.frames_sent) = crate::voice::send::frames();
        st.shared_heard = crate::voice::recv::shared_heard();
        if let Some(call) = inner.active.as_ref() {
            for (sid, peer) in call.peers.iter() {
                if let Some(p) = st.peers.iter_mut().find(|p| p.pubkey == peer.pubkey) {
                    p.frames_heard = crate::voice::recv::frames_heard(sid);
                    p.frames_repaired = crate::voice::recv::frames_repaired(sid);
                }
            }
        }
        st
    }

    #[cfg(test)]
    pub async fn current_gate_is_ptt(&self) -> bool {
        self.state().await.push_to_talk
    }

    /// Look up the peer's long-lived public key for a given session_id.
    ///
    /// Used by bridge.rs to bridge `TrackEnabled` (which only carries
    /// session_id) into `on_peer_track_enabled` (which needs the pubkey to
    /// register the peer for UI / state tracking). The pubkey is populated
    /// by the matching `StreamKeyOffer` that always precedes `TrackEnabled`.
    pub async fn peer_pubkey_for(&self, session_id: &SessionId) -> Option<PublicKey> {
        let inner = self.inner.lock().await;
        inner
            .active
            .as_ref()
            .and_then(|c| c.peer_pubkeys.get(session_id).cloned())
    }

    /// Back-compat join used by existing tests: Open Mic, no saved volumes.
    pub async fn join(
        &self,
        channel_id: u64,
        server: Arc<dyn ServerSession>,
    ) -> Result<(), String> {
        self.join_with_config(channel_id, server, JoinConfig::default())
            .await
    }

    pub async fn join_with_config(
        &self,
        channel_id: u64,
        server: Arc<dyn ServerSession>,
        config: JoinConfig,
    ) -> Result<(), String> {
        // Auto-leave any existing call first.
        let has_active = self.inner.lock().await.active.is_some();
        if has_active {
            self.leave().await?;
        }
        // Only events from THIS join's set-up time are held for it.
        {
            let mut inner = self.inner.lock().await;
            inner.early.clear();
            inner.pending_tracks.clear();
        }

        // 1. JoinStream → session_id
        let session_id = server.join_stream(channel_id).await?;

        // 2. Derive stream key + wrap for each remote participant.
        let stream_key = farder_crypto::media::derive_stream_key();
        let participants = server.get_media_state(channel_id).await?;
        let keypair = server.my_keypair();
        let my_sk = *keypair.signing_key_bytes();
        let my_pk_bytes = *keypair.public_key().as_bytes();
        let wrapped: Vec<(PublicKey, Vec<u8>)> = participants
            .iter()
            .filter(|m| m.public_key.as_bytes() != &my_pk_bytes)
            .filter_map(|m| {
                farder_crypto::media::wrap_stream_key_for_peer(
                    &stream_key,
                    &my_sk,
                    m.public_key.as_bytes(),
                )
                .ok()
                .map(|w| (m.public_key.clone(), w))
            })
            .collect();
        if !wrapped.is_empty() {
            server
                .offer_stream_key(TrackKind::Audio, wrapped)
                .await?;
        }

        // 3. Spawn audio pipeline (mixer + send + I/O).
        let peer_rings: crate::voice::mixer::PeerRings = Default::default();
        let screen_audio_rings: crate::voice::mixer::PeerRings = Default::default();
        let muted_flag = self.inner.lock().await.muted.clone();
        self.ptt.store(config.mode == VoiceMode::PushToTalk, Ordering::Release);
        self.transmit.store(false, Ordering::Release);
        let (speak_tx, mut speak_rx) = tokio::sync::watch::channel(false);
        let (level_tx, mut level_rx) = tokio::sync::watch::channel((0.0f32, false));
        let server_for_sink = server.clone();
        let pipeline = self.pipeline_factory.spawn(PipelineParams {
            session_id,
            stream_key,
            speaker_pk: my_pk_bytes,
            peer_rings: peer_rings.clone(),
            screen_audio_rings: screen_audio_rings.clone(),
            muted: muted_flag,
            gate: crate::voice::gate::GateMode::Live { push_to_talk: self.ptt.clone(), talking: self.transmit.clone() },
            clip: self.clip.clone(),
            speak_threshold: self.speak_threshold.clone(),
            local_speaking_tx: speak_tx,
            input_level_tx: level_tx,
            datagram_sink: Box::new(move |b: Bytes| {
                let _ = server_for_sink.send_datagram(b);
            }),
            input_device: config.input_device.clone(),
            output_device: config.output_device.clone(),
        })?;

        // 4. EnableTrack last, after pipeline is up. Somebody who may only listen still joins.
        let may_not_speak = match server.enable_track(TrackKind::Audio).await {
            Ok(()) => false,
            Err(e) if e == MAY_NOT_SPEAK => true,
            Err(e) => return Err(e),
        };

        // 5. Speaking-event forwarder.
        let emitter_for_speak = self.emitter.clone();
        tokio::spawn(async move {
            while speak_rx.changed().await.is_ok() {
                let s = *speak_rx.borrow();
                emitter_for_speak.emit(
                    "voice://local-speaking",
                    serde_json::json!({ "speaking": s }),
                );
            }
        });

        // 5a. Input-level forwarder (drives the mic-sensitivity meter in
        // settings). Emits the RMS ~10x/sec while the call is active.
        let emitter_for_level = self.emitter.clone();
        tokio::spawn(async move {
            while level_rx.changed().await.is_ok() {
                let (level, sent) = *level_rx.borrow();
                emitter_for_level.emit(
                    "voice://input-level",
                    serde_json::json!({ "level": level, "sent": sent }),
                );
            }
        });

        // 5b. Connection-quality poller (only when a real connection is
        // supplied). Samples QUIC path stats ~1/s and emits the tier numbers.
        // Aborted in leave().
        let quality_poller = config.connection.as_ref().map(|conn| {
            let conn = conn.clone();
            let emitter = self.emitter.clone();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
                loop {
                    tick.tick().await;
                    let p = conn.stats().path;
                    let (rtt_ms, loss_pct) =
                        quality_from_stats(p.rtt, p.lost_packets, p.sent_packets);
                    emitter.emit(
                        "voice://connection-quality",
                        serde_json::json!({ "rtt_ms": rtt_ms, "loss_pct": loss_pct }),
                    );
                }
            })
        });

        // 6. Commit state + emit.
        let snap = {
            let mut inner = self.inner.lock().await;
            inner.state.channel_id = Some(channel_id_bytes(channel_id));
            inner.state.push_to_talk = self.push_to_talk();
            inner.active = Some(ActiveCall {
                server,
                pipeline: Some(pipeline),
                peer_rings,
                screen_audio_rings,
                peers: HashMap::new(),
                peer_keys: HashMap::new(),
                peer_pubkeys: HashMap::new(),
                video_peers: HashMap::new(),
                camera_peers: HashMap::new(),
                screen_audio_peers: HashMap::new(),
                peer_status: HashMap::new(),
                peer_volumes: config.peer_volumes.clone(),
                my_session_id: session_id,
                channel_id,
                audio_key: stream_key,
                quality_poller,
                video_share: None,
                camera: None,
            });
            self.in_call.send_replace(true);
            inner.state.clone()
        };
        self.emitter
            .emit("voice://state-changed", serde_json::to_value(&snap).unwrap_or_default());
        // Replay the key offers that arrived while we were setting up; each starts the held tracks it names.
        let early = std::mem::take(&mut self.inner.lock().await.early);
        for e in early {
            match e {
                EarlyEvent::KeyOffer { session_id, kind, sender, wrapped } => self.on_stream_key_offer(session_id, kind, sender, wrapped).await,
                EarlyEvent::Joined { session_id: who, .. } if who == session_id => {} // ourselves
                EarlyEvent::Joined { session_id, muted, deafened } => self.on_peer_stream_joined(session_id, muted, deafened).await,
            }
        }
        if may_not_speak { self.only_listens().await; }
        Ok(())
    }

    pub async fn leave(&self) -> Result<(), String> {
        // Phase 1: pull the active call out while holding the lock briefly.
        // Between here and Phase 3, inner.active is None — any concurrent
        // join() that checks active.is_some() will not see an active call.
        let call = self.inner.lock().await.active.take();
        self.clip.stop();

        if let Some(mut call) = call {
            // Phase 2: all network I/O + audio teardown outside the lock so
            // concurrent set_mute / on_peer_activity callers are not stalled
            // during these round-trips.

            // Best-effort protocol shutdown; ignore errors so leave is
            // robust against a broken connection.
            let _ = call.server.disable_track(TrackKind::Audio).await;
            // Tear down any active screen share BEFORE the call is dropped, so
            // the capture+encode thread ends and stops emitting datagrams on the
            // old connection. Dropping VideoShareState does NOT stop it; we must
            // set stop + call stop_capture explicitly (the whole stream is going
            // away so we don't bother disabling the Video track here).
            if let Some(s) = call.video_share.take() {
                shutdown_video_share(s);
            }
            let _ = call.server.leave_stream().await;
            // Stop the audio pipeline (closes channels → send/mixer exit).
            if let Some(p) = call.pipeline.take() {
                p.stop();
            }
            // Stop the connection-quality poller.
            if let Some(h) = call.quality_poller.take() {
                h.abort();
            }
            // Abort every peer recv task and unregister its dispatcher route.
            let dispatcher = call.server.dispatcher();
            for (sid, peer) in call.peers.drain() {
                peer.recv_handle.abort();
                let d = dispatcher.clone();
                tokio::spawn(async move {
                    d.unregister(&sid, TrackKind::Audio).await;
                });
            }
            for (sid, entry) in call.video_peers.drain() {
                entry.recv_handle.abort();
                let d = dispatcher.clone();
                tokio::spawn(async move {
                    d.unregister(&sid, TrackKind::Video).await;
                });
            }
            for (sid, entry) in call.camera_peers.drain() {
                entry.recv_handle.abort();
                let d = dispatcher.clone();
                tokio::spawn(async move {
                    d.unregister(&sid, TrackKind::Camera).await;
                });
            }
            for (sid, entry) in call.screen_audio_peers.drain() {
                entry.recv_handle.abort();
                let d = dispatcher.clone();
                tokio::spawn(async move {
                    d.unregister(&sid, TrackKind::ScreenAudio).await;
                });
            }
            call.peer_rings.lock().expect("peer_rings poisoned").clear();
            call.screen_audio_rings
                .lock()
                .expect("screen_audio_rings poisoned")
                .clear();
        }

        // Phase 3: re-lock to commit the cleared state, then emit.
        let snap = {
            let mut inner = self.inner.lock().await;
            inner.state = VoiceState {
                channel_id: None,
                muted: false,
                deafened: false,
                transmitting: false,
                push_to_talk: false,
                keys_blocked: None,
                sound_problem: None,
                    sharing: false,
                    sound_only: false,
                    may_not_speak: false,
                    camera: false,
                frames_made: 0,
                frames_sent: 0,
                shared_heard: 0,
                peers: vec![],
            };
            inner.muted.store(false, Ordering::Release);
            inner.deafened.store(false, Ordering::Release);
            self.transmit.store(false, Ordering::Release);
            self.in_call.send_replace(false);
            inner.pre_deafen_muted = false;
            inner.state.clone()
        };
        self.emitter
            .emit("voice://state-changed", serde_json::to_value(&snap).unwrap_or_default());
        Ok(())
    }

    /// The server refused this person's voice: muted, so nothing of the microphone leaves this PC, until
    /// they unmute themselves after they may talk again.
    async fn only_listens(&self) {
        {
            let mut inner = self.inner.lock().await;
            inner.state.may_not_speak = true;
            inner.pre_deafen_muted = true;
            self.clip.stop();
        }
        let _ = self.set_mute(true).await;
    }

    /// Asks the server again whether this person may talk. False when they may not.
    async fn ask_to_speak(&self) -> bool {
        let server = self.inner.lock().await.active.as_ref().map(|c| c.server.clone());
        let Some(server) = server else { return true };
        match server.enable_track(TrackKind::Audio).await {
            Err(e) if e == MAY_NOT_SPEAK => false,
            Err(e) => { eprintln!("[voice] could not ask whether we may talk: {e}"); true }
            Ok(()) => {
                let snap = {
                    let mut inner = self.inner.lock().await;
                    inner.state.may_not_speak = false;
                    inner.state.clone()
                };
                self.emitter.emit("voice://state-changed", serde_json::to_value(&snap).unwrap_or_default());
                true
            }
        }
    }

    /// Roles or permissions changed on a server: whoever could only listen may talk now, perhaps.
    pub async fn on_powers_changed(&self) {
        if self.inner.lock().await.state.may_not_speak { self.ask_to_speak().await; }
    }

    /// The server closed a track of our own. That also follows on our own stop, so ask before believing it.
    async fn on_own_track_disabled(&self, kind: TrackKind) {
        match kind {
            TrackKind::Audio => if !self.ask_to_speak().await { self.only_listens().await },
            TrackKind::Video => {
                let server = self.inner.lock().await.active.as_ref().filter(|c| c.video_share.as_ref().is_some_and(|s| s.picture.is_some())).map(|c| c.server.clone());
                let Some(server) = server else { return };
                if server.enable_track(TrackKind::Video).await.is_err_and(|e| e == MAY_NOT_SHARE) {
                    let _ = self.stop_screen_share().await;
                    self.emitter.emit("voice://share-ended", serde_json::json!({ "reason": MAY_NOT_SHARE }));
                }
            }
            TrackKind::Camera => {
                let server = self.inner.lock().await.active.as_ref().filter(|c| c.camera.is_some()).map(|c| c.server.clone());
                let Some(server) = server else { return };
                if server.enable_track(TrackKind::Camera).await.is_err_and(|e| e == MAY_NOT_SHOW_CAMERA) {
                    let _ = self.stop_camera().await;
                    self.emitter.emit("voice://camera-ended", serde_json::json!({ "reason": MAY_NOT_SHOW_CAMERA }));
                }
            }
            // With a picture, the picture's track says the same.
            TrackKind::ScreenAudio => {
                let server = self.inner.lock().await.active.as_ref().filter(|c| c.video_share.as_ref().is_some_and(|s| s.picture.is_none())).map(|c| c.server.clone());
                let Some(server) = server else { return };
                if server.enable_track(TrackKind::ScreenAudio).await.is_err_and(|e| e == MAY_NOT_SHARE) {
                    let _ = self.stop_screen_share().await;
                    self.emitter.emit("voice://share-ended", serde_json::json!({ "reason": MAY_NOT_SHARE }));
                }
            }
        }
    }

    /// Turns the own camera on for the others. The pictures come with [`send_camera`](Self::send_camera).
    pub async fn start_camera(&self) -> Result<(), String> {
        let (server, channel_id, session) = {
            let inner = self.inner.lock().await;
            let call = inner.active.as_ref().ok_or("not in a call")?;
            if call.camera.is_some() { return Ok(()); }
            (call.server.clone(), call.channel_id, call.my_session_id)
        };
        if !server.knows_cameras() { return Err("This server is too old for cameras. It needs an update.".into()); }
        let key = farder_crypto::media::derive_stream_key();
        // The key goes first, so that the pictures can be opened as soon as the track is announced.
        offer_track_key(&server, channel_id, TrackKind::Camera, &key).await?;
        server.enable_track(TrackKind::Camera).await?;
        let speaker = *server.my_keypair().public_key().as_bytes();
        let kept = {
            let mut inner = self.inner.lock().await;
            match inner.active.as_mut() {
                Some(call) if call.my_session_id == session && call.camera.is_none() => {
                    call.camera = Some(CameraState { key, sender: crate::voice::send_video::VideoSender::new(TrackKind::Camera, key, session, speaker) });
                    true
                }
                _ => false,
            }
        };
        if !kept { return Err("the call ended".into()); }
        self.say_sharing().await;
        Ok(())
    }

    /// One compressed picture (H.264, Annex B) of the own camera. Ignored when it is off.
    pub async fn send_camera(&self, data: Vec<u8>, is_keyframe: bool) {
        let mut inner = self.inner.lock().await;
        let Some(call) = inner.active.as_mut() else { return };
        let (server, Some(camera)) = (call.server.clone(), call.camera.as_mut()) else { return };
        let ask = camera.sender.send(&crate::video_encoder::EncodedFrame { data: data.clone(), is_keyframe, timestamp_ms: 0 }, server.waiting(), |b| { let _ = server.send_datagram(b); });
        drop(inner);
        if ask { self.emitter.emit("voice://camera-keyframe", serde_json::json!({})); }
        // Every window that shows cameras shows exactly what the others get.
        use base64::Engine;
        self.emitter.emit("voice://self-camera-frame", serde_json::json!({ "data": base64::engine::general_purpose::STANDARD.encode(&data), "key": is_keyframe }));
    }

    pub async fn stop_camera(&self) -> Result<(), String> {
        let server = {
            let mut inner = self.inner.lock().await;
            inner.active.as_mut().and_then(|c| c.camera.take().map(|_| c.server.clone()))
        };
        if let Some(server) = server {
            let _ = server.disable_track(TrackKind::Camera).await;
            self.say_sharing().await;
        }
        Ok(())
    }

    pub async fn set_mute(&self, muted: bool) -> Result<(), String> {
        if !muted && self.inner.lock().await.state.may_not_speak && !self.ask_to_speak().await {
            return Ok(());
        }
        let (snap, server) = {
            let mut inner = self.inner.lock().await;
            inner.muted.store(muted, Ordering::Release);
            inner.state.muted = muted;
            let server = inner.active.as_ref().map(|c| c.server.clone());
            (inner.state.clone(), server)
        };
        if let Some(server) = server {
            if let Err(e) = server.set_mute(muted).await {
                eprintln!("[voice] set_mute server notify failed: {e}");
            }
        }
        self.emitter
            .emit("voice://state-changed", serde_json::to_value(&snap).unwrap_or_default());
        Ok(())
    }

    /// A sound for everybody in the call, also while the microphone is muted. Not for somebody who may only listen, nor while
    /// deafened: one should hear what one plays.
    pub async fn play_sound(&self, pcm: Vec<f32>) -> Result<(), String> {
        let inner = self.inner.lock().await;
        if inner.active.is_none() { return Err("You are not in a call.".into()); }
        if inner.state.may_not_speak { return Err("This server lets you listen here, but not talk.".into()); }
        if inner.state.deafened { return Err("You have switched your sound off. Switch it on to play something.".into()); }
        self.clip.play(pcm); // still locked: whoever takes the permission away stops it after this
        Ok(())
    }

    pub fn stop_sound(&self) { self.clip.stop(); }

    pub async fn set_deafen(&self, deafened: bool) -> Result<(), String> {
        let (snap, server) = {
            let mut inner = self.inner.lock().await;
            if deafened {
                inner.pre_deafen_muted = inner.muted.load(Ordering::Acquire);
                inner.muted.store(true, Ordering::Release);
                inner.deafened.store(true, Ordering::Release);
                self.clip.stop();
            } else {
                let restore = inner.pre_deafen_muted;
                inner.muted.store(restore, Ordering::Release);
                inner.deafened.store(false, Ordering::Release);
            }
            inner.state.muted = inner.muted.load(Ordering::Acquire);
            inner.state.deafened = deafened;
            let server = inner.active.as_ref().map(|c| c.server.clone());
            (inner.state.clone(), server)
        };
        if let Some(server) = server {
            if let Err(e) = server.set_deafen(deafened).await {
                eprintln!("[voice] set_deafen server notify failed: {e}");
            }
        }
        self.emitter
            .emit("voice://state-changed", serde_json::to_value(&snap).unwrap_or_default());
        Ok(())
    }

    /// Push-to-talk or Open Mic, also in the middle of a call.
    pub async fn set_mode(&self, mode: VoiceMode) {
        self.ptt.store(mode == VoiceMode::PushToTalk, Ordering::Release);
        let snap = {
            let mut inner = self.inner.lock().await;
            if inner.active.is_none() { return; }
            inner.state.push_to_talk = self.push_to_talk();
            inner.state.clone()
        };
        self.emitter.emit("voice://state-changed", serde_json::to_value(&snap).unwrap_or_default());
    }

    pub fn push_to_talk(&self) -> bool {
        self.ptt.load(Ordering::Acquire)
    }

    /// Follows whether a call is active (`keys.rs` looks at keys only then).
    pub fn in_call(&self) -> tokio::sync::watch::Receiver<bool> {
        self.in_call.subscribe()
    }

    /// The push-to-talk key is down or not. Says so on screen when it changed.
    pub async fn set_transmitting(&self, transmitting: bool) {
        if self.transmit.load(Ordering::Acquire) == transmitting { return; }
        let snap = {
            let mut inner = self.inner.lock().await;
            // Nothing is opened outside a call: the next one would start with the microphone on.
            let on = transmitting && inner.active.is_some();
            self.transmit.store(on, Ordering::Release);
            if inner.state.transmitting == on { return; }
            inner.state.transmitting = on;
            inner.state.clone()
        };
        self.emitter.emit("voice://state-changed", serde_json::to_value(&snap).unwrap_or_default());
    }

    /// The mute key. In a game nobody sees the button, so the main window plays a sound for it (`voice://key`).
    pub async fn key_mute(&self) {
        let on = !self.inner.lock().await.state.muted;
        let _ = self.set_mute(on).await;
        self.emitter.emit("voice://key", serde_json::json!({ "what": "mute", "on": on }));
    }

    pub async fn key_deafen(&self) {
        let on = !self.inner.lock().await.state.deafened;
        let _ = self.set_deafen(on).await;
        self.emitter.emit("voice://key", serde_json::json!({ "what": "deafen", "on": on }));
    }

    /// Runs as long as the app: tells the page when a microphone or loudspeaker goes missing or comes back during a call.
    pub async fn watch_devices(self: Arc<Self>) {
        let mut in_call = self.in_call();
        loop {
            if in_call.wait_for(|on| *on).await.is_err() { return; }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let now = crate::audio_cpal::problem().map(str::to_string);
            let snap = {
                let mut inner = self.inner.lock().await;
                if inner.active.is_none() || inner.state.sound_problem == now { continue; }
                inner.state.sound_problem = now;
                inner.state.clone()
            };
            self.emitter.emit("voice://state-changed", serde_json::to_value(&snap).unwrap_or_default());
        }
    }

    /// Windows hides the keys from Farder while this program is in front. Stays until a key is seen after all, or the call ends.
    pub async fn keys_blocked(&self, by: Option<String>) {
        let snap = {
            let mut inner = self.inner.lock().await;
            if inner.active.is_none() { return; }
            inner.state.keys_blocked = by;
            inner.state.clone()
        };
        self.emitter.emit("voice://state-changed", serde_json::to_value(&snap).unwrap_or_default());
    }

    /// Clamp a per-peer volume (keyed by pubkey hex) and, if that peer is
    /// currently in the call, update its live mixer gain. Persistence is
    /// handled by the command layer so the controller stays independent of
    /// the settings file in tests.
    pub async fn set_peer_volume(&self, pubkey_hex: String, volume: f32) -> Result<(), String> {
        let clamped = volume.clamp(0.0, 2.0);
        let inner = self.inner.lock().await;
        if let Some(call) = inner.active.as_ref() {
            let rings = call.peer_rings.lock().expect("peer_rings poisoned");
            for (sid, (_, gain)) in rings.iter() {
                if let Some(entry) = call.peers.get(sid) {
                    if entry.pubkey.to_string() == pubkey_hex {
                        gain.store(clamped.to_bits(), Ordering::Release);
                    }
                }
            }
        }
        Ok(())
    }

    /// Set a peer's GAME-AUDIO (ScreenAudio) volume, independent of their voice.
    pub async fn set_screen_audio_gain(&self, pubkey_hex: String, gain: f32) -> Result<(), String> {
        let clamped = gain.clamp(0.0, 2.0);
        let inner = self.inner.lock().await;
        if let Some(call) = inner.active.as_ref() {
            let rings = call.screen_audio_rings.lock().expect("screen_audio_rings poisoned");
            for (sid, (_, g)) in rings.iter() {
                if let Some(pk) = call.peer_pubkeys.get(sid) {
                    if pk.to_string() == pubkey_hex {
                        g.store(clamped.to_bits(), Ordering::Release);
                    }
                }
            }
        }
        Ok(())
    }

    // ── Inbound media-event handlers (Task 11 wires server events to these) ──

    /// Server told us a peer offered us a wrapped stream key. Unwrap it with
    /// our long-lived keypair and remember it for the matching TrackEnabled.
    pub async fn on_stream_key_offer(
        &self,
        session_id: SessionId,
        kind: TrackKind,
        sender_pubkey: PublicKey,
        wrapped_key: Vec<u8>,
    ) {
        let mut inner = self.inner.lock().await;
        if inner.active.is_none() {
            if inner.early.len() < EARLY_EVENTS_MAX {
                inner.early.push(EarlyEvent::KeyOffer { session_id, kind, sender: sender_pubkey, wrapped: wrapped_key });
            }
            return;
        }
        let call = match inner.active.as_mut() {
            Some(c) => c,
            None => return,
        };
        let keypair = call.server.my_keypair();
        let my_sk = *keypair.signing_key_bytes();
        match farder_crypto::media::unwrap_stream_key(
            &wrapped_key,
            &my_sk,
            sender_pubkey.as_bytes(),
        ) {
            Ok(key) => {
                call.peer_keys.insert((session_id, kind), key);
                call.peer_pubkeys.insert(session_id, sender_pubkey.clone());
            }
            Err(e) => {
                eprintln!("[voice] unwrap_stream_key: {e}");
                return;
            }
        }
        // Start the track this key is for, if it was announced before. The session's other tracks go on waiting for theirs:
        // starting them now would lose them, because each kind has its own key.
        let held = inner.pending_tracks.len();
        inner.pending_tracks.retain(|t| *t != (session_id, kind));
        let ready = inner.pending_tracks.len() < held;
        drop(inner);
        if ready {
            self.on_peer_track_enabled(session_id, sender_pubkey, kind).await;
        }
    }

    /// The server's TrackEnabled (it names only the session). Starts the track now if its key offer came
    /// first (that also says who the session is), otherwise holds it until that key arrives.
    pub async fn on_track_enabled(&self, session_id: SessionId, kind: TrackKind) {
        let pk = {
            let mut inner = self.inner.lock().await;
            let known = inner.active.as_ref().filter(|c| c.peer_keys.contains_key(&(session_id, kind))).and_then(|c| c.peer_pubkeys.get(&session_id).cloned());
            if known.is_none() && inner.pending_tracks.len() < EARLY_EVENTS_MAX && !inner.pending_tracks.contains(&(session_id, kind)) {
                inner.pending_tracks.push((session_id, kind));
            }
            known
        };
        if let Some(pk) = pk {
            self.on_peer_track_enabled(session_id, pk, kind).await;
        }
    }

    /// Server announced a peer enabled a track. Dispatches to the audio or
    /// video handler based on `kind`.
    pub async fn on_peer_track_enabled(
        &self,
        session_id: SessionId,
        peer_pubkey: PublicKey,
        kind: TrackKind,
    ) {
        match kind {
            TrackKind::Audio => self.on_peer_audio_track_enabled(session_id, peer_pubkey).await,
            TrackKind::Video | TrackKind::Camera => self.on_peer_video_track_enabled(session_id, peer_pubkey, kind).await,
            TrackKind::ScreenAudio => self.on_peer_screen_audio_track_enabled(session_id, peer_pubkey).await,
        }
    }

    /// Spawn an audio RecvTask, register a per-peer ring with the mixer, and
    /// register a dispatcher route so inbound datagrams get to this peer.
    async fn on_peer_audio_track_enabled(&self, session_id: SessionId, peer_pubkey: PublicKey) {
        let mut inner = self.inner.lock().await;
        let deafened_flag = inner.deafened.clone();
        let call = match inner.active.as_mut() {
            Some(c) => c,
            None => return,
        };
        if call.peers.contains_key(&session_id) {
            return; // already running
        }
        let stream_key = match call.peer_keys.get(&(session_id, TrackKind::Audio)) {
            Some(k) => *k,
            None => {
                eprintln!(
                    "[voice] TrackEnabled(Audio) for unknown session; missing StreamKeyOffer?"
                );
                return;
            }
        };
        let ring = Arc::new(PeerPcmRing::new(10));
        let pubkey_hex = peer_pubkey.to_string();
        let seed_gain = call
            .peer_volumes
            .get(&pubkey_hex)
            .copied()
            .unwrap_or(1.0)
            .clamp(0.0, 2.0);
        let gain = Arc::new(std::sync::atomic::AtomicU32::new(seed_gain.to_bits()));
        call.peer_rings
            .lock()
            .expect("peer_rings poisoned")
            .insert(session_id, (ring.clone(), gain));

        let (tx, rx) = mpsc::unbounded_channel::<Bytes>();
        let dispatcher = call.server.dispatcher();
        let tx_for_register = tx.clone();
        tokio::spawn(async move {
            dispatcher.register(session_id, TrackKind::Audio, tx_for_register).await;
        });

        let recv_handle = tokio::spawn(async move {
            crate::voice::recv::run(crate::voice::recv::RecvTaskConfig {
                session_id,
                stream_key,
                deafened: deafened_flag,
                datagram_rx: rx,
                pcm_ring: ring,
                clean: || crate::voice::apm::current().incoming,
                voice: true,
            })
            .await;
        });

        call.peers.insert(
            session_id,
            PeerEntry {
                pubkey: peer_pubkey.clone(),
                recv_handle,
                datagram_tx: tx,
            },
        );
        let (m, d) = call
            .peer_status
            .get(&session_id)
            .copied()
            .unwrap_or((false, false));
        if !inner.state.peers.iter().any(|p| p.pubkey == peer_pubkey) {
            inner.state.peers.push(VoicePeer {
                pubkey: peer_pubkey,
                speaking: false,
                muted: m,
                deafened: d,
                frames_heard: 0,
                frames_repaired: 0,
            });
        }
        let snap = inner.state.clone();
        drop(inner);
        self.emitter
            .emit("voice://state-changed", serde_json::to_value(&snap).unwrap_or_default());
    }

    /// The two kinds of picture: the receivers kept for it, and the events that tell the page of a picture and of on/off.
    fn pictures(call: &mut ActiveCall, kind: TrackKind) -> (&mut HashMap<SessionId, VideoPeerEntry>, &'static str, &'static str) {
        if kind == TrackKind::Camera { (&mut call.camera_peers, "voice://peer-camera-frame", "voice://peer-camera") }
        else { (&mut call.video_peers, "voice://peer-video-frame", "voice://peer-video-sharing") }
    }

    /// Spawn a video recv task for the peer and register a dispatcher route
    /// so inbound video datagrams get to this peer's recv task.
    async fn on_peer_video_track_enabled(&self, session_id: SessionId, peer_pubkey: PublicKey, kind: TrackKind) {
        let emitter = self.emitter.clone();
        let mut inner = self.inner.lock().await;
        let call = match inner.active.as_mut() {
            Some(c) => c,
            None => return,
        };
        let (running, frame_event, on_event) = Self::pictures(call, kind);
        if running.contains_key(&session_id) {
            return; // already running
        }
        let stream_key = match call.peer_keys.get(&(session_id, kind)) {
            Some(k) => *k,
            None => {
                eprintln!("[voice] TrackEnabled({kind:?}) for a session without its key; missing StreamKeyOffer?");
                return;
            }
        };
        let (tx, rx) = mpsc::unbounded_channel::<Bytes>();
        let dispatcher = call.server.dispatcher();
        let tx_for_register = tx.clone();
        tokio::spawn(async move {
            dispatcher.register(session_id, kind, tx_for_register).await;
        });

        let session_hex = hex::encode(session_id);
        let peer_hex = peer_pubkey.to_string();
        let peer_hex_for_emit = peer_hex.clone();
        let recv_handle = tokio::spawn(async move {
            crate::voice::recv_video::run(
                crate::voice::recv_video::RecvVideoConfig { session_id, stream_key, datagram_rx: rx },
                move |v| {
                    use base64::Engine;
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&v.data);
                    emitter.emit(
                        frame_event,
                        serde_json::json!({ "session": session_hex, "pubkey": peer_hex, "data": b64, "key": v.is_keyframe, "seq": v.seq }),
                    );
                },
            )
            .await;
        });

        Self::pictures(call, kind).0.insert(session_id, VideoPeerEntry { recv_handle, datagram_tx: tx });
        drop(inner);
        self.emitter.emit(
            on_event,
            serde_json::json!({ "pubkey": peer_hex_for_emit, "sharing": true }),
        );
    }

    /// Spawn a screen/game-audio RecvTask for the peer, register an independent
    /// ring + gain (NOT tied to that peer's voice gain) with the mixer, and
    /// register a dispatcher route so inbound ScreenAudio datagrams reach this
    /// task. Mirrors `on_peer_audio_track_enabled` minus the VoicePeer /
    /// peer_status / peer_volumes / UI-state plumbing.
    async fn on_peer_screen_audio_track_enabled(&self, session_id: SessionId, peer_pubkey: PublicKey) {
        let mut inner = self.inner.lock().await;
        let deafened_flag = inner.deafened.clone();
        let call = match inner.active.as_mut() {
            Some(c) => c,
            None => return,
        };
        if call.screen_audio_peers.contains_key(&session_id) {
            return; // already running
        }
        let stream_key = match call.peer_keys.get(&(session_id, TrackKind::ScreenAudio)) {
            Some(k) => *k,
            None => {
                eprintln!("[voice] TrackEnabled(ScreenAudio) for session with no key; missing StreamKeyOffer(ScreenAudio)?");
                return;
            }
        };
        let ring = Arc::new(PeerPcmRing::new(10));
        // Fresh, independent gain (default unity). The screen-audio volume
        // slider (Phase E) will drive this ring's gain, separate from voice.
        let gain = Arc::new(std::sync::atomic::AtomicU32::new(1.0f32.to_bits()));
        call.screen_audio_rings
            .lock()
            .expect("screen_audio_rings poisoned")
            .insert(session_id, (ring.clone(), gain));

        let (tx, rx) = mpsc::unbounded_channel::<Bytes>();
        let dispatcher = call.server.dispatcher();
        let tx_for_register = tx.clone();
        tokio::spawn(async move {
            dispatcher.register(session_id, TrackKind::ScreenAudio, tx_for_register).await;
        });

        let recv_handle = tokio::spawn(async move {
            crate::voice::recv::run(crate::voice::recv::RecvTaskConfig {
                session_id,
                stream_key,
                deafened: deafened_flag,
                datagram_rx: rx,
                pcm_ring: ring,
                clean: || false,
                voice: false,
            })
            .await;
        });

        call.screen_audio_peers
            .insert(session_id, ScreenAudioPeerEntry { recv_handle, datagram_tx: tx });
        drop(inner);
        self.emitter.emit("voice://peer-sound-sharing", serde_json::json!({ "pubkey": peer_pubkey.to_string(), "sharing": true }));
    }

    /// Peer disabled a track. For Video: tears down the video recv task +
    /// dispatcher route, then emits `voice://peer-video-sharing {sharing:false}`
    /// so the UI clears the LIVE badge. For Audio: tears down their recv task +
    /// dispatcher route + drops their ring, then re-emits the full state snapshot.
    pub async fn on_peer_track_disabled(&self, session_id: SessionId, kind: TrackKind) {
        if self.inner.lock().await.active.as_ref().is_some_and(|c| c.my_session_id == session_id) {
            return self.on_own_track_disabled(kind).await;
        }
        self.inner.lock().await.pending_tracks.retain(|t| *t != (session_id, kind));
        if matches!(kind, TrackKind::Video | TrackKind::Camera) {
            let shed: Option<(String, &'static str)> = {
                let mut inner = self.inner.lock().await;
                if let Some(call) = inner.active.as_mut() {
                    let (running, _, on_event) = Self::pictures(call, kind);
                    if let Some(entry) = running.remove(&session_id) {
                        let pubkey_str = call.peer_pubkeys.get(&session_id).map(|p| p.to_string());
                        entry.recv_handle.abort();
                        let dispatcher = call.server.dispatcher();
                        tokio::spawn(async move {
                            dispatcher.unregister(&session_id, kind).await;
                        });
                        pubkey_str.map(|p| (p, on_event))
                    } else {
                        None
                    }
                } else {
                    None
                }
            }; // lock released here
            if let Some((pubkey, on_event)) = shed {
                self.emitter.emit(
                    on_event,
                    serde_json::json!({ "pubkey": pubkey, "sharing": false }),
                );
            }
            return;
        }
        if matches!(kind, TrackKind::ScreenAudio) {
            let mut who: Option<String> = None;
            let mut inner = self.inner.lock().await;
            if let Some(call) = inner.active.as_mut() {
                if let Some(entry) = call.screen_audio_peers.remove(&session_id) {
                    who = call.peer_pubkeys.get(&session_id).map(|p| p.to_string());
                    entry.recv_handle.abort();
                    call.screen_audio_rings
                        .lock()
                        .expect("screen_audio_rings poisoned")
                        .remove(&session_id);
                    let dispatcher = call.server.dispatcher();
                    tokio::spawn(async move {
                        dispatcher.unregister(&session_id, TrackKind::ScreenAudio).await;
                    });
                }
            }
            drop(inner);
            if let Some(pubkey) = who { self.emitter.emit("voice://peer-sound-sharing", serde_json::json!({ "pubkey": pubkey, "sharing": false })); }
            return;
        }
        // Audio teardown: remove peer, ring, dispatcher route, and re-emit state.
        let snap = {
            let mut inner = self.inner.lock().await;
            let removed_pubkey: Option<PublicKey> = {
                let call = match inner.active.as_mut() {
                    Some(c) => c,
                    None => return,
                };
                // Drop any mute/deafen seed for this session so it can't leak or
                // seed a rebuilt VoicePeer with stale state if the id recurs.
                call.peer_status.remove(&session_id);
                if let Some(peer) = call.peers.remove(&session_id) {
                    peer.recv_handle.abort();
                    call.peer_rings
                        .lock()
                        .expect("peer_rings poisoned")
                        .remove(&session_id);
                    let dispatcher = call.server.dispatcher();
                    tokio::spawn(async move {
                        dispatcher.unregister(&session_id, TrackKind::Audio).await;
                    });
                    Some(peer.pubkey)
                } else {
                    None
                }
            };
            let pk = match removed_pubkey {
                Some(pk) => pk,
                None => return, // no peer with that session_id; no-op
            };
            inner.state.peers.retain(|p| p.pubkey != pk);
            inner.state.clone()
        };
        self.emitter
            .emit("voice://state-changed", serde_json::to_value(&snap).unwrap_or_default());
    }

    /// Peer left the stream entirely (different event from TrackDisabled but
    /// same controller-side cleanup).
    pub async fn on_peer_stream_left(&self, session_id: SessionId) {
        // Our own: the server took us out (we may not be in this channel any more). After our own leave nothing is active.
        let mine = self.inner.lock().await.active.as_ref().filter(|c| c.my_session_id == session_id).map(|c| c.channel_id);
        if let Some(channel_id) = mine {
            let _ = self.leave().await;
            self.emitter.emit("voice://put-out", serde_json::json!({ "channel_id": channel_id }));
            return;
        }
        // A peer leaving the call emits only StreamLeft (no per-track TrackDisabled),
        // so we must tear down every track kind for this session here — otherwise a
        // sharing peer's video/screen-audio recv task + ring leak (the screen-audio
        // ring would keep being mixed as silence forever). Each on_peer_track_disabled
        // arm guards on presence, so calling it for a kind the peer never had is a no-op.
        self.on_peer_track_disabled(session_id, TrackKind::Audio).await;
        self.on_peer_track_disabled(session_id, TrackKind::Video).await;
        self.on_peer_track_disabled(session_id, TrackKind::Camera).await;
        self.on_peer_track_disabled(session_id, TrackKind::ScreenAudio).await;
    }

    /// A peer's StreamJoined arrived — remember their initial mute/deafen so
    /// it seeds the VoicePeer when their TrackEnabled registers them.
    pub async fn on_peer_stream_joined(&self, session_id: SessionId, muted: bool, deafened: bool) {
        // Our VOICE must reach the newcomer too. Our audio key was wrapped only for the people present when we
        // joined, and the server does not replay tracks to a late joiner, so without this the person who joins
        // second hears nobody who was already there (found 2026-11-28: the selftest's frames-heard check).
        let audio = {
            let mut inner = self.inner.lock().await;
            if inner.active.is_none() {
                if inner.early.len() < EARLY_EVENTS_MAX { inner.early.push(EarlyEvent::Joined { session_id, muted, deafened }); }
                return;
            }
            inner.active.as_ref().map(|c| (c.server.clone(), c.channel_id, c.audio_key))
        };
        if let Some((server, channel_id, audio_key)) = audio {
            if let Err(e) = offer_track_key(&server, channel_id, TrackKind::Audio, &audio_key).await {
                eprintln!("[voice] re-offer of audio key on peer join failed: {e}");
            }
            // Re-announce the Audio track so the newcomer builds its receive route (a duplicate for the others
            // is a no-op: their route for us already exists).
            if !self.inner.lock().await.state.may_not_speak {
                if let Err(e) = server.enable_track(TrackKind::Audio).await {
                    eprintln!("[voice] re-enable Audio on peer join failed: {e}");
                }
            }
        }
        // The same for our camera; the page makes a whole picture next, so the newcomer sees it at once.
        let camera = self.inner.lock().await.active.as_ref().and_then(|c| c.camera.as_ref().map(|m| (c.server.clone(), c.channel_id, m.key)));
        if let Some((server, channel_id, key)) = camera {
            if let Err(e) = offer_track_key(&server, channel_id, TrackKind::Camera, &key).await {
                eprintln!("[voice] re-offer of the camera key on peer join failed: {e}");
            }
            if let Err(e) = server.enable_track(TrackKind::Camera).await {
                eprintln!("[voice] re-enable Camera on peer join failed: {e}");
            }
            self.emitter.emit("voice://camera-keyframe", serde_json::json!({}));
        }
        let reoffer = {
            let mut inner = self.inner.lock().await;
            match inner.active.as_mut() {
                Some(call) => {
                    call.peer_status.insert(session_id, (muted, deafened));
                    // If we're sharing, re-offer the video key to everyone (the
                    // new member is now in get_media_state) and force a keyframe
                    // so they can start decoding immediately. Capture what we need
                    // to offer AFTER releasing the lock (don't hold the inner lock
                    // across the offer_track_key await).
                    if let Some(s) = call.video_share.as_ref() {
                        if let Some(p) = &s.picture { p.force_keyframe.store(true, Ordering::Relaxed); }
                        Some((call.server.clone(), call.channel_id, s.picture.as_ref().map(|p| p.video_key), s.screen_audio_key))
                    } else {
                        None
                    }
                }
                None => None,
            }
        };
        if let Some((server, channel_id, video_key, screen_audio_key)) = reoffer {
            if let Some(video_key) = video_key {
                if let Err(e) = offer_track_key(&server, channel_id, TrackKind::Video, &video_key).await {
                    eprintln!("[voice] re-offer of video key on peer join failed: {e}");
                }
                // Re-enable the Video track so the server re-broadcasts TrackEnabled
                // to the new joiner (the server doesn't replay existing tracks on
                // join). The key offer above is sent first on this ordered stream, so
                // the joiner's on_peer_video_track_enabled finds it and spins up the
                // recv route. Existing viewers get a duplicate TrackEnabled, which is
                // a no-op (their video_peers route already exists).
                if let Err(e) = server.enable_track(TrackKind::Video).await {
                    eprintln!("[voice] re-enable Video on peer join failed: {e}");
                }
            }
            // If we're ALSO sharing screen/game audio, re-offer its key + re-enable
            // the ScreenAudio track so the late joiner can decrypt + receive it too.
            if let Some(sa_key) = screen_audio_key {
                if let Err(e) = offer_track_key(&server, channel_id, TrackKind::ScreenAudio, &sa_key).await {
                    eprintln!("[voice] re-offer screen-audio key on join failed: {e}");
                }
                if let Err(e) = server.enable_track(TrackKind::ScreenAudio).await {
                    eprintln!("[voice] re-enable ScreenAudio on join failed: {e}");
                }
            }
        }
    }

    /// A peer toggled mute/deafen — update the live peer (if registered) and
    /// the seed map, then re-emit the full state snapshot.
    pub async fn on_peer_stream_state(&self, session_id: SessionId, muted: bool, deafened: bool) {
        let snap = {
            let mut inner = self.inner.lock().await;
            let pk = inner
                .active
                .as_ref()
                .and_then(|c| c.peers.get(&session_id).map(|p| p.pubkey.clone()));
            if let Some(call) = inner.active.as_mut() {
                call.peer_status.insert(session_id, (muted, deafened));
            }
            if let Some(pk) = pk {
                for peer in inner.state.peers.iter_mut() {
                    if peer.pubkey == pk {
                        peer.muted = muted;
                        peer.deafened = deafened;
                        break;
                    }
                }
            }
            inner.state.clone()
        };
        self.emitter
            .emit("voice://state-changed", serde_json::to_value(&snap).unwrap_or_default());
    }

    /// Who of the others is talking, from the sound that arrived until now. Called ten times a second during a call.
    pub async fn notice_talking(&self, now: std::time::Instant) {
        let changed: Vec<(SessionId, bool)> = {
            let inner = self.inner.lock().await;
            let Some(call) = inner.active.as_ref() else { return };
            call.peers.iter().filter_map(|(sid, p)| {
                let talking = recv::talked_at(sid).is_some_and(|at| now.saturating_duration_since(at) < PAUSE);
                let shown = inner.state.peers.iter().find(|s| s.pubkey == p.pubkey)?.speaking;
                (talking != shown).then_some((*sid, talking))
            }).collect()
        };
        for (sid, talking) in changed {
            self.on_peer_activity(sid, TrackKind::Audio, talking).await;
        }
    }

    /// Flip the speaking flag on the matching peer + emit `voice://peer-speaking`.
    pub async fn on_peer_activity(
        &self,
        session_id: SessionId,
        kind: TrackKind,
        active: bool,
    ) {
        if !matches!(kind, TrackKind::Audio) {
            return;
        }
        let pubkey_opt = {
            let mut inner = self.inner.lock().await;
            let pk = inner
                .active
                .as_ref()
                .and_then(|c| c.peers.get(&session_id).map(|p| p.pubkey.clone()));
            if let Some(pk) = pk.as_ref() {
                for peer in inner.state.peers.iter_mut() {
                    if &peer.pubkey == pk {
                        peer.speaking = active;
                        break;
                    }
                }
            }
            pk
        };
        if let Some(pk) = pubkey_opt {
            self.emitter.emit(
                "voice://peer-speaking",
                serde_json::json!({
                    "session_id": session_id,
                    "pubkey": pk.to_string(),
                    "active": active,
                }),
            );
        }
    }

    /// Start sharing our screen into the active call: derive a video key, offer
    /// it to current members, enable the Video track, and drive the Phase B
    /// capture->encode loop into the C1 VideoSender over this call's connection.
    /// `sound`: see `screen_audio::choose`. Ok(Some(why)): it is shared, but without its sound.
    /// `picture` false: only the sound. Nothing is filmed then, and no sound is an error.
    pub async fn start_screen_share_with(&self, picture: bool, fps: u32, max_width: u32, max_height: u32, source_id: Option<String>, sound: Option<String>) -> Result<Option<String>, String> {
        let (server, my_session_id, channel_id, my_pk_bytes, already) = {
            let inner = self.inner.lock().await;
            match inner.active.as_ref() {
                Some(c) => {
                    let kp = c.server.my_keypair();
                    (c.server.clone(), c.my_session_id, c.channel_id, *kp.public_key().as_bytes(), c.video_share.is_some())
                }
                None => return Err("not in a voice channel".into()),
            }
        };
        if already {
            return Err("already sharing your screen".into());
        }

        let backend = crate::display::make_display_backend();
        let source_id = match source_id {
            Some(id) => id,
            None => {
                let sources = backend.enumerate_sources()?;
                sources.first().map(|s| s.id.clone()).ok_or("no capture source")?
            }
        };
        // The window whose program is heard: the shared one, or one chosen for its sound.
        let heard = sound.as_deref().filter(|s| s.starts_with("window:")).or(Some(source_id.as_str()).filter(|s| sound.is_none() && s.starts_with("window:"))).map(str::to_string);
        let sound = crate::screen_audio::choose(sound.as_deref(), source_id.starts_with("window:"), heard.as_deref().and_then(|w| backend.program_of(w)));
        if !picture { return self.share_only_sound(server, my_session_id, channel_id, my_pk_bytes, backend, heard, sound).await; }

        // Start capture. On Wayland it waits until the person has chosen in a window of the desktop, which takes as long as it takes:
        // the call goes on meanwhile, and people come and go.
        let shown = source_id.clone();
        let format = crate::display::DisplayFormat { fps, max_width, max_height, gpu: crate::screenshare::choice() == crate::video_encoder::Choice::Gpu };
        let (backend, rx) = tokio::task::spawn_blocking(move || { let rx = backend.start_capture(&source_id, format); (backend, rx) }).await.map_err(|e| e.to_string())?;
        let rx = rx?;
        if !self.inner.lock().await.active.as_ref().is_some_and(|c| c.my_session_id == my_session_id) {
            let _ = backend.stop_capture();
            return Err("not in a voice channel".into());
        }

        // Derive + offer the video key to current members.
        let video_key = farder_crypto::media::derive_stream_key();
        if let Err(e) = offer_track_key(&server, channel_id, TrackKind::Video, &video_key).await {
            let _ = backend.stop_capture();
            return Err(e);
        }


        let stop = Arc::new(AtomicBool::new(false));
        let force_keyframe = Arc::new(AtomicBool::new(false));

        // Spawn the capture->encode->send thread (encoder is !Send -> built inside).
        let stop_t = stop.clone();
        let (force_t, ask_t) = (force_keyframe.clone(), force_keyframe.clone());
        let server_t = server.clone();
        let emitter_t = self.emitter.clone();
        // Bitrate ~ pixels × fps (≈0.1 bit/px/frame), clamped to a sane range.
        let video_bitrate = ((max_width as u64 * max_height as u64 * fps as u64 / 10)
            .clamp(1_000_000, 16_000_000)) as u32;
        let thread = std::thread::spawn(move || {
            let mut encoder = crate::video_encoder::VideoEncoder::new(fps, video_bitrate);
            let told = emitter_t.clone();
            encoder.tell = Box::new(move |r| told.emit("voice://share-encoder", serde_json::to_value(r).unwrap_or_default()));
            let mut sender = crate::voice::send_video::VideoSender::new(TrackKind::Video, video_key, my_session_id, my_pk_bytes);
            let (stopped, ended) = (stop_t.clone(), emitter_t.clone());
            crate::screenshare::run_encode_loop(rx, encoder, stop_t, force_t, fps, max_width, max_height, move |enc| {
                // Self-preview: emit the same encoded frame locally so the sharer's
                // stage shows exactly what's being sent (no second capture).
                use base64::Engine;
                let b64 = base64::engine::general_purpose::STANDARD.encode(&enc.data);
                emitter_t.emit(
                    "voice://self-video-frame",
                    serde_json::json!({ "data": b64, "key": enc.is_keyframe, "seq": enc.timestamp_ms }),
                );
                if sender.send(&enc, server_t.waiting(), |b| { let _ = server_t.send_datagram(b); }) { ask_t.store(true, Ordering::Relaxed); }
            });
            // Nobody stopped it: what was shared is gone (its window was closed).
            if !stopped.load(Ordering::Relaxed) { ended.emit("voice://share-ended", serde_json::json!({})); }
        });

        // Enable the Video track (after capture is up). If this fails the thread
        // is already running with no handle stored, so tear it down before
        // returning rather than leaking the capture+encode thread + backend.
        if let Err(e) = server.enable_track(TrackKind::Video).await {
            stop.store(true, Ordering::Relaxed);
            let _ = backend.stop_capture();
            return Err(e);
        }

        // Best-effort screen/game audio: capture the chosen sound and spin up the
        // ScreenAudio send loop under its OWN stream key. If capture fails to
        // start, share VIDEO ONLY and say so (don't abort the whole share).
        let mut silent: Option<String> = None;
        let screen_audio_stop = Arc::new(AtomicBool::new(false));
        let mut screen_audio_key: Option<[u8; 32]> = None;
        let mut screen_audio_capture: Option<Box<dyn crate::screen_audio::ScreenAudioCapture>> = None;
        // It waits for Windows: not on a thread that carries the call.
        let begun = match sound {
            crate::screen_audio::Sound::Nothing => None,
            s => Some(tokio::task::spawn_blocking(move || crate::screen_audio::start_capture(s)).await.unwrap_or_else(|e| Err(e.to_string()))),
        };
        match begun {
            None => {}
            Some(Ok((cap, pcm_rx))) => {
                let sa_key = farder_crypto::media::derive_stream_key();
                if let Err(e) = offer_track_key(&server, channel_id, TrackKind::ScreenAudio, &sa_key).await {
                    eprintln!("[voice] offer screen-audio key failed: {e}");
                }
                send_shared_sound(&server, my_session_id, my_pk_bytes, sa_key, pcm_rx, screen_audio_stop.clone());
                screen_audio_key = Some(sa_key);
                screen_audio_capture = Some(cap);
                let _ = server.enable_track(TrackKind::ScreenAudio).await;
            }
            Some(Err(e)) => { eprintln!("[voice] screen-audio capture failed to start (sharing video only): {e}"); silent = Some(e); }
        }

        // Record share state. Decide the outcome while borrowing `inner`; only
        // hand the just-built share to the call when we're actually storing it.
        // Held in an Option so the borrow checker tracks the move via `.take()`
        // (unconditional from its view): on a bail path the Option still owns the
        // share so we can tear it down after releasing the lock (we can't drop the
        // lock while `call` borrows it). `bail` carries the error for that path.
        end_with_window(crate::display::make_display_backend(), shown, stop.clone(), self.emitter.clone(), std::time::Duration::from_secs(1));
        let mut share = Some(VideoShareState {
            picture: Some(SharedPicture { stop, force_keyframe, backend, video_key, thread }),
            heard,
            screen_audio_key,
            screen_audio_stop,
            screen_audio_capture,
        });
        // On a bail path we carry both the error message AND whether to disable
        // the Video track during teardown. The track toggle is a single
        // per-connection on/off (not refcounted), so we must only disable it when
        // nobody else owns it — i.e. the call ended. On a lost start-share race
        // the winning start legitimately enabled the track; disabling it here
        // would clobber the winner's live share.
        let bail: Option<(&'static str, bool)> = {
            let mut inner = self.inner.lock().await;
            match inner.active.as_mut() {
                // Lost a concurrent-start race: another start already installed a
                // video_share. Do NOT overwrite (that would leak theirs) — bail
                // and tear down the share we just built. Leave the track enabled:
                // it's the winner's, not ours.
                Some(call) if call.video_share.is_some() => {
                    Some(("already sharing your screen", false))
                }
                Some(call) => {
                    call.video_share = share.take();
                    None
                }
                // The call ended while we were starting. Nobody else owns the
                // track, so disable the one we enabled above.
                None => Some(("not in a voice channel", true)),
            }
            // `inner` lock dropped here.
        };
        if let Some((msg, disable_track)) = bail {
            // `share` was not stored on a bail path, so the Option still owns it.
            // Note whether screen audio was enabled before the share is consumed,
            // so we mirror the Video track disable for ScreenAudio below.
            let had_screen_audio = share.as_ref().map(|s| s.screen_audio_key.is_some()).unwrap_or(false);
            if let Some(s) = share.take() {
                // shutdown_video_share also stops the screen-audio send loop +
                // loopback capture thread (best-effort).
                shutdown_video_share(s);
            }
            // We enabled the Video track above; best-effort disable it only when
            // nobody else owns it (call ended), so we don't leave it enabled with
            // no share behind it — but never clobber a race winner's track. Mirror
            // the same logic for the ScreenAudio track when it was enabled.
            if disable_track {
                let _ = server.disable_track(TrackKind::Video).await;
                if had_screen_audio {
                    let _ = server.disable_track(TrackKind::ScreenAudio).await;
                }
            }
            return Err(msg.into());
        }
        self.say_sharing().await;
        Ok(silent)
    }

    /// The sound of a program, or of everything but Farder, without filming anything.
    #[allow(clippy::too_many_arguments)]
    async fn share_only_sound(&self, server: Arc<dyn ServerSession>, my_session_id: SessionId, channel_id: u64, my_pk_bytes: [u8; 32],
        backend: Box<dyn crate::display::DisplayBackend>, heard: Option<String>, sound: crate::screen_audio::Sound) -> Result<Option<String>, String> {
        if sound == crate::screen_audio::Sound::Nothing { return Err("Neither picture nor sound was chosen.".into()); }
        let (capture, pcm_rx) = tokio::task::spawn_blocking(move || crate::screen_audio::start_capture(sound)).await.unwrap_or_else(|e| Err(e.to_string()))?;
        let key = farder_crypto::media::derive_stream_key();
        let told = async {
            offer_track_key(&server, channel_id, TrackKind::ScreenAudio, &key).await?;
            server.enable_track(TrackKind::ScreenAudio).await
        };
        if let Err(e) = told.await { capture.stop(); return Err(e); }
        let stop = Arc::new(AtomicBool::new(false));
        send_shared_sound(&server, my_session_id, my_pk_bytes, key, pcm_rx, stop.clone());
        let mut share = Some(VideoShareState { picture: None, heard: heard.clone(), screen_audio_key: Some(key), screen_audio_stop: stop.clone(), screen_audio_capture: Some(capture) });
        let lost = {
            let mut inner = self.inner.lock().await;
            match inner.active.as_mut() {
                // Another start was faster, and the track is its own now.
                Some(call) if call.video_share.is_some() => Some(("already sharing your screen", false)),
                Some(call) if call.my_session_id == my_session_id => { call.video_share = share.take(); None }
                _ => Some(("not in a voice channel", true)),
            }
        };
        if let Some((why, close)) = lost {
            if let Some(s) = share.take() { shutdown_video_share(s); }
            if close { let _ = server.disable_track(TrackKind::ScreenAudio).await; }
            return Err(why.into());
        }
        if let Some(window) = heard { self.end_with_program(backend, window, stop); }
        self.say_sharing().await;
        Ok(None)
    }

    /// Windows gives silence for a program that has ended, and with no picture nothing else would tell.
    fn end_with_program(&self, backend: Box<dyn crate::display::DisplayBackend>, window: String, stop: Arc<AtomicBool>) {
        let emitter = self.emitter.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if backend.program_of(&window).is_none() { emitter.emit("voice://share-ended", serde_json::json!({})); return; }
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        });
    }

    /// Goes on with the sound and takes the picture away. Without sound there is nothing left to share, so that ends.
    pub async fn share_sound_only_now(&self) -> Result<(), String> {
        let (picture, heard, stop, server) = {
            let mut inner = self.inner.lock().await;
            let Some(call) = inner.active.as_mut() else { return Ok(()) };
            let Some(share) = call.video_share.as_mut() else { return Ok(()) };
            if share.screen_audio_key.is_none() { return Err("There is no sound to go on with.".into()); }
            (share.picture.take(), share.heard.clone(), share.screen_audio_stop.clone(), call.server.clone())
        };
        if let Some(p) = picture {
            p.end();
            let _ = server.disable_track(TrackKind::Video).await;
            if let Some(window) = heard { self.end_with_program(crate::display::make_display_backend(), window, stop); }
            self.say_sharing().await;
        }
        Ok(())
    }

    /// With a picture; see [`start_screen_share_with`](Self::start_screen_share_with).
    #[cfg(test)]
    pub async fn start_screen_share(&self, fps: u32, max_width: u32, max_height: u32, source_id: Option<String>, sound: Option<String>) -> Result<Option<String>, String> {
        self.start_screen_share_with(true, fps, max_width, max_height, source_id, sound).await
    }

    /// Tells every window whether something is shared, and whether the camera is on, now.
    async fn say_sharing(&self) {
        let snap = {
            let mut inner = self.inner.lock().await;
            inner.state.sharing = inner.active.as_ref().is_some_and(|c| c.video_share.is_some());
            inner.state.sound_only = inner.active.as_ref().is_some_and(|c| c.video_share.as_ref().is_some_and(|s| s.picture.is_none()));
            inner.state.camera = inner.active.as_ref().is_some_and(|c| c.camera.is_some());
            inner.state.clone()
        };
        self.emitter.emit("voice://state-changed", serde_json::to_value(&snap).unwrap_or_default());
    }

    /// Stop sharing: tear down capture, stop the send loop, disable the track.
    pub async fn stop_screen_share(&self) -> Result<(), String> {
        let (share, server) = {
            let mut inner = self.inner.lock().await;
            match inner.active.as_mut() {
                Some(c) => (c.video_share.take(), Some(c.server.clone())),
                None => (None, None),
            }
        };
        if let Some(s) = share {
            // Remember whether this share also carried screen audio before the
            // share is consumed, so we only disable the ScreenAudio track when it
            // was actually enabled (capture may have failed at start).
            let (had_screen_audio, had_picture) = (s.screen_audio_key.is_some(), s.picture.is_some());
            shutdown_video_share(s);
            if let Some(server) = server {
                if had_picture { let _ = server.disable_track(TrackKind::Video).await; }
                if had_screen_audio {
                    let _ = server.disable_track(TrackKind::ScreenAudio).await;
                }
            }
            self.say_sharing().await;
        }
        Ok(())
    }

    /// Force the next encoded video frame to be a keyframe (IDR). Used when a
    /// viewer attaches mid-stream (e.g. the pop-out preview window opens) so it
    /// can start decoding immediately instead of waiting for the periodic one.
    pub async fn request_keyframe(&self) {
        let inner = self.inner.lock().await;
        if let Some(call) = inner.active.as_ref() {
            if let Some(p) = call.video_share.as_ref().and_then(|s| s.picture.as_ref()) {
                p.force_keyframe.store(true, Ordering::Relaxed);
            }
        }
    }
}

/// Windows tells when a filmed window was closed, but not every time, and then a black picture was shared until somebody noticed.
/// So look as well. Twice, so that the usual way comes first.
fn end_with_window(backend: Box<dyn crate::display::DisplayBackend>, window: String, stop: Arc<AtomicBool>, emitter: Arc<dyn VoiceEventEmitter>, every: std::time::Duration) {
    std::thread::spawn(move || {
        let mut gone = 0;
        while !stop.load(Ordering::Relaxed) {
            gone = if backend.is_gone(&window) { gone + 1 } else { 0 };
            if gone == 2 { eprintln!("[voice] the shared window is gone and Windows did not say so"); emitter.emit("voice://share-ended", serde_json::json!({})); return; }
            std::thread::sleep(every);
        }
    });
}

/// Tear down a screen share: stop the capture+encode thread by setting `stop`
/// AND calling `backend.stop_capture()` (which drops the capture sender so
/// `rx.recv()` errors and `run_encode_loop` breaks). Both are required — see
/// the module note: dropping a VideoShareState stops nothing on its own.
/// (Video track disable is handled by the caller where it has the server; on a
/// full call teardown the whole stream is going away so the track dies with it.)
fn shutdown_video_share(s: VideoShareState) {
    if let Some(p) = &s.picture { p.end(); }
    // Best-effort screen-audio teardown: stop the send loop + the loopback
    // capture thread. No-ops when screen audio never started (capture None).
    s.screen_audio_stop.store(true, Ordering::Relaxed);
    if let Some(cap) = s.screen_audio_capture.as_ref() {
        cap.stop();
    }
}

/// Sends what was captured to the call, until `stop`.
fn send_shared_sound(server: &Arc<dyn ServerSession>, session_id: SessionId, speaker_pk: [u8; 32], stream_key: [u8; 32], pcm_rx: std::sync::mpsc::Receiver<crate::audio::PcmChunk>, stop: Arc<AtomicBool>) {
    let server = server.clone();
    std::thread::spawn(move || {
        crate::voice::send_screen_audio::run(
            crate::voice::send_screen_audio::ScreenAudioSendConfig { pcm_rx, session_id, stream_key, speaker_pk, datagram_sink: Box::new(move |b| { let _ = server.send_datagram(b); }) },
            stop,
        );
    });
}

/// Wrap `key` for every current channel member (except self) and offer it for
/// the given `kind` track.
async fn offer_track_key(server: &Arc<dyn ServerSession>, channel_id: u64, kind: TrackKind, key: &[u8; 32]) -> Result<(), String> {
    let participants = server.get_media_state(channel_id).await?;
    let keypair = server.my_keypair();
    let my_sk = *keypair.signing_key_bytes();
    let my_pk = *keypair.public_key().as_bytes();
    let wrapped: Vec<(PublicKey, Vec<u8>)> = participants
        .iter()
        .filter(|m| m.public_key.as_bytes() != &my_pk)
        .filter_map(|m| {
            match farder_crypto::media::wrap_stream_key_for_peer(key, &my_sk, m.public_key.as_bytes()) {
                Ok(w) => Some((m.public_key.clone(), w)),
                Err(e) => {
                    eprintln!("[voice] failed to wrap key for a peer: {e}");
                    None
                }
            }
        })
        .collect();
    if !wrapped.is_empty() {
        server.offer_stream_key(kind, wrapped).await?;
    }
    Ok(())
}

// ────────────────────────────────────────────────────────────────────────────
// Tests — controller state machine + event emissions.
// ────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod controller_tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    // ── FakeServerSession ────────────────────────────────────────────────

    struct FakeServerSession {
        keypair: Option<Arc<Keypair>>,
        dispatcher: Arc<MediaInboundDispatcher>,
        calls: StdMutex<Vec<String>>,
        canned_session_id: SessionId,
        set_mute_calls: StdMutex<Vec<bool>>,
        set_deafen_calls: StdMutex<Vec<bool>>,
        /// Extra members returned from get_media_state (besides ourselves).
        members: StdMutex<Vec<VoiceMember>>,
        /// TrackKinds passed to offer_stream_key / enable_track / disable_track,
        /// so video-share tests can assert the Video track specifically.
        offered_kinds: StdMutex<Vec<TrackKind>>,
        enabled_kinds: StdMutex<Vec<TrackKind>>,
        disabled_kinds: StdMutex<Vec<TrackKind>>,
        /// Kinds the server refuses.
        refuses: StdMutex<Vec<TrackKind>>,
        /// A server from before cameras.
        old: AtomicBool,
        sent: StdMutex<Vec<Bytes>>,
    }

    impl FakeServerSession {
        fn new() -> Arc<Self> {
            Self::build([9u8; 16], Vec::new())
        }
        fn new_with_sid(sid: SessionId) -> Arc<Self> {
            Self::build(sid, Vec::new())
        }
        /// Build a fake whose get_media_state returns the given extra members.
        fn new_with_members(members: Vec<VoiceMember>) -> Arc<Self> {
            Self::build([9u8; 16], members)
        }
        fn build(sid: SessionId, members: Vec<VoiceMember>) -> Arc<Self> {
            Arc::new(Self {
                keypair: Some(Arc::new(Keypair::generate())),
                dispatcher: Arc::new(MediaInboundDispatcher::default()),
                calls: StdMutex::new(Vec::new()),
                canned_session_id: sid,
                set_mute_calls: StdMutex::new(Vec::new()),
                set_deafen_calls: StdMutex::new(Vec::new()),
                members: StdMutex::new(members),
                offered_kinds: StdMutex::new(Vec::new()),
                enabled_kinds: StdMutex::new(Vec::new()),
                disabled_kinds: StdMutex::new(Vec::new()),
                refuses: StdMutex::new(Vec::new()),
                old: AtomicBool::new(false),
                sent: StdMutex::new(Vec::new()),
            })
        }
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
        fn log(&self, s: impl Into<String>) {
            self.calls.lock().unwrap().push(s.into());
        }
    }

    #[async_trait]
    impl ServerSession for FakeServerSession {
        async fn join_stream(&self, _channel_id: u64) -> Result<SessionId, String> {
            self.log("join_stream");
            Ok(self.canned_session_id)
        }
        async fn leave_stream(&self) -> Result<(), String> {
            self.log("leave_stream");
            Ok(())
        }
        async fn get_media_state(
            &self,
            _channel_id: u64,
        ) -> Result<Vec<VoiceMember>, String> {
            self.log("get_media_state");
            Ok(self.members.lock().unwrap().clone())
        }
        async fn offer_stream_key(
            &self,
            k: TrackKind,
            _w: Vec<(PublicKey, Vec<u8>)>,
        ) -> Result<(), String> {
            self.log("offer_stream_key");
            self.offered_kinds.lock().unwrap().push(k);
            Ok(())
        }
        async fn enable_track(&self, k: TrackKind) -> Result<(), String> {
            self.log("enable_track");
            if self.refuses.lock().unwrap().contains(&k) {
                return Err(match k { TrackKind::Audio => MAY_NOT_SPEAK, TrackKind::Camera => MAY_NOT_SHOW_CAMERA, _ => MAY_NOT_SHARE }.into());
            }
            self.enabled_kinds.lock().unwrap().push(k);
            Ok(())
        }
        async fn disable_track(&self, k: TrackKind) -> Result<(), String> {
            self.log("disable_track");
            self.disabled_kinds.lock().unwrap().push(k);
            Ok(())
        }
        fn knows_cameras(&self) -> bool { !self.old.load(Ordering::Relaxed) }
        async fn set_mute(&self, muted: bool) -> Result<(), String> {
            self.set_mute_calls.lock().unwrap().push(muted);
            Ok(())
        }
        async fn set_deafen(&self, deafened: bool) -> Result<(), String> {
            self.set_deafen_calls.lock().unwrap().push(deafened);
            Ok(())
        }
        fn send_datagram(&self, b: Bytes) -> Result<(), String> {
            self.sent.lock().unwrap().push(b);
            Ok(())
        }
        fn my_keypair(&self) -> Arc<Keypair> {
            self.keypair.as_ref().unwrap().clone()
        }
        fn dispatcher(&self) -> Arc<MediaInboundDispatcher> {
            self.dispatcher.clone()
        }
    }

    // ── MockEmitter ──────────────────────────────────────────────────────

    #[derive(Default)]
    struct MockEmitter {
        events: StdMutex<Vec<(String, serde_json::Value)>>,
    }

    impl MockEmitter {
        fn new() -> Arc<Self> {
            Arc::new(Self::default())
        }
        fn events(&self) -> Vec<(String, serde_json::Value)> {
            self.events.lock().unwrap().clone()
        }
        fn count(&self, event: &str) -> usize {
            self.events
                .lock()
                .unwrap()
                .iter()
                .filter(|(e, _)| e == event)
                .count()
        }
    }

    impl VoiceEventEmitter for MockEmitter {
        fn emit(&self, event: &str, payload: serde_json::Value) {
            self.events
                .lock()
                .unwrap()
                .push((event.to_string(), payload));
        }
    }

    // ── NoopPipelineFactory ──────────────────────────────────────────────

    #[derive(Default)]
    struct NoopPipelineFactory;

    struct NoopPipelineHandle;
    impl VoicePipelineHandle for NoopPipelineHandle {
        fn stop(self: Box<Self>) {}
    }

    impl VoicePipelineFactory for NoopPipelineFactory {
        fn spawn(
            &self,
            _params: PipelineParams,
        ) -> Result<Box<dyn VoicePipelineHandle>, String> {
            Ok(Box::new(NoopPipelineHandle))
        }
    }

    fn make_controller() -> (Arc<VoiceController>, Arc<MockEmitter>) {
        let emitter = MockEmitter::new();
        let factory: Arc<dyn VoicePipelineFactory> = Arc::new(NoopPipelineFactory);
        let ctrl = Arc::new(VoiceController::with_runtime(
            emitter.clone() as Arc<dyn VoiceEventEmitter>,
            factory,
        ));
        (ctrl, emitter)
    }

    /// Both answer at the same moment: B asks for the sound of A while A is still opening the microphone.
    #[tokio::test(flavor = "multi_thread")]
    async fn somebody_who_joins_while_we_set_up_gets_our_key_too() {
        struct Slow(StdMutex<Option<Arc<VoiceController>>>);
        impl VoicePipelineFactory for Slow {
            fn spawn(&self, _: PipelineParams) -> Result<Box<dyn VoicePipelineHandle>, String> {
                let (ctrl, h) = (self.0.lock().unwrap().take().unwrap(), tokio::runtime::Handle::current());
                std::thread::spawn(move || h.block_on(async {
                    ctrl.on_peer_stream_joined([9u8; 16], false, false).await; // word of our own joining
                    ctrl.on_peer_stream_joined([8u8; 16], true, false).await;
                })).join().unwrap();
                Ok(Box::new(NoopPipelineHandle))
            }
        }
        let slow = Arc::new(Slow(StdMutex::new(None)));
        let ctrl = Arc::new(VoiceController::with_runtime(MockEmitter::new() as Arc<dyn VoiceEventEmitter>, slow.clone()));
        *slow.0.lock().unwrap() = Some(ctrl.clone());
        let member = VoiceMember { public_key: Keypair::generate().public_key(), display_name: "B".into(), joined_at: 1 };
        let server = FakeServerSession::new_with_members(vec![member]);
        ctrl.join(7, server.clone()).await.unwrap();
        assert_eq!(server.offered_kinds.lock().unwrap().len(), 2, "once on joining, once more for B");
        assert_eq!(server.calls().last().unwrap(), "enable_track", "and the track is announced after the key");
    }

    /// Spin up a controller and join a call, returning the controller, the
    /// fake server session (for asserting set_mute/set_deafen relays), and
    /// the emitter. Drains the join emit by leaving callers to account for it.
    async fn setup_joined_call(
    ) -> (Arc<VoiceController>, Arc<FakeServerSession>, Arc<MockEmitter>) {
        let (ctrl, emitter) = make_controller();
        let server = FakeServerSession::new();
        ctrl.join(7, server.clone()).await.unwrap();
        (ctrl, server, emitter)
    }

    // ── Tests ────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn join_then_leave_round_trip_updates_state() {
        let (ctrl, emitter) = make_controller();
        let server = FakeServerSession::new();

        ctrl.join(7, server.clone()).await.unwrap();
        let after_join = ctrl.state().await;
        assert!(after_join.channel_id.is_some(), "channel_id set after join");
        assert_eq!(emitter.count("voice://state-changed"), 1);

        ctrl.leave().await.unwrap();
        let after_leave = ctrl.state().await;
        assert!(after_leave.channel_id.is_none(), "channel_id cleared after leave");
        assert_eq!(emitter.count("voice://state-changed"), 2);

        let calls = server.calls();
        let join_idx = calls.iter().position(|c| c == "join_stream").unwrap();
        let enable_idx = calls.iter().position(|c| c == "enable_track").unwrap();
        let disable_idx = calls.iter().position(|c| c == "disable_track").unwrap();
        let leave_idx = calls.iter().position(|c| c == "leave_stream").unwrap();
        assert!(join_idx < enable_idx, "join_stream before enable_track");
        assert!(enable_idx < disable_idx, "enable_track before disable_track");
        assert!(disable_idx < leave_idx, "disable_track before leave_stream");
    }

    #[tokio::test]
    async fn double_join_auto_leaves_previous() {
        let (ctrl, _emitter) = make_controller();
        let server = FakeServerSession::new();

        ctrl.join(7, server.clone()).await.unwrap();
        ctrl.join(8, server.clone()).await.unwrap();

        let calls = server.calls();
        let first_join = calls.iter().position(|c| c == "join_stream").unwrap();
        let leave = calls.iter().position(|c| c == "leave_stream").unwrap();
        let second_join = calls.iter().rposition(|c| c == "join_stream").unwrap();
        assert!(
            first_join < leave && leave < second_join,
            "expected order first_join < leave < second_join; got {calls:?}"
        );
    }

    #[tokio::test]
    async fn set_mute_updates_atomic_and_emits_state() {
        let (ctrl, emitter) = make_controller();

        ctrl.set_mute(true).await.unwrap();
        let st = ctrl.state().await;
        assert!(st.muted);

        ctrl.set_mute(false).await.unwrap();
        let st = ctrl.state().await;
        assert!(!st.muted);

        // Two emits, both state-changed.
        let events = emitter.events();
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|(e, _)| e == "voice://state-changed"));
        // Payload muted flag tracks the call.
        assert_eq!(events[0].1.get("muted"), Some(&serde_json::json!(true)));
        assert_eq!(events[1].1.get("muted"), Some(&serde_json::json!(false)));
    }

    #[tokio::test]
    async fn a_sound_needs_a_call_the_right_to_talk_and_open_ears() {
        let (ctrl, _emitter) = make_controller();
        let server = FakeServerSession::new();
        let sound = || vec![0.5; 48_000];
        assert!(ctrl.play_sound(sound()).await.is_err());
        ctrl.join(7, server.clone()).await.unwrap();
        ctrl.set_mute(true).await.unwrap();
        ctrl.play_sound(sound()).await.unwrap();
        assert!(ctrl.clip.next_sent().is_some());
        ctrl.set_deafen(true).await.unwrap();
        assert!(ctrl.clip.next_sent().is_none(), "stops with the ears");
        assert!(ctrl.play_sound(sound()).await.is_err());
        ctrl.set_deafen(false).await.unwrap();
        ctrl.play_sound(sound()).await.unwrap();
        // The right to talk is taken away while it plays.
        server.refuses.lock().unwrap().push(TrackKind::Audio);
        ctrl.on_peer_track_disabled([9u8; 16], TrackKind::Audio).await;
        assert!(ctrl.clip.next_sent().is_none());
        assert!(ctrl.play_sound(sound()).await.is_err());
        server.refuses.lock().unwrap().clear();
        ctrl.on_powers_changed().await;
        ctrl.play_sound(sound()).await.unwrap();
        ctrl.leave().await.unwrap();
        assert!(ctrl.clip.next_sent().is_none(), "nothing is left for the next call");
    }

    #[tokio::test]
    async fn who_may_only_listen_joins_muted_and_can_talk_as_soon_as_the_server_allows_it() {
        let (ctrl, _emitter) = make_controller();
        let server = FakeServerSession::new();
        server.refuses.lock().unwrap().push(TrackKind::Audio);
        ctrl.join(7, server.clone()).await.unwrap();
        let st = ctrl.state().await;
        assert!(st.channel_id.is_some() && st.muted && st.may_not_speak);
        // Neither unmuting nor deafening and back opens the microphone.
        ctrl.set_mute(false).await.unwrap();
        assert!(ctrl.state().await.muted);
        ctrl.set_deafen(true).await.unwrap();
        ctrl.set_deafen(false).await.unwrap();
        assert!(ctrl.state().await.muted);
        // Allowed again: the note goes, the microphone waits for the person.
        server.refuses.lock().unwrap().clear();
        ctrl.on_powers_changed().await;
        let st = ctrl.state().await;
        assert!(st.muted && !st.may_not_speak);
        ctrl.set_mute(false).await.unwrap();
        assert!(!ctrl.state().await.muted);
        // Taken away during the call.
        server.refuses.lock().unwrap().push(TrackKind::Audio);
        ctrl.on_peer_track_disabled([9u8; 16], TrackKind::Audio).await;
        let st = ctrl.state().await;
        assert!(st.channel_id.is_some() && st.muted && st.may_not_speak);
        ctrl.leave().await.unwrap();
        assert!(!ctrl.state().await.may_not_speak);
    }

    #[tokio::test]
    async fn taken_out_by_the_server_the_call_ends_here_too() {
        let (ctrl, emitter) = make_controller();
        ctrl.join(7, FakeServerSession::new()).await.unwrap();
        ctrl.on_peer_stream_left([8u8; 16]).await;
        assert!(ctrl.state().await.channel_id.is_some(), "somebody else left");
        ctrl.on_peer_stream_left([9u8; 16]).await;
        assert!(ctrl.state().await.channel_id.is_none());
        assert_eq!(emitter.events().iter().filter(|(e, _)| e == "voice://put-out").count(), 1);
    }

    #[tokio::test]
    async fn a_share_ends_when_the_server_forbids_it_and_not_on_the_echo_of_an_earlier_stop() {
        let _env = crate::test_env::lock();
        std::env::set_var("FARDER_DISPLAY_BACKEND", "mock");
        let (ctrl, emitter) = make_controller();
        let server = FakeServerSession::new();
        ctrl.join(7, server.clone()).await.unwrap();
        ctrl.start_screen_share(15, 320, 240, None, None).await.unwrap();
        ctrl.on_peer_track_disabled([9u8; 16], TrackKind::Video).await;
        assert!(ctrl.state().await.sharing);
        server.refuses.lock().unwrap().push(TrackKind::Video);
        ctrl.on_peer_track_disabled([9u8; 16], TrackKind::Video).await;
        assert!(!ctrl.state().await.sharing);
        assert!(emitter.events().iter().any(|(e, p)| e == "voice://share-ended" && p["reason"] == MAY_NOT_SHARE));
        assert_eq!(ctrl.start_screen_share(15, 320, 240, None, None).await.unwrap_err(), MAY_NOT_SHARE);
        ctrl.leave().await.unwrap();
    }

    #[tokio::test]
    async fn only_the_sound_is_shared_without_any_picture_and_newcomers_get_it_too() {
        let _env = crate::test_env::lock();
        std::env::set_var("FARDER_DISPLAY_BACKEND", "mock");
        let (ctrl, emitter) = make_controller();
        let server = FakeServerSession::new_with_members(vec![VoiceMember { public_key: Keypair::generate().public_key(), display_name: "peer".into(), joined_at: 0 }]);
        ctrl.join(7, server.clone()).await.unwrap();
        let kinds = |v: &std::sync::Mutex<Vec<TrackKind>>, k: TrackKind| v.lock().unwrap().iter().filter(|x| **x == k).count();

        assert!(ctrl.start_screen_share_with(false, 15, 320, 240, None, Some("none".into())).await.is_err(), "nothing at all is not a share");
        assert_eq!(ctrl.start_screen_share_with(false, 15, 320, 240, None, None).await.unwrap(), None);
        let st = ctrl.state().await;
        assert!(st.sharing && st.sound_only);
        assert!(ctrl.start_screen_share(15, 320, 240, None, None).await.is_err(), "one share at a time");
        ctrl.on_peer_stream_joined([42u8; 16], false, false).await;
        assert_eq!(kinds(&server.offered_kinds, TrackKind::ScreenAudio), 2);
        assert_eq!(kinds(&server.enabled_kinds, TrackKind::ScreenAudio), 2);
        assert_eq!(kinds(&server.offered_kinds, TrackKind::Video) + kinds(&server.enabled_kinds, TrackKind::Video), 0, "nobody is told of a picture");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(!emitter.events().iter().any(|(e, _)| e == "voice://self-video-frame"), "nothing is filmed");

        // Sharing taken away: the sound ends as well, and the person hears why.
        server.refuses.lock().unwrap().push(TrackKind::ScreenAudio);
        ctrl.on_peer_track_disabled([9u8; 16], TrackKind::ScreenAudio).await;
        assert!(!ctrl.state().await.sharing);
        assert!(emitter.events().iter().any(|(e, p)| e == "voice://share-ended" && p["reason"] == MAY_NOT_SHARE));
        assert_eq!(ctrl.start_screen_share_with(false, 15, 320, 240, None, None).await.unwrap_err(), MAY_NOT_SHARE);
        assert!(!ctrl.state().await.sharing);
        ctrl.leave().await.unwrap();
    }

    #[tokio::test]
    async fn without_its_picture_a_share_still_ends_with_its_program() {
        let _env = crate::test_env::lock();
        std::env::set_var("FARDER_DISPLAY_BACKEND", "mock");
        let (ctrl, emitter) = make_controller();
        ctrl.join(7, FakeServerSession::new()).await.unwrap();
        // The stand-in for the screen knows no programs: this one is gone already.
        ctrl.start_screen_share(15, 320, 240, None, Some("window:5".into())).await.unwrap();
        let ended = || emitter.events().iter().any(|(e, _)| e == "voice://share-ended");
        assert!(!ended(), "with a picture the sharing goes on");
        ctrl.share_sound_only_now().await.unwrap();
        for _ in 0..40 { if ended() { break; } tokio::time::sleep(std::time::Duration::from_millis(50)).await; }
        assert!(ended());
        ctrl.leave().await.unwrap();
    }

    #[test]
    fn a_shared_window_that_is_gone_ends_the_sharing_also_when_nothing_tells_so() {
        struct Shown(Arc<AtomicBool>);
        impl crate::display::DisplayBackend for Shown {
            fn enumerate_sources(&self) -> Result<Vec<crate::display::DisplaySource>, String> { Ok(vec![]) }
            fn start_capture(&self, _: &str, _: crate::display::DisplayFormat) -> Result<std::sync::mpsc::Receiver<crate::display::VideoFrame>, String> { Err("not here".into()) }
            fn is_gone(&self, id: &str) -> bool { id == "window:7" && self.0.load(Ordering::Relaxed) }
            fn stop_capture(&self) -> Result<(), String> { Ok(()) }
            fn backend_name(&self) -> &'static str { "shown" }
        }
        let ms = std::time::Duration::from_millis;
        let run = |stopped: bool| {
            let (gone, stop, (_ctrl, emitter)) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)), make_controller());
            end_with_window(Box::new(Shown(gone.clone())), "window:7".into(), stop.clone(), emitter.clone(), ms(20));
            std::thread::sleep(ms(150));
            assert!(emitter.events().is_empty(), "it is still there");
            stop.store(stopped, Ordering::Relaxed); if stopped { std::thread::sleep(ms(60)); }
            gone.store(true, Ordering::Relaxed);
            std::thread::sleep(ms(400));
            emitter.events().iter().filter(|(e, _)| e == "voice://share-ended").count()
        };
        assert_eq!((run(false), run(true)), (1, 0), "said once, and not after the person stopped");
    }

    #[tokio::test]
    async fn the_picture_can_go_while_the_sound_goes_on() {
        let _env = crate::test_env::lock();
        std::env::set_var("FARDER_DISPLAY_BACKEND", "mock");
        let (ctrl, emitter) = make_controller();
        let server = FakeServerSession::new();
        ctrl.join(7, server.clone()).await.unwrap();
        ctrl.start_screen_share(15, 320, 240, None, Some("none".into())).await.unwrap();
        assert!(ctrl.share_sound_only_now().await.is_err(), "there is no sound");
        assert!(ctrl.state().await.sharing, "and the picture stays");
        ctrl.stop_screen_share().await.unwrap();
        ctrl.start_screen_share(15, 320, 240, None, None).await.unwrap();
        ctrl.share_sound_only_now().await.unwrap();
        assert!(ctrl.state().await.sharing && ctrl.state().await.sound_only);
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let frames = || emitter.events().iter().filter(|(e, _)| e == "voice://self-video-frame").count();
        let n = frames();
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        assert_eq!(frames(), n, "nothing is filmed any more");
        assert!(!emitter.events().iter().any(|(e, _)| e == "voice://share-ended"));
        ctrl.stop_screen_share().await.unwrap();
        assert!(!ctrl.state().await.sharing && !ctrl.state().await.sound_only);
        ctrl.leave().await.unwrap();
    }

    #[tokio::test]
    async fn a_camera_goes_out_under_its_own_key_and_reaches_the_page_apart_from_a_shared_screen() {
        // Both ends: what one controller sends, another one opens.
        let (ctrl, emitter) = make_controller();
        let peer = Keypair::generate();
        let server = FakeServerSession::new_with_members(vec![VoiceMember { public_key: peer.public_key(), display_name: "peer".into(), joined_at: 0 }]);
        server.old.store(true, Ordering::Relaxed);
        ctrl.join(7, server.clone()).await.unwrap();
        assert!(ctrl.start_camera().await.unwrap_err().contains("too old"));
        assert!(!server.offered_kinds.lock().unwrap().contains(&TrackKind::Camera), "nothing is asked of an old server");
        server.old.store(false, Ordering::Relaxed);
        ctrl.send_camera(vec![1], true).await;
        assert!(server.sent.lock().unwrap().is_empty(), "nothing leaves while it is off");
        ctrl.start_camera().await.unwrap();
        assert!(ctrl.state().await.camera && !ctrl.state().await.sharing);
        ctrl.send_camera(vec![0, 0, 0, 1, 0x65], true).await;
        let sent = server.sent.lock().unwrap().pop().unwrap();
        assert_eq!(farder_protocol::media_datagram::OuterHeader::parse(&sent).unwrap().0.track_kind, TrackKind::Camera);
        // Somebody comes later: the key again, the track again, and a whole picture.
        ctrl.on_peer_stream_joined([8u8; 16], false, false).await;
        assert_eq!(server.offered_kinds.lock().unwrap().iter().filter(|k| **k == TrackKind::Camera).count(), 2);
        assert_eq!(emitter.count("voice://camera-keyframe"), 1);
        // The other way round, with a shared screen of the same person next to it.
        let sid = [8u8; 16];
        let pk = peer.public_key();
        for (kind, frame) in [(TrackKind::Video, 1u8), (TrackKind::Camera, 2)] {
            let key = farder_crypto::media::derive_stream_key();
            let wrapped = farder_crypto::media::wrap_stream_key_for_peer(&key, peer.signing_key_bytes(), server.my_keypair().public_key().as_bytes()).unwrap();
            ctrl.on_stream_key_offer(sid, kind, pk.clone(), wrapped).await;
            ctrl.on_track_enabled(sid, kind).await;
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let mut s = crate::voice::send_video::VideoSender::new(kind, key, sid, *pk.as_bytes());
            let mut out = Vec::new();
            s.send(&crate::video_encoder::EncodedFrame { data: vec![frame], is_keyframe: true, timestamp_ms: 0 }, 0, |b| out.push(b));
            for b in out { server.dispatcher().dispatch(b).await; }
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        use base64::Engine;
        for (event, frame) in [("voice://peer-video-frame", 1u8), ("voice://peer-camera-frame", 2)] {
            let got: Vec<_> = emitter.events().into_iter().filter(|(e, _)| e == event).collect();
            assert_eq!(got.len(), 1, "{event}");
            assert_eq!(got[0].1["data"], base64::engine::general_purpose::STANDARD.encode([frame]));
        }
        ctrl.on_peer_track_disabled(sid, TrackKind::Camera).await;
        assert_eq!(emitter.events().last().unwrap(), &("voice://peer-camera".to_string(), serde_json::json!({ "pubkey": pk.to_string(), "sharing": false })));
        // The server forbids it during the call.
        server.refuses.lock().unwrap().push(TrackKind::Camera);
        ctrl.on_peer_track_disabled([9u8; 16], TrackKind::Camera).await;
        assert!(!ctrl.state().await.camera);
        assert_eq!(emitter.count("voice://camera-ended"), 1);
        ctrl.leave().await.unwrap();
    }

    #[tokio::test]
    async fn tracks_announced_before_their_keys_each_wait_for_their_own() {
        // Somebody who shares announces everything again when we join, and all of it can come while our call is being set up.
        // Their voice's key is the first to be looked at; it must not use up the notices of the picture and the sound.
        let (ctrl, server, emitter) = setup_joined_call().await;
        let (sid, gone, peer) = ([8u8; 16], [6u8; 16], Keypair::generate());
        let kinds = [TrackKind::Audio, TrackKind::Video, TrackKind::ScreenAudio, TrackKind::Camera];
        let offer = |s, kind| {
            let wrapped = farder_crypto::media::wrap_stream_key_for_peer(&farder_crypto::media::derive_stream_key(), peer.signing_key_bytes(), server.my_keypair().public_key().as_bytes()).unwrap();
            ctrl.on_stream_key_offer(s, kind, peer.public_key(), wrapped)
        };
        for kind in kinds { ctrl.on_track_enabled(sid, kind).await; }
        for kind in kinds { offer(sid, kind).await; }
        {
            let inner = ctrl.inner.lock().await;
            let call = inner.active.as_ref().unwrap();
            assert!(call.peers.contains_key(&sid), "voice");
            assert!(call.video_peers.contains_key(&sid), "picture");
            assert!(call.screen_audio_peers.contains_key(&sid), "shared sound");
            assert!(call.camera_peers.contains_key(&sid), "camera");
            assert!(inner.pending_tracks.is_empty());
        }
        assert_eq!(emitter.count("voice://peer-sound-sharing"), 1);
        // One that ended before its key came does not start when the key comes.
        ctrl.on_track_enabled(gone, TrackKind::ScreenAudio).await;
        ctrl.on_track_enabled(gone, TrackKind::Video).await;
        ctrl.on_peer_track_disabled(gone, TrackKind::ScreenAudio).await;
        ctrl.on_peer_stream_left(gone).await;
        for kind in kinds { offer(gone, kind).await; }
        let inner = ctrl.inner.lock().await;
        let call = inner.active.as_ref().unwrap();
        assert!(!call.screen_audio_peers.contains_key(&gone) && !call.video_peers.contains_key(&gone));
    }

    #[tokio::test]
    async fn set_deafen_implicitly_mutes_and_restores_on_undeafen() {
        let (ctrl, _emitter) = make_controller();

        // Start unmuted; deafen forces mute=true.
        ctrl.set_deafen(true).await.unwrap();
        let st = ctrl.state().await;
        assert!(st.deafened);
        assert!(st.muted, "deafen must imply mute");

        // Undeafen restores pre-deafen muted (false).
        ctrl.set_deafen(false).await.unwrap();
        let st = ctrl.state().await;
        assert!(!st.deafened);
        assert!(!st.muted, "undeafen must restore pre-deafen mute=false");

        // Pre-deafen muted=true must be preserved across deafen/undeafen.
        ctrl.set_mute(true).await.unwrap();
        ctrl.set_deafen(true).await.unwrap();
        assert!(ctrl.state().await.muted);
        ctrl.set_deafen(false).await.unwrap();
        let st = ctrl.state().await;
        assert!(!st.deafened);
        assert!(st.muted, "undeafen must restore pre-deafen mute=true");
    }

    // Bonus coverage: leave-without-join is a no-op that still emits.
    #[tokio::test]
    async fn leave_with_no_active_call_is_idempotent() {
        let (ctrl, emitter) = make_controller();
        ctrl.leave().await.unwrap();
        assert!(ctrl.state().await.channel_id.is_none());
        assert_eq!(emitter.count("voice://state-changed"), 1);
    }

    #[tokio::test]
    async fn fresh_controller_reports_not_transmitting() {
        let (ctrl, _emitter) = make_controller();
        let st = ctrl.state().await;
        assert!(!st.transmitting, "fresh controller must not be transmitting");
    }

    #[tokio::test]
    async fn the_key_opens_the_microphone_only_in_a_call_and_leaving_closes_it() {
        let (ctrl, _server, emitter) = setup_joined_call().await;
        ctrl.set_mode(super::VoiceMode::PushToTalk).await;
        assert!(ctrl.state().await.push_to_talk, "switched during the call");
        let before = emitter.count("voice://state-changed");
        ctrl.set_transmitting(true).await;
        ctrl.set_transmitting(true).await;
        assert!(ctrl.state().await.transmitting);
        assert_eq!(emitter.count("voice://state-changed"), before + 1, "said once, not a hundred times a second");
        ctrl.leave().await.unwrap();
        assert!(!ctrl.state().await.transmitting && !*ctrl.in_call().borrow());
        ctrl.set_transmitting(true).await;
        assert!(!ctrl.state().await.transmitting && !ctrl.transmit.load(Ordering::Acquire), "no call, nothing to open");
    }

    #[tokio::test]
    async fn the_mute_key_turns_it_on_and_off_and_is_heard() {
        let (ctrl, _server, emitter) = setup_joined_call().await;
        ctrl.key_mute().await;
        assert!(ctrl.state().await.muted);
        ctrl.key_mute().await;
        assert!(!ctrl.state().await.muted);
        ctrl.key_deafen().await;
        assert!(ctrl.state().await.deafened && ctrl.state().await.muted);
        assert_eq!(emitter.count("voice://key"), 3);
    }

    #[tokio::test]
    async fn join_with_ptt_mode_selects_ptt_gate() {
        let (ctrl, _emitter) = make_controller();
        let server = FakeServerSession::new();
        ctrl.join_with_config(
            7,
            server.clone(),
            super::JoinConfig {
                mode: super::VoiceMode::PushToTalk,
                peer_volumes: std::collections::HashMap::new(),
                connection: None,
                input_device: None,
                output_device: None,
            },
        )
        .await
        .unwrap();
        assert!(ctrl.current_gate_is_ptt().await, "PTT mode selects Ptt gate");
        ctrl.leave().await.unwrap();
    }

    #[tokio::test]
    async fn join_with_open_mic_mode_selects_open_gate() {
        let (ctrl, _emitter) = make_controller();
        let server = FakeServerSession::new();
        ctrl.join_with_config(
            7,
            server.clone(),
            super::JoinConfig {
                mode: super::VoiceMode::OpenMic,
                peer_volumes: std::collections::HashMap::new(),
                connection: None,
                input_device: None,
                output_device: None,
            },
        )
        .await
        .unwrap();
        assert!(!ctrl.current_gate_is_ptt().await, "Open Mic selects Open gate");
        ctrl.leave().await.unwrap();
    }

    #[test]
    fn quality_from_stats_computes_ms_and_loss_pct() {
        use std::time::Duration;
        // 50 ms rtt, 3 lost of 100 sent => 50.0 ms, 3.0%.
        let (rtt_ms, loss_pct) = super::quality_from_stats(Duration::from_millis(50), 3, 100);
        assert!((rtt_ms - 50.0).abs() < 1e-6);
        assert!((loss_pct - 3.0).abs() < 1e-6);
        // 10 lost of 1000 sent => 1.0%.
        let (_, loss1) = super::quality_from_stats(Duration::from_millis(50), 10, 1000);
        assert!((loss1 - 1.0).abs() < 1e-6);
        // Zero sent must not divide-by-zero: max(1, sent) => 0.0% loss.
        let (_, loss0) = super::quality_from_stats(Duration::from_millis(10), 0, 0);
        assert_eq!(loss0, 0.0);
    }

    // Join/leave with a `None` connection (the only path testable on this
    // mock/WSL box) must not spawn a poller and must round-trip cleanly.
    #[tokio::test]
    async fn join_with_config_none_connection_round_trips() {
        let (ctrl, _emitter) = make_controller();
        let server = FakeServerSession::new();
        ctrl.join_with_config(7, server.clone(), super::JoinConfig::default())
            .await
            .unwrap();
        assert!(ctrl.state().await.channel_id.is_some());
        ctrl.leave().await.unwrap();
        assert!(ctrl.state().await.channel_id.is_none());
    }

    // Sanity: the canned session_id flows through to the controller's
    // internal state for downstream peer-event routing.
    #[tokio::test]
    async fn join_records_session_id_for_peer_routing() {
        let (ctrl, _emitter) = make_controller();
        let server = FakeServerSession::new_with_sid([0x55; 16]);
        ctrl.join(1, server.clone()).await.unwrap();
        // peer_keys starts empty; on_stream_key_offer populates it.
        // We use a fresh keypair pair so the unwrap can round-trip.
        let peer_kp = Keypair::generate();
        let our_kp = server.my_keypair();
        let key = farder_crypto::media::derive_stream_key();
        let wrapped = farder_crypto::media::wrap_stream_key_for_peer(
            &key,
            peer_kp.signing_key_bytes(),
            our_kp.public_key().as_bytes(),
        )
        .unwrap();
        ctrl.on_stream_key_offer([0xAA; 16], TrackKind::Audio, peer_kp.public_key(), wrapped)
            .await;
        // No public accessor to peek peer_keys, but if we got here without
        // panicking, the unwrap path is exercised.
        ctrl.leave().await.unwrap();
    }

    #[tokio::test]
    async fn set_mute_notifies_server_and_emits_state() {
        let (ctrl, fake, emitter) = setup_joined_call().await;
        ctrl.set_mute(true).await.unwrap();
        assert_eq!(fake.set_mute_calls.lock().unwrap().as_slice(), &[true]);
        assert!(emitter.count("voice://state-changed") >= 1);
    }

    /// No server says who talks: it has to come from the sound itself, or nobody's ring ever lights up.
    #[tokio::test]
    async fn who_talks_is_seen_from_their_sound_and_ends_after_a_pause() {
        let (ctrl, fake, emitter) = setup_joined_call().await;
        let sid: SessionId = [0x5au8; 16];
        let peer = Keypair::generate();
        let key = farder_crypto::media::derive_stream_key();
        let wrapped = farder_crypto::media::wrap_stream_key_for_peer(&key, peer.signing_key_bytes(), fake.my_keypair().public_key().as_bytes()).unwrap();
        ctrl.on_stream_key_offer(sid, TrackKind::Audio, peer.public_key(), wrapped).await;
        ctrl.on_peer_track_enabled(sid, peer.public_key(), TrackKind::Audio).await;
        let now = std::time::Instant::now;
        ctrl.notice_talking(now()).await;
        assert_eq!(emitter.count("voice://peer-speaking"), 0);
        // Their sound finds its way only once their track has started, a moment later.
        for seq in 0..100 {
            fake.dispatcher().dispatch(recv::tests::tone_frame(&key, &sid, seq, 0.2)).await;
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            if recv::talked_at(&sid).is_some() { break; }
        }
        let heard = recv::talked_at(&sid).expect("the sound arrived");
        ctrl.notice_talking(heard).await;
        ctrl.notice_talking(heard + PAUSE / 2).await;
        assert!(ctrl.state().await.peers[0].speaking);
        assert_eq!(emitter.count("voice://peer-speaking"), 1, "said once");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        ctrl.notice_talking(now() + PAUSE).await;
        assert!(!ctrl.state().await.peers[0].speaking);
        assert_eq!(emitter.count("voice://peer-speaking"), 2);
    }

    #[tokio::test]
    async fn on_peer_stream_state_updates_peer_and_emits() {
        let (ctrl, _fake, emitter) = setup_joined_call().await;
        let sid: SessionId = [9u8; 16];
        let pk = PublicKey::from_bytes([3u8; 32]);

        // Register the peer first: offer a stream key (so peer_keys has the
        // session_id), then TrackEnabled registers the VoicePeer. The wrapped
        // key must round-trip against the fake server's keypair.
        let peer_kp = Keypair::generate();
        let our_kp = _fake.my_keypair();
        let key = farder_crypto::media::derive_stream_key();
        let wrapped = farder_crypto::media::wrap_stream_key_for_peer(
            &key,
            peer_kp.signing_key_bytes(),
            our_kp.public_key().as_bytes(),
        )
        .unwrap();
        // We register with `pk` as the peer pubkey for the UI VoicePeer; the
        // key offer's sender pubkey only matters for the unwrap round-trip.
        ctrl.on_stream_key_offer(sid, TrackKind::Audio, peer_kp.public_key(), wrapped)
            .await;
        ctrl.on_peer_track_enabled(sid, pk.clone(), TrackKind::Audio)
            .await;

        ctrl.on_peer_stream_state(sid, true, false).await;

        let state = ctrl.state().await;
        let peer = state
            .peers
            .iter()
            .find(|p| p.pubkey == pk)
            .expect("peer present");
        assert!(peer.muted);
        assert!(!peer.deafened);
        assert!(emitter.count("voice://state-changed") >= 1);
    }

    #[tokio::test]
    async fn on_peer_stream_joined_seeds_late_registered_peer() {
        let (ctrl, fake, _emitter) = setup_joined_call().await;
        let sid: SessionId = [9u8; 16];
        let pk = PublicKey::from_bytes([4u8; 32]);

        // StreamJoined arrives BEFORE the peer's TrackEnabled — its mute/deafen
        // must be remembered and applied when the VoicePeer is later created.
        ctrl.on_peer_stream_joined(sid, true, true).await;

        let peer_kp = Keypair::generate();
        let our_kp = fake.my_keypair();
        let key = farder_crypto::media::derive_stream_key();
        let wrapped = farder_crypto::media::wrap_stream_key_for_peer(
            &key,
            peer_kp.signing_key_bytes(),
            our_kp.public_key().as_bytes(),
        )
        .unwrap();
        ctrl.on_stream_key_offer(sid, TrackKind::Audio, peer_kp.public_key(), wrapped)
            .await;
        ctrl.on_peer_track_enabled(sid, pk.clone(), TrackKind::Audio)
            .await;

        let state = ctrl.state().await;
        let peer = state
            .peers
            .iter()
            .find(|p| p.pubkey == pk)
            .expect("peer present");
        assert!(peer.muted, "seeded mute must carry into the new VoicePeer");
        assert!(peer.deafened, "seeded deafen must carry into the new VoicePeer");
    }

    // A late joiner must get our AUDIO key and a fresh TrackEnabled(Audio), or the person who joins second hears
    // nobody who was already in the call.
    #[tokio::test]
    async fn on_peer_stream_joined_reoffers_the_audio_key_to_a_late_joiner() {
        let (ctrl, _emitter) = make_controller();
        let peer = VoiceMember { public_key: Keypair::generate().public_key(), display_name: "peer".into(), joined_at: 0 };
        let server = FakeServerSession::new_with_members(vec![peer]);
        ctrl.join(7, server.clone()).await.unwrap();
        let count = |v: &std::sync::Mutex<Vec<TrackKind>>| v.lock().unwrap().iter().filter(|k| **k == TrackKind::Audio).count();
        let (offers0, enables0) = (count(&server.offered_kinds), count(&server.enabled_kinds));
        ctrl.on_peer_stream_joined([42u8; 16], false, false).await;
        assert_eq!(count(&server.offered_kinds), offers0 + 1, "the audio key is offered again for the newcomer");
        assert_eq!(count(&server.enabled_kinds), enables0 + 1, "the Audio track is announced again");
    }

    // When a viewer joins mid-share, on_peer_stream_joined must (a) re-offer the
    // Video stream key so the late joiner can decrypt (the new member is now in
    // get_media_state), and (b) set the force_keyframe flag so the encoder emits
    // a fresh IDR the new viewer can start decoding from. Uses the mock display
    // backend so it runs headless in WSL (same as the Task 3 share test).
    #[tokio::test]
    async fn on_peer_stream_joined_reoffers_video_key_and_forces_keyframe_mid_share() {
        let _env = crate::test_env::lock();
        std::env::set_var("FARDER_DISPLAY_BACKEND", "mock");
        let (ctrl, _emitter) = make_controller();

        // One remote member already in the channel so start_screen_share wraps+
        // offers the video key once.
        let peer = VoiceMember {
            public_key: Keypair::generate().public_key(),
            display_name: "peer".into(),
            joined_at: 0,
        };
        let server = FakeServerSession::new_with_members(vec![peer]);
        ctrl.join(7, server.clone()).await.unwrap();
        ctrl.start_screen_share(15, 320, 240, None, None).await.unwrap();

        // Exactly one Video offer so far (from start_screen_share).
        assert_eq!(
            server
                .offered_kinds
                .lock()
                .unwrap()
                .iter()
                .filter(|k| **k == TrackKind::Video)
                .count(),
            1,
            "precondition: one Video offer after start_screen_share"
        );

        // A new viewer joins the channel mid-share.
        let new_sid: SessionId = [42u8; 16];
        ctrl.on_peer_stream_joined(new_sid, false, false).await;

        // (a) A SECOND Video offer must have been recorded (the late-joiner
        // re-offer), so the new member can decrypt the stream.
        assert_eq!(
            server
                .offered_kinds
                .lock()
                .unwrap()
                .iter()
                .filter(|k| **k == TrackKind::Video)
                .count(),
            2,
            "joining mid-share must re-offer the Video key; offered={:?}",
            server.offered_kinds.lock().unwrap()
        );

        // (a') The Video track must also be re-enabled so the server
        // re-broadcasts TrackEnabled(Video) to the new joiner (who then builds
        // its recv route). One enable from start_screen_share + one from the
        // join re-enable == 2.
        assert_eq!(
            server
                .enabled_kinds
                .lock()
                .unwrap()
                .iter()
                .filter(|k| **k == TrackKind::Video)
                .count(),
            2,
            "joining mid-share must re-enable the Video track; enabled={:?}",
            server.enabled_kinds.lock().unwrap()
        );

        // The seed map still got the new peer's mute/deafen (unchanged behavior).
        // (b) force_keyframe must be set so the encoder emits a fresh IDR.
        {
            let inner = ctrl.inner.lock().await;
            let call = inner.active.as_ref().expect("still in call");
            assert_eq!(
                call.peer_status.get(&new_sid),
                Some(&(false, false)),
                "peer_status seeding must still happen for the new peer"
            );
            let share = call.video_share.as_ref().expect("sharing");
            assert!(
                share.picture.as_ref().expect("a picture").force_keyframe.load(Ordering::Relaxed),
                "force_keyframe must be set when a viewer joins mid-share"
            );
        }

        ctrl.leave().await.unwrap();
    }

    #[tokio::test]
    async fn peer_leave_clears_mute_deafen_seed() {
        let (ctrl, fake, _emitter) = setup_joined_call().await;
        let sid: SessionId = [8u8; 16];
        let pk = PublicKey::from_bytes([5u8; 32]);

        // Seed mute+deafen, then the peer leaves before ever registering. The
        // seed must be cleared so a later re-registration on the same session_id
        // does not inherit the stale state.
        ctrl.on_peer_stream_joined(sid, true, true).await;
        ctrl.on_peer_stream_left(sid).await;

        let peer_kp = Keypair::generate();
        let our_kp = fake.my_keypair();
        let key = farder_crypto::media::derive_stream_key();
        let wrapped = farder_crypto::media::wrap_stream_key_for_peer(
            &key,
            peer_kp.signing_key_bytes(),
            our_kp.public_key().as_bytes(),
        )
        .unwrap();
        ctrl.on_stream_key_offer(sid, TrackKind::Audio, peer_kp.public_key(), wrapped)
            .await;
        ctrl.on_peer_track_enabled(sid, pk.clone(), TrackKind::Audio)
            .await;

        let state = ctrl.state().await;
        let peer = state
            .peers
            .iter()
            .find(|p| p.pubkey == pk)
            .expect("peer present");
        assert!(!peer.muted, "stale mute seed must not survive a leave");
        assert!(!peer.deafened, "stale deafen seed must not survive a leave");
    }

    #[tokio::test]
    async fn peer_stream_left_tears_down_screen_audio_ring() {
        // A peer sharing screen audio leaves the call (StreamLeft only — no
        // per-track TrackDisabled). on_peer_stream_left must tear down the
        // ScreenAudio recv task + ring, not just Audio. Otherwise the orphaned
        // screen-audio ring keeps being summed into the mix forever.
        let (ctrl, fake, _emitter) = setup_joined_call().await;
        let sid: SessionId = [11u8; 16];
        let pk = PublicKey::from_bytes([7u8; 32]);

        // Seed a ScreenAudio track the same way audio is seeded: offer the
        // ScreenAudio key for this session, then TrackEnabled(ScreenAudio).
        let peer_kp = Keypair::generate();
        let our_kp = fake.my_keypair();
        let key = farder_crypto::media::derive_stream_key();
        let wrapped = farder_crypto::media::wrap_stream_key_for_peer(
            &key,
            peer_kp.signing_key_bytes(),
            our_kp.public_key().as_bytes(),
        )
        .unwrap();
        ctrl.on_stream_key_offer(sid, TrackKind::ScreenAudio, peer_kp.public_key(), wrapped)
            .await;
        ctrl.on_peer_track_enabled(sid, pk.clone(), TrackKind::ScreenAudio)
            .await;

        // Precondition: the screen-audio ring + peer entry are present.
        {
            let inner = ctrl.inner.lock().await;
            let call = inner.active.as_ref().expect("still in call");
            assert_eq!(
                call.screen_audio_rings
                    .lock()
                    .expect("screen_audio_rings poisoned")
                    .len(),
                1,
                "ScreenAudio ring must be seeded before the leave"
            );
            assert_eq!(
                call.screen_audio_peers.len(),
                1,
                "ScreenAudio peer entry must be seeded before the leave"
            );
        }

        // The peer leaves the call: StreamLeft only.
        ctrl.on_peer_stream_left(sid).await;

        // The screen-audio ring AND the peer entry must both be gone.
        {
            let inner = ctrl.inner.lock().await;
            let call = inner.active.as_ref().expect("still in call");
            assert!(
                call.screen_audio_rings
                    .lock()
                    .expect("screen_audio_rings poisoned")
                    .is_empty(),
                "on_peer_stream_left must drop the ScreenAudio ring (mix leak)"
            );
            assert!(
                call.screen_audio_peers.is_empty(),
                "on_peer_stream_left must drop the ScreenAudio peer entry (recv-task leak)"
            );
        }

        ctrl.leave().await.unwrap();
    }

    async fn live_gain_for(ctrl: &VoiceController, sid: &SessionId) -> Option<f32> {
        let inner = ctrl.inner.lock().await;
        inner.active.as_ref().and_then(|c| {
            c.peer_rings
                .lock()
                .ok()
                .and_then(|r| r.get(sid).map(|(_, g)| f32::from_bits(g.load(Ordering::Acquire))))
        })
    }

    #[tokio::test]
    async fn peer_join_seeds_gain_from_saved_volume_and_set_peer_volume_clamps() {
        let (ctrl, _emitter) = make_controller();
        let server = FakeServerSession::new();
        let pk = PublicKey::from_bytes([6u8; 32]);
        let hex = pk.to_string(); // controller keys peer_volumes by this exact string
        let mut vols = std::collections::HashMap::new();
        vols.insert(hex.clone(), 0.5f32);
        ctrl.join_with_config(
            3,
            server.clone(),
            super::JoinConfig {
                mode: super::VoiceMode::OpenMic,
                peer_volumes: vols,
                connection: None,
                input_device: None,
                output_device: None,
            },
        )
        .await
        .unwrap();

        let sid: SessionId = [9u8; 16];
        // Register the peer (offer key then TrackEnabled), reusing the existing
        // round-trip helper pattern.
        let peer_kp = Keypair::generate();
        let our_kp = server.my_keypair();
        let key = farder_crypto::media::derive_stream_key();
        let wrapped = farder_crypto::media::wrap_stream_key_for_peer(
            &key,
            peer_kp.signing_key_bytes(),
            our_kp.public_key().as_bytes(),
        )
        .unwrap();
        ctrl.on_stream_key_offer(sid, TrackKind::Audio, peer_kp.public_key(), wrapped).await;
        ctrl.on_peer_track_enabled(sid, pk.clone(), TrackKind::Audio).await;

        assert_eq!(live_gain_for(&ctrl, &sid).await, Some(0.5), "seeded from saved volume");

        // Over-range clamps to 2.0; live gain updates for the present peer.
        ctrl.set_peer_volume(hex.clone(), 5.0).await.unwrap();
        assert_eq!(live_gain_for(&ctrl, &sid).await, Some(2.0), "clamped to 2.0");

        // Negative clamps to 0.0.
        ctrl.set_peer_volume(hex.clone(), -1.0).await.unwrap();
        assert_eq!(live_gain_for(&ctrl, &sid).await, Some(0.0), "clamped to 0.0");

        ctrl.leave().await.unwrap();
    }

    // Full controller path for screen share: join (1 peer in the channel),
    // start sharing, assert the Video stream-key offer + Video TrackEnabled
    // were recorded, then stop and assert Video TrackDisabled. Uses the mock
    // display backend (headless) and the bundled openh264 software encoder so
    // this runs without a GPU/display in WSL.
    #[tokio::test]
    async fn start_then_stop_screen_share_offers_enables_and_disables_video() {
        let _env = crate::test_env::lock();
        std::env::set_var("FARDER_DISPLAY_BACKEND", "mock");
        let (ctrl, _emitter) = make_controller();

        // One remote member in the channel so the video key gets wrapped+offered.
        let peer = VoiceMember {
            public_key: Keypair::generate().public_key(),
            display_name: "peer".into(),
            joined_at: 0,
        };
        let server = FakeServerSession::new_with_members(vec![peer]);
        ctrl.join(7, server.clone()).await.unwrap();

        ctrl.start_screen_share(15, 320, 240, None, None).await.unwrap();

        assert!(
            server.offered_kinds.lock().unwrap().contains(&TrackKind::Video),
            "start_screen_share must offer a Video stream key; offered={:?}",
            server.offered_kinds.lock().unwrap()
        );
        assert!(
            server.enabled_kinds.lock().unwrap().contains(&TrackKind::Video),
            "start_screen_share must enable the Video track; enabled={:?}",
            server.enabled_kinds.lock().unwrap()
        );

        // Starting again while sharing must be rejected.
        assert!(
            ctrl.start_screen_share(15, 320, 240, None, None).await.is_err(),
            "second start_screen_share must error while already sharing"
        );

        ctrl.stop_screen_share().await.unwrap();
        assert!(
            server.disabled_kinds.lock().unwrap().contains(&TrackKind::Video),
            "stop_screen_share must disable the Video track; disabled={:?}",
            server.disabled_kinds.lock().unwrap()
        );

        ctrl.leave().await.unwrap();
    }

    // Self-preview: while sharing, each encoded frame must also be emitted
    // locally as voice://self-video-frame so the sharer's stage can render
    // exactly what's being sent (no second capture). Uses the mock display
    // backend (headless) + bundled openh264 software encoder, then polls the
    // recording emitter for the self-frame event the encode loop produces.
    #[tokio::test]
    async fn sharing_emits_self_video_frames() {
        let _env = crate::test_env::lock();
        std::env::set_var("FARDER_DISPLAY_BACKEND", "mock");
        let (ctrl, emitter) = make_controller();

        let peer = VoiceMember {
            public_key: Keypair::generate().public_key(),
            display_name: "peer".into(),
            joined_at: 0,
        };
        let server = FakeServerSession::new_with_members(vec![peer]);
        ctrl.join(7, server.clone()).await.unwrap();
        ctrl.start_screen_share(15, 320, 240, None, None).await.unwrap();

        // Poll up to ~1.6s for the mock capture + encode to produce a frame.
        let mut saw = false;
        for _ in 0..8 {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            if emitter
                .events()
                .iter()
                .any(|(n, _)| n == "voice://self-video-frame")
            {
                saw = true;
                break;
            }
        }
        assert!(
            saw,
            "sharing must emit voice://self-video-frame for the self-preview"
        );

        ctrl.stop_screen_share().await.unwrap();
        ctrl.leave().await.unwrap();
        std::env::remove_var("FARDER_DISPLAY_BACKEND");
    }

    // Task 5: the SAME share must also start screen/game audio under its OWN
    // stream key. With FARDER_DISPLAY_BACKEND=mock (headless display) and the
    // non-Windows mock screen-audio capture, start_screen_share must offer a
    // ScreenAudio stream key + enable the ScreenAudio track, and stop_screen_share
    // must disable it. Mirrors the Video share test exactly, asserting ScreenAudio.
    #[tokio::test]
    async fn start_then_stop_screen_share_offers_enables_and_disables_screen_audio() {
        let _env = crate::test_env::lock();
        std::env::set_var("FARDER_DISPLAY_BACKEND", "mock");
        let (ctrl, _emitter) = make_controller();

        // One remote member in the channel so the screen-audio key gets wrapped+offered.
        let peer = VoiceMember {
            public_key: Keypair::generate().public_key(),
            display_name: "peer".into(),
            joined_at: 0,
        };
        let server = FakeServerSession::new_with_members(vec![peer]);
        ctrl.join(7, server.clone()).await.unwrap();

        ctrl.start_screen_share(15, 320, 240, None, None).await.unwrap();

        assert!(
            server.offered_kinds.lock().unwrap().contains(&TrackKind::ScreenAudio),
            "start_screen_share must offer a ScreenAudio stream key; offered={:?}",
            server.offered_kinds.lock().unwrap()
        );
        assert!(
            server.enabled_kinds.lock().unwrap().contains(&TrackKind::ScreenAudio),
            "start_screen_share must enable the ScreenAudio track; enabled={:?}",
            server.enabled_kinds.lock().unwrap()
        );

        ctrl.stop_screen_share().await.unwrap();
        assert!(
            server.disabled_kinds.lock().unwrap().contains(&TrackKind::ScreenAudio),
            "stop_screen_share must disable the ScreenAudio track; disabled={:?}",
            server.disabled_kinds.lock().unwrap()
        );

        ctrl.leave().await.unwrap();
    }

    // Regression for C1: leave() must tear down an active screen share, not
    // leak it. The MockDisplayBackend exposes no public stop-capture counter,
    // so the strongest available observable is behavioral: after start +
    // leave() while sharing, the share state must be gone — proven by (a)
    // stop_screen_share() being a clean no-op (nothing left to stop) and (b) a
    // fresh start_screen_share after rejoining succeeding rather than hitting
    // stale "already sharing" state. A leaked share (video_share not taken on
    // leave) would carry over and a fresh start would have to overwrite it.
    #[tokio::test]
    async fn leave_while_sharing_tears_down_share_no_stale_state() {
        let _env = crate::test_env::lock();
        std::env::set_var("FARDER_DISPLAY_BACKEND", "mock");
        let (ctrl, _emitter) = make_controller();

        let peer = VoiceMember {
            public_key: Keypair::generate().public_key(),
            display_name: "peer".into(),
            joined_at: 0,
        };
        let server = FakeServerSession::new_with_members(vec![peer]);
        ctrl.join(7, server.clone()).await.unwrap();
        ctrl.start_screen_share(15, 320, 240, None, None).await.unwrap();

        // Leave WITHOUT first calling stop_screen_share: leave() must shut down
        // the active share itself.
        ctrl.leave().await.unwrap();
        assert!(ctrl.state().await.channel_id.is_none(), "left the call");

        // No active call → stop_screen_share is a clean no-op (the share was
        // already torn down by leave(), not still dangling).
        ctrl.stop_screen_share().await.unwrap();

        // Rejoin and start again: must succeed (no stale "already sharing"
        // VideoShareState carried over from the previous call).
        ctrl.join(7, server.clone()).await.unwrap();
        ctrl.start_screen_share(15, 320, 240, None, None)
            .await
            .expect("fresh start after leave must succeed; stale share would block it");

        // And starting a SECOND time in this fresh call is still correctly
        // rejected (proving the new share installed cleanly, not the old one).
        assert!(
            ctrl.start_screen_share(15, 320, 240, None, None).await.is_err(),
            "second start in the fresh call must still error while sharing"
        );

        ctrl.stop_screen_share().await.unwrap();
        ctrl.leave().await.unwrap();
    }

    // Task E2: enabling a peer's Video track must emit voice://peer-video-sharing
    // with sharing:true, and disabling it (or a stream left) must emit sharing:false.
    // Mirrors the ScreenAudio seeding pattern: offer the Video key then TrackEnabled,
    // then TrackDisabled, asserting both events fire with the correct pubkey.
    #[tokio::test]
    async fn peer_video_track_enable_disable_emits_sharing_events() {
        let (ctrl, fake, emitter) = setup_joined_call().await;
        let sid: SessionId = [42u8; 16];

        // Seed the video key for this session via on_stream_key_offer so
        // on_peer_video_track_enabled finds it in peer_keys and peer_pubkeys.
        // In the real protocol the same keypair identifies both the StreamKeyOffer
        // sender and the TrackEnabled peer, so we use peer_kp.public_key() for both.
        let peer_kp = Keypair::generate();
        let our_kp = fake.my_keypair();
        let key = farder_crypto::media::derive_stream_key();
        let wrapped = farder_crypto::media::wrap_stream_key_for_peer(
            &key,
            peer_kp.signing_key_bytes(),
            our_kp.public_key().as_bytes(),
        )
        .unwrap();
        let peer_pk = peer_kp.public_key();
        ctrl.on_stream_key_offer(sid, TrackKind::Video, peer_pk.clone(), wrapped)
            .await;

        // Enable the video track: must emit sharing:true with the peer's pubkey.
        let expected_pubkey = peer_pk.to_string();
        ctrl.on_peer_track_enabled(sid, peer_pk.clone(), TrackKind::Video).await;

        let events_after_enable = emitter.events();
        let enable_event = events_after_enable
            .iter()
            .find(|(e, _)| e == "voice://peer-video-sharing")
            .expect("voice://peer-video-sharing must be emitted on video track enable");
        assert_eq!(
            enable_event.1.get("sharing").and_then(|v| v.as_bool()),
            Some(true),
            "sharing must be true on enable; payload={:?}",
            enable_event.1
        );
        assert_eq!(
            enable_event.1.get("pubkey").and_then(|v| v.as_str()),
            Some(expected_pubkey.as_str()),
            "pubkey must match the peer's key on enable; payload={:?}",
            enable_event.1
        );

        // Disable the video track: must emit sharing:false with the same pubkey.
        ctrl.on_peer_track_disabled(sid, TrackKind::Video).await;

        let events_after_disable = emitter.events();
        let disable_event = events_after_disable
            .iter()
            .rev()
            .find(|(e, _)| e == "voice://peer-video-sharing")
            .expect("voice://peer-video-sharing must be emitted on video track disable");
        assert_eq!(
            disable_event.1.get("sharing").and_then(|v| v.as_bool()),
            Some(false),
            "sharing must be false on disable; payload={:?}",
            disable_event.1
        );
        assert_eq!(
            disable_event.1.get("pubkey").and_then(|v| v.as_str()),
            Some(expected_pubkey.as_str()),
            "pubkey must match the peer's key on disable; payload={:?}",
            disable_event.1
        );

        ctrl.leave().await.unwrap();
    }

    #[tokio::test]
    async fn set_screen_audio_gain_updates_ring_gain_and_clamps() {
        // Seed a ScreenAudio peer the same way peer_stream_left_tears_down_screen_audio_ring
        // does: offer a ScreenAudio key via on_stream_key_offer, then enable via
        // on_peer_track_enabled(ScreenAudio).
        let (ctrl, fake, _emitter) = setup_joined_call().await;
        let sid: SessionId = [11u8; 16];
        // pk is used for on_peer_track_enabled but peer_pubkeys is keyed by the
        // sender_pubkey passed to on_stream_key_offer (peer_kp.public_key()).
        let pk = PublicKey::from_bytes([7u8; 32]);

        let peer_kp = Keypair::generate();
        let our_kp = fake.my_keypair();
        let key = farder_crypto::media::derive_stream_key();
        let wrapped = farder_crypto::media::wrap_stream_key_for_peer(
            &key,
            peer_kp.signing_key_bytes(),
            our_kp.public_key().as_bytes(),
        )
        .unwrap();
        // on_stream_key_offer inserts peer_pubkeys[sid] = peer_kp.public_key()
        ctrl.on_stream_key_offer(sid, TrackKind::ScreenAudio, peer_kp.public_key(), wrapped)
            .await;
        ctrl.on_peer_track_enabled(sid, pk.clone(), TrackKind::ScreenAudio)
            .await;

        // The ring must be seeded at gain=1.0 (default unity).
        {
            let inner = ctrl.inner.lock().await;
            let call = inner.active.as_ref().expect("still in call");
            let rings = call.screen_audio_rings.lock().expect("screen_audio_rings poisoned");
            let (_, gain) = rings.get(&sid).expect("screen_audio ring present");
            assert_eq!(
                f32::from_bits(gain.load(Ordering::Acquire)),
                1.0,
                "default gain must be 1.0"
            );
        }

        // set_screen_audio_gain matches by peer_pubkeys, which holds peer_kp.public_key()
        let pubkey_hex = peer_kp.public_key().to_string();

        // Normal set to 0.5.
        ctrl.set_screen_audio_gain(pubkey_hex.clone(), 0.5)
            .await
            .unwrap();
        {
            let inner = ctrl.inner.lock().await;
            let call = inner.active.as_ref().expect("still in call");
            let rings = call.screen_audio_rings.lock().expect("screen_audio_rings poisoned");
            let (_, gain) = rings.get(&sid).expect("screen_audio ring present");
            assert_eq!(
                f32::from_bits(gain.load(Ordering::Acquire)),
                0.5,
                "gain must be 0.5 after set"
            );
        }

        // Over-range clamps to 2.0.
        ctrl.set_screen_audio_gain(pubkey_hex.clone(), 3.0)
            .await
            .unwrap();
        {
            let inner = ctrl.inner.lock().await;
            let call = inner.active.as_ref().expect("still in call");
            let rings = call.screen_audio_rings.lock().expect("screen_audio_rings poisoned");
            let (_, gain) = rings.get(&sid).expect("screen_audio ring present");
            assert_eq!(
                f32::from_bits(gain.load(Ordering::Acquire)),
                2.0,
                "gain must clamp to 2.0 for input 3.0"
            );
        }

        // Negative clamps to 0.0.
        ctrl.set_screen_audio_gain(pubkey_hex.clone(), -1.0)
            .await
            .unwrap();
        {
            let inner = ctrl.inner.lock().await;
            let call = inner.active.as_ref().expect("still in call");
            let rings = call.screen_audio_rings.lock().expect("screen_audio_rings poisoned");
            let (_, gain) = rings.get(&sid).expect("screen_audio ring present");
            assert_eq!(
                f32::from_bits(gain.load(Ordering::Acquire)),
                0.0,
                "gain must clamp to 0.0 for negative input"
            );
        }

        // Unknown pubkey is a no-op (must not error).
        ctrl.set_screen_audio_gain("vk_unknown".to_string(), 1.0)
            .await
            .unwrap();

        ctrl.leave().await.unwrap();
    }
}

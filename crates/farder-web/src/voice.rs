//! The app's own voice encryption for the browser (issue #61, step 2 of browser voice): the SAME
//! `farder_crypto::media` and `farder_protocol::media_datagram` the app calls in
//! `client/src-tauri/src/voice/{send,recv}.rs`, wrapped for JavaScript. Crypto and datagram framing
//! only: no microphone, no codec, no network.
//!
//! The plain Rust (`SenderCore`, `ReceiverCore`) is tested natively; `VoiceSender`, `VoiceReceiver`
//! and `Datagrams` are thin `#[wasm_bindgen]` wrappers. Nothing here derives `Debug` (types hold keys),
//! and no error text carries key material.

use crate::GuestKey;
use farder_crypto::media::{
    derive_stream_key, open_audio_wire_frame, seal_audio_packet_to_wire, unwrap_stream_key,
    wrap_stream_key_for_peer, SessionId, MEDIA_FRAME_HEADER_LEN, SESSION_ID_LEN,
};
use farder_protocol::media_datagram::{fragment, OuterHeader, Reassembler, DEFAULT_MAX_DGRAM_PAYLOAD};
use farder_protocol::server::TrackKind;
use wasm_bindgen::prelude::*;

fn session_id_from(bytes: &[u8]) -> Result<SessionId, String> {
    bytes.try_into().map_err(|_| format!("a media session id is {SESSION_ID_LEN} bytes"))
}

fn key32(bytes: &[u8], what: &str) -> Result<[u8; 32], String> {
    bytes.try_into().map_err(|_| format!("{what} is 32 bytes"))
}

// ---- sending ----

/// One guest's outgoing audio for one call. The stream key, `seq` and `frame_id` are private and have
/// no accessor: the nonce comes from (session id, seq), so a repeated key or `seq` would repeat a nonce.
pub struct SenderCore {
    stream_key: [u8; 32],
    secret: [u8; 32],
    public: [u8; 32],
    session_id: SessionId,
    seq: u64,
    frame_id: u32,
}

impl SenderCore {
    pub fn new(secret: &[u8; 32], session_id: &[u8]) -> Result<Self, String> {
        let session_id = session_id_from(session_id)?;
        let public = *farder_crypto::identity::Keypair::from_signing_key_bytes(secret).public_key().as_bytes();
        Ok(Self { stream_key: derive_stream_key(), secret: *secret, public, session_id, seq: 0, frame_id: 0 })
    }

    /// The stream key wrapped for one peer (the `OfferStreamKey` payload).
    pub fn wrap_for(&self, peer_public_key: &[u8]) -> Result<Vec<u8>, String> {
        let peer = key32(peer_public_key, "a public key")?;
        wrap_stream_key_for_peer(&self.stream_key, &self.secret, &peer).map_err(|_| "could not wrap the key for that peer".to_string())
    }

    /// Move `seq` on; running out is an error, never a wrap (a wrap would repeat a nonce).
    fn take_seq(&mut self) -> Result<u64, String> {
        let seq = self.seq;
        self.seq = seq.checked_add(1).ok_or("this call has used all its sequence numbers; start a new call")?;
        Ok(seq)
    }

    /// Seal one Opus packet into the datagrams to send. Like `voice/send.rs`: `seq` moves on whether or
    /// not sealing worked, `frame_id` only when a frame was sent.
    pub fn seal(&mut self, opus_packet: &[u8]) -> Result<Vec<Vec<u8>>, String> {
        let seq = self.take_seq()?;
        let wire = seal_audio_packet_to_wire(&self.stream_key, seq, &self.session_id, &self.public, opus_packet)
            .map_err(|_| "could not seal the frame".to_string())?;
        let out = fragment(TrackKind::Audio, &self.session_id, self.frame_id, &wire, DEFAULT_MAX_DGRAM_PAYLOAD);
        self.frame_id = self.frame_id.wrapping_add(1);
        Ok(out)
    }

    /// A muted or silent frame: only `seq` moves on (as in `voice/send.rs`).
    pub fn skip(&mut self) -> Result<(), String> {
        self.take_seq().map(|_| ())
    }
}

// ---- receiving ----

/// How many sequence numbers behind the newest one still open (frames that arrive a little late).
pub const REPLAY_WINDOW: u64 = 64;

/// Which `seq` values were already opened: the newest, and a bit for each of the `REPLAY_WINDOW` before it.
#[derive(Default)]
struct ReplayWindow {
    top: Option<u64>,
    seen: u64, // bit i set = `top - i` was opened
}

impl ReplayWindow {
    fn fresh(&self, seq: u64) -> bool {
        match self.top {
            None => true,
            Some(top) if seq > top => true,
            Some(top) => {
                let back = top - seq;
                back < REPLAY_WINDOW && self.seen >> back & 1 == 0
            }
        }
    }

    /// Call only for a frame that passed authentication, so forged numbers cannot move the window.
    fn mark(&mut self, seq: u64) {
        match self.top {
            Some(top) if seq <= top => self.seen |= 1 << (top - seq),
            Some(top) => {
                let ahead = seq - top;
                self.seen = if ahead >= REPLAY_WINDOW { 1 } else { self.seen << ahead | 1 };
                self.top = Some(seq);
            }
            None => {
                self.seen = 1;
                self.top = Some(seq);
            }
        }
    }
}

/// One peer's incoming audio for one call.
pub struct ReceiverCore {
    stream_key: [u8; 32],
    sender: [u8; 32],
    session_id: SessionId,
    reassembler: Reassembler,
    window: ReplayWindow,
}

impl ReceiverCore {
    /// `secret` is this guest's identity secret; `sender_public_key` and `wrapped_key` come from the
    /// `StreamKeyOffer` event, `session_id` is the peer's media session id.
    pub fn new(secret: &[u8; 32], session_id: &[u8], sender_public_key: &[u8], wrapped_key: &[u8]) -> Result<Self, String> {
        let session_id = session_id_from(session_id)?;
        let sender = key32(sender_public_key, "a public key")?;
        let stream_key = unwrap_stream_key(wrapped_key, secret, &sender).map_err(|_| "that key was not wrapped for this guest by that sender".to_string())?;
        Ok(Self { stream_key, sender, session_id, reassembler: Reassembler::new(), window: ReplayWindow::default() })
    }

    /// Feed one datagram. `Ok(None)` while a frame is still incomplete; `Ok(Some((seq, opus)))` when it
    /// is whole. An error is for this datagram only: later good ones still open.
    pub fn open(&mut self, datagram: &[u8]) -> Result<Option<(u64, Vec<u8>)>, String> {
        let (header, payload) = OuterHeader::parse(datagram).map_err(|_| "not a media datagram".to_string())?;
        if header.session_id != self.session_id {
            return Err("that datagram is for another media session".into());
        }
        if header.track_kind != TrackKind::Audio {
            return Err("that datagram is not audio".into());
        }
        let Some(sealed) = self.reassembler.accept(&header, payload) else { return Ok(None) };
        // The sealed frame repeats the session id inside its own authenticated header: it must agree.
        if sealed.len() < MEDIA_FRAME_HEADER_LEN || sealed[12..28] != self.session_id {
            return Err("that frame is for another media session".into());
        }
        let (seq, speaker, opus) = open_audio_wire_frame(&self.stream_key, &sealed).map_err(|_| "could not open that frame".to_string())?;
        if speaker != self.sender {
            return Err("that frame names a different speaker than the sender of the key".into());
        }
        if !self.window.fresh(seq) {
            return Err("that frame was already opened, or is too old".into());
        }
        self.window.mark(seq);
        Ok(Some((seq, opus)))
    }
}

// ---- the JavaScript layer ----

/// The datagrams for one sealed frame. `length` of them; `get(i)` is one datagram to send.
#[wasm_bindgen]
pub struct Datagrams {
    items: Vec<Vec<u8>>,
}

#[wasm_bindgen]
impl Datagrams {
    #[wasm_bindgen(getter)]
    pub fn length(&self) -> usize {
        self.items.len()
    }

    pub fn get(&self, index: usize) -> Result<Vec<u8>, JsError> {
        self.items.get(index).cloned().ok_or_else(|| JsError::new("no such datagram"))
    }
}

/// This guest's outgoing audio for one call. Make a new one for each call (it makes a new key).
#[wasm_bindgen]
pub struct VoiceSender {
    core: SenderCore,
}

#[wasm_bindgen]
impl VoiceSender {
    /// `session_id` is the 16 bytes the server answered to `JoinStream`.
    #[wasm_bindgen(constructor)]
    pub fn new(guest: &GuestKey, session_id: &[u8]) -> Result<VoiceSender, JsError> {
        SenderCore::new(guest.kp.signing_key_bytes(), session_id).map(|core| VoiceSender { core }).map_err(|e| JsError::new(&e))
    }

    /// The stream key wrapped for one peer (32-byte public key), for `OfferStreamKey`.
    pub fn wrap_for(&self, peer_public_key: &[u8]) -> Result<Vec<u8>, JsError> {
        self.core.wrap_for(peer_public_key).map_err(|e| JsError::new(&e))
    }

    /// Seal one Opus packet; returns the datagrams to send.
    pub fn seal(&mut self, opus_packet: &[u8]) -> Result<Datagrams, JsError> {
        self.core.seal(opus_packet).map(|items| Datagrams { items }).map_err(|e| JsError::new(&e))
    }

    /// A muted or silent frame: nothing is sent, the sequence number moves on.
    pub fn skip(&mut self) -> Result<(), JsError> {
        self.core.skip().map_err(|e| JsError::new(&e))
    }
}

/// A complete frame: `seq` is a BigInt (a u64, so no precision is lost) and `opus` the packet.
#[wasm_bindgen]
pub struct OpenedFrame {
    seq: u64,
    opus: Vec<u8>,
}

#[wasm_bindgen]
impl OpenedFrame {
    #[wasm_bindgen(getter)]
    pub fn seq(&self) -> u64 {
        self.seq
    }

    #[wasm_bindgen(getter)]
    pub fn opus(&self) -> Vec<u8> {
        self.opus.clone()
    }
}

/// One peer's incoming audio for one call.
#[wasm_bindgen]
pub struct VoiceReceiver {
    core: ReceiverCore,
}

#[wasm_bindgen]
impl VoiceReceiver {
    /// `session_id` is the peer's media session id; `sender_public_key` and `wrapped_key` are from the
    /// `StreamKeyOffer` event. A key wrapped for someone else is an error.
    #[wasm_bindgen(constructor)]
    pub fn new(guest: &GuestKey, session_id: &[u8], sender_public_key: &[u8], wrapped_key: &[u8]) -> Result<VoiceReceiver, JsError> {
        ReceiverCore::new(guest.kp.signing_key_bytes(), session_id, sender_public_key, wrapped_key)
            .map(|core| VoiceReceiver { core })
            .map_err(|e| JsError::new(&e))
    }

    /// Feed one datagram. `undefined` until a frame is complete, then an `OpenedFrame`. A bad datagram
    /// throws; the next good one still opens.
    pub fn open(&mut self, datagram: &[u8]) -> Result<Option<OpenedFrame>, JsError> {
        self.core.open(datagram).map(|o| o.map(|(seq, opus)| OpenedFrame { seq, opus })).map_err(|e| JsError::new(&e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farder_crypto::identity::Keypair;
    use farder_crypto::media::{open_audio_wire_frame, seal_audio_packet_to_wire};

    const SID: [u8; 16] = [7; 16];

    struct Pair {
        a: Keypair,
        b: Keypair,
    }
    fn pair() -> Pair {
        Pair { a: Keypair::generate(), b: Keypair::generate() }
    }
    fn secret(k: &Keypair) -> [u8; 32] {
        *k.signing_key_bytes()
    }
    fn pk(k: &Keypair) -> [u8; 32] {
        *k.public_key().as_bytes()
    }
    /// web sender (a) -> web receiver (b)
    fn web_pair() -> (SenderCore, ReceiverCore) {
        let p = pair();
        let tx = SenderCore::new(&secret(&p.a), &SID).unwrap();
        let wrapped = tx.wrap_for(&pk(&p.b)).unwrap();
        let rx = ReceiverCore::new(&secret(&p.b), &SID, &pk(&p.a), &wrapped).unwrap();
        (tx, rx)
    }
    fn seq_of(dgram: &[u8]) -> u64 {
        // the sealed frame's header starts after the 26-byte outer header; seq is bytes 4..12 of it
        u64::from_be_bytes(dgram[26 + 4..26 + 12].try_into().unwrap())
    }
    fn big(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn app_seals_web_opens_even_split_and_out_of_order() {
        let p = pair();
        let stream_key = derive_stream_key();
        let wrapped = wrap_stream_key_for_peer(&stream_key, &secret(&p.a), &pk(&p.b)).unwrap();
        let mut rx = ReceiverCore::new(&secret(&p.b), &SID, &pk(&p.a), &wrapped).unwrap();
        // What voice/send.rs does, called directly.
        let small = seal_audio_packet_to_wire(&stream_key, 0, &SID, &pk(&p.a), b"hello").unwrap();
        let d0 = fragment(TrackKind::Audio, &SID, 0, &small, DEFAULT_MAX_DGRAM_PAYLOAD);
        assert_eq!(d0.len(), 1);
        assert_eq!(rx.open(&d0[0]).unwrap(), Some((0, b"hello".to_vec())));
        let payload = big(3000);
        let wire = seal_audio_packet_to_wire(&stream_key, 1, &SID, &pk(&p.a), &payload).unwrap();
        let mut d1 = fragment(TrackKind::Audio, &SID, 1, &wire, DEFAULT_MAX_DGRAM_PAYLOAD);
        assert!(d1.len() >= 3);
        d1.reverse();
        let n = d1.len();
        for d in &d1[..n - 1] {
            assert_eq!(rx.open(d).unwrap(), None);
        }
        assert_eq!(rx.open(&d1[n - 1]).unwrap(), Some((1, payload)));
    }

    #[test]
    fn web_seals_app_opens_even_split_and_out_of_order() {
        let p = pair();
        let mut tx = SenderCore::new(&secret(&p.a), &SID).unwrap();
        let wrapped = tx.wrap_for(&pk(&p.b)).unwrap();
        // What voice/mod.rs and voice/recv.rs do, called directly.
        let key = unwrap_stream_key(&wrapped, &secret(&p.b), &pk(&p.a)).unwrap();
        let mut reassembler = Reassembler::new();
        let payload = big(3000);
        tx.skip().unwrap();
        let mut dgrams = tx.seal(&payload).unwrap();
        assert!(dgrams.len() >= 3);
        dgrams.rotate_left(1);
        let mut got = None;
        for d in &dgrams {
            let (h, body) = OuterHeader::parse(d).unwrap();
            if let Some(sealed) = reassembler.accept(&h, body) {
                got = Some(open_audio_wire_frame(&key, &sealed).unwrap());
            }
        }
        let (seq, speaker, opus) = got.expect("frame completed");
        assert_eq!((seq, speaker, opus), (1, pk(&p.a), payload));
    }

    #[test]
    fn web_to_web_round_trip() {
        let (mut tx, mut rx) = web_pair();
        for i in 0..5u8 {
            let d = tx.seal(&[i; 40]).unwrap();
            assert_eq!(rx.open(&d[0]).unwrap(), Some((i as u64, vec![i; 40])));
        }
    }

    #[test]
    fn a_session_id_must_be_16_bytes() {
        let k = Keypair::generate();
        assert!(SenderCore::new(&secret(&k), &[0; 15]).is_err());
        assert!(SenderCore::new(&secret(&k), &[0; 17]).is_err());
        let (tx, _) = web_pair();
        assert!(tx.wrap_for(&[0; 31]).is_err());
        let p = pair();
        let w = SenderCore::new(&secret(&p.a), &SID).unwrap().wrap_for(&pk(&p.b)).unwrap();
        assert!(ReceiverCore::new(&secret(&p.b), &[0; 8], &pk(&p.a), &w).is_err());
        assert!(ReceiverCore::new(&secret(&p.b), &SID, &[0; 8], &w).is_err());
    }

    #[test]
    fn a_key_wrapped_for_someone_else_is_refused() {
        let p = pair();
        let other = Keypair::generate();
        let tx = SenderCore::new(&secret(&p.a), &SID).unwrap();
        let wrapped = tx.wrap_for(&pk(&p.b)).unwrap();
        assert!(ReceiverCore::new(&secret(&other), &SID, &pk(&p.a), &wrapped).is_err());
        // ... and a key from someone who is not the one who wrapped it.
        assert!(ReceiverCore::new(&secret(&p.b), &SID, &pk(&other), &wrapped).is_err());
    }

    #[test]
    fn a_datagram_for_another_session_is_refused() {
        let (mut tx, mut rx) = web_pair();
        let mut d = tx.seal(b"x").unwrap().remove(0);
        d[2] ^= 1; // outer session id
        assert!(rx.open(&d).is_err());
        // Outer header right, but the sealed frame inside is another session's: a second, separate check.
        let p = pair();
        let key = derive_stream_key();
        let w = wrap_stream_key_for_peer(&key, &secret(&p.a), &pk(&p.b)).unwrap();
        let mut rx3 = ReceiverCore::new(&secret(&p.b), &SID, &pk(&p.a), &w).unwrap();
        let inner = seal_audio_packet_to_wire(&key, 0, &[8; 16], &pk(&p.a), b"x").unwrap();
        let d = fragment(TrackKind::Audio, &SID, 0, &inner, DEFAULT_MAX_DGRAM_PAYLOAD).remove(0);
        assert!(rx3.open(&d).unwrap_err().contains("another media session"));
    }

    #[test]
    fn a_datagram_that_is_not_audio_is_refused() {
        let (mut tx, mut rx) = web_pair();
        let mut d = tx.seal(b"x").unwrap().remove(0);
        d[1] = 0x02; // outer track kind: video
        assert!(rx.open(&d).unwrap_err().contains("not audio"));
        d[1] = 0x03; // screen audio
        assert!(rx.open(&d).unwrap_err().contains("not audio"));
    }

    #[test]
    fn a_tampered_datagram_is_refused_and_the_next_good_one_opens() {
        let (mut tx, mut rx) = web_pair();
        let good0 = tx.seal(b"first").unwrap().remove(0);
        let good1 = tx.seal(b"second").unwrap().remove(0);
        for at in [26 + 4, 26 + 12 + 3, 26 + 28 + 2, good0.len() - 1] {
            let mut bad = good0.clone();
            bad[at] ^= 0x40;
            assert!(rx.open(&bad).is_err(), "byte {at}");
        }
        assert!(rx.open(&[1, 2, 3]).is_err());
        assert!(rx.open(&[]).is_err());
        assert_eq!(rx.open(&good0).unwrap(), Some((0, b"first".to_vec())));
        assert_eq!(rx.open(&good1).unwrap(), Some((1, b"second".to_vec())));
    }

    #[test]
    fn a_frame_naming_another_speaker_is_refused() {
        let p = pair();
        let key = derive_stream_key();
        let w = wrap_stream_key_for_peer(&key, &secret(&p.a), &pk(&p.b)).unwrap();
        let mut rx = ReceiverCore::new(&secret(&p.b), &SID, &pk(&p.a), &w).unwrap();
        let liar = Keypair::generate();
        let wire = seal_audio_packet_to_wire(&key, 0, &SID, &pk(&liar), b"x").unwrap();
        let d = fragment(TrackKind::Audio, &SID, 0, &wire, DEFAULT_MAX_DGRAM_PAYLOAD).remove(0);
        assert!(rx.open(&d).unwrap_err().contains("different speaker"));
        let wire = seal_audio_packet_to_wire(&key, 1, &SID, &pk(&p.a), b"y").unwrap();
        let d = fragment(TrackKind::Audio, &SID, 1, &wire, DEFAULT_MAX_DGRAM_PAYLOAD).remove(0);
        assert_eq!(rx.open(&d).unwrap(), Some((1, b"y".to_vec())));
    }

    #[test]
    fn a_replayed_frame_is_refused_but_slightly_late_ones_open() {
        let (mut tx, mut rx) = web_pair();
        let frames: Vec<Vec<u8>> = (0..10).map(|i| tx.seal(&[i as u8; 8]).unwrap().remove(0)).collect();
        // 0, then 5, then the late 1..4, out of order, all open once.
        for i in [0usize, 5, 3, 1, 4, 2] {
            assert!(rx.open(&frames[i]).unwrap().is_some(), "frame {i}");
        }
        for i in [0usize, 5, 3, 1, 4, 2] {
            assert!(rx.open(&frames[i]).is_err(), "replay of {i}");
        }
        assert!(rx.open(&frames[9]).unwrap().is_some());
        assert!(rx.open(&frames[9]).is_err());
    }

    #[test]
    fn a_frame_older_than_the_window_is_refused() {
        let (mut tx, mut rx) = web_pair();
        let old = tx.seal(b"old").unwrap().remove(0);
        for _ in 0..REPLAY_WINDOW {
            tx.skip().unwrap();
        }
        let newest = tx.seal(b"new").unwrap().remove(0); // seq = 1 + WINDOW
        assert!(rx.open(&newest).unwrap().is_some());
        assert!(rx.open(&old).is_err(), "seq 0 is {} behind", REPLAY_WINDOW + 1);
    }

    #[test]
    fn a_forged_frame_does_not_move_the_replay_window() {
        let (mut tx, mut rx) = web_pair();
        let good = tx.seal(b"ok").unwrap().remove(0);
        let mut forged = good.clone();
        forged[26 + 11] = 0xff; // a huge seq in the header, tag now wrong
        assert!(rx.open(&forged).is_err());
        assert_eq!(rx.open(&good).unwrap(), Some((0, b"ok".to_vec())));
    }

    #[test]
    fn no_two_seals_share_a_nonce() {
        // One sealed frame per seal call, each with its own seq; skips use up a seq too.
        let seqs: Vec<u64> = {
            let (mut t, _) = web_pair();
            let mut v = Vec::new();
            for i in 0..12 {
                if i % 3 == 1 {
                    t.skip().unwrap();
                } else {
                    v.push(seq_of(&t.seal(b"x").unwrap()[0]));
                }
            }
            v
        };
        assert_eq!(seqs, vec![0, 2, 3, 5, 6, 8, 9, 11]);
        let unique: std::collections::HashSet<_> = seqs.iter().collect();
        assert_eq!(unique.len(), seqs.len());
    }

    #[test]
    fn frame_id_moves_with_each_sent_frame_but_not_with_a_skip() {
        let (mut tx, _) = web_pair();
        let ids = |d: &[u8]| OuterHeader::parse(d).unwrap().0.frame_id;
        let a = tx.seal(b"a").unwrap();
        tx.skip().unwrap();
        let b = tx.seal(&big(2500)).unwrap();
        let c = tx.seal(b"c").unwrap();
        assert_eq!((ids(&a[0]), ids(&b[0]), ids(&c[0])), (0, 1, 2));
        assert!(b.iter().all(|d| ids(d) == 1), "fragments of one frame share its id");
    }

    #[test]
    fn running_out_of_sequence_numbers_is_an_error_not_a_wrap() {
        let (mut tx, _) = web_pair();
        tx.seq = u64::MAX - 1;
        assert_eq!(seq_of(&tx.seal(b"x").unwrap()[0]), u64::MAX - 1);
        assert!(tx.seal(b"x").is_err());
        assert!(tx.skip().is_err());
        assert_eq!(tx.seq, u64::MAX, "it stays put");
    }

    #[test]
    fn a_new_sender_has_a_new_key() {
        let p = pair();
        let a = SenderCore::new(&secret(&p.a), &SID).unwrap();
        let b = SenderCore::new(&secret(&p.a), &SID).unwrap();
        assert_ne!(a.stream_key, b.stream_key);
    }

    #[test]
    fn errors_do_not_carry_key_material() {
        let p = pair();
        let tx = SenderCore::new(&secret(&p.a), &SID).unwrap();
        let w = tx.wrap_for(&pk(&p.b)).unwrap();
        let errs = [
            ReceiverCore::new(&secret(&p.b), &SID, &pk(&Keypair::generate()), &w).err().unwrap(),
            tx.wrap_for(&[1, 2, 3]).unwrap_err(),
            SenderCore::new(&secret(&p.a), &[1]).err().unwrap(),
        ];
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        for e in errs {
            for k in [hex(&secret(&p.a)), hex(&secret(&p.b)), hex(&tx.stream_key)] {
                assert!(!e.contains(&k));
            }
        }
    }
}

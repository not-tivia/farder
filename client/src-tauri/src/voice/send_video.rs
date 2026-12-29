//! Video send path: take encoded H.264 frames (from the Phase B encoder),
//! seal them with the peer-shared VIDEO stream key, fragment (Phase A), and
//! push each datagram to the connection. Mirrors voice::send but for video:
//! no Opus/APM — the frames are already H.264.
//!
//! The keyframe flag travels INSIDE the encrypted payload (1 leading byte) so
//! the receiver can tag the WebCodecs chunk key/delta without a side channel.

use crate::video_encoder::EncodedFrame;
use crate::voice::SessionId;
use bytes::Bytes;
use farder_crypto::media::seal_video_frame_to_wire;
use farder_protocol::media_datagram::{fragment, DEFAULT_MAX_DGRAM_PAYLOAD};
use farder_protocol::server::TrackKind;

/// Build the sealed+fragmented datagrams for one encoded video frame. Pure
/// (no I/O) so it's unit-testable; the caller sends each datagram.
/// `seq` is monotonic per stream (AEAD nonce); `frame_id` groups fragments.
pub fn build_video_datagrams(
    kind: TrackKind,
    stream_key: &[u8; 32],
    session_id: &SessionId,
    speaker_pk: &[u8; 32],
    seq: u64,
    frame_id: u32,
    frame: &EncodedFrame,
) -> Result<Vec<Vec<u8>>, String> {
    // Payload = [keyframe:1][H.264 Annex-B...] (encrypted together).
    let mut payload = Vec::with_capacity(1 + frame.data.len());
    payload.push(frame.is_keyframe as u8);
    payload.extend_from_slice(&frame.data);
    let wire = seal_video_frame_to_wire(stream_key, seq, session_id, speaker_pk, &payload)
        .map_err(|e| format!("seal video: {e}"))?;
    Ok(fragment(kind, session_id, frame_id, &wire, DEFAULT_MAX_DGRAM_PAYLOAD))
}

/// A whole picture up to this size goes out twice. It is in many datagrams, nobody sends a lost one again, and without it a viewer
/// waits for the next whole picture. (Bigger ones would push each other out of the 1 MB that wait to be sent.)
const TWICE: usize = 256 * 1024;

/// A reusable sender that seals+fragments each frame and pushes datagrams to a
/// sink, advancing its own seq/frame_id counters.
pub struct VideoSender {
    /// `Video` (a shared screen) or `Camera`.
    kind: TrackKind,
    stream_key: [u8; 32],
    session_id: SessionId,
    speaker_pk: [u8; 32],
    seq: u64,
    frame_id: u32,
    behind: bool,
}

/// Behind, until no more than this waits: then the next whole picture goes out at once.
const CLEAR: usize = 32 * 1024;

impl VideoSender {
    pub fn new(kind: TrackKind, stream_key: [u8; 32], session_id: SessionId, speaker_pk: [u8; 32]) -> Self {
        Self { kind, stream_key, session_id, speaker_pk, seq: 0, frame_id: 0, behind: false }
    }

    /// Seal+fragment `frame` and push each datagram via `sink`. When too much is `waiting` already, pictures are left out until the
    /// line is clear, so that voices do not wait behind them. `true`: go on with a whole picture, the ones between were left out.
    pub fn send(&mut self, frame: &EncodedFrame, waiting: usize, mut sink: impl FnMut(Bytes)) -> bool {
        if waiting > farder_tls::PICTURES_WAIT { self.behind = true; }
        if self.behind {
            if waiting > CLEAR { return false; }
            if !frame.is_keyframe { return true; }
        }
        // On a line that is too slow, the second copy only makes the next one late.
        let twice = !std::mem::take(&mut self.behind) && frame.is_keyframe && frame.data.len() <= TWICE;
        match build_video_datagrams(self.kind, &self.stream_key, &self.session_id, &self.speaker_pk, self.seq, self.frame_id, frame) {
            Ok(dgrams) => {
                let all: Vec<Bytes> = dgrams.into_iter().map(Bytes::from).collect();
                all.iter().for_each(|d| sink(d.clone()));
                if twice { all.into_iter().for_each(sink); }
            }
            Err(e) => eprintln!("[voice::send_video] dropped a frame: {e}"),
        }
        self.seq = self.seq.wrapping_add(1);
        self.frame_id = self.frame_id.wrapping_add(1);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farder_crypto::media::open_video_wire_frame;
    use farder_protocol::media_datagram::{OuterHeader, Reassembler};

    fn enc_frame(key: bool, body: &[u8]) -> EncodedFrame {
        EncodedFrame { data: body.to_vec(), is_keyframe: key, timestamp_ms: 0 }
    }

    #[test]
    fn small_frame_seals_fragments_and_roundtrips_with_keyframe_flag() {
        let key = [0x22u8; 32];
        let session: SessionId = [0x33u8; 16];
        let speaker = [0x44u8; 32];
        let frame = enc_frame(true, &[0, 0, 0, 1, 0x67, 9, 8, 7]);
        let dgrams = build_video_datagrams(TrackKind::Camera, &key, &session, &speaker, 3, 3, &frame).unwrap();
        assert_eq!(dgrams.len(), 1, "small frame is one datagram");

        let mut reasm = Reassembler::new();
        let (header, payload) = OuterHeader::parse(&dgrams[0]).unwrap();
        assert_eq!(header.track_kind, TrackKind::Camera);
        let sealed = reasm.accept(&header, payload).unwrap();
        let (seq, got_speaker, plaintext) = open_video_wire_frame(&key, &sealed).unwrap();
        assert_eq!(seq, 3);
        assert_eq!(got_speaker, speaker);
        assert_eq!(plaintext[0], 1, "keyframe byte == 1");
        assert_eq!(&plaintext[1..], &frame.data[..]);
    }

    #[test]
    fn a_line_that_is_behind_gets_no_pictures_until_it_is_clear_and_then_a_whole_one() {
        let mut s = VideoSender::new(TrackKind::Video, [1; 32], [2; 16], [3; 32]);
        let mut go = |key: bool, waiting: usize| { let mut n = 0; let ask = s.send(&enc_frame(key, &[7; 3000]), waiting, |_| n += 1); (n, ask) };
        assert_eq!(go(true, 0), (6, false), "whole pictures go out twice");
        assert_eq!(go(false, farder_tls::PICTURES_WAIT), (3, false), "a whole picture waiting is no reason yet");
        assert_eq!(go(false, farder_tls::PICTURES_WAIT + 1), (0, false));
        assert_eq!(go(true, 100_000), (0, false), "not clear yet, not even for a whole one");
        assert_eq!(go(false, 1000), (0, true), "clear: but this one builds on pictures that nobody got");
        assert_eq!(go(true, 1000), (3, false), "once");
        assert_eq!(go(false, 0), (3, false));
        assert_eq!(go(true, 0), (6, false));
    }

    #[test]
    fn large_frame_fragments_and_reassembles() {
        let key = [1u8; 32];
        let session: SessionId = [2u8; 16];
        let speaker = [3u8; 32];
        let big: Vec<u8> = (0..6000u32).map(|i| (i % 251) as u8).collect();
        let frame = enc_frame(false, &big);
        let dgrams = build_video_datagrams(TrackKind::Video, &key, &session, &speaker, 0, 0, &frame).unwrap();
        assert!(dgrams.len() > 1, "a 6KB frame must span multiple datagrams");

        let mut reasm = Reassembler::new();
        let mut sealed = None;
        for d in dgrams.iter().rev() {
            let (h, p) = OuterHeader::parse(d).unwrap();
            if let Some(s) = reasm.accept(&h, p) {
                sealed = Some(s);
            }
        }
        let (_, _, plaintext) = open_video_wire_frame(&key, &sealed.unwrap()).unwrap();
        assert_eq!(plaintext[0], 0, "keyframe byte == 0");
        assert_eq!(&plaintext[1..], &big[..]);
    }

    #[test]
    fn sender_advances_seq_and_pushes() {
        let mut s = VideoSender::new(TrackKind::Video, [7u8; 32], [8u8; 16], [9u8; 32]);
        let collected = std::cell::RefCell::new(Vec::new());
        s.send(&enc_frame(true, b"a"), 0, |b| collected.borrow_mut().push(b));
        s.send(&enc_frame(false, b"b"), 0, |b| collected.borrow_mut().push(b));
        let c = collected.borrow();
        assert_eq!(c.len(), 3, "the whole picture twice, the other once");
        assert!(c[0] == c[1] && c[1] != c[2]);
    }
}

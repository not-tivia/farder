//! Video receive task (one per remote peer's video session): inbound datagram
//! -> reassemble -> open with the peer's video stream key -> split the keyframe
//! byte -> hand the encoded H.264 to a sink (the controller forwards it to the
//! webview, which decodes via WebCodecs). No jitter buffer / no decode here —
//! video timing is handled by the WebCodecs decoder on the frontend.

use crate::voice::SessionId;
use bytes::Bytes;
use farder_crypto::media::open_video_wire_frame;
use farder_protocol::media_datagram::{OuterHeader, Reassembler};
use tokio::sync::mpsc;

/// One decoded-from-the-wire (still H.264-encoded) video frame for the frontend.
pub struct VideoOut {
    pub data: Vec<u8>,     // H.264 Annex-B
    pub is_keyframe: bool,
    pub seq: u64,
}

pub struct RecvVideoConfig {
    pub session_id: SessionId,
    pub stream_key: [u8; 32],
    pub datagram_rx: mpsc::UnboundedReceiver<Bytes>,
}

/// Run the video recv task. Calls `sink` for each fully-received, decrypted
/// frame. Returns when the datagram channel closes.
pub async fn run(mut cfg: RecvVideoConfig, mut sink: impl FnMut(VideoOut)) {
    let _session_id = cfg.session_id; // retained for controller bookkeeping symmetry
    let mut reassembler = Reassembler::new();
    let mut last_whole = None;
    while let Some(bytes) = cfg.datagram_rx.recv().await {
        let (header, payload) = match OuterHeader::parse(&bytes) {
            Ok(t) => t,
            Err(_) => continue,
        };
        let sealed = match reassembler.accept(&header, payload) {
            Some(s) => s,
            None => continue,
        };
        let (seq, _speaker_pk, plaintext) = match open_video_wire_frame(&cfg.stream_key, &sealed) {
            Ok(t) => t,
            Err(_) => continue, // wrong key / not yet keyed / corrupt -> drop
        };
        // Older versions also sent the pictures their encoder had skipped: empty ones, which stop a decoder.
        if plaintext.len() < 2 {
            continue;
        }
        let is_keyframe = plaintext[0] == 1;
        // Whole pictures come twice (send_video.rs).
        if is_keyframe && last_whole.replace(seq) == Some(seq) { continue; }
        sink(VideoOut { data: plaintext[1..].to_vec(), is_keyframe, seq });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video_encoder::EncodedFrame;
    use crate::voice::send_video::build_video_datagrams;
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn receives_and_emits_a_keyframe() {
        let key = [0x55u8; 32];
        let session: SessionId = [0x66u8; 16];
        let speaker = [0x77u8; 32];
        let frame = EncodedFrame { data: vec![0, 0, 0, 1, 0x65, 1, 2], is_keyframe: true, timestamp_ms: 0 };
        let dgrams = build_video_datagrams(farder_protocol::server::TrackKind::Video, &key, &session, &speaker, 0, 0, &frame).unwrap();

        let (tx, rx) = mpsc::unbounded_channel();
        for d in dgrams { tx.send(Bytes::from(d)).unwrap(); }
        drop(tx);

        let out = Arc::new(Mutex::new(Vec::<VideoOut>::new()));
        let out2 = out.clone();
        run(RecvVideoConfig { session_id: session, stream_key: key, datagram_rx: rx }, move |v| {
            out2.lock().unwrap().push(v);
        }).await;

        let frames = out.lock().unwrap();
        assert_eq!(frames.len(), 1);
        assert!(frames[0].is_keyframe);
        assert_eq!(frames[0].data, frame.data);
    }

    /// One piece in ten is lost, another one in each copy: the whole picture arrives, and only once.
    #[tokio::test]
    async fn a_whole_picture_survives_lost_pieces_and_is_shown_once() {
        let (key, session) = ([5u8; 32], [6u8; 16]);
        for lossy in [true, false] {
            let mut sent = Vec::new();
            let mut s = crate::voice::send_video::VideoSender::new(farder_protocol::server::TrackKind::Video, key, session, [7; 32]);
            let whole = EncodedFrame { data: vec![3; 40_000], is_keyframe: true, timestamp_ms: 0 };
            s.send(&whole, 0, |b| sent.push(b));
            let half = sent.len() / 2;
            assert!(half > 20 && sent[0] == sent[half]);
            s.send(&EncodedFrame { data: vec![4; 10], is_keyframe: false, timestamp_ms: 1 }, 0, |b| sent.push(b));
            let (tx, rx) = mpsc::unbounded_channel();
            for (i, d) in sent.into_iter().enumerate() {
                let lost = lossy && i < half * 2 && (i % half) % 10 == if i < half { 3 } else { 7 };
                if !lost { tx.send(d).unwrap(); }
            }
            drop(tx);
            let mut got = Vec::new();
            run(RecvVideoConfig { session_id: session, stream_key: key, datagram_rx: rx }, |v| got.push((v.is_keyframe, v.data.len()))).await;
            assert_eq!(got, [(true, 40_000), (false, 10)], "lossy: {lossy}");
        }
    }

    #[tokio::test]
    async fn wrong_key_drops_frame() {
        let key = [1u8; 32];
        let session: SessionId = [2u8; 16];
        let frame = EncodedFrame { data: vec![9, 9, 9], is_keyframe: false, timestamp_ms: 0 };
        let dgrams = build_video_datagrams(farder_protocol::server::TrackKind::Video, &key, &session, &[3u8; 32], 0, 0, &frame).unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        for d in dgrams { tx.send(Bytes::from(d)).unwrap(); }
        drop(tx);

        let out = Arc::new(Mutex::new(Vec::<VideoOut>::new()));
        let out2 = out.clone();
        // Decrypt with the WRONG key.
        run(RecvVideoConfig { session_id: session, stream_key: [0xFFu8; 32], datagram_rx: rx }, move |v| {
            out2.lock().unwrap().push(v);
        }).await;
        assert!(out.lock().unwrap().is_empty(), "a frame under the wrong key must be dropped, not panic");
    }
}

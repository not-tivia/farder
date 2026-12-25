//! Fixed cross vectors (tests/voice_vectors.json): a later change to the wire format cannot slip through
//! by changing the sender and the receiver together, because these bytes are written down. The same file
//! is opened by the real WebAssembly in `scripts/web_voice_vectors.sh`.
//!
//! Throwaway keys only. To rewrite the file on purpose: `cargo test -p farder-web --test voice_vectors
//! -- --ignored --nocapture print_vectors` and paste the output (the wrapped key has a random nonce).

use farder_crypto::identity::Keypair;
use farder_crypto::media::{seal_audio_packet_to_wire, unwrap_stream_key, wrap_stream_key_for_peer};
use farder_protocol::media_datagram::{fragment, DEFAULT_MAX_DGRAM_PAYLOAD};
use farder_protocol::server::{ClientFrame, ServerEvent, ServerFrame, ServerRequest, TrackKind};
use farder_protocol::codec;
use farder_web::voice::ReceiverCore;

const FILE: &str = include_str!("voice_vectors.json");
const SENDER_SECRET: [u8; 32] = [0x11; 32];
const RECEIVER_SECRET: [u8; 32] = [0x22; 32];
const STREAM_KEY: [u8; 32] = [0x33; 32];
const SESSION: [u8; 16] = [0x44; 16];

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
}
fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}
fn public(secret: &[u8; 32]) -> [u8; 32] {
    *Keypair::from_signing_key_bytes(secret).public_key().as_bytes()
}

/// (name, seq, frame_id, opus)
fn cases() -> Vec<(&'static str, u64, u32, Vec<u8>)> {
    vec![("single", 7, 3, pattern(20)), ("split", 8, 4, pattern(1300))]
}

#[test]
#[ignore]
fn print_vectors() {
    let wrapped = wrap_stream_key_for_peer(&STREAM_KEY, &SENDER_SECRET, &public(&RECEIVER_SECRET)).unwrap();
    let mut frames = Vec::new();
    for (name, seq, frame_id, opus) in cases() {
        let wire = seal_audio_packet_to_wire(&STREAM_KEY, seq, &SESSION, &public(&SENDER_SECRET), &opus).unwrap();
        let dgrams: Vec<String> = fragment(TrackKind::Audio, &SESSION, frame_id, &wire, DEFAULT_MAX_DGRAM_PAYLOAD).iter().map(|d| hex(d)).collect();
        frames.push(serde_json::json!({ "name": name, "seq": seq.to_string(), "frame_id": frame_id, "opus": hex(&opus), "wire": hex(&wire), "datagrams": dgrams }));
    }
    let v = serde_json::json!({
        "note": "Throwaway keys. Hex everywhere. seq is a string (a u64).",
        "sender_secret": hex(&SENDER_SECRET), "sender_public": hex(&public(&SENDER_SECRET)),
        "receiver_secret": hex(&RECEIVER_SECRET), "receiver_public": hex(&public(&RECEIVER_SECRET)),
        "session_id": hex(&SESSION), "stream_key": hex(&STREAM_KEY), "wrapped_key": hex(&wrapped),
        "frames": frames,
    });
    println!("{}", serde_json::to_string_pretty(&v).unwrap());
}

fn vectors() -> serde_json::Value {
    serde_json::from_str(FILE).unwrap()
}
fn field(v: &serde_json::Value, k: &str) -> Vec<u8> {
    unhex(v[k].as_str().unwrap())
}

#[test]
fn the_written_down_bytes_are_what_the_app_crypto_makes() {
    let v = vectors();
    assert_eq!(field(&v, "sender_public"), public(&SENDER_SECRET));
    assert_eq!(field(&v, "receiver_public"), public(&RECEIVER_SECRET));
    assert_eq!(field(&v, "session_id"), SESSION);
    assert_eq!(field(&v, "stream_key"), STREAM_KEY);
    // The wrapped key opens for the receiver (the wrap itself has a random nonce, so it is only checked this way).
    let key = unwrap_stream_key(&field(&v, "wrapped_key"), &RECEIVER_SECRET, &public(&SENDER_SECRET)).unwrap();
    assert_eq!(key, STREAM_KEY);
    let frames = v["frames"].as_array().unwrap();
    assert_eq!(frames.len(), cases().len());
    for (f, (name, seq, frame_id, opus)) in frames.iter().zip(cases()) {
        assert_eq!(f["name"], name);
        assert_eq!(field(f, "opus"), opus);
        let wire = seal_audio_packet_to_wire(&STREAM_KEY, seq, &SESSION, &public(&SENDER_SECRET), &opus).unwrap();
        assert_eq!(field(f, "wire"), wire, "{name}: sealed bytes changed");
        let d: Vec<Vec<u8>> = f["datagrams"].as_array().unwrap().iter().map(|x| unhex(x.as_str().unwrap())).collect();
        assert_eq!(d, fragment(TrackKind::Audio, &SESSION, frame_id, &wire, DEFAULT_MAX_DGRAM_PAYLOAD), "{name}: datagrams changed");
    }
    assert!(frames[1]["datagrams"].as_array().unwrap().len() > 1, "one vector must be split");
}

#[test]
fn the_web_receiver_opens_the_written_down_datagrams() {
    let v = vectors();
    let mut rx = ReceiverCore::new(&RECEIVER_SECRET, &field(&v, "session_id"), &field(&v, "sender_public"), &field(&v, "wrapped_key")).unwrap();
    for f in v["frames"].as_array().unwrap() {
        let mut got = None;
        for d in f["datagrams"].as_array().unwrap().iter().rev() {
            if let Some(r) = rx.open(&unhex(d.as_str().unwrap())).unwrap() {
                got = Some(r);
            }
        }
        let (seq, opus) = got.expect("frame completed");
        assert_eq!((seq.to_string(), opus), (f["seq"].as_str().unwrap().to_string(), field(f, "opus")));
    }
}

#[test]
fn a_wrapped_key_survives_the_json_trip_both_ways() {
    let v = vectors();
    let wrapped = field(&v, "wrapped_key");
    let sender = Keypair::from_signing_key_bytes(&SENDER_SECRET).public_key();
    let receiver = Keypair::from_signing_key_bytes(&RECEIVER_SECRET).public_key();
    // Out: what the page sends as JSON (OfferStreamKey), decoded by the server.
    let json = serde_json::json!({ "OfferStreamKey": { "kind": "Audio", "wrapped_keys": [[receiver, wrapped]] } }).to_string();
    let bytes = farder_web::encode_request_impl(5, &json).unwrap();
    let ClientFrame::Request { id: 5, body: ServerRequest::OfferStreamKey { kind: TrackKind::Audio, wrapped_keys } } = codec::decode(&bytes).unwrap() else { panic!("not OfferStreamKey") };
    assert_eq!(wrapped_keys, vec![(receiver.clone(), wrapped.clone())]);
    // In: what the server sends (StreamKeyOffer), shown to the page as JSON.
    let frame = ServerFrame::Event(ServerEvent::StreamKeyOffer { channel_id: 1, sender: sender.clone(), session_id: SESSION, kind: TrackKind::Audio, wrapped_key: wrapped.clone() });
    let text = farder_web::decode_server_frame_impl(&codec::encode(&frame).unwrap()).unwrap();
    let back: serde_json::Value = serde_json::from_str(&text).unwrap();
    let offer = &back["Event"]["StreamKeyOffer"];
    let page_bytes = |x: &serde_json::Value| -> Vec<u8> { x.as_array().unwrap().iter().map(|n| n.as_u64().unwrap() as u8).collect() };
    assert_eq!(page_bytes(&offer["wrapped_key"]), wrapped);
    assert_eq!(page_bytes(&offer["session_id"]), SESSION);
    // The page hands those same bytes to VoiceReceiver, which opens the key.
    let sender_bytes = page_bytes(&offer["sender"]["bytes"]);
    assert_eq!(sender_bytes, sender.as_bytes());
    ReceiverCore::new(&RECEIVER_SECRET, &page_bytes(&offer["session_id"]), &sender_bytes, &page_bytes(&offer["wrapped_key"])).unwrap();
}

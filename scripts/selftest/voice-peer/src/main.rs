//! The OTHER side of a browser call, made of the app's own pieces: `SenderCore`/`ReceiverCore` (the same
//! `farder_crypto::media` code as `client/src-tauri/src/voice/{send,recv}.rs`) and `audiopus` with the app's Opus settings
//! (`client/src-tauri/src/opus_codec.rs`: 48 kHz, mono, Voip, 24 kbit/s, DTX and in-band FEC on, 20 ms frames).
//! It joins a SESSION as a guest through the gateway (as the page does), speaks a tone, listens, and prints what it HEARD:
//!
//!   voice-peer <ws url> <session code> <tone to send Hz> <tone expected Hz> <seconds>
//!   -> PEER_HEARD amp=<amplitude of the expected tone in what it decoded> ctl=<the same at 3100 Hz, where nobody plays> from=<peers heard> frames=<n> sent=<n>
//!
//! A crate of its own (scripts/selftest/voice-peer), not in the workspace, so `cargo test --workspace` needs no libopus build. Used by scripts/selftest/guest-voice.mjs (a real browser in the same call). Not part of the app.
use audiopus::{coder::{Decoder, Encoder}, packet::Packet, Application, Bitrate, Channels, MutSignals, SampleRate};
use farder_crypto::{identity::Keypair, login::LoginTo};
use farder_protocol::{codec, server::*};
use farder_web::voice::{ReceiverCore, SenderCore};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as Ws};

const FRAME: usize = 960;
fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() }

/// 32 bytes written as 64 hex characters.
fn id(s: &str) -> Option<[u8; 32]> {
    let b: Vec<u8> = (0..s.len()).step_by(2).map(|i| s.get(i..i + 2).and_then(|x| u8::from_str_radix(x, 16).ok())).collect::<Option<_>>()?;
    b.try_into().ok()
}

/// Amplitude of `freq` in `x` (Hann window), like the page test measures what a page plays.
fn amp(x: &[f32], freq: f32) -> f32 {
    let (mut re, mut im, mut norm) = (0f32, 0f32, 0f32);
    let w = 2.0 * std::f32::consts::PI * freq / 48000.0;
    for (i, v) in x.iter().enumerate() {
        let h = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (x.len() - 1) as f32).cos();
        norm += h; re += h * v * (w * i as f32).cos(); im -= h * v * (w * i as f32).sin();
    }
    2.0 * re.hypot(im) / norm
}

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (url, code) = (&a[1], &a[2]);
    let (send_hz, hear_hz, secs): (f32, f32, u64) = (a[3].parse().unwrap(), a[4].parse().unwrap(), a[5].parse().unwrap());
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert("Sec-WebSocket-Protocol", "farder-voice-1".parse().unwrap());
    let (mut ws, resp) = tokio_tungstenite::connect_async(req).await.unwrap();
    assert_eq!(resp.headers().get("sec-websocket-protocol").unwrap(), "farder-voice-1");

    // The server a login names: a relayed one by its id at the end of the address, a direct one by what the gateway says.
    let mut to = url.rsplit('/').next().and_then(id).map(LoginTo::Relayed);
    let kp = Keypair::generate();
    let (mut next_id, mut events, mut dgrams): (u32, Vec<ServerEvent>, Vec<Vec<u8>>) = (1, vec![], vec![]);
    // Every message is tagged: 0 = a frame, 1 = a datagram.
    macro_rules! send { ($f:expr) => { { let mut m = vec![0u8]; m.extend(codec::encode(&$f).unwrap()); ws.send(Ws::Binary(m)).await.unwrap(); } } }
    macro_rules! pump { ($wait:expr) => { match tokio::time::timeout($wait, ws.next()).await {
        Ok(Some(Ok(Ws::Binary(b)))) => Some(b),
        Ok(Some(Ok(Ws::Text(t)))) => { to = t.split('"').nth(3).and_then(id).map(LoginTo::Direct); None }
        Ok(Some(Ok(_))) => None, Ok(_) => panic!("the connection ended"), Err(_) => None } } }
    // The first frame is the Challenge.
    let first = loop { if let Some(b) = pump!(Duration::from_secs(10)) { break b; } };
    let ServerFrame::Challenge { nonce } = codec::decode(&first[1..]).unwrap() else { panic!("no challenge") };
    send!(ClientFrame::Authenticate { public_key: kp.public_key(), signed_challenge: to.expect("which server").sign(&kp, &nonce), invite_code: Some(code.clone()), setup_token: None });
    let mut responses: HashMap<u32, ServerResponse> = HashMap::new();
    // One request, answered; events and datagrams that arrive meanwhile are kept.
    macro_rules! ask_frame { ($frame:expr, $id:expr) => { { send!($frame); loop {
        if let Some(r) = responses.remove(&$id) { break r; }
        if let Some(b) = pump!(Duration::from_secs(10)) { match b[0] {
            1 => dgrams.push(b[1..].to_vec()),
            _ => match codec::decode::<ServerFrame>(&b[1..]) { Ok(ServerFrame::Response { request_id, body }) => { responses.insert(request_id, body); }
                Ok(ServerFrame::Event(e)) => events.push(e), _ => {} } } } } } } }
    macro_rules! ask { ($body:expr) => { { let id = next_id; next_id += 1; ask_frame!(ClientFrame::Request { id, body: $body }, id) } } }
    loop { if let Some(b) = pump!(Duration::from_secs(10)) { if matches!(codec::decode::<ServerFrame>(&b[1..]), Ok(ServerFrame::Authenticated { .. })) { break; } } }

    // Join the session the way the page does: device, invite from the history, join.
    let ServerResponse::ServerInfo { server_id: Some(sid), .. } = ask!(ServerRequest::GetServerInfo) else { panic!("info") };
    let (first_ev, bytes) = farder_web::begin_join(&kp, next_id, &sid, now()).unwrap();
    let id = next_id; next_id += 1;
    let r = { send_raw(&mut ws, bytes).await; loop { if let Some(r) = responses.remove(&id) { break r; } if let Some(b) = pump!(Duration::from_secs(10)) { if let Ok(ServerFrame::Response { request_id, body }) = codec::decode::<ServerFrame>(&b[1..]) { responses.insert(request_id, body); } } } };
    assert!(!matches!(r, ServerResponse::Error { .. }), "device: {r:?}");
    let ServerResponse::InviteResolved { invite_event: Some(ie) } = ask!(ServerRequest::ResolveInvite { code: code.clone() }) else { panic!("invite") };
    let id = next_id; next_id += 1;
    let bytes = farder_web::finish_join(&kp, id, &sid, &ie, &first_ev, now()).unwrap();
    let r = { send_raw(&mut ws, bytes).await; loop { if let Some(r) = responses.remove(&id) { break r; } if let Some(b) = pump!(Duration::from_secs(10)) { if let Ok(ServerFrame::Response { request_id, body }) = codec::decode::<ServerFrame>(&b[1..]) { responses.insert(request_id, body); } } } };
    assert!(!matches!(r, ServerResponse::Error { .. }), "join: {r:?}");
    ask!(ServerRequest::GetServerInfo);
    ask!(ServerRequest::NegotiateProtocol { client_version: 2 });
    let ServerResponse::Members { members } = ask!(ServerRequest::GetMembers) else { panic!("members") };
    let me = members.iter().find(|m| m.public_key == kp.public_key()).unwrap();
    let ServerResponse::Sessions { sessions } = ask!(ServerRequest::ListSessions) else { panic!("sessions") };
    let channel_id = sessions.iter().find(|s| Some(s.id) == me.session_id).unwrap().channel_id;

    // The call, in the app's order: media join, JoinStream, offer the key to each peer, then EnableTrack.
    ask!(ServerRequest::JoinChannelMedia { channel_id });
    let ServerResponse::StreamSessionStarted { session_id } = ask!(ServerRequest::JoinStream { channel_id }) else { panic!("stream") };
    let mut tx = SenderCore::new(kp.signing_key_bytes(), &session_id).unwrap();
    let ServerResponse::MediaStateResp { participants } = ask!(ServerRequest::GetMediaState { channel_id }) else { panic!("media") };
    let others: Vec<_> = participants.into_iter().filter(|p| p.public_key != kp.public_key()).collect();
    if !others.is_empty() {
        let wrapped = others.iter().map(|p| (p.public_key.clone(), tx.wrap_for(p.public_key.as_bytes()).unwrap())).collect();
        ask!(ServerRequest::OfferStreamKey { kind: TrackKind::Audio, wrapped_keys: wrapped });
    }
    ask!(ServerRequest::EnableTrack { kind: TrackKind::Audio });
    println!("PEER_IN_CALL");

    // The app's Opus settings (opus_codec.rs).
    let mut enc = Encoder::new(SampleRate::Hz48000, Channels::Mono, Application::Voip).unwrap();
    enc.set_bitrate(Bitrate::BitsPerSecond(24_000)).unwrap();
    enc.enable_dtx().unwrap();
    enc.set_inband_fec(true).unwrap();
    let mut decoders: HashMap<[u8; 16], (ReceiverCore, Decoder)> = HashMap::new();
    let mut heard: HashMap<[u8; 16], Vec<f32>> = HashMap::new();       // each speaker's own audio, kept apart
    let (mut frames_heard, mut sent, mut n) = (0usize, 0usize, 0usize);
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    let start = Instant::now();
    let mut out = vec![0u8; 4000];
    while start.elapsed() < Duration::from_secs(secs) {
        tokio::select! {
            _ = tick.tick() => {
                let pcm: Vec<f32> = (0..FRAME).map(|i| (2.0 * std::f32::consts::PI * send_hz * (n * FRAME + i) as f32 / 48000.0).sin() * 0.5).collect();
                n += 1;
                let len = enc.encode_float(&pcm, &mut out).unwrap();
                for d in tx.seal(&out[..len]).unwrap() { let mut m = vec![1u8]; m.extend(d); ws.send(Ws::Binary(m)).await.unwrap(); }
                sent += 1;
            }
            m = ws.next() => {
                let Some(Ok(Ws::Binary(b))) = m else { continue };
                if b[0] == 1 { dgrams.push(b[1..].to_vec()); }
                else if let Ok(ServerFrame::Event(e)) = codec::decode::<ServerFrame>(&b[1..]) { events.push(e); }
            }
        }
        for e in events.drain(..).collect::<Vec<_>>() {
            match e {
                ServerEvent::StreamKeyOffer { sender, session_id, wrapped_key, .. } => {
                    if let Ok(rx) = ReceiverCore::new(kp.signing_key_bytes(), &session_id, sender.as_bytes(), &wrapped_key) {
                        decoders.insert(session_id, (rx, Decoder::new(SampleRate::Hz48000, Channels::Mono).unwrap()));
                    }
                }
                ServerEvent::StreamJoined { public_key, .. } if public_key != kp.public_key() => {
                    // A newcomer needs our key (the app does the same on StreamJoined).
                    let w = tx.wrap_for(public_key.as_bytes()).unwrap();
                    let id = next_id; next_id += 1;
                    send!(ClientFrame::Request { id, body: ServerRequest::OfferStreamKey { kind: TrackKind::Audio, wrapped_keys: vec![(public_key, w)] } });
                    let id = next_id; next_id += 1;
                    send!(ClientFrame::Request { id, body: ServerRequest::EnableTrack { kind: TrackKind::Audio } });
                }
                _ => {}
            }
        }
        for d in dgrams.drain(..) {
            if d.len() < 18 { continue; }
            let mut sid16 = [0u8; 16]; sid16.copy_from_slice(&d[2..18]);
            let Some((rx, dec)) = decoders.get_mut(&sid16) else { continue };
            let Ok(Some((_seq, opus))) = rx.open(&d) else { continue };
            let mut pcm = vec![0f32; FRAME];
            let Ok(pkt) = Packet::try_from(&opus[..]) else { continue };
            let Ok(got) = dec.decode_float(Some(pkt), MutSignals::try_from(&mut pcm[..]).unwrap(), false) else { continue };
            frames_heard += 1;
            heard.entry(sid16).or_default().extend_from_slice(&pcm[..got]);
        }
    }
    // The loudest 2048-sample stretch at the expected frequency in the second half of what was heard.
    // `ctl`: the same stretch at a frequency nobody plays, so "the tone is there" means "far above what noise gives".
    let (mut best, mut ctl) = (0f32, 0f32);
    for pcm in heard.values() {
        let mut i = pcm.len() / 2;
        while i + 2048 <= pcm.len() {
            let a = amp(&pcm[i..i + 2048], hear_hz);
            if a > best { best = a; ctl = amp(&pcm[i..i + 2048], 3100.0); }
            i += 960;
        }
    }
    println!("PEER_HEARD amp={best:.3} ctl={ctl:.4} frames={frames_heard} sent={sent} speakers={}", decoders.len());
}

async fn send_raw<S>(ws: &mut S, bytes: Vec<u8>) where S: SinkExt<Ws> + Unpin, <S as futures_util::Sink<Ws>>::Error: std::fmt::Debug {
    let mut m = vec![0u8]; m.extend(bytes);
    ws.send(Ws::Binary(m)).await.unwrap();
}

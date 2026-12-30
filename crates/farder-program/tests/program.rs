//! The real program against the real server: a script writes lines to it and reads lines from it, while a member (with the same media
//! code as the app) is in the call and opens what comes. Build the server first: `cargo build -p farder-server` (or set FARDER_SERVER).
use farder_crypto::event_log::{invite_code_hash, ChannelClass, DeviceCert, Event, EventPayload, E2EE_CHANNEL_ID_FLOOR};
use farder_crypto::identity::Keypair;
use farder_program::Link;
use farder_protocol::server::*;
use farder_replica::Session;
use farder_crypto::media::{open_audio_wire_frame, unwrap_stream_key};
use farder_protocol::media_datagram::{OuterHeader, Reassembler};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Kill(Child);
impl Drop for Kill { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }

struct Bot { child: Kill, lines: std::sync::mpsc::Receiver<Value> }
impl Bot {
    fn start(dir: &std::path::Path, more: &[&str]) -> Bot {
        let mut c = Command::new(env!("CARGO_BIN_EXE_farder-program")).arg("--dir").arg(dir).args(["--name", "Radio"]).args(more)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let out = BufReader::new(c.stdout.take().unwrap());
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || for l in out.lines().map_while(Result::ok) { let _ = tx.send(serde_json::from_str(&l).unwrap()); });
        Bot { child: Kill(c), lines }
    }
    fn tell(&mut self, v: Value) { writeln!(self.child.0.stdin.as_mut().unwrap(), "{v}").unwrap(); }
    fn until(&self, event: &str) -> Value {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let v = self.lines.recv_timeout(end.saturating_duration_since(Instant::now())).unwrap_or_else(|_| panic!("no \"{event}\" came"));
            if v["event"] == event { return v; }
        }
    }
    fn ask(&mut self, mut v: Value) -> Value { v["id"] = json!("x1"); self.tell(v); let a = self.until("answer"); assert_eq!(a["id"], "x1"); a }
}

/// `farder_server::permissions::STREAM`.
const STREAM: u64 = 1 << 6;

fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() }

#[tokio::test(flavor = "multi_thread")]
async fn a_program_joins_reads_writes_and_plays_sound_that_a_member_hears() {
    // A real server.
    let bin = std::env::var("FARDER_SERVER").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/debug/farder-server").into());
    let port = { let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap(); s.local_addr().unwrap().port() };
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("server.log");
    let out = std::fs::File::create(&log).unwrap();
    let _server = Kill(Command::new(&bin).args(["--bind", &format!("127.0.0.1:{port}"), "--name", "Program Test", "--db"]).arg(dir.path().join("s.db"))
        .arg("--storage-dir").arg(dir.path().join("files")).arg("--data-dir").arg(dir.path().join("sd")).stdout(out.try_clone().unwrap()).stderr(out).spawn().expect("build the server first"));
    let mut token = None;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let t: String = std::fs::read_to_string(&log).unwrap_or_default().chars().filter(|c| !c.is_control() || *c == '\n').collect();
        if t.contains("Server listening") { token = t.split("token instead: ").nth(1).map(|x| x.split_whitespace().next().unwrap().trim_matches(|c: char| !c.is_ascii_hexdigit()).to_string()); break; }
    }
    // Its owner, with a voice channel and an invite.
    let (owner, dev) = (Keypair::generate(), Keypair::generate());
    let addr = format!("127.0.0.1:{port}");
    let mut s = Session::connect(addr.parse().unwrap(), None, &owner, None, Some(token.expect("the server did not start"))).await.unwrap();
    let ServerResponse::ServerInfo { server_id: Some(sid), channels, .. } = s.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let da = Event::next(&dev, owner.public_key(), sid.clone(), None, 0, now(), EventPayload::DeviceAuthorized { cert: DeviceCert::create(&owner, &dev.public_key(), now()) });
    assert!(!matches!(s.ask(ServerRequest::SubmitEvent { event: da.clone() }).await.unwrap(), ServerResponse::Error { .. }));
    let ServerResponse::InviteCreated { code } = s.ask(ServerRequest::CreateInvite { max_uses: Some(1), expires_in_secs: None, target_channel: None }).await.unwrap() else { panic!() };
    let inv = Event::next(&dev, owner.public_key(), sid.clone(), Some(&da), da.core.lamport, now(), EventPayload::InviteCreated { code_hash: invite_code_hash(&code), max_uses: 1, expires_at: now() + 3600, requires_approval: false });
    assert!(!matches!(s.ask(ServerRequest::SubmitEvent { event: inv.clone() }).await.unwrap(), ServerResponse::Error { .. }));
    s.ask(ServerRequest::NegotiateProtocol { client_version: SERVER_PROTOCOL_VERSION }).await.unwrap();
    s.ask(ServerRequest::CreateChannel { name: "Lounge".into(), channel_type: ChannelType::Voice, category_id: None, position: None }).await.unwrap();
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;
    s.ask(ServerRequest::Subscribe { channel_ids: vec![general] }).await.unwrap();
    let ServerResponse::ServerInfo { channels, .. } = s.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let lounge = channels.iter().find(|c| c.name == "Lounge").unwrap().id;

    // The program comes with the invite, is named and marked.
    let home = dir.path().join("radio");
    let mut bot = Bot::start(&home, &["--invite", &format!("farder://{addr}/{code}")]);
    let ready = bot.until("ready");
    assert_eq!((ready["server"].as_str(), ready["channels"].as_array().map(|c| c.len())), (Some("Program Test"), Some(2)), "{ready}");
    let ServerResponse::Members { members } = s.ask(ServerRequest::GetMembers).await.unwrap() else { panic!() };
    let seen = members.iter().find(|m| m.display_name == "Radio").expect("its name");
    assert!(seen.program && !seen.is_bot && Some(seen.public_key.to_string().as_str()) == ready["me"].as_str());
    let bot_key = seen.public_key.clone();

    // It hears what is written, and answers; its own words do not come back to it.
    let (me, dgrams) = { let (conn, send, recv) = s.into_parts(); (conn, (send, recv)) };
    let (link, mut events) = Link::from_parts(me.clone(), dgrams.0, dgrams.1);
    link.ask(ServerRequest::SendMessage { channel_id: general, content: "!play".into(), reply_to: None, attachment_ids: vec![] }).await.unwrap();
    let m = bot.until("message");
    assert_eq!((m["text"].as_str(), m["channel"].as_u64(), m["from"]["program"].as_bool()), (Some("!play"), Some(general), Some(false)), "{m}");
    assert_eq!(bot.ask(json!({ "do": "say", "channel": "general", "text": "here it comes", "reply_to": m["message"] }))["ok"], true);
    let got = tokio::time::timeout(Duration::from_secs(10), async { loop { if let Some(ServerEvent::NewMessage { message }) = events.recv().await { if message.author == bot_key { break message; } } } }).await.unwrap();
    assert_eq!((got.content.as_str(), got.reply_to), ("here it comes", m["message"].as_u64()));

    // What was said can be changed, marked, taken back and read again, and a file goes along.
    let its = got.id;
    assert_eq!(bot.ask(json!({ "do": "edit", "message": its, "text": "here it is" }))["ok"], true);
    assert_eq!(bot.until("edited")["text"], "here it is");
    link.ask(ServerRequest::AddReaction { message_id: its, emoji: "\u{1F44D}".into(), file_id: None }).await.unwrap();
    let r = bot.until("reacted");
    assert_eq!((r["message"].as_u64(), r["emoji"].as_str(), r["who"]["key"].as_str()), (Some(its), Some("\u{1F44D}"), Some(owner.public_key().to_string().as_str())), "{r}");
    assert_eq!(bot.ask(json!({ "do": "react", "message": m["message"], "emoji": "\u{2705}" }))["ok"], true);
    let note = dir.path().join("note.txt");
    std::fs::write(&note, "milk and sugar\n").unwrap();
    let a = bot.ask(json!({ "do": "say", "channel": general, "file": note, "text": "the list" }));
    assert_eq!(a["ok"], true, "{a}");
    let ServerResponse::History { messages } = link.ask(ServerRequest::FetchHistory { channel_id: general, before_id: None, limit: 50 }).await.unwrap() else { panic!() };
    let find = |id: &Value| messages.iter().find(|x| Some(x.id) == id.as_u64()).unwrap();
    assert_eq!((find(&a["message"]).attachments[0].name.as_str(), find(&a["message"]).attachments[0].size), ("note.txt", 15));
    assert_eq!(find(&m["message"]).reactions[0].emoji, "\u{2705}");
    assert_eq!(find(&json!(its)).content, "here it is");
    let old = bot.ask(json!({ "do": "read", "channel": "general", "count": 2 }));
    let old: Vec<_> = old["messages"].as_array().unwrap().iter().map(|x| (x["text"].as_str().unwrap(), x["files"][0].as_str())).collect();
    assert!(old.len() == 2 && old.contains(&("the list", Some("note.txt"))) && old.contains(&("here it is", None)), "{old:?}");
    assert_eq!(bot.ask(json!({ "do": "delete", "message": a["message"] }))["ok"], true);
    assert_eq!(bot.until("deleted")["message"], a["message"]);

    // Buttons: a member presses one, the program hears who it was and changes the message.
    let b = bot.ask(json!({ "do": "buttons", "channel": "general", "text": "Tea or **coffee**?", "buttons": ["Tea", { "label": "Something else", "colour": "#336699", "ask": "What then?" }] }));
    assert_eq!(b["ok"], true, "{b}");
    let card = b["card"].as_i64().unwrap();
    let ServerResponse::Card { card: seen, .. } = link.ask(ServerRequest::GetCard { card_id: card }).await.unwrap() else { panic!() };
    assert_eq!((seen.text.as_str(), seen.buttons.len(), seen.buttons[1].ask[0].as_str()), ("Tea or **coffee**?", 2, "What then?"));
    link.ask(ServerRequest::PressCard { card_id: card, button: 2, answers: vec!["cocoa".into()] }).await.unwrap();
    let p = bot.until("pressed");
    assert_eq!((p["button"].as_u64(), p["label"].as_str(), p["answer"].as_str(), p["who"]["key"].as_str(), p["message"].as_u64()), (Some(2), Some("Something else"), Some("cocoa"), Some(owner.public_key().to_string().as_str()), b["message"].as_u64()), "{p}");
    assert_eq!(bot.ask(json!({ "do": "buttons", "channel": "general", "card": card, "text": "Cocoa it is.", "buttons": [] }))["ok"], true);
    let ServerResponse::Card { card: seen, .. } = link.ask(ServerRequest::GetCard { card_id: card }).await.unwrap() else { panic!() };
    assert_eq!((seen.text.as_str(), seen.buttons.len()), ("Cocoa it is.", 0));

    // Somebody comes. It has no powers of its own; with a role that has them it gives a role and a time-out, by key and not by name.
    let ServerResponse::InviteCreated { code: second } = link.ask(ServerRequest::CreateInvite { max_uses: Some(1), expires_in_secs: None, target_channel: None }).await.unwrap() else { panic!() };
    let inv = Event::next(&dev, owner.public_key(), sid.clone(), Some(&inv), inv.core.lamport, now(), EventPayload::InviteCreated { code_hash: invite_code_hash(&second), max_uses: 1, expires_at: now() + 3600, requires_approval: false });
    assert!(!matches!(link.ask(ServerRequest::SubmitEvent { event: inv.clone() }).await.unwrap(), ServerResponse::Error { .. }));
    let guest = Keypair::generate();
    let mut g = Session::connect(addr.parse().unwrap(), None, &guest, Some(second.clone()), None).await.unwrap();
    g.join_history(&guest, &second).await.unwrap();
    let who = guest.public_key().to_string();
    // The name comes later, and it is waited for. Going and coming back is not joining.
    g.set_name(&guest, "Mia").await.unwrap();
    let j = bot.until("joined");
    assert_eq!((j["who"]["key"].as_str(), j["who"]["name"].as_str()), (Some(who.as_str()), Some("Mia")), "{j}");
    drop(g);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut g = Session::connect(addr.parse().unwrap(), None, &guest, None, None).await.unwrap();
    bot.tell(json!({ "do": "people", "id": "x1" }));
    let mut between = vec![];
    loop { let v = bot.lines.recv_timeout(Duration::from_secs(20)).unwrap(); if v["event"] == "answer" { break; } between.push(v); }
    assert!(!between.iter().any(|v| v["event"] == "joined" || v["event"] == "left"), "{between:?}");
    for (name, permissions) in [("Doorman", 1u64 << 8 | 1 << 14), ("Friend", 0)] { link.ask(ServerRequest::CreateRole { name: name.into(), permissions, color: None, position: Some(if permissions > 0 { 9 } else { 1 }), hoist: None }).await.unwrap(); }
    let ServerResponse::ServerInfo { roles, .. } = link.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let doorman = roles.iter().find(|r| r.name == "Doorman").unwrap().id;
    bot.ask(json!({ "do": "people" }));
    let no = bot.ask(json!({ "do": "give_role", "who": who, "role": "friend" }));
    assert!(no["ok"] == false && no["why"].as_str().unwrap().contains("MANAGE_ROLES"), "{no}");
    assert_eq!(bot.ask(json!({ "do": "delete", "message": m["message"] }))["ok"], false, "somebody else's message");
    link.ask(ServerRequest::AssignRole { member_key: bot_key.clone(), role_id: doorman }).await.unwrap();
    let yes = bot.ask(json!({ "do": "give_role", "who": who, "role": "friend" }));
    assert_eq!(yes["ok"], true, "{yes}");
    let all = bot.ask(json!({ "do": "people" }));
    let them = all["people"].as_array().unwrap().iter().find(|p| p["key"] == who).unwrap();
    assert!(them["roles"].as_array().unwrap().contains(&json!("Friend")) && them["online"] == true, "{them}");
    assert!(all["roles"].as_array().unwrap().iter().any(|r| r["name"] == "Friend" && r["id"].is_u64()), "{all}");
    assert_eq!(bot.ask(json!({ "do": "timeout", "who": who, "minutes": 5, "why": "a rest" }))["ok"], true);
    assert!(matches!(g.ask(ServerRequest::SendMessage { channel_id: general, content: "x".into(), reply_to: None, attachment_ids: vec![] }).await.unwrap(), ServerResponse::Error { .. }));
    assert_eq!(bot.ask(json!({ "do": "timeout", "who": who, "minutes": 0 }))["ok"], true);
    assert!(matches!(g.ask(ServerRequest::SendMessage { channel_id: general, content: "hello".into(), reply_to: None, attachment_ids: vec![] }).await.unwrap(), ServerResponse::MessageSent { .. }));
    assert!(bot.ask(json!({ "do": "timeout", "who": "Radio", "minutes": 5 }))["why"].as_str().unwrap().contains("nobody here has that key"));
    link.ask(ServerRequest::RemoveRole { member_key: bot_key.clone(), role_id: doorman }).await.unwrap();
    link.ask(ServerRequest::KickMember { member_key: guest.public_key() }).await.unwrap();
    assert_eq!(bot.until("left")["who"]["name"], "Mia");

    // An encrypted channel: it is not told of it, nothing written there comes, and it cannot write there.
    let vault = E2EE_CHANNEL_ID_FLOOR + 7;
    let mut last = inv;
    for payload in [
        EventPayload::ChannelCreated { channel_id: vault, name: "vault".into(), kind: "text".into(), class: ChannelClass::E2ee, parent: None },
        EventPayload::MlsCommit { channel_id: vault, generation: 0, epoch: 0, mls_message: vec![0xC0], adds: vec![], removes: vec![], prev_epoch_authenticator: [0; 32], post_epoch_authenticator: [11; 32], post_tree_hash: [21; 32], authz_head: "a".repeat(64), store_instance_hash: [3; 32] },
        EventPayload::MessagePostedE2ee { channel_id: vault, generation: 0, epoch: 1, ciphertext: b"SECRETNEEDLE".to_vec(), reply_to: None, attachments: vec![], authz_head: "a".repeat(64) },
    ] {
        last = Event::next(&dev, owner.public_key(), sid.clone(), Some(&last), last.core.lamport, now(), payload);
        link.ask(ServerRequest::SubmitEvent { event: last.clone() }).await.unwrap();
    }
    let ServerResponse::HistoryV2 { messages } = link.ask(ServerRequest::FetchHistoryV2 { channel_id: vault, before_id: None, limit: 10 }).await.unwrap() else { panic!() };
    assert_eq!(messages.len(), 1, "the message is on the server");
    link.ask(ServerRequest::SendMessage { channel_id: general, content: "a plain one".into(), reply_to: None, attachment_ids: vec![] }).await.unwrap();
    loop {
        let v = bot.lines.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(!v.to_string().contains("vault") && !v.to_string().contains("SECRETNEEDLE") && v["channel"].as_u64() != Some(vault), "{v}");
        if v["text"] == "a plain one" { break; }
    }
    assert_eq!(bot.ask(json!({ "do": "channels" }))["channels"].as_array().unwrap().len(), 2);
    assert_eq!(bot.ask(json!({ "do": "say", "channel": vault, "text": "x" }))["ok"], false);

    // Mistakes are told in words and end nothing.
    for (wrong, why) in [(json!({ "do": "dance" }), "can be say"), (json!({ "do": "say", "channel": "nowhere", "text": "x" }), "no text channel"), (json!({ "do": "play", "file": "x.wav" }), "join a voice channel first")] {
        let a = bot.ask(wrong);
        assert!(a["ok"] == false && a["why"].as_str().unwrap().contains(why), "{a}");
    }
    writeln!(bot.child.0.stdin.as_mut().unwrap(), "not json").unwrap();
    assert_eq!(bot.until("answer")["ok"], false);

    // A tone of one second, 44.1 kHz, stereo.
    let file = dir.path().join("tone.wav");
    let data: Vec<u8> = (0..44_100).flat_map(|i| { let v = ((i as f32 * 440.0 * std::f32::consts::TAU / 44_100.0).sin() * 9000.0) as i16; [v.to_le_bytes(), v.to_le_bytes()].concat() }).collect();
    let mut w = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    for n in [16u32.to_le_bytes().to_vec(), 1u16.to_le_bytes().to_vec(), 2u16.to_le_bytes().to_vec(), 44_100u32.to_le_bytes().to_vec(), 176_400u32.to_le_bytes().to_vec(), 4u16.to_le_bytes().to_vec(), 16u16.to_le_bytes().to_vec()] { w.extend(n); }
    w.extend(b"data"); w.extend((data.len() as u32).to_le_bytes()); w.extend(data);
    std::fs::write(&file, w).unwrap();

    // The owner is in the call first; what comes is opened as the app does it.
    link.ask(ServerRequest::JoinChannelMedia { channel_id: lounge }).await.unwrap();
    assert_eq!(bot.until("joined_call")["channel"], lounge);
    link.ask(ServerRequest::JoinStream { channel_id: lounge }).await.unwrap();
    assert_eq!(bot.ask(json!({ "do": "join", "channel": "Lounge" }))["ok"], true);
    let a = bot.ask(json!({ "do": "play", "file": file }));
    assert_eq!(a["ok"], true, "{a}");
    let (pieces, loudest) = listen(&owner, &bot_key, &mut events, &me, Duration::from_millis(1800)).await;
    assert!(pieces >= 40, "{pieces} of 50 pieces came");
    assert!((0.2..0.4).contains(&loudest), "loudness {loudest}");
    bot.until("played");

    // Somebody who comes while it plays hears it too; `stop` ends it.
    link.ask(ServerRequest::LeaveStream).await.unwrap(); link.ask(ServerRequest::LeaveChannelMedia { channel_id: lounge }).await.unwrap();
    let long = dir.path().join("long.raw");
    std::fs::write(&long, [0u8, 0x20].repeat(48_000 * 20)).unwrap();
    assert_eq!(bot.ask(json!({ "do": "play", "raw": long }))["ok"], true);
    while events.try_recv().is_ok() {}
    link.ask(ServerRequest::JoinChannelMedia { channel_id: lounge }).await.unwrap(); link.ask(ServerRequest::JoinStream { channel_id: lounge }).await.unwrap();
    let (pieces, _) = listen(&owner, &bot_key, &mut events, &me, Duration::from_millis(1500)).await;
    assert!(pieces >= 40, "who came later got {pieces} pieces");
    assert_eq!(bot.ask(json!({ "do": "stop" }))["ok"], true);
    tokio::time::sleep(Duration::from_millis(300)).await;
    while tokio::time::timeout(Duration::from_millis(1), me.read_datagram()).await.is_ok() {}
    assert!(tokio::time::timeout(Duration::from_millis(500), me.read_datagram()).await.is_err(), "silence after stop");

    // The owner forbids sharing: the next sound is refused, in the server's words.
    let ServerResponse::ServerInfo { roles, .. } = link.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let everyone = roles.iter().min_by_key(|r| r.position).unwrap();
    link.ask(ServerRequest::UpdateRole { role_id: everyone.id, name: None, permissions: Some(everyone.permissions & !STREAM), color: None, position: None, hoist: None }).await.unwrap();
    let a = bot.ask(json!({ "do": "play", "raw": long }));
    assert!(a["ok"] == false && a["why"] == MAY_NOT_SHARE, "{a}");

    // It goes when told to, and comes back without the invite (that one was good for one person only).
    bot.tell(json!({ "do": "quit" }));
    let end = Instant::now() + Duration::from_secs(10);
    while bot.child.0.try_wait().unwrap().is_none() { assert!(Instant::now() < end, "it did not quit"); tokio::time::sleep(Duration::from_millis(50)).await; }
    let bot = Bot::start(&home, &[]);
    assert_eq!(bot.until("ready")["me"], ready["me"]);
}

/// (pieces opened, loudest sample) of what `from` plays.
async fn listen(me: &Keypair, from: &farder_crypto::identity::PublicKey, events: &mut tokio::sync::mpsc::Receiver<ServerEvent>, conn: &quinn::Connection, time: Duration) -> (usize, f32) {
    let mut dec = audiopus::coder::Decoder::new(audiopus::SampleRate::Hz48000, audiopus::Channels::Mono).unwrap();
    let (mut rx, mut n, mut top) = (None, 0, 0f32);
    let end = tokio::time::Instant::now() + time;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(end) => return (n, top),
            e = events.recv() => if let Some(ServerEvent::StreamKeyOffer { sender, session_id, kind: TrackKind::ScreenAudio, wrapped_key, .. }) = e {
                if &sender == from { rx = Some((session_id, unwrap_stream_key(&wrapped_key, me.signing_key_bytes(), sender.as_bytes()).unwrap(), Reassembler::new())); }
            },
            d = conn.read_datagram() => {
                let (d, Some((session, key, parts))) = (d.unwrap(), rx.as_mut()) else { continue };
                let (head, body) = OuterHeader::parse(&d).unwrap();
                assert_eq!((head.track_kind, &head.session_id), (TrackKind::ScreenAudio, &*session), "only shared sound, not a microphone");
                let Some(sealed) = parts.accept(&head, body) else { continue };
                let Ok((_, who, opus)) = open_audio_wire_frame(key, &sealed) else { continue };
                assert_eq!(&who, from.as_bytes());
                let mut pcm = vec![0f32; 960];
                let k = dec.decode_float(Some((&opus[..]).try_into().unwrap()), (&mut pcm[..]).try_into().unwrap(), false).unwrap();
                n += 1;
                top = pcm[..k].iter().fold(top, |a, b| a.max(b.abs()));
            }
        }
    }
}

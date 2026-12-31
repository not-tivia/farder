//! An account of a Farder server that a program runs. The program is written in any language: it starts `farder-program`, reads one
//! JSON line per thing that happens, and writes one JSON line per thing it wants done (docs/modules/programs.md).
//! It reads only what the server itself can read; encrypted channels and private messages are not passed on.
use anyhow::{bail, Result};
use audiopus::{coder::Encoder, Application, Bitrate, Channels, SampleRate};
use farder_crypto::identity::{Keypair, PublicKey};
use farder_crypto::media::{derive_stream_key, seal_audio_packet_to_wire, wrap_stream_key_for_peer};
use farder_protocol::media_datagram::{fragment, DEFAULT_MAX_DGRAM_PAYLOAD};
use farder_protocol::{codec, server::*};
use farder_replica::{read_frame, write_frame, Session, Streams};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{atomic::{AtomicBool, AtomicU32, Ordering}, mpsc::TryRecvError, Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

pub mod sound;

/// Music needs more than a voice.
const BITS_PER_SECOND: i32 = 96_000;
const FOR_A_NAME: std::time::Duration = std::time::Duration::from_secs(10);
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(30);

type Waiting = Arc<Mutex<Option<HashMap<u32, oneshot::Sender<ServerResponse>>>>>;

/// One login: requests with their answers, and what happens in between.
pub struct Link {
    conn: quinn::Connection,
    send: tokio::sync::Mutex<quinn::SendStream>,
    /// None once the connection is gone.
    waiting: Waiting,
    next: AtomicU32,
}

impl Link {
    /// What happens comes out of the receiver, which closes with the connection.
    pub fn new(s: Session) -> (Arc<Link>, mpsc::Receiver<ServerEvent>) {
        let (conn, send, recv) = s.into_parts();
        Self::from_parts(conn, send, recv)
    }

    pub fn from_parts(conn: quinn::Connection, send: quinn::SendStream, mut recv: quinn::RecvStream) -> (Arc<Link>, mpsc::Receiver<ServerEvent>) {
        let waiting: Waiting = Arc::new(Mutex::new(Some(HashMap::new())));
        let (tx, rx) = mpsc::channel(1024);
        let answers = waiting.clone();
        tokio::spawn(async move {
            while let Ok(bytes) = read_frame(&mut recv).await {
                match codec::decode::<ServerFrame>(&bytes) {
                    Ok(ServerFrame::Response { request_id, body }) => {
                        let who = answers.lock().unwrap().as_mut().and_then(|w| w.remove(&request_id));
                        if let Some(who) = who { let _ = who.send(body); }
                    }
                    // A program that does not read for long loses events rather than its answers.
                    Ok(ServerFrame::Event(e)) => if tx.try_send(e).is_err() && tx.is_closed() { break },
                    // Something newer than this program.
                    _ => {}
                }
            }
            answers.lock().unwrap().take();
        });
        // 7001 and 7002 were used while joining.
        (Arc::new(Link { conn, send: tokio::sync::Mutex::new(send), waiting, next: AtomicU32::new(10_000) }), rx)
    }

    /// Err: the server said no, in its own words, or it is gone.
    pub async fn ask(&self, body: ServerRequest) -> std::result::Result<ServerResponse, String> {
        const GONE: &str = "the connection was lost";
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().unwrap().as_mut().ok_or(GONE)?.insert(id, tx);
        let bytes = codec::encode(&ClientFrame::Request { id, body }).map_err(|e| e.to_string())?;
        write_frame(&mut *self.send.lock().await, &bytes).await.map_err(|_| GONE)?;
        match tokio::time::timeout(PATIENCE, rx).await {
            Ok(Ok(ServerResponse::Error { reason })) => Err(reason),
            Ok(Ok(r)) => Ok(r),
            Ok(Err(_)) => Err(GONE.into()),
            Err(_) => { if let Some(w) = self.waiting.lock().unwrap().as_mut() { w.remove(&id); } Err("the server did not answer".into()) }
        }
    }
}

/// What is being played. A key is used for one sound only: the numbering of its pieces starts at 0 every time.
struct Playing { key: [u8; 32], stop: Arc<AtomicBool>, number: u64 }

struct Call { channel: u64, session: [u8; 16], playing: Option<Playing> }

pub struct Program {
    link: Arc<Link>,
    key: Keypair,
    channels: Vec<ChannelInfo>,
    members: HashMap<[u8; 32], MemberInfo>,
    /// New here, and not told yet: their name comes a moment after they do.
    nameless: HashSet<[u8; 32]>,
    waited: mpsc::UnboundedSender<[u8; 32]>,
    /// Who left, seen while looking at the list.
    gone: Vec<Value>,
    roles: Vec<RoleInfo>,
    streams: Streams,
    server_version: u32,
    call: Option<Call>,
    sounds: u64,
    ended: mpsc::UnboundedSender<u64>,
}

/// How a login ended.
#[derive(Debug, PartialEq)]
pub enum End { Quit, Lost }

fn kind(t: &ChannelType) -> Option<&'static str> {
    match t { ChannelType::Text | ChannelType::Announcement => Some("text"), ChannelType::Voice => Some("voice"), ChannelType::Thread => Some("thread"), _ => None }
}

/// Runs one login until the program says `quit` (or closes its input), or the connection is lost.
/// `commands`: the lines of the program. `out`: one JSON value per line for it.
pub async fn run(session: Session, key: Keypair, (name, status): (&str, &str), commands: &mut mpsc::Receiver<String>, out: &mpsc::UnboundedSender<Value>) -> Result<End> {
    let streams = session.streams();
    let (link, mut events) = Link::new(session);
    let say = |v: Value| { let _ = out.send(v); };
    let fail = |e: String| anyhow::anyhow!(e);
    let ServerResponse::ProtocolVersion { server_version, .. } = link.ask(ServerRequest::NegotiateProtocol { client_version: SERVER_PROTOCOL_VERSION }).await.map_err(fail)? else { bail!("the server did not say its version") };
    if server_version < MIN_VERSION_FOR_PROGRAMS { bail!("this server is too old for programs. It needs an update."); }
    // The mark comes before the name.
    link.ask(ServerRequest::SayProgram).await.map_err(fail)?;
    let profile = farder_crypto::profile::SignedProfile::create(&key, name.into(), None, Some(status.into())).to_bytes();
    link.ask(ServerRequest::UpdateProfile { profile }).await.map_err(fail)?;
    let (ended, mut over) = mpsc::unbounded_channel();
    let (waited, mut without_name) = mpsc::unbounded_channel();
    let mut p = Program { link: link.clone(), key, channels: vec![], members: HashMap::new(), nameless: HashSet::new(), waited, gone: vec![], roles: vec![], streams, server_version, call: None, sounds: 0, ended };
    let server = p.look_around().await.map_err(fail)?;
    say(json!({ "event": "ready", "me": p.key.public_key().to_string(), "name": name, "server": server, "channels": p.list() }));
    let end = loop {
        tokio::select! {
            line = commands.recv() => {
                let Some(line) = line else { break End::Quit };
                if line.trim().is_empty() { continue; }
                let v: Value = match serde_json::from_str(&line) { Ok(v) => v, Err(e) => { say(json!({ "event": "answer", "ok": false, "why": format!("that line is not JSON: {e}") })); continue } };
                if v["do"] == "quit" { break End::Quit; }
                let mut answer = match p.obey(&v).await { Ok(mut a) => { a["ok"] = true.into(); a } Err(why) => json!({ "ok": false, "why": why }) };
                answer["event"] = "answer".into();
                if !v["id"].is_null() { answer["id"] = v["id"].clone(); }
                say(answer);
            }
            n = over.recv() => if let Some(n) = n { if p.played(n).await { say(json!({ "event": "played" })); } },
            k = without_name.recv() => if let Some(k) = k { for v in p.told_of(k) { say(v); } },
            e = events.recv() => match e {
                None => break End::Lost,
                Some(e) => for v in p.notice(e).await { say(v); },
            }
        }
        for v in p.gone.drain(..) { say(v); }
    };
    p.stop().await;
    if end == End::Quit {
        let _ = p.leave().await;
        link.conn.close(0u32.into(), b"bye");
    }
    Ok(end)
}

impl Program {
    async fn look_around(&mut self) -> std::result::Result<String, String> {
        let ServerResponse::ServerInfo { name, channels, roles, .. } = self.link.ask(ServerRequest::GetServerInfo).await? else { return Err("the server did not describe itself".into()) };
        self.roles = roles;
        self.channels = channels.into_iter().filter(|c| kind(&c.channel_type).is_some()).collect();
        let text = self.channels.iter().filter(|c| c.channel_type != ChannelType::Voice).map(|c| c.id).collect();
        self.link.ask(ServerRequest::Subscribe { channel_ids: text }).await?;
        self.meet().await?;
        Ok(name)
    }

    /// Looks at who is here. Whoever is new or gone since the last look is told, whatever the reason to look was.
    async fn meet(&mut self) -> std::result::Result<(), String> {
        let ServerResponse::Members { members } = self.link.ask(ServerRequest::GetMembers).await? else { return Ok(()) };
        let before = std::mem::replace(&mut self.members, members.into_iter().map(|m| (*m.public_key.as_bytes(), m)).collect());
        if before.is_empty() { return Ok(()); }
        for (k, m) in before.iter().filter(|(k, _)| !self.members.contains_key(*k)) {
            if !self.nameless.remove(k) { self.gone.push(json!({ "event": "left", "who": { "key": m.public_key.to_string(), "name": m.display_name, "program": m.program || m.is_bot } })); }
        }
        for (k, m) in self.members.iter().filter(|(k, _)| !before.contains_key(*k)) {
            self.nameless.insert(*k);
            if m.profile_hash.is_some() { let _ = self.waited.send(*k); continue; }
            let (k, waited) = (*k, self.waited.clone());
            tokio::spawn(async move { tokio::time::sleep(FOR_A_NAME).await; let _ = waited.send(k); });
        }
        Ok(())
    }

    /// Somebody new, once: with their name, or after waiting for it.
    fn told_of(&mut self, who: [u8; 32]) -> Vec<Value> {
        if !self.nameless.remove(&who) { return vec![]; }
        self.members.get(&who).map(|m| json!({ "event": "joined", "who": self.person(&m.public_key) })).into_iter().collect()
    }

    /// One of the channels it was told about: never an encrypted one.
    fn reads(&self, channel: u64) -> bool { self.channels.iter().any(|c| c.id == channel) }

    fn list(&self) -> Value { self.channels.iter().map(|c| json!({ "id": c.id, "name": c.name, "kind": kind(&c.channel_type) })).collect() }

    fn person(&self, who: &PublicKey) -> Value {
        let known = self.members.get(who.as_bytes());
        json!({ "key": who.to_string(), "name": known.map(|k| k.display_name.as_str()).unwrap_or(""), "program": known.is_some_and(|k| k.program || k.is_bot) })
    }

    fn message(&self, m: MessageInfo) -> Value {
        // Written by the server or by a website.
        let from = match m.author_name_override { Some(n) => json!({ "key": m.author.to_string(), "name": n, "program": true }), None => self.person(&m.author) };
        let files: Vec<_> = m.attachments.iter().map(|a| a.name.as_str()).collect();
        let mut v = json!({ "channel": m.channel_id, "message": m.id, "from": from, "text": m.content, "reply_to": m.reply_to });
        if !files.is_empty() { v["files"] = json!(files); }
        v
    }

    /// Somebody on this server, by their key and never by their name: a name can be taken by anybody.
    fn who(&self, v: &Value) -> std::result::Result<PublicKey, String> {
        let key = v.as_str().ok_or("say who, by their \"key\"")?;
        self.members.values().find(|m| m.public_key.to_string() == key).map(|m| m.public_key.clone()).ok_or_else(|| "nobody here has that key".into())
    }

    fn role(&self, v: &Value) -> std::result::Result<u64, String> {
        let fits: Vec<_> = self.roles.iter().filter(|r| v.as_u64() == Some(r.id) || v.as_str().is_some_and(|n| n.eq_ignore_ascii_case(&r.name))).collect();
        match fits[..] { [r] => Ok(r.id), [] => Err(format!("there is no role {v} here")), _ => Err(format!("several roles are called {v}: use the number")) }
    }

    /// A channel by its number or its name.
    fn channel(&self, v: &Value, voice: bool) -> std::result::Result<u64, String> {
        let fits = |c: &&ChannelInfo| (c.channel_type == ChannelType::Voice) == voice;
        let found = match (v.as_u64(), v.as_str()) {
            (Some(id), _) => self.channels.iter().filter(fits).find(|c| c.id == id),
            (_, Some(name)) => self.channels.iter().filter(fits).find(|c| c.name.eq_ignore_ascii_case(name.trim_start_matches('#'))),
            _ => return Err("say which channel, by its number or its name".into()),
        };
        found.map(|c| c.id).ok_or_else(|| format!("there is no {} channel {v} here", if voice { "voice" } else { "text" }))
    }

    async fn obey(&mut self, v: &Value) -> std::result::Result<Value, String> {
        match v["do"].as_str().unwrap_or_default() {
            "say" => {
                let text = v["text"].as_str().or(v["file"].as_str().map(|_| "")).ok_or("say what to write, as text")?;
                let channel = self.channel(&v["channel"], false)?;
                let attachment_ids = match v["file"].as_str() { Some(f) => vec![self.put(channel, Path::new(f)).await?], None => vec![] };
                let ask = ServerRequest::SendMessage { channel_id: channel, content: text.into(), reply_to: v["reply_to"].as_u64(), attachment_ids };
                match self.link.ask(ask).await? { ServerResponse::MessageSent { id, .. } => Ok(json!({ "message": id })), _ => Ok(json!({})) }
            }
            "buttons" => {
                if self.server_version < MIN_VERSION_FOR_BUTTONS { return Err("this server is too old for buttons. It needs an update.".into()); }
                let text = v["text"].as_str().ok_or("say the text above the buttons")?.to_string();
                let buttons = v["buttons"].as_array().ok_or("say which \"buttons\", as a list")?.iter().map(|b| {
                    let word = |k: &str| b[k].as_str().map(str::to_string);
                    b.as_str().map(str::to_string).or(word("label")).map(|label| ProgramButton { label, colour: word("colour"), ask: word("ask") }).ok_or("a button is its label, or {\"label\":..}")
                }).collect::<std::result::Result<Vec<_>, _>>()?;
                let (channel_id, card_id) = (self.channel(&v["channel"], false)?, v["card"].as_i64());
                let ServerResponse::ButtonsPosted { card_id, message_id } = self.link.ask(ServerRequest::PostButtons { channel_id, text, buttons, card_id }).await? else { return Err("the server did not take them".into()) };
                Ok(json!({ "card": card_id, "message": message_id }))
            }
            "edit" => { self.told(ServerRequest::EditMessage { message_id: which(v)?, new_content: v["text"].as_str().ok_or("say the new text")?.into() }).await }
            "delete" => { self.told(ServerRequest::DeleteMessage { message_id: which(v)? }).await }
            how @ ("react" | "unreact") => {
                let (message_id, emoji) = (which(v)?, v["emoji"].as_str().filter(|e| !e.is_empty()).ok_or("say which \"emoji\"")?.to_string());
                self.told(if how == "react" { ServerRequest::AddReaction { message_id, emoji, file_id: None } } else { ServerRequest::RemoveReaction { message_id, emoji, file_id: None } }).await
            }
            "read" => {
                let ask = ServerRequest::FetchHistory { channel_id: self.channel(&v["channel"], false)?, before_id: v["before"].as_u64(), limit: v["count"].as_u64().unwrap_or(50).clamp(1, 200) as u32 };
                let ServerResponse::History { messages } = self.link.ask(ask).await? else { return Err("the server did not send the messages".into()) };
                Ok(json!({ "messages": messages.into_iter().map(|m| self.message(m)).collect::<Vec<_>>() }))
            }
            "people" => {
                self.look_around().await?;
                let name = |id: &u64| self.roles.iter().find(|r| r.id == *id).map(|r| r.name.clone());
                let mut people: Vec<_> = self.members.values().collect();
                people.sort_by_key(|m| (m.joined_at, *m.public_key.as_bytes()));
                Ok(json!({ "people": people.into_iter().map(|m| { let mut p = self.person(&m.public_key); p["roles"] = m.role_ids.iter().filter_map(name).collect(); p["online"] = m.online.into(); p }).collect::<Vec<_>>(),
                    "roles": self.roles.iter().map(|r| json!({ "id": r.id, "name": r.name })).collect::<Vec<_>>() }))
            }
            how @ ("give_role" | "take_role") => {
                let (member_key, role_id) = (self.who(&v["who"])?, self.role(&v["role"])?);
                self.told(if how == "give_role" { ServerRequest::AssignRole { member_key, role_id } } else { ServerRequest::RemoveRole { member_key, role_id } }).await
            }
            "timeout" => {
                let (member_key, minutes) = (self.who(&v["who"])?, v["minutes"].as_u64().ok_or("say for how many \"minutes\"; 0 ends it")?);
                if minutes == 0 { return self.told(ServerRequest::RemoveTimeout { member_key }).await; }
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_millis() as u64;
                self.told(ServerRequest::TimeoutMember { member_key, until_ms: now.saturating_add(minutes.saturating_mul(60_000)), reason: v["why"].as_str().map(Into::into) }).await
            }
            "check" => {
                if self.server_version < MIN_VERSION_FOR_CHECK { return Ok(json!({ "needed": false })); }
                let ask = match v["answer"].as_str() { Some(a) => ServerRequest::PassCheck { answer: a.into() }, None => ServerRequest::GetCheck };
                let ServerResponse::Check { check } = self.link.ask(ask).await? else { return Err("the server did not say".into()) };
                Ok(json!({ "needed": check.needed, "text": check.text, "question": check.question }))
            }
            "channels" => { self.look_around().await?; Ok(json!({ "channels": self.list() })) }
            "join" => { let c = self.channel(&v["channel"], true)?; self.join(c).await?; Ok(json!({})) }
            "leave" => { self.stop().await; self.leave().await?; Ok(json!({})) }
            "play" => { self.play(v).await?; Ok(json!({})) }
            "stop" => { self.stop().await; Ok(json!({})) }
            other => Err(format!("\"do\" can be say, check, buttons, edit, delete, react, unreact, read, people, give_role, take_role, timeout, channels, join, leave, play, stop or quit, not \"{other}\"")),
        }
    }

    async fn told(&self, ask: ServerRequest) -> std::result::Result<Value, String> { self.link.ask(ask).await.map(|_| json!({})) }

    /// Puts a file on the server and says its number.
    async fn put(&self, channel: u64, file: &Path) -> std::result::Result<u64, String> {
        let data = tokio::fs::read(file).await.map_err(|e| format!("{} could not be read: {e}", file.display()))?;
        let name = file.file_name().and_then(|n| n.to_str()).ok_or("that file has no name")?;
        tokio::time::timeout(PATIENCE * 4, self.streams.upload(channel, name, mime(name), &data)).await.map_err(|_| "the server did not take the file in time")?.map_err(|e| format!("{e:#}"))
    }

    async fn join(&mut self, channel: u64) -> std::result::Result<(), String> {
        self.stop().await;
        if self.call.is_some() { self.leave().await?; }
        self.link.ask(ServerRequest::JoinChannelMedia { channel_id: channel }).await?;
        match self.link.ask(ServerRequest::JoinStream { channel_id: channel }).await {
            Ok(ServerResponse::StreamSessionStarted { session_id }) => { self.call = Some(Call { channel, session: session_id, playing: None }); Ok(()) }
            other => { let _ = self.link.ask(ServerRequest::LeaveChannelMedia { channel_id: channel }).await; Err(other.err().unwrap_or_else(|| "the call could not be joined".into())) }
        }
    }

    async fn leave(&mut self) -> std::result::Result<(), String> {
        let Some(c) = self.call.take() else { return Ok(()) };
        self.link.ask(ServerRequest::LeaveStream).await?;
        self.link.ask(ServerRequest::LeaveChannelMedia { channel_id: c.channel }).await.map(|_| ())
    }

    /// Gives the key of the sound to everybody in the call, then says that the sound is there: in this order, as the app does.
    async fn offer(&self, channel: u64, key: &[u8; 32]) -> std::result::Result<(), String> {
        let ServerResponse::MediaStateResp { participants } = self.link.ask(ServerRequest::GetMediaState { channel_id: channel }).await? else { return Err("the server did not say who is in the call".into()) };
        let me = self.key.public_key();
        let wrapped_keys: Vec<_> = participants.into_iter().filter(|p| p.public_key != me)
            .filter_map(|p| Some((p.public_key.clone(), wrap_stream_key_for_peer(key, self.key.signing_key_bytes(), p.public_key.as_bytes()).ok()?))).collect();
        if !wrapped_keys.is_empty() { self.link.ask(ServerRequest::OfferStreamKey { kind: TrackKind::ScreenAudio, wrapped_keys }).await?; }
        self.link.ask(ServerRequest::EnableTrack { kind: TrackKind::ScreenAudio }).await.map(|_| ())
    }

    async fn play(&mut self, v: &Value) -> std::result::Result<(), String> {
        if self.call.is_none() { return Err("join a voice channel first".into()); }
        let (file, raw) = (v["file"].as_str().map(str::to_string), v["raw"].as_str().map(str::to_string));
        let pieces = tokio::task::spawn_blocking(move || match (file, raw) {
            (Some(f), None) => sound::from_wav(Path::new(&f)),
            (None, Some(r)) => sound::from_raw(Path::new(&r)),
            _ => bail!("say what to play: \"file\" (a WAV file) or \"raw\""),
        }).await.map_err(|e| e.to_string())?.map_err(|e| format!("{e:#}"))?;
        self.stop().await;
        let (channel, session) = self.call.as_ref().map(|c| (c.channel, c.session)).ok_or("the call is over")?;
        let key = derive_stream_key();
        self.offer(channel, &key).await?;
        let stop = Arc::new(AtomicBool::new(false));
        self.sounds += 1;
        let number = self.sounds;
        if let Some(c) = &mut self.call { c.playing = Some(Playing { key, stop: stop.clone(), number }); }
        let (conn, me, ended) = (self.link.conn.clone(), *self.key.public_key().as_bytes(), self.ended.clone());
        let mut encoder = encoder().map_err(|e| e.to_string())?;
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_millis(20));
            let (mut seq, mut out) = (0u64, vec![0u8; 4000]);
            while !stop.load(Ordering::Relaxed) {
                tick.tick().await;
                match pieces.try_recv() {
                    Ok(p) => if let Ok(n) = encoder.encode_float(&p, &mut out) {
                        if let Ok(sealed) = seal_audio_packet_to_wire(&key, seq, &session, &me, &out[..n]) {
                            for d in fragment(TrackKind::ScreenAudio, &session, seq as u32, &sealed, DEFAULT_MAX_DGRAM_PAYLOAD) { let _ = conn.send_datagram(d.into()); }
                        }
                        seq += 1;
                    },
                    // A pipe that has nothing right now.
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => break,
                }
            }
            let _ = ended.send(number);
        });
        Ok(())
    }

    /// A sound came to its end by itself (true), and not because another one or `stop` took its place.
    async fn played(&mut self, number: u64) -> bool {
        let now = self.call.as_ref().and_then(|c| c.playing.as_ref()).is_some_and(|p| p.number == number);
        if now { self.stop().await; }
        now
    }

    async fn stop(&mut self) {
        if let Some(p) = self.call.as_mut().and_then(|c| c.playing.take()) {
            p.stop.store(true, Ordering::Relaxed);
            let _ = self.link.ask(ServerRequest::DisableTrack { kind: TrackKind::ScreenAudio }).await;
        }
    }

    async fn notice(&mut self, e: ServerEvent) -> Vec<Value> {
        let me = self.key.public_key();
        match e {
            // Its own words are not told back to it: two lines of code would otherwise make it talk to itself forever.
            ServerEvent::NewMessage { message: m } if m.author != me => {
                if !self.reads(m.channel_id) { return vec![]; }
                if m.author_name_override.is_none() && !self.members.contains_key(m.author.as_bytes()) { let _ = self.meet().await; }
                let mut v = self.message(m);
                v["event"] = "message".into();
                vec![v]
            }
            // Its own edits come as well: the server does not say whose it was. So they are told only as a fact about a message.
            ServerEvent::MessageEdited { message_id, channel_id, new_content, .. } if self.reads(channel_id) => vec![json!({ "event": "edited", "channel": channel_id, "message": message_id, "text": new_content })],
            ServerEvent::ButtonPressed { card_id, channel_id, message_id, button, label, who, answer } => {
                let mut v = json!({ "event": "pressed", "channel": channel_id, "card": card_id, "message": message_id, "button": button, "label": label, "who": self.person(&who) });
                if let Some(a) = answer { v["answer"] = a.into(); }
                vec![v]
            }
            ServerEvent::MessageDeleted { message_id, channel_id } if self.reads(channel_id) => vec![json!({ "event": "deleted", "channel": channel_id, "message": message_id })],
            ServerEvent::ReactionAdded { message_id, channel_id, emoji, public_key, .. } if public_key != me && self.reads(channel_id) => vec![json!({ "event": "reacted", "channel": channel_id, "message": message_id, "emoji": emoji, "who": self.person(&public_key) })],
            ServerEvent::ReactionRemoved { message_id, channel_id, emoji, public_key, .. } if public_key != me && self.reads(channel_id) => vec![json!({ "event": "unreacted", "channel": channel_id, "message": message_id, "emoji": emoji, "who": self.person(&public_key) })],
            ServerEvent::MediaJoined { channel_id, public_key, .. } if public_key != me => vec![json!({ "event": "joined_call", "channel": channel_id, "who": self.person(&public_key) })],
            ServerEvent::MediaLeft { channel_id, public_key } if public_key != me => vec![json!({ "event": "left_call", "channel": channel_id, "who": self.person(&public_key) })],
            // Somebody who comes while it plays needs the key as well.
            ServerEvent::StreamJoined { channel_id, public_key, .. } if public_key != me => {
                if let Some((c, key)) = self.call.as_ref().filter(|c| c.channel == channel_id).and_then(|c| Some((c.channel, c.playing.as_ref()?.key))) { let _ = self.offer(c, &key).await; }
                vec![]
            }
            // The server took it out of the call.
            ServerEvent::StreamLeft { session_id, .. } if self.call.as_ref().is_some_and(|c| c.session == session_id) => {
                let c = self.call.take();
                if let Some(p) = c.as_ref().and_then(|c| c.playing.as_ref()) { p.stop.store(true, Ordering::Relaxed); }
                vec![json!({ "event": "out_of_call", "channel": c.map(|c| c.channel) })]
            }
            // Sharing sound was forbidden meanwhile.
            ServerEvent::TrackDisabled { session_id, kind: TrackKind::ScreenAudio, .. } if self.call.as_ref().is_some_and(|c| c.session == session_id && c.playing.is_some()) => {
                match self.link.ask(ServerRequest::EnableTrack { kind: TrackKind::ScreenAudio }).await {
                    Ok(_) => vec![],
                    Err(why) => { self.stop().await; vec![json!({ "event": "stopped", "why": why })] }
                }
            }
            // `MemberJoined` and `MemberLeft` are about being connected: every start of somebody's app. Who is new or gone, the list says.
            ServerEvent::MemberJoined { .. } | ServerEvent::MemberLeft { .. } => { let _ = self.meet().await; vec![] }
            ServerEvent::MemberProfileUpdated { public_key, .. } => { let _ = self.meet().await; self.told_of(*public_key.as_bytes()) }
            ServerEvent::ChannelCreated { .. } | ServerEvent::ChannelUpdated { .. } | ServerEvent::ChannelDeleted { .. } | ServerEvent::PermissionsChanged | ServerEvent::MembershipChanged { .. } => {
                let before = self.list();
                if self.look_around().await.is_err() || self.list() == before { return vec![]; }
                vec![json!({ "event": "channels", "channels": self.list() })]
            }
            _ => vec![],
        }
    }
}

fn which(v: &Value) -> std::result::Result<u64, String> { v["message"].as_u64().ok_or_else(|| "say which \"message\", by its number".into()) }

/// The app looks at what a file claims to be, as here, and at what is in it.
fn mime(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "webp" => "image/webp",
        "wav" => "audio/wav", "mp3" => "audio/mpeg", "ogg" => "audio/ogg", "m4a" => "audio/mp4", "flac" => "audio/flac",
        "mp4" => "video/mp4", "webm" => "video/webm", "mov" => "video/quicktime",
        "txt" | "log" => "text/plain", "md" => "text/markdown", "csv" => "text/csv", "json" => "application/json", "pdf" => "application/pdf", "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

fn encoder() -> Result<Encoder> {
    let mut e = Encoder::new(SampleRate::Hz48000, Channels::Mono, Application::Audio)?;
    e.set_bitrate(Bitrate::BitsPerSecond(BITS_PER_SECOND))?;
    e.set_inband_fec(true)?;
    Ok(e)
}

//! A replica: a machine that keeps a verified copy of a Farder server, so history survives the host
//! being switched off (docs/mesh-hosting-status.md, step 2).
//!
//! It is a member with its OWN key. The owner allows that key as a replica; the replica then pulls a
//! snapshot of the server's database in pieces, checks the SHA-256 the server announced, checks the
//! database is intact, and checks the signed history inside it replays cleanly and belongs to the
//! server it asked (the history's id is a hash of its first record). Only then does the copy replace
//! `latest.db`; the one before is kept as `previous.db`. A copy that fails any check is thrown away and
//! the old good copy stays.
//!
//! A replica sees EVERYTHING the host sees, including channels a member cannot open and invite codes.
//! Only run one on a machine you trust as much as the host.

use anyhow::{bail, Context, Result};
use farder_crypto::{identity::Keypair, login::LoginTo};
use farder_protocol::{
    codec,
    messages::Message,
    server::{ClientFrame, DownloadRequest, DownloadResponse, RelayStreamRole, ServerFrame, ServerRequest, ServerResponse, UploadRequest, UploadResponse},
};
use quinn::{RecvStream, SendStream};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

pub const CHUNK: u32 = 512 * 1024;
/// Largest attachment a replica will take (the server's own upload limit is lower by default).
pub const MAX_FILE: u64 = 1024 * 1024 * 1024;

/// How to reach a server. `cert_fp` = the SHA-256 the certificate must have (of the server, or of the relay).
#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    Direct { addr: SocketAddr, cert_fp: Option<Vec<u8>> },
    /// Through a relay, to the server with this id. The relay sees no content of a login, but it could answer in the server's
    /// place if its certificate is not checked.
    Relay { addr: SocketAddr, cert_fp: Option<Vec<u8>>, id: [u8; 32] },
}

/// A logged-in connection to one server.
pub struct Session {
    /// For more streams through a relay: whose they are.
    relay_session: Option<Vec<u8>>,
    conn: quinn::Connection,
    send: SendStream,
    recv: RecvStream,
    next_id: u32,
}

pub async fn read_frame(r: &mut RecvStream) -> Result<Vec<u8>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await.context("read frame length")?;
    let n = u32::from_be_bytes(len) as usize;
    if n > 16 * 1024 * 1024 { bail!("frame too large"); }
    let mut b = vec![0u8; n];
    r.read_exact(&mut b).await.context("read frame")?;
    Ok(b)
}
pub async fn write_frame(s: &mut SendStream, b: &[u8]) -> Result<()> {
    s.write_all(&(b.len() as u32).to_be_bytes()).await?;
    s.write_all(b).await?;
    Ok(())
}

/// The further streams of one login, for files.
pub struct Streams { conn: quinn::Connection, relay_session: Option<Vec<u8>> }

impl Streams {
    pub async fn open(&self) -> Result<(SendStream, RecvStream)> {
        let (mut send, recv) = self.conn.open_bi().await.context("open a stream for a file")?;
        if let Some(token) = &self.relay_session { write_frame(&mut send, &codec::encode(&RelayStreamRole::Session { token: token.clone() })?).await?; }
        Ok((send, recv))
    }

    /// Puts a file on the server for `channel`: its number, for `attachment_ids`. Err: in the server's words.
    pub async fn upload(&self, channel: u64, name: &str, mime: &str, data: &[u8]) -> Result<u64> {
        let (mut send, mut recv) = self.open().await?;
        let ask = UploadRequest { channel_id: channel, file_name: name.into(), file_size: data.len() as u64, hash: format!("{:x}", Sha256::digest(data)), mime_type: mime.into(), width: None, height: None, duration_secs: None };
        write_frame(&mut send, &codec::encode(&ask)?).await?;
        let mut answer: UploadResponse = codec::decode(&read_frame(&mut recv).await?)?;
        if matches!(answer, UploadResponse::Ready) {
            send.write_all(data).await?;
            let _ = send.finish();
            answer = codec::decode(&read_frame(&mut recv).await?)?;
        }
        match answer { UploadResponse::Complete { file_id } => Ok(file_id), UploadResponse::Error { reason } => bail!(reason), UploadResponse::Ready => bail!("the server did not say whether it has the file") }
    }
}

impl Session {
    /// Connect and authenticate with `key` (and an invite code the first time).
    pub async fn connect(addr: SocketAddr, cert_fp: Option<Vec<u8>>, key: &Keypair, invite: Option<String>, setup_token: Option<String>) -> Result<Session> {
        Self::open(&Route::Direct { addr, cert_fp }, key, invite, setup_token).await
    }

    /// The same by any route. When a relay Farder comes with does not have the server, the others are tried.
    pub async fn open(route: &Route, key: &Keypair, invite: Option<String>, setup_token: Option<String>) -> Result<Session> {
        let Route::Relay { addr, cert_fp: Some(fp), id } = route else { return Self::open_one(route, key, invite, setup_token).await };
        let mut last = None;
        for (addr, fp) in farder_protocol::default_relay::with_spares(*addr, fp) {
            match Self::open_one(&Route::Relay { addr, cert_fp: Some(fp), id: *id }, key, invite.clone(), setup_token.clone()).await {
                Ok(s) => return Ok(s),
                Err(e) => last = Some(e),
            }
        }
        Err(last.expect("at least one relay was tried"))
    }

    async fn open_one(route: &Route, key: &Keypair, invite: Option<String>, setup_token: Option<String>) -> Result<Session> {
        let mut ep = farder_tls::calling("0.0.0.0:0".parse().unwrap())?;
        let (Route::Direct { addr, cert_fp } | Route::Relay { addr, cert_fp, .. }) = route;
        ep.set_default_client_config(farder_tls::client_config(cert_fp.clone())?);
        let (conn, mut send, mut recv, to) = match route {
            Route::Direct { .. } => {
                let conn = ep.connect(*addr, "farder-server")?.await.context("could not reach the server")?;
                let (send, recv) = conn.accept_bi().await.context("the server did not open its main stream")?;
                let to = LoginTo::Direct(farder_tls::peer_fingerprint(&conn)?);
                (conn, send, recv, to)
            }
            Route::Relay { id, .. } => {
                let conn = ep.connect(*addr, "farder-relay")?.await.context("could not reach the relay")?;
                let (mut ask, mut answer) = conn.open_bi().await?;
                write_frame(&mut ask, &codec::encode(&Message::RelayConnect { destination_id: id.to_vec() })?).await?;
                match codec::decode(&read_frame(&mut answer).await?)? {
                    Message::RelayConnected => {}
                    Message::RelayError { reason } => bail!("the relay refused: {reason}"),
                    other => bail!("unexpected answer of the relay: {other:?}"),
                }
                let (mut send, recv) = conn.open_bi().await?;
                write_frame(&mut send, &codec::encode(&RelayStreamRole::Primary)?).await?;
                (conn, send, recv, LoginTo::Relayed(*id))
            }
        };
        let ServerFrame::Challenge { nonce } = codec::decode(&read_frame(&mut recv).await?)? else { bail!("expected a Challenge") };
        let auth = ClientFrame::Authenticate { public_key: key.public_key(), signed_challenge: to.sign(key, &nonce), invite_code: invite, setup_token };
        write_frame(&mut send, &codec::encode(&auth)?).await?;
        let relay_session = match codec::decode(&read_frame(&mut recv).await?)? {
            ServerFrame::Authenticated { session_token } => matches!(route, Route::Relay { .. }).then_some(session_token),
            ServerFrame::AuthError { reason } => bail!("the server refused this login: {reason}"),
            other => bail!("unexpected {other:?}"),
        };
        Ok(Session { relay_session, conn, send, recv, next_id: 100 })
    }

    /// The login itself, for a program that does more than ask one thing after the other (`farder-program`).
    pub fn into_parts(self) -> (quinn::Connection, SendStream, RecvStream) { (self.conn, self.send, self.recv) }

    pub async fn ask(&mut self, body: ServerRequest) -> Result<ServerResponse> {
        let id = self.next_id;
        self.next_id += 1;
        write_frame(&mut self.send, &codec::encode(&ClientFrame::Request { id, body })?).await?;
        self.wait(id).await
    }

    async fn wait(&mut self, id: u32) -> Result<ServerResponse> {
        loop {
            if let ServerFrame::Response { request_id, body } = codec::decode(&read_frame(&mut self.recv).await?)? {
                if request_id == id { return Ok(body); }
            }
        }
    }

    /// Fetch one stored file (attachment) by id on its own stream. `Ok(None)` when the server answers "not
    /// available" (redacted, missing, or this key may not read it). Returns the hash the server announced and
    /// the bytes; the caller checks the bytes against the hash.
    pub async fn download(&mut self, file_id: u64) -> Result<Option<(String, Vec<u8>)>> {
        let (mut send, mut recv) = self.stream().await?;
        write_frame(&mut send, &codec::encode(&DownloadRequest { file_id })?).await?;
        let _ = send.finish();
        match codec::decode::<DownloadResponse>(&read_frame(&mut recv).await?)? {
            DownloadResponse::Start { hash, file_size, .. } => {
                let data = recv.read_to_end(MAX_FILE as usize).await.context("read the file")?;
                if data.len() as u64 != file_size { bail!("file {file_id}: got {} of {file_size} bytes", data.len()); }
                Ok(Some((hash, data)))
            }
            DownloadResponse::Error { .. } => Ok(None),
        }
    }

    /// Give this replica a name members can recognise (its signed profile), instead of "Anonymous".
    pub async fn set_name(&mut self, key: &Keypair, name: &str) -> Result<()> {
        let p = farder_crypto::profile::SignedProfile::create(key, name.to_string(), None, Some("keeps a copy of this server for when the host is off".into()));
        match self.ask(ServerRequest::UpdateProfile { profile: p.to_bytes() }).await? {
            ServerResponse::Ok => Ok(()),
            ServerResponse::Error { reason } => bail!("could not set the name: {reason}"),
            other => bail!("unexpected {other:?}"),
        }
    }

    /// Tell the host where a read-only copy of this folder can be reached (`AnnounceCopy`), so a host that
    /// comes back after being replaced can ask it for the newer term. NEVER fails the pull: a host that
    /// does not know the request (older server) or refuses it answers with an error, or drops the
    /// connection; either is logged once per process (`warned`) and the replica carries on.
    pub async fn announce_copy(&mut self, address: &str, warned: &mut bool) {
        let why = match self.ask(ServerRequest::AnnounceCopy { address: address.to_string() }).await {
            Ok(ServerResponse::Ok) => return,
            Ok(ServerResponse::Error { reason }) => reason,
            Ok(other) => format!("unexpected {other:?}"),
            Err(e) => format!("{e:#}"),
        };
        if !*warned {
            *warned = true;
            eprintln!("could not announce this copy's address to the host ({why}); the copy itself is fine");
        }
    }

    /// One more stream of this login, for a file.
    pub async fn stream(&self) -> Result<(SendStream, RecvStream)> { self.streams().open().await }

    /// Opens further streams, also after `into_parts`.
    pub fn streams(&self) -> Streams { Streams { conn: self.conn.clone(), relay_session: self.relay_session.clone() } }

    /// A pre-encoded request (from the browser crate's join helpers) with the id it was built for.
    async fn raw(&mut self, id: u32, bytes: Vec<u8>) -> Result<ServerResponse> {
        write_frame(&mut self.send, &bytes).await?;
        self.wait(id).await
    }

    /// Become a member of the server's signed history (a replica must be one): authorize this
    /// device, resolve the invite, announce the join. Uses the same join steps as the browser guest.
    pub async fn join_history(&mut self, key: &Keypair, invite: &str) -> Result<()> {
        let ServerResponse::ServerInfo { server_id: Some(log_id), .. } = self.ask(ServerRequest::GetServerInfo).await? else { bail!("the server has no signed history") };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
        let (first, bytes) = farder_web::begin_join(key, 7001, &log_id, now).map_err(|e| anyhow::anyhow!(e))?;
        if let ServerResponse::Error { reason } = self.raw(7001, bytes).await? {
            // Already authorized earlier is fine.
            if !reason.contains("already") { bail!("join step 1: {reason}"); }
        }
        let ServerResponse::InviteResolved { invite_event: Some(h) } = self.ask(ServerRequest::ResolveInvite { code: invite.to_string() }).await? else { bail!("that invite is not valid on this server") };
        let bytes = farder_web::finish_join(key, 7002, &log_id, &h, &first, now + 1).map_err(|e| anyhow::anyhow!(e))?;
        if let ServerResponse::Error { reason } = self.raw(7002, bytes).await? {
            if !reason.contains("already a member") { bail!("join step 2: {reason}"); }
        }
        Ok(())
    }
}

/// What a successful pull recorded about the copy.
#[derive(Debug, Clone, PartialEq)]
pub struct CopyInfo { pub size: u64, pub sha256: String, pub history_id: String, pub events: u64 }

/// Why a pull produced no new copy.
#[derive(Debug)]
pub enum PullError {
    /// The owner has not allowed this key as a replica yet.
    NotAllowed(String),
    /// This folder's copy was PROMOTED to host (it holds hosting term N): the server running on it owns
    /// the file now, and a pull would replace everything written since the promotion. Never pulled over.
    Promoted(u64),
    Other(anyhow::Error),
}

pub use farder_server::copy_check::held_term;
impl From<anyhow::Error> for PullError { fn from(e: anyhow::Error) -> Self { PullError::Other(e) } }

/// The term of a copy that this host must not replace, because the copy (or another machine) is the host now.
async fn not_to_overwrite(s: &mut Session, latest: &Path) -> Result<Option<u64>> {
    let Some(held) = held_term(latest) else { return Ok(None) };
    if farder_server::copy_check::is_host(latest) { return Ok(Some(held.term)); }
    let host_term = match s.ask(ServerRequest::GetHostTerm).await? { ServerResponse::HostTerm { term } => term, _ => None };
    let ServerResponse::PromotionInfo { host_key, .. } = s.ask(ServerRequest::GetPromotionInfo).await? else { return Ok(Some(held.term)) };
    let key: Option<[u8; 32]> = hex::decode(host_key).ok().and_then(|b| b.try_into().ok());
    let ok = key.is_some_and(|k| farder_crypto::host_term::HostTerm::copy_may_follow(Some(&held), host_term.as_ref(), &k));
    Ok((!ok).then_some(held.term))
}

/// Pull one snapshot, verify it, and install it as `<out>/latest.db` (moving the old one to `previous.db`).
pub async fn pull_once(s: &mut Session, out: &Path) -> std::result::Result<CopyInfo, PullError> {
    std::fs::create_dir_all(out).map_err(|e| PullError::Other(e.into()))?;
    // A promoted copy is a host now: pulling (for example from an old host that came back) would
    // overwrite everything written since the promotion. Checked before anything is downloaded.
    if let Some(term) = not_to_overwrite(s, &out.join("latest.db")).await? { return Err(PullError::Promoted(term)); }
    let (id, size, sha) = match s.ask(ServerRequest::SnapshotBegin).await? {
        ServerResponse::SnapshotInfo { id, size, sha256 } => (id, size, sha256),
        ServerResponse::Error { reason } if reason.contains("only the owner") => return Err(PullError::NotAllowed(reason)),
        ServerResponse::Error { reason } => return Err(PullError::Other(anyhow::anyhow!(reason))),
        other => return Err(PullError::Other(anyhow::anyhow!("unexpected {other:?}"))),
    };
    let partial = out.join("incoming.db.partial");
    let result: Result<CopyInfo> = async {
        let mut f = std::fs::File::create(&partial)?;
        let mut h = Sha256::new();
        let mut got = 0u64;
        use std::io::Write;
        while got < size {
            match s.ask(ServerRequest::SnapshotChunk { id, offset: got, len: CHUNK }).await? {
                ServerResponse::SnapshotData { data } if !data.is_empty() => { h.update(&data); f.write_all(&data)?; got += data.len() as u64; }
                ServerResponse::Error { reason } => bail!("{reason}"),
                _ => bail!("the server sent an empty or unexpected piece"),
            }
        }
        f.sync_all()?;
        if hex::encode(h.finalize()) != sha { bail!("the copy does not match the checksum the server announced"); }
        verify_copy(&partial, size, &sha)
    }.await;
    match result {
        Ok(info) => {
            let latest = out.join("latest.db");
            // Checked again at install time: the folder may have been promoted while we downloaded.
            if let Some(term) = not_to_overwrite(s, &latest).await? {
                let _ = std::fs::remove_file(&partial);
                return Err(PullError::Promoted(term));
            }
            if latest.exists() { let _ = std::fs::rename(&latest, out.join("previous.db")); }
            std::fs::rename(&partial, &latest).map_err(|e| PullError::Other(e.into()))?;
            let meta = serde_json::json!({ "taken_at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
                "size": info.size, "sha256": info.sha256, "history_id": info.history_id, "events": info.events });
            let _ = std::fs::write(out.join("latest.json"), serde_json::to_vec_pretty(&meta).unwrap());
            Ok(info)
        }
        Err(e) => { let _ = std::fs::remove_file(&partial); Err(PullError::Other(e)) }
    }
}

/// Is this file a sound copy of a Farder server? SQLite's own integrity check, then the signed history
/// inside it must replay cleanly and its id must be the hash of its own first record.
pub fn verify_copy(path: &Path, size: u64, sha: &str) -> Result<CopyInfo> {
    let r = farder_server::copy_check::check(path)?;
    Ok(CopyInfo { size, sha256: sha.to_string(), history_id: r.history_id, events: r.events })
}

/// Load a 32-byte key from `path` (hex), or make and save one (owner-only file permissions).
pub fn load_or_create_key(path: &Path) -> Result<(Keypair, bool)> {
    if let Ok(t) = std::fs::read_to_string(path) {
        let b = hex::decode(t.trim()).context("the key file is not hex")?;
        let arr: [u8; 32] = b.as_slice().try_into().map_err(|_| anyhow::anyhow!("the key file must hold 32 bytes"))?;
        return Ok((Keypair::from_signing_key_bytes(&arr), false));
    }
    let kp = Keypair::generate();
    if let Some(p) = path.parent() { std::fs::create_dir_all(p)?; }
    std::fs::write(path, hex::encode(kp.signing_key_bytes()))?;
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?; }
    Ok((kp, true))
}

pub fn state_path(dir: &Path) -> PathBuf { dir.join("replica-state.json") }

/// What `--invite` may be: a bare invite code, a direct link `farder://host:port/CODE`, or the
/// `https://farder.xyz/join/<base64url>` link the app's invite dialog hands out (it wraps the direct link).
/// Returns the server address when the link carries one, and the code. Relay links are refused: a replica
/// connects to the host directly.
pub fn invite_from_link(s: &str) -> Result<(Option<Route>, String)> {
    use base64::Engine;
    let t = s.trim();
    let no_scheme = t.strip_prefix("https://").or_else(|| t.strip_prefix("http://")).unwrap_or(t);
    let inner = match no_scheme.split_once("/join/") {
        Some((_host, enc)) => {
            let enc = enc.split(['?', '#']).next().unwrap_or(enc);
            let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(enc.trim_end_matches('='))
                .context("that join link is damaged (it did not decode)")?;
            String::from_utf8(bytes).context("that join link is damaged")?
        }
        None => t.to_string(),
    };
    let body = inner.strip_prefix("farder://").unwrap_or(&inner);
    // relayd/ID/CODE = the relay Farder comes with; relay/ADDRESS/ID/FINGERPRINT/CODE = another one.
    let (own, own_fp) = farder_protocol::default_relay::relays().into_iter().next().map(|(a, f)| (a.to_string(), hex::encode(f))).context("no relay is built in")?;
    let relayed = body.strip_prefix("relayd/").and_then(|r| r.split_once('/'))
        .map(|(id, code)| (own.as_str(), id, own_fp.as_str(), code))
        .or_else(|| {
            let mut p = body.strip_prefix("relay/")?.splitn(4, '/');
            Some((p.next()?, p.next()?, p.next()?, p.next()?))
        });
    if let Some((addr, id, fp, code)) = relayed {
        if code.is_empty() { bail!("the invite has no code after the address"); }
        let id = hex::decode(id).ok().and_then(|b| b.try_into().ok()).context("that relay link names no server")?;
        let route = Route::Relay { addr: addr.parse().with_context(|| format!("not a relay address: {addr}"))?, cert_fp: Some(hex::decode(fp).context("that relay link is damaged")?), id };
        return Ok((Some(route), code.to_string()));
    }
    if body.starts_with("relay") { bail!("that relay link is damaged"); }
    match body.rsplit_once('/') {
        Some((addr, code)) if !code.is_empty() => {
            let addr: SocketAddr = addr.parse().with_context(|| format!("not a host:port address in the invite: {addr}"))?;
            Ok((Some(Route::Direct { addr, cert_fp: None }), code.to_string()))
        }
        Some(_) => bail!("the invite has no code after the address"),
        None if !body.is_empty() => Ok((None, body.to_string())),
        None => bail!("empty invite"),
    }
}

#[cfg(test)]
mod invite_link_tests {
    use super::{invite_from_link, Route};

    #[test]
    fn accepts_a_bare_code_a_direct_link_and_the_apps_join_link() {
        assert_eq!(invite_from_link("Za6nY8nx").unwrap(), (None, "Za6nY8nx".into()));
        let addr = Some(Route::Direct { addr: "172.21.207.201:4576".parse().unwrap(), cert_fp: None });
        assert_eq!(invite_from_link("farder://172.21.207.201:4576/Za6nY8nx").unwrap(), (addr.clone(), "Za6nY8nx".into()));
        // The exact form the app's invite dialog produced in the failover self-test.
        assert_eq!(invite_from_link("https://farder.xyz/join/MTcyLjIxLjIwNy4yMDE6NDU3Ni9aYTZuWThueA").unwrap(), (addr, "Za6nY8nx".into()));
    }

    #[test]
    fn reads_both_kinds_of_relay_link() {
        let id = "ab".repeat(32);
        let (Some(Route::Relay { id: got, cert_fp: Some(fp), .. }), code) = invite_from_link(&format!("farder://relayd/{id}/tok")).unwrap() else { panic!() };
        assert_eq!((got, fp.len(), code.as_str()), ([0xab; 32], 32, "tok"));
        let (route, code) = invite_from_link(&format!("farder://relay/203.0.113.4:4433/{id}/{}/tok2", "cd".repeat(32))).unwrap();
        assert_eq!((route, code.as_str()), (Some(Route::Relay { addr: "203.0.113.4:4433".parse().unwrap(), cert_fp: Some(vec![0xcd; 32]), id: [0xab; 32] }), "tok2"));
    }

    #[test]
    fn refuses_garbage_plainly() {
        for bad in ["farder://relayd/abcd/tok", "farder://relayd/", "farder://relay/1.2.3.4:5/ab"] { assert!(invite_from_link(bad).is_err(), "{bad}"); }
        assert!(invite_from_link("https://farder.xyz/join/!!!").is_err());
        assert!(invite_from_link("farder://not-an-address/x").is_err());
    }
}

/// What one attachment sync did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct FileSync { pub fetched: u64, pub already_had: u64, pub removed: u64, pub unavailable: u64 }

/// Make `out/files` hold exactly the attachments `out/latest.db` refers to: fetch the ones missing (each
/// checked against its SHA-256 before it is kept), and delete the ones the copy no longer lists, so a file
/// the host redacted (or that was deleted) disappears from the copy too. Layout is the server's own
/// content-addressed one, so `farder-server --read-only --storage-dir out/files` serves them.
pub async fn sync_files(s: &mut Session, out: &Path) -> Result<FileSync> {
    let files_dir = out.join("files");
    let wanted = farder_server::copy_check::files(&rusqlite::Connection::open_with_flags(out.join("latest.db"), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?)?;
    let mut r = FileSync::default();
    let mut keep = std::collections::HashSet::new();
    for (id, hash) in wanted {
        let path = farder_server::attachments::content_path(&files_dir.to_string_lossy(), &hash);
        keep.insert(path.clone());
        if path.exists() && crate::sha256_hex_file(&path).ok().as_deref() == Some(hash.as_str()) { r.already_had += 1; continue; }
        match s.download(id).await? {
            Some((_announced, data)) => {
                if hex::encode(Sha256::digest(&data)) != hash { bail!("file {id} does not match its hash; the copy keeps what it had"); }
                std::fs::create_dir_all(path.parent().unwrap())?;
                let tmp = path.with_extension("partial");
                std::fs::write(&tmp, &data)?;
                std::fs::rename(&tmp, &path)?;
                r.fetched += 1;
            }
            None => r.unavailable += 1,
        }
    }
    // Remove what the copy no longer lists (redacted or deleted on the host).
    if files_dir.exists() {
        let mut stack = vec![files_dir.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d)? {
                let p = e?.path();
                if p.is_dir() { stack.push(p); } else if !keep.contains(&p) { std::fs::remove_file(&p)?; r.removed += 1; }
            }
        }
    }
    Ok(r)
}

fn sha256_hex_file(p: &Path) -> Result<String> {
    let mut h = Sha256::new();
    let mut f = std::fs::File::open(p)?;
    std::io::copy(&mut f, &mut h)?;
    Ok(hex::encode(h.finalize()))
}

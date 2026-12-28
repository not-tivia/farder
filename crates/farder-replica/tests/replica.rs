//! A replica against the REAL farder-server binary: it joins with its own key, is refused until the
//! owner allows it, then pulls a verified copy that really contains the server's data.
use farder_crypto::event_log::{invite_code_hash, DeviceCert, Event, EventPayload};
use farder_crypto::identity::Keypair;
use farder_protocol::server::*;
use farder_replica::{load_or_create_key, pull_once, sync_files, verify_copy, FileSync, PullError, Session};
use std::net::SocketAddr;
use std::time::Duration;

struct Srv { child: std::process::Child, addr: SocketAddr, token: String, _dir: tempfile::TempDir }
impl Drop for Srv { fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); } }

async fn real_server() -> Srv {
    let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/farder-server");
    assert!(bin.exists(), "build the server first: cargo build -p farder-server");
    let port = { let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap(); s.local_addr().unwrap().port() };
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("server.log");
    let out = std::fs::File::create(&log).unwrap();
    let child = std::process::Command::new(&bin)
        .args(["--bind", &format!("127.0.0.1:{port}"), "--name", "Replica Test", "--db"]).arg(dir.path().join("s.db"))
        .arg("--storage-dir").arg(dir.path().join("files")).arg("--data-dir").arg(dir.path().join("sd"))
        .stdout(out.try_clone().unwrap()).stderr(out).spawn().unwrap();
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let t = std::fs::read_to_string(&log).unwrap_or_default();
        if t.contains("Server listening") {
            let clean: String = t.chars().filter(|c| !c.is_control() || *c == '\n').collect();
            let tok = clean.split("token instead: ").nth(1).map(|x| x.split_whitespace().next().unwrap().trim_matches(|c: char| !c.is_ascii_hexdigit()).to_string()).unwrap();
            return Srv { child, addr: format!("127.0.0.1:{port}").parse().unwrap(), token: tok, _dir: dir };
        }
    }
    panic!("server did not start");
}

struct Seeded { srv: Srv, owner: Keypair, o: Session, sid: String, code: String }

/// A real server with an owner, a normal invite (with its signed record), a message and a database-only channel.
async fn seeded() -> Seeded {
    let srv = real_server().await;
    // The owner claims the server, makes a normal invite (with its signed record), and posts a message.
    let owner = Keypair::generate();
    let dev = Keypair::generate();
    let mut o = Session::connect(srv.addr, None, &owner, None, Some(srv.token.clone())).await.unwrap();
    let ServerResponse::ServerInfo { server_id: Some(sid), channels, .. } = o.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let da = Event::next(&dev, owner.public_key(), sid.clone(), None, 0, now, EventPayload::DeviceAuthorized { cert: DeviceCert::create(&owner, &dev.public_key(), now) });
    assert!(!matches!(o.ask(ServerRequest::SubmitEvent { event: da.clone() }).await.unwrap(), ServerResponse::Error { .. }));
    let ServerResponse::InviteCreated { code } = o.ask(ServerRequest::CreateInvite { max_uses: Some(1), expires_in_secs: None, target_channel: None }).await.unwrap() else { panic!() };
    let inv = Event::next(&dev, owner.public_key(), sid.clone(), Some(&da), da.core.lamport, now, EventPayload::InviteCreated { code_hash: invite_code_hash(&code), max_uses: 1, expires_at: now + 3600, requires_approval: false });
    assert!(!matches!(o.ask(ServerRequest::SubmitEvent { event: inv }).await.unwrap(), ServerResponse::Error { .. }));
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;
    assert!(matches!(o.ask(ServerRequest::SendMessage { channel_id: general, content: "history that must survive".into(), reply_to: None, attachment_ids: vec![] }).await.unwrap(), ServerResponse::MessageSent { .. }));
    assert!(matches!(o.ask(ServerRequest::CreateChannel { name: "only-in-the-database".into(), channel_type: ChannelType::Text, category_id: None, position: None }).await.unwrap(), ServerResponse::Ok));

    Seeded { srv, owner, o, sid, code }
}

#[tokio::test]
async fn a_replica_is_refused_until_allowed_then_pulls_a_verified_copy_of_the_real_server() {
    let Seeded { srv, owner: _owner, mut o, sid, code } = seeded().await;
    // The replica: its own key, joins with the invite.
    let work = tempfile::tempdir().unwrap();
    let (rkey, fresh) = load_or_create_key(&work.path().join("replica.key")).unwrap();
    assert!(fresh);
    let mut r = Session::connect(srv.addr, None, &rkey, Some(code.clone()), None).await.unwrap();
    r.join_history(&rkey, &code).await.unwrap();
    // It names itself, so members see "Backup copy" in the member list rather than "Anonymous".
    r.set_name(&rkey, "Backup copy").await.unwrap();
    let ServerResponse::Members { members } = o.ask(ServerRequest::GetMembers).await.unwrap() else { panic!("members") };
    assert!(members.iter().any(|m| m.public_key == rkey.public_key() && m.display_name == "Backup copy"), "{members:?}");
    let out = work.path().join("copies");
    // Not allowed yet.
    match pull_once(&mut r, &out).await {
        Err(PullError::NotAllowed(_)) => {}
        other => panic!("expected NotAllowed, got {other:?}"),
    }
    assert!(!out.join("latest.db").exists(), "no copy before the owner allows it");
    // The owner allows it.
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: true }).await.unwrap(), ServerResponse::Replicas { .. }));
    let info = pull_once(&mut r, &out).await.expect("pull after being allowed");
    assert_eq!(info.history_id, sid, "the copy is of the server that was asked");
    assert!(info.events >= 3, "the signed history came along: {}", info.events);
    // The copy really holds the server's data, including what is NOT in the signed history.
    let copy = rusqlite::Connection::open(out.join("latest.db")).unwrap();
    let msgs: Vec<String> = copy.prepare("SELECT content FROM messages").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
    assert!(msgs.contains(&"history that must survive".to_string()), "{msgs:?}");
    let chans: Vec<String> = copy.prepare("SELECT name FROM channels").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
    assert!(chans.contains(&"general".to_string()) && chans.contains(&"only-in-the-database".to_string()), "channels live only in the database, not the signed history: {chans:?}");
    drop(copy);
    // A second pull keeps the first as previous.db.
    pull_once(&mut r, &out).await.unwrap();
    assert!(out.join("previous.db").exists() && out.join("latest.db").exists());
    // A damaged copy is rejected by the check (and a pull would have kept the old good one).
    let bad = work.path().join("bad.db");
    let mut bytes = std::fs::read(out.join("latest.db")).unwrap();
    // Damage the start of every page after the header, so the damage cannot fall only into unused space.
    for page in (4096..bytes.len().saturating_sub(64)).step_by(4096) { for i in 0..64 { bytes[page + i] ^= 0xFF; } }
    std::fs::write(&bad, &bytes).unwrap();
    assert!(verify_copy(&bad, bytes.len() as u64, "x").is_err(), "a corrupted copy must not verify");
    std::fs::write(&bad, b"not a database at all").unwrap();
    assert!(verify_copy(&bad, 21, "x").is_err());
    // The owner takes the permission away: no more copies.
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: false }).await.unwrap(), ServerResponse::Replicas { .. }));
    assert!(matches!(pull_once(&mut r, &out).await, Err(PullError::NotAllowed(_))));
}

/// A hash of every row of every table (not the file bytes: SQLite may touch its own header on open).
fn logical_hash(db: &std::path::Path) -> String {
    use sha2::{Digest, Sha256};
    let conn = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let tables: Vec<String> = conn.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name").unwrap()
        .query_map([], |r| r.get(0)).unwrap().flatten().collect();
    let mut h = Sha256::new();
    for t in tables {
        h.update(t.as_bytes());
        let mut st = conn.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap();
        let n = st.column_count();
        let mut rows = st.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for i in 0..n { h.update(format!("{:?}|", row.get_ref(i).unwrap()).as_bytes()); }
        }
    }
    hex::encode(h.finalize())
}

async fn start_read_only(copy: &std::path::Path) -> (std::process::Child, SocketAddr, tempfile::TempDir) {
    let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/farder-server");
    let port = { let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap(); s.local_addr().unwrap().port() };
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("ro.log");
    let out = std::fs::File::create(&log).unwrap();
    let child = std::process::Command::new(&bin)
        .args(["--bind", &format!("127.0.0.1:{port}"), "--read-only", "--db"]).arg(copy)
        .arg("--storage-dir").arg(dir.path().join("files")).arg("--data-dir").arg(dir.path().join("sd"))
        .stdout(out.try_clone().unwrap()).stderr(out).spawn().unwrap();
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if std::fs::read_to_string(&log).unwrap_or_default().contains("Server listening") { return (child, format!("127.0.0.1:{port}").parse().unwrap(), dir); }
    }
    panic!("read-only server did not start: {}", std::fs::read_to_string(&log).unwrap_or_default());
}

#[tokio::test]
async fn while_the_host_is_down_the_copy_serves_history_read_only_and_cannot_change() {
    let Seeded { srv, owner, mut o, sid, code } = seeded().await;
    let work = tempfile::tempdir().unwrap();
    let (rkey, _) = load_or_create_key(&work.path().join("replica.key")).unwrap();
    let mut r = Session::connect(srv.addr, None, &rkey, Some(code.clone()), None).await.unwrap();
    r.join_history(&rkey, &code).await.unwrap();
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: true }).await.unwrap(), ServerResponse::Replicas { .. }));
    let out = work.path().join("copies");
    pull_once(&mut r, &out).await.unwrap();
    // The host goes away.
    drop(o); drop(r);
    drop(srv);
    tokio::time::sleep(Duration::from_millis(500)).await;

    let before = logical_hash(&out.join("latest.db"));
    let (mut child, addr, _d) = start_read_only(&out.join("latest.db")).await;
    // The owner, an existing member, signs in on the copy with the SAME key and reads the history.
    let mut c = Session::connect(addr, None, &owner, None, None).await.expect("an existing member can sign in to the copy");
    let ServerResponse::ServerInfo { name, server_id, channels, .. } = c.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    assert_eq!(server_id.as_deref(), Some(sid.as_str()), "it is the same server (same history id)");
    // Started without --name: the copy shows the name the host saved, so a friend's app that falls back to
    // it does not rename the server to the default.
    assert_eq!(name, "Replica Test", "the copy keeps the host's name");
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;
    let ServerResponse::History { messages } = c.ask(ServerRequest::FetchHistory { channel_id: general, before_id: None, limit: 50 }).await.unwrap() else { panic!("history") };
    assert!(messages.iter().any(|m| m.content == "history that must survive"), "the saved history is readable");
    // Everything that writes is refused with the plain reason.
    for req in [
        ServerRequest::SendMessage { channel_id: general, content: "nope".into(), reply_to: None, attachment_ids: vec![] },
        ServerRequest::CreateChannel { name: "nope".into(), channel_type: ChannelType::Text, category_id: None, position: None },
        ServerRequest::CreateInvite { max_uses: None, expires_in_secs: None, target_channel: None },
    ] {
        let r = c.ask(req).await.unwrap();
        assert!(matches!(&r, ServerResponse::Error { reason } if reason.contains("saved copy")), "{r:?}");
    }
    // A newcomer cannot join a copy.
    let newcomer = Keypair::generate();
    let err = Session::connect(addr, None, &newcomer, Some("whatever".into()), None).await.err().expect("a newcomer is refused");
    assert!(format!("{err:#}").contains("saved copy"), "{err:#}");
    drop(c);
    let _ = child.kill(); let _ = child.wait();
    // The copy itself did not change: every row of every table is exactly as it was pulled.
    assert_eq!(logical_hash(&out.join("latest.db")), before, "a read-only copy must not change");
}

async fn read_upload(r: &mut quinn::RecvStream) -> UploadResponse {
    let mut len = [0u8; 4]; r.read_exact(&mut len).await.unwrap();
    let mut b = vec![0u8; u32::from_be_bytes(len) as usize]; r.read_exact(&mut b).await.unwrap();
    farder_protocol::codec::decode::<UploadResponse>(&b).unwrap()
}

/// Upload `data` as the session's member into `channel_id` (the app's upload stream). Returns the file id.
async fn upload(s: &Session, channel_id: u64, name: &str, data: &[u8]) -> u64 {
    use sha2::{Digest, Sha256};
    let (mut send, mut recv) = s.stream().await.unwrap();
    let req = UploadRequest { channel_id, file_name: name.into(), file_size: data.len() as u64, hash: hex::encode(Sha256::digest(data)),
        mime_type: "text/plain".into(), width: None, height: None, duration_secs: None };
    let frame = |b: Vec<u8>| { let mut v = (b.len() as u32).to_be_bytes().to_vec(); v.extend(b); v };
    send.write_all(&frame(farder_protocol::codec::encode(&req).unwrap())).await.unwrap();
    match read_upload(&mut recv).await { UploadResponse::Ready => {}, other => panic!("upload: {other:?}") }
    send.write_all(data).await.unwrap();
    let _ = send.finish();
    match read_upload(&mut recv).await { UploadResponse::Complete { file_id } => file_id, other => panic!("upload: {other:?}") }
}

#[tokio::test]
async fn attachments_come_with_the_copy_are_checked_and_the_copy_serves_them_while_the_host_is_down() {
    let Seeded { srv, owner, mut o, sid: _, code } = seeded().await;
    let ServerResponse::ServerInfo { channels, .. } = o.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;
    // One file on a message in #general, and one the owner uploaded but never posted (no channel can see it).
    let posted = upload(&o, general, "posted.txt", b"an attachment that must survive").await;
    assert!(matches!(o.ask(ServerRequest::SendMessage { channel_id: general, content: "see file".into(), reply_to: None, attachment_ids: vec![posted] }).await.unwrap(), ServerResponse::MessageSent { .. }));
    let unposted = upload(&o, general, "owner-only.txt", b"only the owner and a replica may fetch this").await;

    let work = tempfile::tempdir().unwrap();
    let (rkey, _) = load_or_create_key(&work.path().join("replica.key")).unwrap();
    let mut r = Session::connect(srv.addr, None, &rkey, Some(code.clone()), None).await.unwrap();
    r.join_history(&rkey, &code).await.unwrap();
    // As a plain member it can fetch the posted file but not the unposted one.
    assert!(r.download(posted).await.unwrap().is_some(), "a member who can read #general may fetch its file");
    assert!(r.download(unposted).await.unwrap().is_none(), "a plain member may not fetch a file no channel shows");
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: true }).await.unwrap(), ServerResponse::Replicas { .. }));
    let out = work.path().join("copies");
    pull_once(&mut r, &out).await.unwrap();
    let f = sync_files(&mut r, &out).await.unwrap();
    assert_eq!(f, FileSync { fetched: 2, already_had: 0, removed: 0, unavailable: 0 }, "an allowed replica takes every file");
    // A second sync downloads nothing again.
    assert_eq!(sync_files(&mut r, &out).await.unwrap(), FileSync { fetched: 0, already_had: 2, removed: 0, unavailable: 0 });
    // A file that was tampered with on the copy's disk is fetched again (the hash is checked, not just the name).
    let posted_hash: String = rusqlite::Connection::open(out.join("latest.db")).unwrap()
        .query_row("SELECT hash FROM files WHERE id = ?1", [posted as i64], |r| r.get(0)).unwrap();
    let posted_path = farder_server::attachments::content_path(&out.join("files").to_string_lossy(), &posted_hash);
    std::fs::write(&posted_path, b"tampered").unwrap();
    assert_eq!(sync_files(&mut r, &out).await.unwrap().fetched, 1);
    assert_eq!(std::fs::read(&posted_path).unwrap(), b"an attachment that must survive");

    // Revoking the replica takes its file access away again (the unposted file is owner-only once more).
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: false }).await.unwrap(), ServerResponse::Replicas { .. }));
    assert!(r.download(unposted).await.unwrap().is_none(), "a revoked replica may not fetch an owner-only file");
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: true }).await.unwrap(), ServerResponse::Replicas { .. }));

    // The host goes away; the copy serves the file to an existing member.
    drop(o); drop(r); drop(srv);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (mut child, addr, _d) = start_read_only_with_files(&out.join("latest.db"), &out.join("files")).await;
    let mut c = Session::connect(addr, None, &owner, None, None).await.expect("the owner signs in to the copy");
    let (_, bytes) = c.download(posted).await.unwrap().expect("the copy serves the attachment");
    assert_eq!(bytes, b"an attachment that must survive");
    drop(c);
    let _ = child.kill(); let _ = child.wait();

    // A file the host redacted (marked in the next copy) is deleted from the copy's disk.
    rusqlite::Connection::open(out.join("latest.db")).unwrap()
        .execute("UPDATE files SET redacted_by = x'00' WHERE id = ?1", [posted as i64]).unwrap();
    let srv2 = real_server().await;      // any reachable server: nothing is fetched, only removed
    let k = Keypair::generate();
    let mut s2 = Session::connect(srv2.addr, None, &k, None, Some(srv2.token.clone())).await.unwrap();
    let f = sync_files(&mut s2, &out).await.unwrap();
    assert_eq!((f.removed, f.already_had), (1, 1), "{f:?}");
    assert!(!posted_path.exists(), "a redacted file must not stay on the copy");
}

async fn start_read_only_with_files(copy: &std::path::Path, files: &std::path::Path) -> (std::process::Child, SocketAddr, tempfile::TempDir) {
    let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/farder-server");
    let port = { let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap(); s.local_addr().unwrap().port() };
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("ro.log");
    let out = std::fs::File::create(&log).unwrap();
    let child = std::process::Command::new(&bin)
        .args(["--bind", &format!("127.0.0.1:{port}"), "--read-only", "--db"]).arg(copy)
        .arg("--storage-dir").arg(files).arg("--data-dir").arg(dir.path().join("sd"))
        .stdout(out.try_clone().unwrap()).stderr(out).spawn().unwrap();
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if std::fs::read_to_string(&log).unwrap_or_default().contains("Server listening") { return (child, format!("127.0.0.1:{port}").parse().unwrap(), dir); }
    }
    panic!("read-only server did not start: {}", std::fs::read_to_string(&log).unwrap_or_default());
}

// ---------------------------------------------------------------------------------------------
// Promotion, step 1: an owner-signed HostTerm turns a read-only copy into the writable host.
// ---------------------------------------------------------------------------------------------

/// Start the real server binary on `db` with an explicit `--data-dir` (its host identity lives there).
async fn start_at(db: &std::path::Path, data: &std::path::Path, read_only: bool) -> (std::process::Child, SocketAddr, std::path::PathBuf) {
    let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/farder-server");
    let port = { let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap(); s.local_addr().unwrap().port() };
    let logdir = tempfile::tempdir().unwrap().keep();
    let log = logdir.join("srv.log");
    let out = std::fs::File::create(&log).unwrap();
    let mut cmd = std::process::Command::new(&bin);
    cmd.args(["--bind", &format!("127.0.0.1:{port}"), "--db"]).arg(db)
        .arg("--storage-dir").arg(logdir.join("files")).arg("--data-dir").arg(data);
    if read_only { cmd.arg("--read-only"); }
    let child = cmd.stdout(out.try_clone().unwrap()).stderr(out).spawn().unwrap();
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if std::fs::read_to_string(&log).unwrap_or_default().contains("Server listening") { return (child, format!("127.0.0.1:{port}").parse().unwrap(), log); }
    }
    panic!("server did not start: {}", std::fs::read_to_string(&log).unwrap_or_default());
}

fn head_of(db: &std::path::Path) -> String {
    rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
        .query_row("SELECT event_hash FROM events ORDER BY accept_seq DESC LIMIT 1", [], |r| r.get(0)).unwrap()
}

fn identity_of(data: &std::path::Path) -> [u8; 32] {
    std::fs::read(data.join("server_id")).unwrap().try_into().expect("a 32-byte host identity")
}

fn now_secs() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() }

async fn refused(s: &mut Session, term: farder_crypto::host_term::HostTerm, expect: &str) {
    match s.ask(ServerRequest::PromoteToHost { term }).await.unwrap() {
        ServerResponse::Error { reason } => assert!(reason.contains(expect), "wanted a reason containing {expect:?}, got {reason:?}"),
        other => panic!("the term must be refused ({expect}), got {other:?}"),
    }
}

async fn still_read_only(s: &mut Session, general: u64) {
    let r = s.ask(ServerRequest::SendMessage { channel_id: general, content: "must not be accepted".into(), reply_to: None, attachment_ids: vec![] }).await.unwrap();
    assert!(matches!(&r, ServerResponse::Error { reason } if reason.contains("saved copy")), "the copy must stay read-only: {r:?}");
}

#[tokio::test]
async fn the_owner_promotes_a_read_only_copy_to_the_writable_host_and_it_stays_promoted_after_a_restart() {
    use farder_crypto::host_term::HostTerm;
    let Seeded { srv, owner, mut o, sid, code } = seeded().await;
    let host_data = srv._dir.path().join("sd");
    let work = tempfile::tempdir().unwrap();
    let (rkey, _) = load_or_create_key(&work.path().join("replica.key")).unwrap();
    let mut r = Session::connect(srv.addr, None, &rkey, Some(code.clone()), None).await.unwrap();
    r.join_history(&rkey, &code).await.unwrap();
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: true }).await.unwrap(), ServerResponse::Replicas { .. }));
    let out = work.path().join("copies");
    pull_once(&mut r, &out).await.unwrap();
    let db = out.join("latest.db");
    let ServerResponse::ServerInfo { channels, .. } = o.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;

    // The original host: it holds no term, and it REFUSES promotion (a valid, owner-signed term does not matter).
    assert!(matches!(o.ask(ServerRequest::GetHostTerm).await.unwrap(), ServerResponse::HostTerm { term: None }));
    let on_host = HostTerm::sign(&owner, sid.clone(), 1, identity_of(&host_data), vec![], head_of(&db), now_secs());
    refused(&mut o, on_host, "already the writable host").await;
    assert!(matches!(o.ask(ServerRequest::SendMessage { channel_id: general, content: "the host still writes".into(), reply_to: None, attachment_ids: vec![] }).await.unwrap(), ServerResponse::MessageSent { .. }));
    // (that message is newer than the copy's head: the copy stays as pulled)
    drop(o); drop(r); drop(srv);
    tokio::time::sleep(Duration::from_millis(500)).await;

    // The copy, read-only, with its own data dir (= its host identity).
    let data = work.path().join("copy-data");
    let (mut child, addr, _log) = start_at(&db, &data, true).await;
    let me = identity_of(&data);
    let mut c = Session::connect(addr, None, &owner, None, None).await.unwrap();
    let mut m = Session::connect(addr, None, &rkey, None, None).await.unwrap();
    assert!(matches!(m.ask(ServerRequest::GetHostTerm).await.unwrap(), ServerResponse::HostTerm { term: None }), "a copy answers GetHostTerm");
    still_read_only(&mut m, general).await;

    // What the owner's app asks the copy before signing: its key, its head, its term, read-only.
    let ServerResponse::PromotionInfo { host_key, head_event, term, read_only, .. } = c.ask(ServerRequest::GetPromotionInfo).await.unwrap() else { panic!("GetPromotionInfo") };
    assert_eq!(host_key, hex::encode(me), "the copy reports its own host key");
    assert_eq!(head_event, head_of(&db), "and the head of its log");
    assert_eq!((term, read_only), (0, true));

    let head = head_event;
    let good = |term: u64| HostTerm::sign(&owner, sid.clone(), term, me, vec!["127.0.0.1:1".into()], head.clone(), now_secs());
    // Each of these is refused, and the copy stays read-only.
    let stranger = Keypair::generate();
    refused(&mut c, HostTerm::sign(&stranger, sid.clone(), 1, me, vec![], head.clone(), now_secs()), "not signed by the owner").await;
    // The replica's own key is a member key, not the owner: also refused.
    refused(&mut c, HostTerm::sign(&rkey, sid.clone(), 1, me, vec![], head.clone(), now_secs()), "not signed by the owner").await;
    refused(&mut c, HostTerm::sign(&owner, "someone-else".into(), 1, me, vec![], head.clone(), now_secs()), "different server").await;
    refused(&mut c, HostTerm::sign(&owner, sid.clone(), 1, [9u8; 32], vec![], head.clone(), now_secs()), "different machine").await;
    refused(&mut c, HostTerm::sign(&owner, sid.clone(), 1, me, vec![], "not-the-head".into(), now_secs()), "not the head").await;
    refused(&mut c, HostTerm::sign(&owner, sid.clone(), 0, me, vec![], head.clone(), now_secs()), "not signed by the owner").await;
    let mut tampered = good(1); tampered.after_event = head.clone(); tampered.term = 5;
    refused(&mut c, tampered, "not signed by the owner").await;
    still_read_only(&mut m, general).await;
    assert!(matches!(m.ask(ServerRequest::GetHostTerm).await.unwrap(), ServerResponse::HostTerm { term: None }));

    // The real promotion.
    let t1 = good(1);
    assert!(matches!(c.ask(ServerRequest::PromoteToHost { term: t1.clone() }).await.unwrap(), ServerResponse::Ok));
    // No restart: the SAME connection of a member now writes.
    let sent = m.ask(ServerRequest::SendMessage { channel_id: general, content: "written after promotion".into(), reply_to: None, attachment_ids: vec![] }).await.unwrap();
    assert!(matches!(sent, ServerResponse::MessageSent { .. }), "the promoted copy accepts a message: {sent:?}");
    let ServerResponse::HostTerm { term: Some(held) } = m.ask(ServerRequest::GetHostTerm).await.unwrap() else { panic!("GetHostTerm must return the term") };
    assert_eq!(held, t1);
    let ServerResponse::PromotionInfo { term, read_only, .. } = m.ask(ServerRequest::GetPromotionInfo).await.unwrap() else { panic!() };
    assert_eq!((term, read_only), (1, false), "after promotion: term 1, writable");
    // Now it is a writable host: it refuses a further promotion.
    refused(&mut c, good(2), "already the writable host").await;
    drop(c); drop(m);
    let _ = child.kill(); let _ = child.wait();
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Restart from the same --db, WITHOUT --read-only: still writable, same term.
    let (mut child, addr, _log) = start_at(&db, &data, false).await;
    let mut m = Session::connect(addr, None, &rkey, None, None).await.unwrap();
    let ServerResponse::HostTerm { term: Some(held) } = m.ask(ServerRequest::GetHostTerm).await.unwrap() else { panic!("the term must survive a restart") };
    assert_eq!(held, t1, "same term after restart");
    let sent = m.ask(ServerRequest::SendMessage { channel_id: general, content: "written after restart".into(), reply_to: None, attachment_ids: vec![] }).await.unwrap();
    assert!(matches!(sent, ServerResponse::MessageSent { .. }), "still writable after restart: {sent:?}");
    // The replica must NEVER pull over a promoted copy (#28): the pull is refused before anything is
    // downloaded, and what the promoted host wrote is still there.
    assert_eq!(farder_replica::held_term(&db).map(|t| t.term), Some(1));
    let mut r2 = Session::connect(addr, None, &rkey, None, None).await.unwrap();
    match pull_once(&mut r2, &out).await {
        Err(farder_replica::PullError::Promoted(1)) => {}
        Err(farder_replica::PullError::Promoted(n)) => panic!("refused, but with term {n}"),
        Err(_) => panic!("refused for the wrong reason"),
        Ok(_) => panic!("a pull replaced the promoted copy's database"),
    }
    let kept: i64 = rusqlite::Connection::open(&db).unwrap()
        .query_row("SELECT count(*) FROM messages WHERE content = 'written after restart'", [], |r| r.get(0)).unwrap();
    assert_eq!(kept, 1, "the promoted host's newest message survived the refused pull");
    drop(r2);
    drop(m);
    let _ = child.kill(); let _ = child.wait();
    tokio::time::sleep(Duration::from_millis(300)).await;

    // The same database on a DIFFERENT machine (another identity) must not write, even with no flag:
    // its stored term names someone else as the host.
    let (mut child, addr, _log) = start_at(&db, &work.path().join("other-machine"), false).await;
    let mut m = Session::connect(addr, None, &rkey, None, None).await.unwrap();
    still_read_only(&mut m, general).await;
    drop(m);
    let _ = child.kill(); let _ = child.wait();
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Explicitly read-only again with a stored term: a term that is not higher is refused (even a valid one).
    let (mut child, addr, _log) = start_at(&db, &data, true).await;
    let mut c = Session::connect(addr, None, &owner, None, None).await.unwrap();
    let mut m = Session::connect(addr, None, &rkey, None, None).await.unwrap();
    let head2 = head_of(&db);
    refused(&mut c, HostTerm::sign(&owner, sid.clone(), 1, me, vec![], head2.clone(), now_secs()), "not higher").await;
    still_read_only(&mut m, general).await;
    assert!(matches!(m.ask(ServerRequest::GetHostTerm).await.unwrap(), ServerResponse::HostTerm { term: Some(t) } if t == t1), "the stored term is unchanged");
    let _ = child.kill(); let _ = child.wait();
}

// ---------------------------------------------------------------------------------------------
// Promotion, step 2: a replaced host learns the newer term from any member (NotifyHostTerm).
// ---------------------------------------------------------------------------------------------

async fn notify_refused(s: &mut Session, term: farder_crypto::host_term::HostTerm, expect: &str) {
    match s.ask(ServerRequest::NotifyHostTerm { term }).await.unwrap() {
        ServerResponse::Error { reason } => assert!(reason.contains(expect), "wanted a reason containing {expect:?}, got {reason:?}"),
        other => panic!("the notice must be refused ({expect}), got {other:?}"),
    }
}

async fn send(s: &mut Session, general: u64, text: &str) -> ServerResponse {
    s.ask(ServerRequest::SendMessage { channel_id: general, content: text.into(), reply_to: None, attachment_ids: vec![] }).await.unwrap()
}

#[tokio::test]
async fn a_replaced_host_learns_the_newer_term_from_a_member_and_goes_read_only() {
    use farder_crypto::host_term::HostTerm;
    let Seeded { srv, owner, mut o, sid, code } = seeded().await;
    let host_data = srv._dir.path().join("sd");
    let host_id = identity_of(&host_data);
    let work = tempfile::tempdir().unwrap();
    let (rkey, _) = load_or_create_key(&work.path().join("replica.key")).unwrap();
    let mut r = Session::connect(srv.addr, None, &rkey, Some(code.clone()), None).await.unwrap();
    r.join_history(&rkey, &code).await.unwrap();
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: true }).await.unwrap(), ServerResponse::Replicas { .. }));
    let out = work.path().join("copies");
    pull_once(&mut r, &out).await.unwrap();
    let db = out.join("latest.db");
    let ServerResponse::ServerInfo { channels, .. } = o.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;

    // The copy is promoted with term 1 (as in #26). The old host keeps running, unaware.
    let data = work.path().join("copy-data");
    let (mut child, addr, _log) = start_at(&db, &data, true).await;
    let me = identity_of(&data);
    let mut c = Session::connect(addr, None, &owner, None, None).await.unwrap();
    let t1 = HostTerm::sign(&owner, sid.clone(), 1, me, vec!["127.0.0.1:4433".into()], head_of(&db), now_secs());
    assert!(matches!(c.ask(ServerRequest::PromoteToHost { term: t1.clone() }).await.unwrap(), ServerResponse::Ok));
    assert!(matches!(send(&mut r, general, "old host still writes (nobody told it)").await, ServerResponse::MessageSent { .. }));

    // Refused, and the old host keeps writing.
    let stranger = Keypair::generate();
    notify_refused(&mut r, HostTerm::sign(&stranger, sid.clone(), 1, me, vec![], "h".into(), now_secs()), "not signed by the owner").await;
    notify_refused(&mut r, HostTerm::sign(&owner, "someone-else".into(), 1, me, vec![], "h".into(), now_secs()), "different server").await;
    notify_refused(&mut r, HostTerm::sign(&owner, sid.clone(), 1, host_id, vec![], "h".into(), now_secs()), "PromoteToHost").await;
    assert!(matches!(send(&mut r, general, "still the host").await, ServerResponse::MessageSent { .. }), "refused notices must not stop writes");
    assert!(matches!(r.ask(ServerRequest::GetHostTerm).await.unwrap(), ServerResponse::HostTerm { term: None }));

    // A plain member carries the real term: accepted, then writes are refused.
    assert!(matches!(r.ask(ServerRequest::NotifyHostTerm { term: t1.clone() }).await.unwrap(), ServerResponse::Ok));
    match send(&mut r, general, "after the notice").await {
        ServerResponse::Error { reason } => assert_eq!(reason, "this server moved to a new host (127.0.0.1:4433)"),
        other => panic!("the replaced host must refuse writes: {other:?}"),
    }
    assert!(matches!(r.ask(ServerRequest::GetHostTerm).await.unwrap(), ServerResponse::HostTerm { term: Some(t) } if t == t1));
    // Same term again is not higher: refused. Reads still work.
    notify_refused(&mut r, t1.clone(), "not higher").await;
    assert!(matches!(r.ask(ServerRequest::GetServerInfo).await.unwrap(), ServerResponse::ServerInfo { .. }));

    // It stays read-only after a restart.
    let host_db = srv._dir.path().join("s.db");
    drop(o); drop(r); drop(c);
    let _ = child.kill(); let _ = child.wait();
    let mut srv = srv;
    let _ = srv.child.kill(); let _ = srv.child.wait();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (mut child2, addr2, _l) = start_at(&host_db, &host_data, false).await;
    let mut m = Session::connect(addr2, None, &rkey, None, None).await.unwrap();
    assert!(matches!(m.ask(ServerRequest::GetHostTerm).await.unwrap(), ServerResponse::HostTerm { term: Some(t) } if t == t1));
    assert!(matches!(send(&mut m, general, "after restart").await, ServerResponse::Error { .. }), "stays read-only after a restart");
    let _ = child2.kill(); let _ = child2.wait();
}

// ---------------------------------------------------------------------------------------------
// Promotion step 4: copies announce their address; a restarted old host asks them for a newer term.
// ---------------------------------------------------------------------------------------------

fn free_port() -> u16 { std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port() }

/// Run the REAL `farder-replica` binary once against `srv`; returns its exit code and output.
fn run_replica(srv: SocketAddr, dir: &std::path::Path, invite: &str, announce: Option<&str>) -> (i32, String) {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_farder-replica"));
    cmd.args(["--server", &srv.to_string(), "--once", "--invite", invite, "--dir"]).arg(dir);
    if let Some(a) = announce { cmd.args(["--announce", a]); }
    let o = cmd.output().unwrap();
    (o.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

fn known_copies_of(db: &std::path::Path) -> Vec<String> {
    let conn = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    match conn.query_row("SELECT value FROM server_settings WHERE key = 'known_copies'", [], |r| r.get::<_, String>(0)) {
        Ok(j) => serde_json::from_str(&j).unwrap(),
        Err(_) => vec![],
    }
}

/// A read-only copy server on `db` at a chosen UDP port (the replica announced that port beforehand).
async fn start_copy_on(db: &std::path::Path, data: &std::path::Path, port: u16) -> (std::process::Child, std::path::PathBuf) {
    let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/farder-server");
    let logdir = tempfile::tempdir().unwrap().keep();
    let log = logdir.join("copy.log");
    let out = std::fs::File::create(&log).unwrap();
    let child = std::process::Command::new(&bin)
        .args(["--bind", &format!("127.0.0.1:{port}"), "--read-only", "--db"]).arg(db)
        .arg("--storage-dir").arg(logdir.join("files")).arg("--data-dir").arg(data)
        .stdout(out.try_clone().unwrap()).stderr(out).spawn().unwrap();
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if std::fs::read_to_string(&log).unwrap_or_default().contains("Server listening") { return (child, log); }
    }
    panic!("copy server did not start: {}", std::fs::read_to_string(&log).unwrap_or_default());
}

async fn wait_for_log(log: &std::path::Path, needle: &str, secs: u64) -> bool {
    for _ in 0..secs * 10 {
        if std::fs::read_to_string(log).unwrap_or_default().contains(needle) { return true; }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[tokio::test]
async fn a_copy_announces_itself_and_a_restarted_old_host_asks_it_and_learns_it_was_replaced() {
    use farder_crypto::host_term::HostTerm;
    let Seeded { mut srv, owner, mut o, sid, code } = seeded().await;
    let host_db = srv._dir.path().join("s.db");
    let host_data = srv._dir.path().join("sd");
    let ServerResponse::ServerInfo { channels, .. } = o.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;

    // The real replica binary: first run joins (and waits to be allowed), the owner allows it, the second
    // run pulls and announces the address the copy server will listen on.
    let work = tempfile::tempdir().unwrap();
    let dir = work.path().join("replica");
    let (rkey, _) = load_or_create_key(&dir.join("replica.key")).unwrap();
    let copy_port = free_port();
    let copy_addr = format!("127.0.0.1:{copy_port}");
    let (code1, out1) = run_replica(srv.addr, &dir, &code, Some(&copy_addr));
    assert_eq!(code1, 3, "waiting for the owner: {out1}");
    assert!(known_copies_of(&host_db).is_empty(), "nothing is announced before a successful pull");
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: true }).await.unwrap(), ServerResponse::Replicas { .. }));
    let (code2, out2) = run_replica(srv.addr, &dir, &code, Some(&copy_addr));
    assert_eq!(code2, 0, "{out2}");
    assert_eq!(known_copies_of(&host_db), vec![copy_addr.clone()], "the HOST's database lists the copy's address");
    // Pulling again does not duplicate it.
    let (code3, out3) = run_replica(srv.addr, &dir, &code, Some(&copy_addr));
    assert_eq!(code3, 0, "{out3}");
    assert_eq!(known_copies_of(&host_db), vec![copy_addr.clone()]);

    // The read-only copy server on that folder, promoted by the owner (term 1). The old host is not told.
    let db = dir.join("latest.db");
    let data = work.path().join("copy-data");
    let (mut copy, _copy_log) = start_copy_on(&db, &data, copy_port).await;
    let me = identity_of(&data);
    let mut c = Session::connect(copy_addr.parse().unwrap(), None, &owner, None, None).await.unwrap();
    let t1 = HostTerm::sign(&owner, sid.clone(), 1, me, vec![copy_addr.clone()], head_of(&db), now_secs());
    assert!(matches!(c.ask(ServerRequest::PromoteToHost { term: t1.clone() }).await.unwrap(), ServerResponse::Ok));
    assert!(matches!(send(&mut o, general, "old host, still running").await, ServerResponse::MessageSent { .. }), "nobody has told the old host yet");

    // Restart the OLD host. No app tells it anything: it asks its copy by itself.
    drop(o); drop(c);
    let _ = srv.child.kill(); let _ = srv.child.wait();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (mut host2, _addr2, log2) = start_at(&host_db, &host_data, false).await;
    assert!(wait_for_log(&log2, "REPLACED", 8).await, "the restarted old host must learn it was replaced:\n{}", std::fs::read_to_string(&log2).unwrap_or_default());
    let mut m = Session::connect(_addr2, None, &owner, None, None).await.unwrap();
    match send(&mut m, general, "after the restart").await {
        ServerResponse::Error { reason } => assert!(reason.contains("moved to a new host") && reason.contains(&copy_addr), "{reason}"),
        other => panic!("the replaced host must refuse the message: {other:?}"),
    }
    assert!(matches!(m.ask(ServerRequest::GetHostTerm).await.unwrap(), ServerResponse::HostTerm { term: Some(t) } if t == t1));
    let _ = host2.kill(); let _ = host2.wait(); let _ = copy.kill(); let _ = copy.wait();
}

#[tokio::test]
async fn a_host_whose_copy_is_offline_starts_normally_and_stays_writable() {
    let Seeded { mut srv, owner: _owner, mut o, sid: _sid, code: _code } = seeded().await;
    let host_db = srv._dir.path().join("s.db");
    let host_data = srv._dir.path().join("sd");
    let ServerResponse::ServerInfo { channels, .. } = o.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;
    let dead = format!("127.0.0.1:{}", free_port());
    assert!(matches!(o.ask(ServerRequest::AnnounceCopy { address: dead.clone() }).await.unwrap(), ServerResponse::Ok));
    assert_eq!(known_copies_of(&host_db), vec![dead]);
    drop(o);
    let _ = srv.child.kill(); let _ = srv.child.wait();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let started = std::time::Instant::now();
    let (mut host2, addr2, log2) = start_at(&host_db, &host_data, false).await;
    assert!(started.elapsed() < Duration::from_secs(4), "an offline copy must not hold up start-up");
    let mut m = Session::connect(addr2, None, &_owner, None, None).await.unwrap();
    assert!(matches!(send(&mut m, general, "right away").await, ServerResponse::MessageSent { .. }));
    // Past the 5 s per-copy limit: still the host, nothing about being replaced.
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert!(matches!(send(&mut m, general, "after the probe gave up").await, ServerResponse::MessageSent { .. }));
    assert!(!std::fs::read_to_string(&log2).unwrap_or_default().contains("REPLACED"));
    let _ = host2.kill(); let _ = host2.wait();
}

#[tokio::test]
async fn a_pull_still_finishes_when_the_host_refuses_the_announcement() {
    // The same path an OLD host takes: it answers the unknown request with an error. Here the real host
    // refuses the address, which reaches the replica as the same `ServerResponse::Error`.
    let Seeded { srv, owner: _owner, mut o, sid: _sid, code } = seeded().await;
    let work = tempfile::tempdir().unwrap();
    let dir = work.path().join("replica");
    let (rkey, _) = load_or_create_key(&dir.join("replica.key")).unwrap();
    assert_eq!(run_replica(srv.addr, &dir, &code, None).0, 3);
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: true }).await.unwrap(), ServerResponse::Replicas { .. }));
    let (c, out) = run_replica(srv.addr, &dir, &code, Some("not an address"));
    assert_eq!(c, 0, "the pull must finish: {out}");
    assert!(out.contains("copy saved") && out.contains("could not announce"), "{out}");
    assert_eq!(out.matches("could not announce").count(), 1, "logged once");
    assert!(dir.join("latest.db").exists());
}

// ---------------------------------------------------------------------------------------------
// A running read-only copy follows the replica's newer pulls without a restart (#46).
// ---------------------------------------------------------------------------------------------

/// Poll `FetchHistory` until `text` is served (true) or `secs` pass (false).
async fn serves(c: &mut Session, general: u64, text: &str, secs: u64) -> bool {
    for _ in 0..secs * 5 {
        if let ServerResponse::History { messages } = c.ask(ServerRequest::FetchHistory { channel_id: general, before_id: None, limit: 50 }).await.unwrap() {
            if messages.iter().any(|m| m.content == text) { return true; }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    false
}

#[tokio::test]
async fn a_running_copy_serves_the_replicas_next_pull_without_a_restart() {
    let Seeded { srv, owner, mut o, sid: _sid, code } = seeded().await;
    let work = tempfile::tempdir().unwrap();
    let (rkey, _) = load_or_create_key(&work.path().join("replica.key")).unwrap();
    let mut r = Session::connect(srv.addr, None, &rkey, Some(code.clone()), None).await.unwrap();
    r.join_history(&rkey, &code).await.unwrap();
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: true }).await.unwrap(), ServerResponse::Replicas { .. }));
    let out = work.path().join("copies");
    pull_once(&mut r, &out).await.unwrap();
    let (mut child, addr, _d) = start_read_only(&out.join("latest.db")).await;
    let ServerResponse::ServerInfo { channels, .. } = o.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;
    // A connection opened BEFORE the second pull: its session must survive the switch.
    let mut early = Session::connect(addr, None, &owner, None, None).await.unwrap();
    assert!(!serves(&mut early, general, "posted after the first pull", 0).await);
    assert!(matches!(send(&mut o, general, "posted after the first pull").await, ServerResponse::MessageSent { .. }));
    pull_once(&mut r, &out).await.unwrap();
    let mut c = Session::connect(addr, None, &owner, None, None).await.unwrap();
    assert!(serves(&mut c, general, "posted after the first pull", 10).await, "a new connection reads the new copy");
    assert!(serves(&mut early, general, "posted after the first pull", 2).await, "the earlier session reads it too");
    let _ = child.kill(); let _ = child.wait();
}

#[tokio::test]
async fn a_file_that_is_not_a_valid_copy_is_not_switched_to() {
    let Seeded { srv, owner, mut o, sid: _sid, code } = seeded().await;
    let work = tempfile::tempdir().unwrap();
    let (rkey, _) = load_or_create_key(&work.path().join("replica.key")).unwrap();
    let mut r = Session::connect(srv.addr, None, &rkey, Some(code.clone()), None).await.unwrap();
    r.join_history(&rkey, &code).await.unwrap();
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: true }).await.unwrap(), ServerResponse::Replicas { .. }));
    let out = work.path().join("copies");
    pull_once(&mut r, &out).await.unwrap();
    let (mut child, addr, _d) = start_read_only(&out.join("latest.db")).await;
    let mut c = Session::connect(addr, None, &owner, None, None).await.unwrap();
    let ServerResponse::ServerInfo { channels, .. } = c.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;
    assert!(serves(&mut c, general, "history that must survive", 2).await);
    // Installed the way the replica installs a pull: a new file renamed over the old one.
    std::fs::write(out.join("junk.tmp"), b"not a database, just a few bytes").unwrap();
    std::fs::rename(out.join("junk.tmp"), out.join("latest.db")).unwrap();
    tokio::time::sleep(Duration::from_secs(5)).await; // more than one check
    assert!(serves(&mut c, general, "history that must survive", 2).await, "the old history is still served");
    assert!(child.try_wait().unwrap().is_none(), "the server keeps running");
    let _ = child.kill(); let _ = child.wait();
}

#[tokio::test]
async fn a_promoted_copy_does_not_switch_when_the_file_is_replaced() {
    use farder_crypto::host_term::HostTerm;
    let Seeded { srv, owner, mut o, sid, code } = seeded().await;
    let work = tempfile::tempdir().unwrap();
    let (rkey, _) = load_or_create_key(&work.path().join("replica.key")).unwrap();
    let mut r = Session::connect(srv.addr, None, &rkey, Some(code.clone()), None).await.unwrap();
    r.join_history(&rkey, &code).await.unwrap();
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: true }).await.unwrap(), ServerResponse::Replicas { .. }));
    let out = work.path().join("copies");
    pull_once(&mut r, &out).await.unwrap();
    let db = out.join("latest.db");
    let ServerResponse::ServerInfo { channels, .. } = o.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;
    // A newer pull, kept in another directory until after the promotion.
    assert!(matches!(send(&mut o, general, "only in the newer file").await, ServerResponse::MessageSent { .. }));
    let out2 = work.path().join("copies2");
    pull_once(&mut r, &out2).await.unwrap();

    let data = work.path().join("copy-data");
    let (mut child, addr, _log) = start_at(&db, &data, true).await;
    let me = identity_of(&data);
    let mut c = Session::connect(addr, None, &owner, None, None).await.unwrap();
    let head = head_of(&db);
    let term = HostTerm::sign(&owner, sid.clone(), 1, me, vec!["127.0.0.1:1".into()], head, now_secs());
    assert!(matches!(c.ask(ServerRequest::PromoteToHost { term }).await.unwrap(), ServerResponse::Ok));
    assert!(matches!(send(&mut c, general, "written by the promoted copy").await, ServerResponse::MessageSent { .. }));
    std::fs::rename(out2.join("latest.db"), &db).unwrap();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(serves(&mut c, general, "written by the promoted copy", 2).await, "the promoted copy keeps its own database");
    assert!(!serves(&mut c, general, "only in the newer file", 0).await, "and did not switch to the replaced file");
    let _ = child.kill(); let _ = child.wait();
}

/// A signed invite made by the owner on `s` (a fresh device of the owner signs the record), for a second replica.
async fn signed_invite(s: &mut Session, owner: &Keypair, sid: &str) -> String {
    let dev = Keypair::generate();
    let now = now_secs();
    let da = Event::next(&dev, owner.public_key(), sid.to_string(), None, 0, now, EventPayload::DeviceAuthorized { cert: DeviceCert::create(owner, &dev.public_key(), now) });
    let r = s.ask(ServerRequest::SubmitEvent { event: da.clone() }).await.unwrap();
    assert!(!matches!(r, ServerResponse::Error { .. }), "device: {r:?}");
    let ServerResponse::InviteCreated { code } = s.ask(ServerRequest::CreateInvite { max_uses: Some(1), expires_in_secs: None, target_channel: None }).await.unwrap() else { panic!() };
    let inv = Event::next(&dev, owner.public_key(), sid.to_string(), Some(&da), da.core.lamport, now, EventPayload::InviteCreated { code_hash: invite_code_hash(&code), max_uses: 1, expires_at: now + 3600, requires_approval: false });
    let r = s.ask(ServerRequest::SubmitEvent { event: inv }).await.unwrap();
    assert!(!matches!(r, ServerResponse::Error { .. }), "invite: {r:?}");
    code
}

async fn history_has(s: &mut Session, channel: u64, text: &str) -> bool {
    let ServerResponse::History { messages } = s.ask(ServerRequest::FetchHistory { channel_id: channel, before_id: None, limit: 100 }).await.unwrap() else { panic!("history") };
    messages.iter().any(|m| m.content == text)
}

// The old host, after it was replaced, follows the new host as a copy (docs/specs/2026-11-27-promotion-design.md, step 4):
// it pulls the NEW host's history into a separate folder and serves THAT read-only, keeping its own database untouched as
// an archive (its tail, the messages the copy never got, stays there). If the new host is lost later, the owner can make
// the old machine the host again, from the followed copy, so the history continues without forking.
#[tokio::test]
async fn a_replaced_old_host_follows_the_new_host_and_can_be_made_the_host_again_without_forking() {
    use farder_crypto::host_term::HostTerm;
    let Seeded { mut srv, owner, mut o, sid, code } = seeded().await;
    let host_db = srv._dir.path().join("s.db");
    let host_data = srv._dir.path().join("sd");
    let ServerResponse::ServerInfo { channels, .. } = o.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;

    // A copy on another machine, pulled while the host is up.
    let work = tempfile::tempdir().unwrap();
    let (rkey, _) = load_or_create_key(&work.path().join("replica.key")).unwrap();
    let mut r = Session::connect(srv.addr, None, &rkey, Some(code.clone()), None).await.unwrap();
    r.join_history(&rkey, &code).await.unwrap();
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: true }).await.unwrap(), ServerResponse::Replicas { .. }));
    let copy_dir = work.path().join("copy");
    pull_once(&mut r, &copy_dir).await.unwrap();
    drop(r);
    // The old host takes one more message the copy never gets: its tail.
    assert!(matches!(send(&mut o, general, "tail on the old host").await, ServerResponse::MessageSent { .. }));
    drop(o);
    let _ = srv.child.kill(); let _ = srv.child.wait();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let archive_before = logical_hash(&host_db);

    // The owner makes the copy the host (term 1) and the group carries on there.
    let copy_port = free_port();
    let copy_addr = format!("127.0.0.1:{copy_port}");
    let copy_data = work.path().join("copy-data");
    let (mut new_host, _nlog) = start_copy_on(&copy_dir.join("latest.db"), &copy_data, copy_port).await;
    let mut n = Session::connect(copy_addr.parse().unwrap(), None, &owner, None, None).await.unwrap();
    let t1 = HostTerm::sign(&owner, sid.clone(), 1, identity_of(&copy_data), vec![copy_addr.clone()], head_of(&copy_dir.join("latest.db")), now_secs());
    assert!(matches!(n.ask(ServerRequest::PromoteToHost { term: t1 }).await.unwrap(), ServerResponse::Ok));
    assert!(matches!(send(&mut n, general, "written on the new host").await, ServerResponse::MessageSent { .. }));

    // The old machine follows: the real replica binary, with the old machine's own key, pulls from the NEW host into a
    // separate folder. The owner allows that key like any copy.
    let follow = work.path().join("follow");
    let invite = signed_invite(&mut n, &owner, &sid).await;
    let (c1, out1) = run_replica(copy_addr.parse().unwrap(), &follow, &invite, None);
    assert_eq!(c1, 3, "waiting for the owner: {out1}");
    let (fkey, _) = load_or_create_key(&follow.join("replica.key")).unwrap();
    assert!(matches!(n.ask(ServerRequest::SetReplica { member: fkey.public_key(), enabled: true }).await.unwrap(), ServerResponse::Replicas { .. }));
    let (c2, out2) = run_replica(copy_addr.parse().unwrap(), &follow, &invite, None);
    assert_eq!(c2, 0, "the follow pull: {out2}");
    // The copy holds the new host's own term now. That must not be taken for "this copy is the host".
    let (c3, out3) = run_replica(copy_addr.parse().unwrap(), &follow, &invite, None);
    assert_eq!(c3, 0, "the next pull from the same promoted host: {out3}");

    // The old machine serves the FOLLOWED copy, read-only, with its own identity (its --data-dir).
    let old_port = free_port();
    let old_addr = format!("127.0.0.1:{old_port}");
    let (mut old, old_log) = start_copy_on(&follow.join("latest.db"), &host_data, old_port).await;
    let mut m = Session::connect(old_addr.parse().unwrap(), None, &owner, None, None).await.unwrap();
    assert!(history_has(&mut m, general, "written on the new host").await, "the followed copy has the new host's messages");
    assert!(!history_has(&mut m, general, "tail on the old host").await, "the tail is not mixed in");
    still_read_only(&mut m, general).await;
    assert_eq!(logical_hash(&host_db), archive_before, "the old database is kept untouched as an archive");
    let archived = rusqlite::Connection::open_with_flags(&host_db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
        .query_row("SELECT count(*) FROM messages WHERE content = 'tail on the old host'", [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(archived, 1, "the tail is still in the archive");

    // Later the new host is lost. The owner makes the old machine the host again (term 2), from the followed copy.
    drop(n);
    let _ = new_host.kill(); let _ = new_host.wait();
    let t2 = HostTerm::sign(&owner, sid.clone(), 2, identity_of(&host_data), vec![old_addr.clone()], head_of(&follow.join("latest.db")), now_secs());
    let r2 = m.ask(ServerRequest::PromoteToHost { term: t2 }).await.unwrap();
    assert!(matches!(r2, ServerResponse::Ok), "promote back: {r2:?}\n{}", std::fs::read_to_string(&old_log).unwrap_or_default());
    assert!(matches!(send(&mut m, general, "back on the old machine").await, ServerResponse::MessageSent { .. }));
    assert!(history_has(&mut m, general, "written on the new host").await, "nothing from the new host's era is lost");
    assert!(!history_has(&mut m, general, "tail on the old host").await, "the old tail does not come back (no fork)");
    let _ = old.kill(); let _ = old.wait();
}

/// The real relay program on this computer: its address and its certificate's fingerprint.
async fn real_relay() -> (std::process::Child, SocketAddr, String, tempfile::TempDir) {
    let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/farder-relay");
    assert!(bin.exists(), "build the relay first: cargo build -p farder-relay");
    let dir = tempfile::tempdir().unwrap();
    let addr: SocketAddr = format!("127.0.0.1:{}", free_port()).parse().unwrap();
    let (child, fp) = relay_in(dir.path(), addr).await;
    (child, addr, fp, dir)
}

/// The same in a folder that may have been used before.
async fn relay_in(dir: &std::path::Path, addr: SocketAddr) -> (std::process::Child, String) {
    let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/farder-relay");
    let log = dir.join("relay.log");
    let out = std::fs::File::create(&log).unwrap();
    let child = std::process::Command::new(&bin)
        .args(["--bind", &addr.to_string(), "--webhook-bind", "127.0.0.1:0", "--data-dir"]).arg(dir.join("relay"))
        .stdout(out.try_clone().unwrap()).stderr(out).spawn().unwrap();
    // Its certificate, as anybody sees it.
    let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    ep.set_default_client_config(farder_tls::client_config(None).unwrap());
    for _ in 0..50 {
        if let Ok(Ok(c)) = tokio::time::timeout(Duration::from_secs(1), ep.connect(addr, "farder-relay").unwrap()).await {
            return (child, hex::encode(farder_tls::peer_fingerprint(&c).unwrap()));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the relay did not start: {}", std::fs::read_to_string(&log).unwrap_or_default());
}

/// A server that is only on the relay. Returns its log too.
async fn on_relay(relay: SocketAddr, db: &std::path::Path, data: &std::path::Path, read_only: bool) -> (std::process::Child, std::path::PathBuf) {
    on_relays(&[relay], db, data, read_only).await
}

async fn on_relays(relays: &[SocketAddr], db: &std::path::Path, data: &std::path::Path, read_only: bool) -> (std::process::Child, std::path::PathBuf) {
    let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/farder-server");
    let log = data.with_extension(format!("{}.log", now_secs()));
    let out = std::fs::File::create(&log).unwrap();
    let mut cmd = std::process::Command::new(&bin);
    for r in relays { cmd.args(["--relay", &r.to_string()]); }
    cmd.args(["--name", "Relay Test", "--db"]).arg(db)
        .arg("--storage-dir").arg(data.join("files")).arg("--data-dir").arg(data);
    if read_only { cmd.arg("--read-only"); }
    let child = cmd.stdout(out.try_clone().unwrap()).stderr(out).spawn().unwrap();
    (child, log)
}

#[tokio::test]
async fn a_copy_that_takes_over_answers_under_the_old_address_and_the_old_host_steps_back() {
    let (mut relay_child, relay, fp, relay_dir) = real_relay().await;
    let work = tempfile::tempdir().unwrap();
    let (host_db, host_data) = (work.path().join("host.db"), work.path().join("host"));
    let (mut host, host_log) = on_relay(relay, &host_db, &host_data, false).await;
    assert!(wait_for_log(&host_log, "registered with relay", 15).await, "{}", std::fs::read_to_string(&host_log).unwrap());
    let address = identity_of(&host_data);
    let to = |id: [u8; 32]| farder_replica::Route::Relay { addr: relay, cert_fp: Some(hex::decode(&fp).unwrap()), id };

    // Claimed, with a signed invite and a member; everything by the address in the links.
    let log = std::fs::read_to_string(&host_log).unwrap();
    let token = log.split("token instead: ").nth(1).unwrap().chars().take_while(|c| c.is_ascii_hexdigit()).collect::<String>();
    let owner = Keypair::generate();
    let mut o = Session::open(&to(address), &owner, None, Some(token)).await.unwrap();
    let ServerResponse::ServerInfo { server_id: Some(sid), channels, .. } = o.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;
    let file = upload(&o, general, "note.txt", b"a file from before the move").await;
    assert!(matches!(o.ask(ServerRequest::SendMessage { channel_id: general, content: "before the move".into(), reply_to: None, attachment_ids: vec![file] }).await.unwrap(), ServerResponse::MessageSent { .. }));

    // The replica program joins with the very link the app makes, and pulls through the relay.
    let link = format!("farder://relay/{relay}/{}/{fp}/{}", hex::encode(address), signed_invite(&mut o, &owner, &sid).await);
    let rep = work.path().join("rep");
    let run = |invite: Option<&str>| {
        let bin = std::path::Path::new(env!("CARGO_BIN_EXE_farder-replica"));
        let mut c = std::process::Command::new(bin);
        c.arg("--once").arg("--dir").arg(&rep);
        if let Some(i) = invite { c.args(["--invite", i]); }
        let out = c.output().unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr))
    };
    let (code, said) = run(Some(&link));
    assert_eq!(code, 3, "waits for the owner: {said}");
    let (rkey, _) = load_or_create_key(&rep.join("replica.key")).unwrap();
    assert!(matches!(o.ask(ServerRequest::SetReplica { member: rkey.public_key(), enabled: true }).await.unwrap(), ServerResponse::Replicas { .. }));
    let (code, said) = run(None);
    assert_eq!(code, 0, "it remembers the link: {said}");
    assert!(said.contains("1 fetched") || said.contains("fetched 1") || std::fs::read_dir(rep.join("files")).is_ok_and(|mut d| d.next().is_some()), "the attachment came along: {said}");

    // The host is gone. The copy is on the relay under its OWN address, and the old one answers nobody.
    drop(o);
    let _ = host.kill(); let _ = host.wait();
    let copy_data = work.path().join("copy");
    let (mut copy, copy_log) = on_relay(relay, &rep.join("latest.db"), &copy_data, true).await;
    assert!(wait_for_log(&copy_log, "registered with relay", 15).await);
    let copy_id = identity_of(&copy_data);
    assert!(Session::open(&to(address), &owner, None, None).await.is_err(), "nobody answers under the old address yet");
    let mut c = Session::open(&to(copy_id), &owner, None, None).await.expect("the copy, by its own address");
    still_read_only(&mut c, general).await;

    // The owner makes it the host. Its people come in by the link they always had.
    let ServerResponse::PromotionInfo { host_key, head_event, address: brings, .. } = c.ask(ServerRequest::GetPromotionInfo).await.unwrap() else { panic!() };
    assert_eq!((host_key, brings), (hex::encode(copy_id), hex::encode(address)));
    let term = farder_crypto::host_term::HostTerm::sign(&owner, sid.clone(), 1, copy_id, vec![], head_event, now_secs());
    assert!(matches!(c.ask(ServerRequest::PromoteToHost { term }).await.unwrap(), ServerResponse::Ok));
    let mut m = None;
    for _ in 0..40 {
        if let Ok(s) = Session::open(&to(address), &rkey, None, None).await { m = Some(s); break; }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let mut m = m.unwrap_or_else(|| panic!("the old address leads nowhere: {}", std::fs::read_to_string(&copy_log).unwrap()));
    assert!(history_has(&mut m, general, "before the move").await);
    assert!(matches!(send(&mut m, general, "after the move").await, ServerResponse::MessageSent { .. }), "and it can be written to");

    // The old host is switched on again: it is refused its address, learns why, and only reads from now on. Nobody is moved back.
    let (mut old, old_log) = on_relay(relay, &host_db, &host_data, false).await;
    assert!(wait_for_log(&old_log, "REPLACED", 20).await, "{}", std::fs::read_to_string(&old_log).unwrap());
    let mut again = Session::open(&to(address), &owner, None, None).await.unwrap();
    assert!(history_has(&mut again, general, "after the move").await, "the address still leads to the new host");

    // The new host is off. The old one is started again and still gets nobody, also after the relay was restarted.
    drop(c); drop(m); drop(again);
    let _ = copy.kill(); let _ = copy.wait();
    let _ = old.kill(); let _ = old.wait();
    let _ = relay_child.kill(); let _ = relay_child.wait();
    let (mut relay_child, _) = relay_in(relay_dir.path(), relay).await;
    let (mut old, old_log) = on_relay(relay, &host_db, &host_data, false).await;
    assert!(wait_for_log(&old_log, "another machine is the host of this server now", 20).await, "{}", std::fs::read_to_string(&old_log).unwrap());
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(Session::open(&to(address), &owner, None, None).await.is_err(), "the old host answers under the address of the new one");

    // The new host is started again as an ordinary server: the same.
    let (mut copy, copy_log) = on_relay(relay, &rep.join("latest.db"), &copy_data, false).await;
    assert!(wait_for_log(&copy_log, "took over", 15).await, "{}", std::fs::read_to_string(&copy_log).unwrap());
    let mut back = None;
    for _ in 0..40 {
        if let Ok(s) = Session::open(&to(address), &owner, None, None).await { back = Some(s); break; }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let mut back = back.expect("the address after a restart");
    assert!(matches!(send(&mut back, general, "and on it goes").await, ServerResponse::MessageSent { .. }));
    for c in [&mut old, &mut copy, &mut relay_child] { let _ = c.kill(); let _ = c.wait(); }
}

#[tokio::test]
async fn a_server_at_two_relays_stays_reachable_when_either_goes_down() {
    let (mut one, a, fa, _d1) = real_relay().await;
    let (mut two, b, fb, _d2) = real_relay().await;
    std::env::set_var("FARDER_RELAYS", format!("{a}/{fa},{b}/{fb}"));
    let work = tempfile::tempdir().unwrap();
    let data = work.path().join("host");
    let (mut host, log) = on_relays(&[a, b], &work.path().join("host.db"), &data, false).await;
    for r in [a, b] { assert!(wait_for_log(&log, &format!("registered with relay {r}"), 15).await, "{}", std::fs::read_to_string(&log).unwrap()); }
    let said = std::fs::read_to_string(&log).unwrap();
    let token = said.split("token instead: ").nth(1).unwrap().chars().take_while(|c| c.is_ascii_hexdigit()).collect::<String>();
    let owner = Keypair::generate();
    // The link names the first relay.
    let route = farder_replica::Route::Relay { addr: a, cert_fp: Some(hex::decode(&fa).unwrap()), id: identity_of(&data) };
    let mut o = Session::open(&route, &owner, None, Some(token)).await.unwrap();
    let ServerResponse::ServerInfo { channels, .. } = o.ask(ServerRequest::GetServerInfo).await.unwrap() else { panic!() };
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;
    assert!(matches!(send(&mut o, general, "over the first relay").await, ServerResponse::MessageSent { .. }));
    // The first relay is gone: the same link leads there over the second one.
    drop(o);
    let _ = one.kill(); let _ = one.wait();
    let mut o = tokio::time::timeout(Duration::from_secs(60), Session::open(&route, &owner, None, None)).await.expect("in time").expect("over the second relay");
    assert!(history_has(&mut o, general, "over the first relay").await);
    assert!(matches!(send(&mut o, general, "over the second relay").await, ServerResponse::MessageSent { .. }));
    std::env::remove_var("FARDER_RELAYS");
    for c in [&mut host, &mut two] { let _ = c.kill(); let _ = c.wait(); }
}

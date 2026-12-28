use anyhow::{Context, Result};
use clap::Parser;
use farder_server::{auth, connection, db, members, permissions, retention, state::ServerState, templates};
use quinn::Endpoint;
use std::net::SocketAddr;
use std::sync::Arc;
use tracing::info;

#[derive(Parser, Debug)]
#[command(name = "farder-server", about = "Farder community server")]
struct Args {
    #[arg(long, default_value = "0.0.0.0:4435")]
    bind: SocketAddr,
    /// The server's name. Saved in the database, so later starts (and a read-only copy made from the
    /// database) keep it without the flag; giving the flag again renames the server.
    #[arg(long)]
    name: Option<String>,
    #[arg(long, default_value = "farder-server.db")]
    db: String,
    #[arg(long, default_value = "blank")]
    template: String,
    #[arg(long, default_value = "3600")]
    retention_interval: u64,
    #[arg(long, default_value = "./files")]
    storage_dir: String,
    #[arg(long, default_value = "52428800")]
    max_file_size: u64,

    /// If set, run relay-only: register with this relay instead of binding a
    /// public listener (hides the server's IP).
    /// `farder` = the relays Farder comes with. Several (`--relay A --relay B`): it is reachable while at least one is up.
    #[arg(long)]
    relay: Vec<String>,

    /// Directory for the server's stable relay identity (server_id).
    #[arg(long, default_value = "./server-data")]
    data_dir: std::path::PathBuf,

    /// Keep automatic backups in this folder (a backup is a plain folder you can copy to
    /// another machine). One is made at start and then every --backup-interval seconds.
    #[arg(long)]
    backup_dir: Option<std::path::PathBuf>,
    /// Seconds between automatic backups (default 6 hours).
    #[arg(long, default_value = "21600")]
    backup_interval: u64,
    /// How many automatic backups to keep; older ones are deleted (default 14, minimum 1).
    #[arg(long, default_value = "14")]
    backup_keep: usize,
    /// Make ONE backup into this folder and exit. Safe to run while the server is running.
    #[arg(long)]
    backup_now: Option<std::path::PathBuf>,
    /// Restore the backup in this folder (verified first) over --db, --storage-dir and
    /// --data-dir, then exit. The server must not be running.
    #[arg(long)]
    restore_from: Option<std::path::PathBuf>,
    /// Check a copy of a server (`--check-copy <latest.db>`), print what it holds as one line of JSON, and exit. Fails when
    /// the file is damaged or its signed history does not hold up. The app runs this on every copy it fetches.
    #[arg(long)]
    check_copy: Option<std::path::PathBuf>,
    /// With --restore-from: replace an existing server. The old data is moved aside, not deleted.
    #[arg(long)]
    force: bool,
    /// Host-side owner reset, then exit: make this member (vk_ + 64 hex) the owner. For a
    /// server whose owner lost the account and has no recovery key. The server must be stopped.
    /// Takes a backup first, moves the old signed history aside (not deleted). Friends rejoin
    /// with a fresh invite; channels and plaintext messages stay. See docs/hosting-on-ubuntu.md.
    #[arg(long)]
    reset_owner: Option<String>,

    /// How many seconds a recovery-key takeover must wait before it can finish (default 72
    /// hours). The waiting period is what lets the real owner notice and react, so values
    /// under 24 hours are for testing only and are warned about at start.
    #[arg(long, default_value_t = farder_server::state::DEFAULT_RECOVERY_WAIT_SECS)]
    recovery_wait_secs: u64,

    /// How many destructive changes (deleting channels/categories/roles, kicking, banning, removing
    /// bots or webhooks) one account may make in 10 minutes before the server says "slow down" (default 5,
    /// 0 turns it off). Protects the server if an account is stolen. See crates/farder-server/src/brake.rs.
    #[arg(long, default_value_t = farder_server::brake::DEFAULT_BUDGET)]
    destructive_budget: usize,

    /// Serve a COPY of a server read-only (history and members; nothing can be sent or changed). For a
    /// replica's `latest.db` while the host is down. See docs/mesh-hosting-status.md.
    #[arg(long)]
    read_only: bool,

    /// With --relay: also listen on --bind, for the app on this computer that opened the copy.
    #[arg(long)]
    also_here: bool,

    /// With --read-only: stand in for the host. Ordinary messages are taken too, and kept in this file for the host. The copy
    /// given with --db is not touched; the server runs on a second one next to it. See docs/modules/stand-in.md.
    #[arg(long)]
    keep_messages: Option<std::path::PathBuf>,
}

/// The listener, and the fingerprint of its certificate.
fn make_server_endpoint(bind_addr: SocketAddr) -> Result<(Endpoint, farder_tls::Fingerprint)> {
    let certified = rcgen::generate_simple_self_signed(vec!["farder-server".to_string()])?;
    let cert_der = rustls::pki_types::CertificateDer::from(certified.cert.der().to_vec());
    let cert_fp = farder_tls::fingerprint(&cert_der);
    let key_der = rustls::pki_types::PrivateKeyDer::try_from(certified.key_pair.serialize_der())
        .map_err(|e| anyhow::anyhow!("key error: {}", e))?;
    let server_crypto = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)?;
    let mut server_config = quinn::ServerConfig::with_crypto(Arc::new(
        quinn::crypto::rustls::QuicServerConfig::try_from(server_crypto)?,
    ));
    // Enable QUIC datagrams (used by voice calls in v1).
    let mut transport = quinn::TransportConfig::default();
    transport.datagram_receive_buffer_size(Some(1 << 20));
    transport.datagram_send_buffer_size(1 << 20);
    server_config.transport_config(Arc::new(transport));
    Ok((Endpoint::server(server_config, bind_addr)?, cert_fp))
}

/// The name this server shows. A copy (`--read-only`) uses the name the host saved, so friends who fall
/// back to it still see the same server, and never writes. Otherwise the flag wins and is saved.
fn server_name(conn: &rusqlite::Connection, flag: Option<&str>, read_only: bool) -> Result<String> {
    let saved = db::get_setting(conn, "server_name")?;
    if read_only {
        return Ok(saved.or_else(|| flag.map(str::to_string)).unwrap_or_else(|| DEFAULT_NAME.to_string()));
    }
    let name = flag.map(str::to_string).or(saved).unwrap_or_else(|| DEFAULT_NAME.to_string());
    db::set_setting(conn, "server_name", &name)?;
    Ok(name)
}
const DEFAULT_NAME: &str = "My Farder Server";

async fn init_server(args: &Args) -> Result<(ServerState, bool)> {
    let conn = db::open_file(&args.db)?;
    let member_count: i64 = conn.query_row("SELECT count(*) FROM members", [], |row| row.get(0))?;
    let first_run = member_count == 0;
    // Nobody owns it yet, but it may have been started before: its roles and channels are there already.
    let empty: bool = conn.query_row("SELECT NOT EXISTS(SELECT 1 FROM roles)", [], |row| row.get(0))?;

    if first_run && empty {
        members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false)?;
        let builtin = templates::list_builtin_templates();
        let template = builtin.iter()
            .find(|t| t.template.name.to_lowercase().replace(' ', "-") == args.template)
            .or_else(|| builtin.iter().find(|t| t.template.name == "Blank"));
        if let Some(t) = template {
            templates::apply_template(&conn, t)?;
            info!("Applied template: {}", t.template.name);
        }
    }

    // This machine's own host identity (see `promotion.rs`). A database whose stored hosting term
    // names ANOTHER machine as host starts read-only even without `--read-only`: it was replaced.
    let identity = farder_server::promotion::own_identity(&conn, &args.data_dir)?;
    let read_only = args.read_only || farder_server::promotion::must_start_read_only(&conn, &identity)?;
    if read_only && !args.read_only {
        tracing::warn!("this database holds a hosting term that names another machine as the host, so it starts READ-ONLY");
    }
    let name = server_name(&conn, args.name.as_deref(), read_only)?;
    if !read_only {
        permissions::allow_voice_once(&conn)?;
    }
    let mut state = ServerState::new(conn, name, args.storage_dir.clone(), args.max_file_size);
    state.recovery_wait_secs = args.recovery_wait_secs;
    state.read_only.store(read_only, std::sync::atomic::Ordering::SeqCst);
    *state.host_identity.lock().unwrap() = Some(identity);
    state.brake = farder_server::brake::Brake::new(args.destructive_budget, farder_server::brake::DEFAULT_WINDOW_SECS);
    if args.recovery_wait_secs < 24 * 3600 {
        tracing::warn!(
            "the recovery takeover waiting period is only {} seconds; under 24 hours it gives the real owner little time to notice (fine for testing)",
            args.recovery_wait_secs
        );
    }
    if !first_run {
        // Detect owner: first member by joined_at
        let owner_key: Option<Vec<u8>> = {
            let db = state.db.lock().unwrap();
            db.query_row(
                "SELECT public_key FROM members WHERE banned = 0 AND revoked = 0 ORDER BY joined_at ASC LIMIT 1",
                [], |row| row.get(0),
            ).ok()
        };
        if let Some(key_bytes) = owner_key {
            if let Ok(arr) = <[u8; 32]>::try_from(key_bytes.as_slice()) {
                let pk = farder_crypto::identity::PublicKey::from_bytes(arr);
                *state.owner.write().await = Some(pk);
            }
        }
    }

    Ok((state, first_run))
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("failed to install rustls crypto provider");

    let mut args = Args::parse();
    if args.keep_messages.is_some() {
        anyhow::ensure!(args.read_only, "--keep-messages goes with --read-only");
        args.db = farder_server::stand_in::prepare(std::path::Path::new(&args.db))?.to_string_lossy().into_owned();
    }
    let args = args;

    // One-shot jobs that do not start the server.
    if let Some(copy) = &args.check_copy {
        println!("{}", serde_json::to_string(&farder_server::copy_check::check(copy)?)?);
        return Ok(());
    }
    if let Some(from) = &args.restore_from {
        let m = farder_server::backup::restore_backup(
            from,
            std::path::Path::new(&args.db),
            std::path::Path::new(&args.storage_dir),
            &args.data_dir,
            args.force,
        )?;
        info!("Restored the backup made at unix time {} ({} files). Start the server normally now.", m.created_at, m.files_count);
        return Ok(());
    }
    if let Some(key) = &args.reset_owner {
        let new_owner = farder_server::reset_owner::parse_member_key(key)?;
        let mut conn = db::open_file(&args.db)?;
        let pre = args.backup_dir.clone().unwrap_or_else(|| args.data_dir.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| std::path::PathBuf::from(".")).join("farder-pre-reset-backups"));
        let made = farder_server::backup::create_backup(&conn, std::path::Path::new(&args.storage_dir), &args.data_dir, &pre)?;
        info!("Backup made first: {}", made.display());
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
        let r = farder_server::reset_owner::reset_owner(&mut conn, &new_owner, args.force, now)?;
        info!("Owner reset. Old server history id {} moved aside ({} signed records kept in events_before_reset_{}). New history id {}.",
              r.old_server_id, r.events_moved_aside, now, r.new_server_id);
        info!("Start the server normally. The new owner may need to reconnect; other friends rejoin with a fresh invite.");
        return Ok(());
    }
    if let Some(out) = &args.backup_now {
        let conn = db::open_file(&args.db)?;
        let made = farder_server::backup::create_backup(&conn, std::path::Path::new(&args.storage_dir), &args.data_dir, out)?;
        let removed = farder_server::backup::prune(out, args.backup_keep)?;
        info!("Backup written to {} ({} older backup(s) removed)", made.display(), removed);
        println!("{}", made.display());
        return Ok(());
    }

    let (server_state, first_run) = init_server(&args).await?;

    // Mesh Rung 1: if a genesis already exists in the DB, rebuild the in-memory
    // LogState so the server is ready to validate/append events without waiting
    // for an owner-establish trigger.
    {
        let conn = server_state.db.lock().unwrap();
        if let Some(g) = farder_server::event_ingest::load_genesis(&conn)? {
            let ls = farder_server::event_ingest::build_log_state(&conn)?;
            *server_state.genesis.lock().unwrap() = Some(g);
            *server_state.log_state.lock().unwrap() = ls;
            // Re-derive the channel-class mirror from the log FIRST. The column is
            // only a mirror of an accepted `ChannelCreated`; this re-asserts it,
            // and refuses (rather than resolves) any disagreement that would WIDEN
            // a channel the DB currently treats as sealed. It runs before
            // `reconcile_messages` because the message choke point resolves class
            // from that very column: a drifted mirror would make the sealed derive
            // door refuse the rows it is there to rebuild.
            // NOT `unwrap_or(0)`. This pass is the thing that repairs a mirror
            // saying `plaintext` for a channel the log declares `e2ee`, and a
            // drifted mirror is exactly the fail-OPEN state: every server-authored
            // writer (SendMessage, webhooks, slash commands, the sweeper) resolves
            // the class from that column and would be waved into a sealed channel.
            // Swallowing the error boots a server whose repair silently did not
            // run. Refusing to start is the loud answer, and the only one
            // consistent with what `channel_class.rs` promises.
            let reclassed = farder_server::channel_class::reconcile_channel_classes(&conn)
                .context("channel-class mirror repair failed; refusing to start")?;
            if reclassed > 0 {
                tracing::info!(count = reclassed, "repaired drifted channel class mirrors from the event log");
            }
            // The `LogState` is handed in so deletions survive the restart: this
            // pass re-derives every log message lacking a row, and without the
            // fold's tombstones it would re-derive the deleted ones too (spec F2).
            // Also not swallowed: this pass carries the F2 guarantee that a
            // content-blind delete survives a restart. A silent failure here
            // resurrects deleted messages on the next boot with nothing in the
            // log to say it happened.
            let repaired = {
                let guard = server_state.log_state.lock().unwrap();
                farder_server::event_ingest::reconcile_messages(&conn, guard.as_ref())
                    .context("event-sourced message reconciliation failed; refusing to start")?
            };
            if repaired > 0 {
                tracing::info!("reconciled {} event-sourced messages missing from the view", repaired);
            }
            let repaired_att = farder_server::event_ingest::reconcile_attachments(&conn)
                .context("attachment reconciliation failed; refusing to start")?;
            if repaired_att > 0 {
                tracing::info!(count = repaired_att, "reconciled missing attachment rows from the event log");
            }
            let swept = farder_server::event_ingest::sweep_redacted_bytes(&conn, &server_state.storage_dir).unwrap_or(0);
            if swept > 0 { tracing::info!(count = swept, "swept bytes of already-redacted attachments"); }
            drop(conn);
        }
    }

    std::fs::create_dir_all(&args.storage_dir)?;
    let state = Arc::new(server_state);
    let read_only = state.is_read_only();

    if first_run {
        let setup_token = auth::generate_setup_token();
        let setup_hex = hex::encode(setup_token);
        info!("=== FIRST RUN ===");
        info!("The first user to connect will automatically become the server owner.");
        info!("For headless/remote setup, use this token instead: {}", setup_hex);
        *state.setup_token.lock().unwrap() = Some(setup_token);
    }

    // Automatic backups: one now, then one every --backup-interval seconds. They use their
    // own database connection (SQLite lets readers and the writer work side by side), so a
    // backup never makes the server wait.
    let backup_plan = args.backup_dir.clone().map(|dir| farder_server::promotion::BackupPlan {
        db_path: args.db.clone(),
        storage_dir: args.storage_dir.clone(),
        data_dir: args.data_dir.clone(),
        backup_dir: dir,
        every: std::time::Duration::from_secs(args.backup_interval.max(60)),
        keep: args.backup_keep,
    });
    // A read-only copy starts them only when it is promoted (see `promoted_hook`).
    let _backups = backup_plan.as_ref().filter(|_| !read_only).map(|p| p.start());

    // A read-only copy runs none of the background jobs that write (cleanup, bots, widgets), and SQLite
    // itself is told not to write, which is the guarantee: the copy cannot change.
    let (_retention, _bot_poller, _widget_sweeper, _session_sweeper);
    if let Some(file) = args.keep_messages.as_ref().filter(|_| read_only) {
        farder_server::stand_in::start(&state, file)?;
        info!("STANDING IN for the host: messages are taken and kept for it.");
    } else if read_only {
        state.db.lock().unwrap().pragma_update(None, "query_only", true)?;
        info!("READ-ONLY copy: history and members can be read; nothing can be sent or changed.");
        // If the owner promotes this copy (`PromoteToHost`), it starts the jobs a writable host runs.
        let start_jobs = farder_server::promotion::promoted_hook(&state, args.retention_interval, backup_plan, farder_server::sessions::SweepClock::default());
        let db = std::path::PathBuf::from(&args.db);
        *state.on_promoted.lock().unwrap() = Some(Box::new(move || {
            if let Err(e) = farder_server::copy_check::mark_as_host(&db) { tracing::error!("could not mark this copy as the host: {e}"); }
            start_jobs();
        }));
        // The replica installs each pull by renaming a new file over this path: follow it without a restart.
        farder_server::copy_reload::spawn_copy_watcher(Arc::clone(&state), args.db.clone());
    } else {
        _retention = Some(retention::spawn_retention_task(Arc::clone(&state), args.retention_interval));
        _bot_poller = Some(farder_server::bots::spawn_bot_poll_task(Arc::clone(&state)));
        _widget_sweeper = Some(farder_server::widgets::spawn_widget_sweeper(Arc::clone(&state)));
        // Only a writable host ends sessions (a read-only copy never does; promotion starts it).
        _session_sweeper = Some(farder_server::sessions::spawn_sweeper(Arc::clone(&state), farder_server::sessions::SweepClock::default()));
    }

    // Promotion step 4: while this server is the host, ask the copies that announced themselves whether
    // a newer hosting term exists (now, then every 10 minutes). Runs in the background: start-up never waits.
    let _copy_probe = farder_server::promotion::spawn_copy_probe(Arc::clone(&state));

    let mut others = None;
    if !args.relay.is_empty() {
        let server_key = Arc::new(farder_crypto::server_key::load_or_create(&args.data_dir)?);
        // Record the relay routing id (hex) so webhook URLs use the value the relay
        // routes by (NOT the mesh genesis).
        *state.relay_server_id.lock().unwrap() = Some(hex::encode(server_key.public_key().as_bytes()));
        let mut relays = Vec::new();
        for r in &args.relay {
            if r == "farder" { relays.extend(farder_protocol::default_relay::relays().into_iter().map(|(addr, _)| addr)); }
            else { relays.push(r.parse().with_context(|| format!("--relay {r}: not an ip:port"))?); }
        }
        info!("Relay-only mode: registering with {:?}", relays);
        if !args.also_here {
            farder_server::relay::serve_via_relays_until(state, &relays, server_key, farder_server::shutdown::requested()).await?;
            return Ok(());
        }
        let state = Arc::clone(&state);
        let (tell, told) = tokio::sync::oneshot::channel::<()>();
        // Those who came over the relay hear of the end like those who came here: both say goodbye.
        others = Some((tell, tokio::spawn(async move {
            if let Err(e) = farder_server::relay::serve_via_relays_until(state, &relays, server_key, async { let _ = told.await; }).await { tracing::warn!("not reachable for others any more: {e:#}"); }
        })));
    }

    let (endpoint, cert_fp) = make_server_endpoint(args.bind)?;
    info!("Server listening on {}", args.bind);

    let stop = farder_server::shutdown::requested();
    tokio::pin!(stop);
    loop {
        let incoming = tokio::select! {
            inc = endpoint.accept() => match inc {
                Some(inc) => inc,
                None => break,
            },
            _ = &mut stop => {
                info!("Stopping");
                let over_relay = async { if let Some((tell, task)) = others.take() { let _ = tell.send(()); let _ = task.await; } };
                tokio::join!(farder_server::shutdown::goodbye(&endpoint), over_relay);
                break;
            }
        };
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            match incoming.await {
                Ok(conn) => {
                    let remote = conn.remote_address();
                    info!("New connection from {}", remote);
                    if let Err(e) = connection::handle_connection(state, conn, cert_fp).await {
                        info!("Client {} disconnected: {}", remote, e);
                    }
                }
                Err(e) => tracing::warn!("Connection handshake failed: {}", e),
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn starting_again_before_anybody_owns_it_makes_no_second_everyone_role_or_channel() {
        let dir = std::env::temp_dir().join(format!("farder-unclaimed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = |n: &str| dir.join(n).to_str().unwrap().to_string();
        let args = Args::parse_from(["farder-server", "--db", &path("s.db"), "--data-dir", &path("id"), "--storage-dir", &path("files")]);
        let count = |state: &ServerState| -> (i64, i64) {
            let c = state.db.lock().unwrap();
            let n = |t: &str| c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0)).unwrap();
            (n("roles"), n("channels"))
        };
        let (state, first) = init_server(&args).await.unwrap();
        let made = count(&state);
        assert!(first && made.0 >= 1 && made.1 >= 1, "{made:?}");
        drop(state);
        let (state, first) = init_server(&args).await.unwrap();
        assert!(first, "it is still nobody's");
        assert_eq!(count(&state), made);
        drop(state);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

/// Information about a managed (locally-spawned) server.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ManagedServer {
    pub name: String,
    pub port: u16,
    pub data_dir: String,
    pub template: String,
    pub privacy: String, // "invite-only" or "open"
    #[serde(default)]
    pub relayed: bool,
}

/// How a spawned server is reached.
pub enum ServerMode {
    /// Bind a public UDP listener on `port`.
    Direct { port: u16 },
    /// Dial out to these relays and register (no local bind); the stable
    /// server_id lives in the data dir.
    Relay { relays: Vec<SocketAddr> },
}

/// Direct servers used to keep their key in `server-data` of the folder the app was started from (`old`). One that is there already takes it
/// along once, or it would be another server to those who know it.
fn bring_the_key(old: &std::path::Path, data_dir: &std::path::Path) {
    if !data_dir.join("server.db").exists() || data_dir.join("server_key").exists() { return; }
    for f in ["server_id.old", "server_id", "server_key"] {
        if old.join(f).exists() { if let Err(e) = std::fs::copy(old.join(f), data_dir.join(f)) { eprintln!("[server] {f} was not brought along: {e}"); } }
    }
}

/// Build the farder-server CLI args for the given mode. Pure (testable).
pub fn build_server_args(name: &str, template: &str, data_dir: &std::path::Path, mode: &ServerMode) -> Vec<String> {
    let db = data_dir.join("server.db").to_string_lossy().into_owned();
    let files = data_dir.join("files").to_string_lossy().into_owned();
    let mut args = vec![
        "--name".into(), name.to_string(),
        "--template".into(), template.to_string(),
        "--db".into(), db,
        "--storage-dir".into(), files,
        // Its key too: without this it goes into whatever folder the app was started from.
        "--data-dir".into(), data_dir.to_string_lossy().into_owned(),
    ];
    match mode {
        ServerMode::Direct { port } => {
            args.push("--bind".into());
            args.push(format!("0.0.0.0:{}", port));
        }
        ServerMode::Relay { relays } => {
            for r in relays { args.push("--relay".into()); args.push(r.to_string()); }
        }
    }
    args
}

/// Tracks all locally-spawned server processes.
pub struct ServerProcesses {
    children: Mutex<HashMap<u16, (ManagedServer, Child)>>,
}

impl ServerProcesses {
    pub fn new() -> Self {
        Self {
            children: Mutex::new(HashMap::new()),
        }
    }

    pub fn register(&self, info: ManagedServer, child: Child) {
        let port = info.port;
        self.children.lock().unwrap_or_else(|e| e.into_inner()).insert(port, (info, child));
    }

    pub fn list(&self) -> Vec<ManagedServer> {
        self.children.lock().unwrap_or_else(|e| e.into_inner()).values().map(|(info, _)| info.clone()).collect()
    }

    pub fn stop_all(&self) {
        let mut children = self.children.lock().unwrap_or_else(|e| e.into_inner());
        let mut all: Vec<Child> = children.drain().map(|(_port, (_info, child))| child).collect();
        end(&mut all);
    }
}

/// How long servers get to say goodbye (`farder_server::shutdown::GOODBYE` is 800 ms) before they are killed.
const PATIENCE: std::time::Duration = std::time::Duration::from_millis(1500);

/// Ends servers: closing their stdin asks them to tell everybody connected and stop (`server_command`), so nobody waits
/// for a dead line to time out. All are asked first and then waited for together.
fn end(children: &mut [Child]) {
    for child in children.iter_mut() { drop(child.stdin.take()); }
    let until = std::time::Instant::now() + PATIENCE;
    for child in children.iter_mut() {
        while matches!(child.try_wait(), Ok(None)) && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        if !matches!(child.try_wait(), Ok(Some(_))) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Ports given to servers of this run. One that just started has not bound its port yet, so it still looks free.
static GIVEN: Mutex<Vec<u16>> = Mutex::new(Vec::new());

/// The number a new server is listed under (`ServerProcesses`). It must be its own: a second server under the same number
/// would push the first one out of the list, and dropping it ends it (`server_command`).
/// Direct: its real port. Relayed: it binds nothing, so a plain counter, below every port a server could get.
fn new_number(relayed: bool, preferred: Option<u16>) -> Result<u16, String> {
    static NEXT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(1);
    if relayed { return Ok(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)); }
    let mut given = GIVEN.lock().unwrap_or_else(|e| e.into_inner());
    let port = pick_port(preferred, 4435, |p| !given.contains(&p) && port_is_free(p))
        .ok_or_else(|| "no available port found (tried 4435-4534)".to_string())?;
    given.push(port);
    Ok(port)
}

fn port_is_free(port: u16) -> bool {
    std::net::UdpSocket::bind(("0.0.0.0", port)).is_ok()
}

/// Choose a port: the one this server used last time if it is free (so a direct
/// server keeps the same address across restarts and the people who joined it can
/// still find it), otherwise the first free one from `start`.
pub fn pick_port(preferred: Option<u16>, start: u16, is_free: impl Fn(u16) -> bool) -> Option<u16> {
    if let Some(p) = preferred {
        if p != 0 && is_free(p) {
            return Some(p);
        }
    }
    (start..start.saturating_add(100)).find(|&port| is_free(port))
}

/// PowerShell that stops every `farder-server*` process whose command line names
/// `data_dir`. Windows has no `pgrep`; this is the equivalent. Pure so it can be
/// tested on any machine.
pub fn windows_reap_script(data_dir: &str) -> String {
    // The whole database path, so that cleaning up "Game" leaves "Game-2" running.
    let dir = format!(r"{}\server.db", data_dir.replace('\'', "''"));
    format!(
        "Get-CimInstance Win32_Process | Where-Object {{ $_.Name -like 'farder-server*' -and $_.CommandLine -and $_.CommandLine.IndexOf('{dir}', [System.StringComparison]::OrdinalIgnoreCase) -ge 0 }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue; Wait-Process -Id $_.ProcessId -Timeout 5 -ErrorAction SilentlyContinue }}"
    )
}

/// Stop leftover servers for a data directory (Windows). Best-effort.
#[cfg(windows)]
pub fn reap_orphans_windows(data_dir: &str) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &windows_reap_script(data_dir)])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Resolve the data directory for a server. Creates it if needed.
/// `<base>/<name>`, or `<name>-2`, `-3`, ... when a server lives there already: one that was removed from the list, or
/// another account's on this computer. A new server on top of it would take over its members and its address.
fn unused_dir(base: &std::path::Path, name: &str) -> PathBuf {
    let taken = |d: &PathBuf| d.join("server.db").exists() || d.join("server_id").exists();
    std::iter::once(base.join(name))
        .chain((2u32..).map(|n| base.join(format!("{name}-{n}"))))
        .find(|d| !taken(d))
        .expect("endless names")
}

pub fn server_data_dir(server_name: &str) -> Result<PathBuf, String> {
    let safe_name = server_name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect::<String>();
    // A separate copy of the app (FARDER_DATA) keeps its servers with its other data.
    let base = match std::env::var_os("FARDER_DATA") {
        Some(d) => PathBuf::from(d).join("hosted"),
        None => dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("farder").join("servers"),
    };
    let dir = unused_dir(&base, &safe_name);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("failed to create server data dir {:?}: {}", dir, e))?;
    let files_dir = dir.join("files");
    std::fs::create_dir_all(&files_dir)
        .map_err(|e| format!("failed to create files dir {:?}: {}", files_dir, e))?;
    Ok(dir)
}

/// Find the farder-server binary. Checks:
/// 1. Next to the current executable (sidecar location for production builds)
/// 2. The workspace target/debug directory (for dev builds)
/// 3. System PATH
fn find_server_binary() -> Result<PathBuf, String> {
    // Candidate file names next to the executable, most-specific first. On
    // Windows the binary carries a ".exe" suffix (EXE_SUFFIX); the Tauri sidecar
    // is named with the build target triple. We try every combination so the
    // binary is found whether it was placed with or without the suffix/triple
    // (a long-standing Windows bug: we only checked the suffix-less names, so on
    // Windows we never matched `farder-server-<triple>.exe` and fell through to a
    // stale PATH binary).
    let triple = env!("TARGET");
    let ext = std::env::consts::EXE_SUFFIX; // ".exe" on Windows, "" elsewhere
    let names = [
        format!("farder-server-{triple}{ext}"),
        format!("farder-server-{triple}"),
        format!("farder-server{ext}"),
        "farder-server".to_string(),
    ];

    // Check next to the current executable (the Tauri sidecar location).
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            for name in &names {
                let candidate = exe_dir.join(name);
                if candidate.exists() {
                    return Ok(candidate);
                }
            }
        }
    }

    // Check if farder-server is on PATH (Command resolves the platform suffix).
    if let Ok(output) = Command::new("farder-server").arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).status() {
        if output.success() {
            return Ok(PathBuf::from("farder-server"));
        }
    }

    Err("could not find the farder-server binary next to the app or on PATH. Build it (`cargo build -p farder-server`) and place the sidecar (see client/src-tauri/binaries/copy-sidecar.sh on Linux/macOS or copy-sidecar.ps1 on Windows).".to_string())
}

/// The installed app has no console, so without this Windows opens a black window for every hosted server.
fn server_command(bin: &std::path::Path) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(bin);
    // The server ends when this pipe closes: in `end`, and also when Farder is killed.
    cmd.stdin(Stdio::piped()).env("FARDER_STOP_WITH_STDIN", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // It passes the voices of a call on: a game that uses the whole processor would make holes in them.
        const ABOVE_NORMAL_PRIORITY_CLASS: u32 = 0x8000;
        cmd.creation_flags(CREATE_NO_WINDOW | ABOVE_NORMAL_PRIORITY_CLASS);
    }
    cmd
}

/// `farder_server::copy_check::CopyReport`, as `farder-server --check-copy` prints it.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct CopyReport {
    pub history_id: String,
    pub events: u64,
    /// The hosting term in it (`HostTerm::to_bytes`, hex).
    pub term: Option<String>,
    pub files: Vec<(u64, String)>,
}

/// Have the bundled server check a copy: undamaged, and a signed history that holds up. The app itself has no database code.
pub fn check_copy(path: &std::path::Path) -> Result<CopyReport, String> {
    let out = server_command(&find_server_binary()?).arg("--check-copy").arg(path)
        .stdin(Stdio::null()).output().map_err(|e| format!("could not check the copy: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(format!("the copy did not pass the check: {}", why.lines().last().unwrap_or("").trim_start_matches("Error: ")));
    }
    // The last line: a log line may come before it.
    String::from_utf8_lossy(&out.stdout).lines().rev().find_map(|l| serde_json::from_str(l).ok()).ok_or_else(|| "the check gave no answer".into())
}

/// A saved copy, shown read-only on this computer. Ends when dropped.
pub struct CopyServer { child: Child, port: u16 }

impl CopyServer {
    pub fn address(&self) -> String { format!("127.0.0.1:{}", self.port) }
    pub fn running(&mut self) -> bool { matches!(self.child.try_wait(), Ok(None)) }
}

impl Drop for CopyServer {
    fn drop(&mut self) { end(std::slice::from_mut(&mut self.child)); }
}

/// `dir` = a folder of `copies.rs`. `door`: the relays where the other members may read it too; none = this computer only.
/// It stands in for the host: messages people write there are kept in `keep` (docs/modules/stand-in.md).
pub fn serve_copy(dir: &std::path::Path, door: &[SocketAddr], keep: &std::path::Path) -> Result<CopyServer, String> {
    serve_read_only(&dir.join("latest.db"), &dir.join("files"), &reader_dir(dir), door, Some(keep))
}

/// Holds the key a copy is known by, always the same one: the others learn it while the host is still there.
pub fn reader_dir(dir: &std::path::Path) -> std::path::PathBuf { dir.join("reader") }

/// `data_dir` holds the key the copy is known by.
pub fn serve_read_only(db: &std::path::Path, files: &std::path::Path, data_dir: &std::path::Path, door: &[SocketAddr], keep: Option<&std::path::Path>) -> Result<CopyServer, String> {
    let port = std::net::UdpSocket::bind("127.0.0.1:0").and_then(|s| s.local_addr()).map_err(|e| e.to_string())?.port();
    let child = server_command(&find_server_binary()?)
        .arg("--read-only")
        .arg("--db").arg(db)
        .arg("--storage-dir").arg(files)
        .arg("--data-dir").arg(data_dir)
        .args(["--bind", &format!("127.0.0.1:{port}")])
        .args(keep.map(|k| [std::ffi::OsStr::new("--keep-messages"), k.as_os_str()]).into_iter().flatten())
        .args(if door.is_empty() { None } else { Some("--also-here") })
        .args(door.iter().flat_map(|r| ["--relay".to_string(), r.to_string()]))
        .stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().map_err(|e| format!("could not open the copy: {e}"))?;
    Ok(CopyServer { child, port })
}

/// The id of the server in this folder (its public key; the key is made if the server never had one).
pub fn server_id(data_dir: &str) -> Result<[u8; 32], String> {
    farder_crypto::server_key::load_or_create(std::path::Path::new(data_dir))
        .map(|k| *k.public_key().as_bytes())
        .map_err(|e| format!("the server's key: {e:#}"))
}

/// Spawn a farder-server process. `relay` = Some(relays) starts
/// it in relay mode (makes its key, dials the relay, no bind); None is a
/// direct server bound to a local port.
pub fn spawn_server(
    name: &str,
    template: &str,
    _privacy: &str,
    relay: Option<Vec<SocketAddr>>,
) -> Result<(ManagedServer, Child), String> {
    let relayed = relay.is_some();
    let port = new_number(relayed, None)?;
    let data_dir = server_data_dir(name)?;
    let server_bin = find_server_binary()?;

    let mode = match relay {
        Some(relays) => {
            // Made here, before the server starts, so the caller can read the id from the folder.
            server_id(&data_dir.to_string_lossy())?;
            ServerMode::Relay { relays }
        }
        None => ServerMode::Direct { port },
    };
    let args = build_server_args(name, template, &data_dir, &mode);

    let child = server_command(&server_bin)
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn farder-server at {:?}: {}", server_bin, e))?;

    let info = ManagedServer {
        name: name.to_string(),
        port,
        data_dir: data_dir.to_string_lossy().to_string(),
        template: template.to_string(),
        privacy: _privacy.to_string(),
        relayed,
    };
    Ok((info, child))
}

/// Spawn a server using an existing data directory (for restarting on app
/// relaunch). `relays` = Some respawns in relay mode (reuses the
/// existing key in the data dir); None is a direct server.
pub fn spawn_server_with_data_dir(
    name: &str,
    template: &str,
    data_dir: &str,
    relays: Option<Vec<SocketAddr>>,
    preferred_port: Option<u16>,
) -> Result<(ManagedServer, Child), String> {
    let relayed = relays.is_some();
    let port = new_number(relayed, preferred_port)?;
    let data_path = PathBuf::from(data_dir);
    let server_bin = find_server_binary()?;

    let mode = match relays {
        Some(relays) => ServerMode::Relay { relays },
        None => ServerMode::Direct { port },
    };
    if matches!(mode, ServerMode::Direct { .. }) { bring_the_key(std::path::Path::new("server-data"), &data_path); }
    let args = build_server_args(name, template, &data_path, &mode);

    let child = server_command(&server_bin)
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn farder-server at {:?}: {}", server_bin, e))?;

    let info = ManagedServer {
        name: name.to_string(),
        port,
        data_dir: data_dir.to_string(),
        template: template.to_string(),
        privacy: "invite-only".to_string(),
        relayed,
    };
    Ok((info, child))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;
    use std::path::Path;

    #[test]
    fn a_new_server_never_gets_a_folder_with_a_server_in_it() {
        let base = std::env::temp_dir().join(format!("farder-unused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(unused_dir(&base, "Game"), base.join("Game"));
        std::fs::create_dir_all(base.join("Game")).unwrap();
        assert_eq!(unused_dir(&base, "Game"), base.join("Game"), "an empty folder is fine");
        std::fs::write(base.join("Game/server.db"), b"x").unwrap();
        assert_eq!(unused_dir(&base, "Game"), base.join("Game-2"));
        std::fs::create_dir_all(base.join("Game-2")).unwrap();
        std::fs::write(base.join("Game-2/server_id"), b"x").unwrap();
        assert_eq!(unused_dir(&base, "Game"), base.join("Game-3"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn relay_mode_args_use_relay_and_data_dir_not_bind() {
        let addr: SocketAddr = "203.0.113.42:4433".parse().unwrap();
        let args = build_server_args("MyServer", "blank", Path::new("/tmp/s"), &ServerMode::Relay { relays: vec![addr, "203.0.113.43:4433".parse().unwrap()] });
        assert_eq!(args.iter().filter(|a| *a == "--relay").count(), 2, "at every relay");
        assert!(args.iter().any(|a| a == "--relay"));
        assert!(args.iter().any(|a| a == "203.0.113.42:4433"));
        assert!(args.iter().any(|a| a == "--data-dir"));
        assert!(!args.iter().any(|a| a == "--bind"), "relay mode must not bind a port");
    }

    #[test]
    fn no_two_servers_get_the_same_number() {
        // Nothing binds a port in between, as when Farder starts all its servers at once.
        let n = [new_number(true, None), new_number(false, None), new_number(false, None), new_number(true, None)].map(|n| n.unwrap());
        let again = new_number(false, Some(n[1])).unwrap();
        let all: std::collections::HashSet<u16> = n.iter().copied().chain([again]).collect();
        assert_eq!(all.len(), 5, "{n:?} {again}");
        assert!(n[0] < 1024 && n[1] >= 1024);
    }

    #[cfg(unix)]
    #[test]
    fn ending_asks_first_and_kills_what_does_not_listen() {
        let run = |script: &str| server_command(Path::new("sh")).args(["-c", script]).spawn().unwrap();
        // `cat` ends with its stdin, and then says so with its own exit code: it was not killed.
        let mut polite = [run("cat; exit 7")];
        let t0 = std::time::Instant::now();
        end(&mut polite);
        assert_eq!(polite[0].try_wait().unwrap().unwrap().code(), Some(7));
        assert!(t0.elapsed() < std::time::Duration::from_millis(1000));
        let mut deaf = [run("exec sleep 60"), run("exec sleep 60")];
        let t0 = std::time::Instant::now();
        end(&mut deaf);
        assert!(deaf.iter_mut().all(|c| c.try_wait().unwrap().is_some()));
        assert!(t0.elapsed() < PATIENCE * 2, "they are waited for together");
    }

    #[test]
    fn a_server_keeps_its_old_port_when_it_is_free() {
        assert_eq!(pick_port(Some(4440), 4435, |_| true), Some(4440));
        // Taken: fall back to the first free one from the start.
        assert_eq!(pick_port(Some(4440), 4435, |p| p != 4440 && p != 4435), Some(4436));
        // No preference, or a nonsense one, behaves as before.
        assert_eq!(pick_port(None, 4435, |_| true), Some(4435));
        assert_eq!(pick_port(Some(0), 4435, |_| true), Some(4435));
        assert_eq!(pick_port(None, 4435, |_| false), None);
    }

    #[test]
    fn the_windows_cleanup_script_names_the_folder_and_survives_quotes() {
        let s = windows_reap_script(r"C:\Users\O'Brien\farder\srv");
        assert!(s.contains(r"C:\Users\O''Brien\farder\srv\server.db'"), "{s}");
        assert!(s.contains("farder-server*"));
        assert!(s.contains("OrdinalIgnoreCase"));
    }

    #[test]
    fn direct_mode_args_bind_a_port() {
        let args = build_server_args("MyServer", "blank", Path::new("/tmp/s"), &ServerMode::Direct { port: 4435 });
        assert!(args.iter().any(|a| a == "--bind"));
        assert!(args.iter().any(|a| a == "0.0.0.0:4435"));
        assert!(!args.iter().any(|a| a == "--relay"));
        assert!(args.windows(2).any(|w| w == ["--data-dir", "/tmp/s"]));
    }

    #[test]
    fn a_direct_server_of_before_keeps_its_key_and_a_new_one_gets_its_own() {
        let t = tempfile::tempdir().unwrap();
        let (old, here, new) = (t.path().join("old"), t.path().join("here"), t.path().join("new"));
        for d in [&old, &here, &new] { std::fs::create_dir_all(d).unwrap(); }
        std::fs::write(old.join("server_key"), b"first").unwrap();
        bring_the_key(&old, &new);
        assert!(!new.join("server_key").exists());
        std::fs::write(here.join("server.db"), b"x").unwrap();
        bring_the_key(&old, &here);
        std::fs::write(old.join("server_key"), b"later").unwrap();
        bring_the_key(&old, &here);
        assert_eq!(std::fs::read(here.join("server_key")).unwrap(), b"first");
    }
}

/// Stop a locally-managed server by port.
/// Stop the server that runs from this folder, if one does.
pub fn stop_server_in(procs: &ServerProcesses, data_dir: &str) -> Result<(), String> {
    let port = procs.list().into_iter().find(|s| s.data_dir == data_dir).map(|s| s.port);
    port.map_or(Ok(()), |p| stop_server(procs, p))
}

pub fn stop_server(procs: &ServerProcesses, port: u16) -> Result<(), String> {
    let mut children = procs.children.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_info, child)) = children.remove(&port) {
        end(&mut [child]);
        GIVEN.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| *p != port);
    }
    Ok(())
}

use anyhow::{bail, Context, Result};
use clap::Parser;
use farder_program::{run, End};
use farder_replica::{invite_from_link, load_or_create_key, Session};
use serde_json::json;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;

/// Lets a program of your own take part in a Farder server. It writes one JSON line for each thing that happens, and reads one JSON
/// line for each thing to do. The first time, give it an invite link; after that the folder is enough.
#[derive(Parser)]
struct Args {
    /// An invite link of the server, needed only the first time.
    #[arg(long)]
    invite: Option<String>,
    /// Folder for this account: its key and which server it is on. One folder is one account; keep it private.
    #[arg(long, default_value = "farder-program")]
    dir: PathBuf,
    /// The name people see. It always has the mark BOT next to it.
    #[arg(long, default_value = "Program")]
    name: String,
    /// The line below its name.
    #[arg(long, default_value = "a program")]
    status: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    let a = Args::parse();
    let (known, joined) = (a.dir.join("server.link"), a.dir.join("joined"));
    let link = match (&a.invite, std::fs::read_to_string(&known)) {
        (Some(new), Ok(old)) if new.trim() != old.trim() && joined.exists() => bail!("the account in {} is on another server already: use another --dir", a.dir.display()),
        (Some(l), _) => l.clone(),
        (None, Ok(l)) => l,
        (None, Err(_)) => bail!("give --invite with an invite link the first time"),
    };
    let (Some(route), code) = invite_from_link(&link)? else { bail!("use the whole invite link, not only the code") };
    let (key, _) = load_or_create_key(&a.dir.join("account.key"))?;
    std::fs::write(&known, &link).with_context(|| format!("cannot write in {}", a.dir.display()))?;

    let (tx, mut commands) = tokio::sync::mpsc::channel(256);
    std::thread::spawn(move || for l in std::io::stdin().lock().lines() { match l { Ok(l) => if tx.blocking_send(l).is_err() { return }, Err(_) => return } });
    let (out, mut lines) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();
    let writer = tokio::task::spawn_blocking(move || while let Some(v) = lines.blocking_recv() {
        let mut o = std::io::stdout().lock();
        // Whoever read this is gone.
        if writeln!(o, "{v}").and_then(|_| o.flush()).is_err() { std::process::exit(0); }
    });

    let mut wait = 2;
    loop {
        let once = async {
            let first = !joined.exists();
            let mut s = Session::open(&route, &key, first.then(|| code.clone()), None).await?;
            if first { s.join_history(&key, &code).await?; std::fs::write(&joined, "")?; }
            wait = 2;
            run(s, farder_crypto::identity::Keypair::from_signing_key_bytes(key.signing_key_bytes()), (&a.name, &a.status), &mut commands, &out).await
        };
        match once.await {
            Ok(End::Quit) => break,
            Ok(End::Lost) => { let _ = out.send(json!({ "event": "offline", "why": "the connection was lost" })); }
            Err(e) => {
                let why = format!("{e:#}");
                let _ = out.send(json!({ "event": "offline", "why": why }));
                // Trying again changes nothing.
                if why.contains("refused this login") || why.contains("too old for programs") { drop(out); let _ = writer.await; std::process::exit(2); }
            }
        }
        tokio::time::sleep(Duration::from_secs(wait)).await;
        wait = (wait * 2).min(60);
    }
    drop(out);
    let _ = writer.await;
    Ok(())
}

//! Ending on purpose: say goodbye, so everybody connected knows at once. A server that is simply killed leaves them
//! waiting for the line to time out, up to a minute.

use std::time::Duration;

/// Set by Farder for the servers it runs: end when stdin closes. Farder holds the other end, so this also happens when
/// Farder itself is killed. An environment variable, not an argument: an older server ignores it instead of refusing to start.
pub const WITH_STDIN: &str = "FARDER_STOP_WITH_STDIN";

/// Longest a goodbye may take. Farder waits a little longer than this before it kills the server.
const GOODBYE: Duration = Duration::from_millis(800);

/// Resolves when this server should end: stdin closed (only with `WITH_STDIN`), Ctrl+C, or SIGTERM (`docker stop`).
pub async fn requested() {
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    if std::env::var_os(WITH_STDIN).is_some() {
        // A thread of its own: tokio's stdin would keep the program from ending.
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            let _ = tx.send(());
        });
    } else {
        std::mem::forget(tx);
    }
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => { s.recv().await; }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    let ctrl_c = async {
        if tokio::signal::ctrl_c().await.is_err() { std::future::pending::<()>().await }
    };
    tokio::select! {
        _ = rx => {}
        _ = term => {}
        _ = ctrl_c => {}
    }
}

/// Closes every connection of `endpoint` and waits, briefly, until the other sides know.
pub async fn goodbye(endpoint: &quinn::Endpoint) {
    endpoint.close(0u32.into(), b"server stopped");
    let _ = tokio::time::timeout(GOODBYE, endpoint.wait_idle()).await;
}

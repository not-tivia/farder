use crate::voice::MediaInboundDispatcher;
use farder_protocol::server::ServerResponse;
use quinn::{Connection, Endpoint, SendStream};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::sync::Arc;
use tokio::task::JoinHandle;

pub struct ServerConnection {
    pub endpoint: Endpoint,
    pub connection: Connection,
    pub send_stream: tokio::sync::Mutex<SendStream>,
    pub next_request_id: AtomicU32,
    pub pending_requests: Mutex<HashMap<u32, tokio::sync::oneshot::Sender<ServerResponse>>>,
    pub event_reader_handle: Mutex<Option<JoinHandle<()>>>,
    pub server_name: Mutex<String>,
    /// Dispatcher for inbound QUIC media datagrams; fed by the datagram recv
    /// loop spawned in commands.rs immediately after authentication.
    pub media_dispatcher: Arc<MediaInboundDispatcher>,
    /// Session token issued at login; presented on relay file-transfer streams.
    pub session_token: Vec<u8>,
    /// True if this connection is routed through a relay (so file streams need a
    /// RelayStreamRole::Session marker and voice is unavailable).
    pub relayed: bool,
    /// `Some(address)` when the host did not answer and this connection is to a backup address (a
    /// read-only saved copy): the app says so and keeps trying the host in the background. `commands::OWN_COPY` and
    /// `copy:<vk_...>` (`copies::FRIEND`, whose copy it is) are the two that are not an address.
    pub on_fallback: Mutex<Option<String>>,
    /// `Some(where the server moved)` when THIS machine is a host the owner has replaced (it holds a lower
    /// hosting term than one this app has seen). The app only reads from it: `bridge::send_request`
    /// refuses every request that is not `ServerRequest::is_read_only`.
    pub moved_to: Mutex<Option<String>>,
    /// The protocol version the server says it speaks (`NegotiateProtocol`); 1 until it has said so.
    pub server_version: AtomicU32,
    /// How many events of the outbox this copy has had over this connection (`outbox.rs`).
    pub outbox_sent: std::sync::atomic::AtomicUsize,
}

impl ServerConnection {
    /// Ends this connection for good, without the notice that it was lost: it was replaced, or the person left. Only dropping it is not
    /// enough, its reader keeps it alive, and a server serves every connection of a person: this app would get everything twice.
    /// Questions still open end now, not a minute later on top of whatever is next.
    pub fn end(&self, why: &[u8]) {
        if let Some(reader) = self.event_reader_handle.lock().unwrap().take() { reader.abort(); }
        self.connection.close(0u32.into(), why);
        self.pending_requests.lock().unwrap().clear();
    }

    /// Why nothing but reading may go over this line. Asked before anything is sent: what a person writes is not for a machine
    /// that cannot take it, least of all another member's.
    pub fn only_reads(&self) -> Option<String> {
        if let Some(to) = self.moved_to.lock().unwrap().as_ref() {
            return Some(format!("this server moved to a new host ({to}). This machine is the old host, so you can only read here; the app keeps trying the new host."));
        }
        let friend = self.on_fallback.lock().unwrap().as_ref().is_some_and(|f| f.starts_with(crate::copies::FRIEND));
        friend.then(|| "the host is off: only messages in ordinary channels can be sent, the rest waits until it is back.".to_string())
    }

    pub fn next_id(&self) -> u32 {
        self.next_request_id.fetch_add(1, Ordering::Relaxed)
    }
}

pub struct AppState {
    pub signing_key_bytes: Mutex<Option<[u8; 32]>>,
    pub servers: Mutex<HashMap<String, Arc<ServerConnection>>>,
    /// Serializes all device-chain critical sections (load → mutate → save)
    /// across the three commands that write the per-(server,device) state file.
    /// Must be tokio::sync::Mutex so it can be held across `.await` points.
    pub device_chain_lock: tokio::sync::Mutex<()>,
    /// The call that is on, for sending straight to the other person (`direct_call.rs`).
    pub direct_line: Mutex<Option<Arc<crate::direct_call::Line>>>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            signing_key_bytes: Mutex::new(None),
            servers: Mutex::new(HashMap::new()),
            device_chain_lock: tokio::sync::Mutex::new(()),
            direct_line: Mutex::new(None),
        }
    }

    pub fn get_server(&self, server_id: &str) -> Result<Arc<ServerConnection>, String> {
        let servers = self.servers.lock().map_err(|e| e.to_string())?;
        servers.get(server_id).cloned().ok_or_else(|| format!("not connected to {}", server_id))
    }
}

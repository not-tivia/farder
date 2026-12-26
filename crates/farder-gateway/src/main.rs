use anyhow::{bail, Result};
use clap::Parser;
use farder_gateway::{serve, GatewayConfig, Network, RelayRoute, Route};
use std::net::SocketAddr;

/// Browser gateway for guest links. Put a TLS-terminating web server (Caddy) in front of it so
/// browsers reach it as wss://.
#[derive(Parser)]
struct Args {
    /// Address to listen on for WebSocket connections (keep it on localhost behind Caddy).
    #[arg(long, default_value = "127.0.0.1:8480")]
    listen: SocketAddr,
    /// A server browsers may reach: name=host:port[,fp=<sha256 hex of its certificate>].
    /// A route without fp does NOT check the certificate: only for a server on this machine/LAN.
    #[arg(long = "route")]
    routes: Vec<String>,
    /// Reach servers registered at a relay: ip:port,fp=<sha256 hex of the relay's certificate>. The fingerprint
    /// is required. Then /ws/<the server's 64 hex character id> reaches it (a --route name wins over this).
    #[arg(long)]
    relay: Option<String>,
    /// Simultaneous connections allowed per client address.
    #[arg(long, default_value_t = 8)]
    max_per_ip: usize,
    /// The web server in front when it is not on localhost, e.g. Caddy in its own container: its network, such as
    /// 172.18.0.0/16. It is then believed about who the visitor is (X-Forwarded-For), so --max-per-ip counts visitors.
    #[arg(long)]
    trust_proxy: Option<Network>,
    /// Voice datagrams per second one browser connection may send; more are dropped.
    #[arg(long, default_value_t = 100)]
    datagram_rate: u32,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let args = Args::parse();
    let mut cfg = GatewayConfig { max_per_ip: args.max_per_ip, trust_proxy: args.trust_proxy, datagram_rate: args.datagram_rate, ..Default::default() };
    for r in &args.routes {
        let (name, rest) = r.split_once('=').ok_or_else(|| anyhow::anyhow!("route must look like name=host:port[,fp=hex]"))?;
        let mut parts = rest.split(',');
        let addr: SocketAddr = parts.next().unwrap().parse()?;
        let mut cert_fp = None;
        for p in parts {
            match p.strip_prefix("fp=") {
                Some(h) => cert_fp = Some(hex::decode(h)?),
                None => bail!("unknown route option {p}"),
            }
        }
        cfg.routes.insert(name.to_string(), Route { addr, cert_fp });
    }
    if let Some(r) = &args.relay {
        let (addr, rest) = r.split_once(',').ok_or_else(|| anyhow::anyhow!("--relay must look like ip:port,fp=<sha256 hex of the relay's certificate> (the fingerprint is required)"))?;
        let fp = rest.strip_prefix("fp=").ok_or_else(|| anyhow::anyhow!("--relay: expected fp=<hex> after the address"))?;
        let cert_fp = hex::decode(fp)?;
        if cert_fp.len() != 32 { bail!("--relay: the fingerprint is a SHA-256 (64 hex characters)"); }
        cfg.relay = Some(RelayRoute { addr: addr.parse()?, cert_fp });
    }
    if cfg.routes.is_empty() && cfg.relay.is_none() { bail!("give at least one --route name=host:port, or --relay"); }
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    tracing::info!("gateway listening on ws://{} for {} server(s)", args.listen, cfg.routes.len());
    serve(listener, cfg).await
}

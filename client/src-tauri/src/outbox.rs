//! What this person wrote while the host was off (docs/modules/stand-in.md).
//!
//! A copy that stands in for the host takes ordinary messages. They are signed events with their place in this device's chain,
//! so the host has to get them, in order, before anything newer. Every `SubmitEvent` of the app passes through `submit`, which
//! sees to that; nothing else may send one.

use crate::bridge::send_on;
use crate::device::DeviceState;
use crate::state::{AppState, ServerConnection};
use farder_crypto::event_log::{Event, EventCore, EventPayload};
use farder_crypto::held;
use farder_crypto::identity::Keypair;
use farder_protocol::server::{wait_before_writing, ServerRequest, ServerResponse};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{atomic::Ordering, Arc};
use tauri::{AppHandle, Emitter};

/// In seconds; nothing else can be sent to this server meanwhile.
const LONGEST_WAIT: u64 = 15;

fn folder(log: &str) -> Result<PathBuf, String> {
    DeviceState::validate_server_id(log)?;
    Ok(crate::commands::farder_data_dir().join("servers").join(log))
}

fn outbox(log: &str) -> Result<PathBuf, String> { folder(log).map(|f| f.join("outbox.held")) }

/// A message the host did not take. The words stay here until the person has seen them.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Refused { pub channel_id: u64, pub content: String, pub reason: String }

fn refused(log: &str) -> Result<Vec<Refused>, String> {
    Ok(std::fs::read(folder(log)?.join("refused.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default())
}

#[tauri::command]
pub fn get_refused_messages(log_server_id: String) -> Result<Vec<Refused>, String> { refused(&log_server_id) }

#[tauri::command]
pub fn forget_refused_messages(log_server_id: String) -> Result<(), String> {
    let _ = std::fs::remove_file(folder(&log_server_id)?.join("refused.json"));
    Ok(())
}

/// Send an event, after everything the other side has to know first. The caller holds `device_chain_lock`.
pub async fn submit(state: &AppState, conn: &ServerConnection, server_id: &str, event: Event) -> anyhow::Result<ServerResponse> {
    let copy = conn.on_fallback.lock().unwrap().is_some();
    if copy && !matches!(event.core.payload, EventPayload::MessagePosted { .. }) {
        anyhow::bail!("the host is off: this waits until it is back");
    }
    let log = event.core.server_id.clone();
    bring_up_to_date(state, conn, server_id, &log).await.map_err(|e| anyhow::anyhow!(e))?;
    if !copy { return send_on(conn, server_id, ServerRequest::SubmitEvent { event }).await; }
    // On disk first: when the answer gets lost, the copy may have it, and then it is part of the chain.
    let path = outbox(&log).map_err(|e| anyhow::anyhow!(e))?;
    if let Some(dir) = path.parent() { std::fs::create_dir_all(dir)?; }
    let before = held::read(&path)?;
    held::append(&path, &event)?;
    let answer = send_on(conn, server_id, ServerRequest::SubmitEvent { event }).await;
    match &answer {
        Ok(ServerResponse::EventAccepted { .. }) => { conn.outbox_sent.fetch_add(1, Ordering::Relaxed); }
        Ok(_) => held::replace(&path, &before)?,
        Err(_) => {}
    }
    answer
}

/// Give this machine what is in the outbox. A copy gets what it has not had on this connection; the host gets everything, and
/// then the outbox is empty. `Err`: the line broke, and nothing newer may be sent.
async fn bring_up_to_date(state: &AppState, conn: &ServerConnection, server_id: &str, log: &str) -> Result<(), String> {
    let path = outbox(log)?;
    let mut events = held::read(&path).map_err(|e| e.to_string())?;
    if events.is_empty() { return Ok(()); }
    let send = |event: Event| async move {
        match send_on(conn, server_id, ServerRequest::SubmitEvent { event }).await.map_err(|e| e.to_string())? {
            ServerResponse::EventAccepted { .. } => Ok(None),
            ServerResponse::Error { reason } => Ok(Some(reason)),
            other => Err(format!("unexpected response: {other:?}")),
        }
    };
    if conn.on_fallback.lock().unwrap().is_some() {
        for e in events.into_iter().skip(conn.outbox_sent.load(Ordering::Relaxed)) {
            // Refused: the new one after it will be too, and that answer is the one the person gets to see.
            if send(e).await?.is_some() { break; }
            conn.outbox_sent.fetch_add(1, Ordering::Relaxed);
        }
        return Ok(());
    }
    let mut no = Vec::new();
    let (mut at, mut signed_again) = (0, None);
    while at < events.len() {
        let Some(reason) = send(events[at].clone()).await? else { at += 1; continue };
        // Too many at once: the same one again in a moment. A long wait (slow mode) is a refusal; the person sees the words again.
        if let Some(secs) = wait_before_writing(&reason).filter(|s| *s <= LONGEST_WAIT) {
            tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
            continue;
        }
        // The host's chain ends somewhere else: put this one and the rest behind its end. Once; after that it is a refusal.
        let chain = farder_e2ee_client::TransportError::rejected(&reason).is_chain_refused() && signed_again != Some(at);
        if !chain {
            if let EventPayload::MessagePosted { channel_id, content, .. } = &events[at].core.payload {
                no.push(Refused { channel_id: *channel_id, content: content.clone(), reason: reason.trim_start_matches("event rejected: ").to_string() });
            }
            events.remove(at);
            note(log, &no)?; // before the event is gone from the outbox
        }
        signed_again = Some(at);
        let rest = events.split_off(at);
        events.extend(sign_again(state, conn, server_id, log, rest).await?);
        held::replace(&path, &events).map_err(|e| e.to_string())?;
        no.clear();
    }
    held::replace(&path, &[]).map_err(|e| e.to_string())
}

fn note(log: &str, new: &[Refused]) -> Result<(), String> {
    let mut all = refused(log)?;
    all.extend_from_slice(new);
    std::fs::write(folder(log)?.join("refused.json"), serde_json::to_vec(&all).unwrap()).map_err(|e| e.to_string())
}

/// These events behind what the host has of this device, in the same order, with the same words and time.
async fn sign_again(state: &AppState, conn: &ServerConnection, server_id: &str, log: &str, events: Vec<Event>) -> Result<Vec<Event>, String> {
    let seed = state.signing_key_bytes.lock().unwrap().ok_or("unlock your identity first")?;
    let (identity, device) = (Keypair::from_signing_key_bytes(&seed), crate::device::load_or_create_device_keypair(&seed)?);
    let id = farder_crypto::event_log::device_id(&device.public_key());
    let head = match send_on(conn, server_id, ServerRequest::GetOwnChainHead { device: id }).await.map_err(|e| e.to_string())? {
        ServerResponse::OwnChainHead { event: Some(e) } => e,
        _ => return Err("the host does not know this device".into()),
    };
    if let Some(left) = after(&events, &head) { return Ok(left); }
    let mut chain = farder_e2ee_client::ChainState { next_seq: 0, last_event_hash: None, lamport: 0 };
    if !farder_e2ee_client::adopt_own_chain_head(&farder_e2ee_client::Actor { device: &device, identity: &identity, log_server_id: log }, &mut chain, &head) {
        return Err("the host answered with an event that is not this device's".into());
    }
    let again = chain_again(events, &mut chain, &device);
    // This first: with an older note and newer events the next start would only do this once more.
    if let Some(mut ds) = DeviceState::load(log)? {
        (ds.next_seq, ds.last_event_hash, ds.lamport) = (chain.next_seq, chain.last_event_hash.clone(), chain.lamport);
        ds.save(log)?;
    }
    Ok(again)
}

/// What comes after `head`, when that is one of these: the host had them up to there already, and says so with a "chain refused" when it
/// is older than protocol version 7. Signing those again would give it every one of them twice.
fn after(events: &[Event], head: &Event) -> Option<Vec<Event>> {
    let hash = head.hash();
    events.iter().rposition(|e| e.hash() == hash).map(|i| events[i + 1..].to_vec())
}

fn chain_again(events: Vec<Event>, chain: &mut farder_e2ee_client::ChainState, device: &Keypair) -> Vec<Event> {
    let mut now_called = HashMap::new();
    events.into_iter().map(|old| {
        let was = old.hash();
        let mut payload = old.core.payload;
        // An answer to one of these: that one has another name now.
        if let EventPayload::MessagePosted { reply_to: Some(r), .. } = &mut payload { if let Some(n) = now_called.get(r) { *r = String::clone(n); } }
        let e = Event::sign(EventCore { seq: chain.next_seq, prev: chain.last_event_hash.clone(), lamport: chain.lamport + 1, payload, ..old.core }, device);
        chain.advance(&e);
        now_called.insert(was, e.hash());
        e
    }).collect()
}

/// After connecting. A copy gets this person's words at once, so the others there see them. The host first gets what somebody
/// here kept for others (`copies::hand_over`), in the order it was said; this person's own follow, unless they were in it.
pub fn after_connect(app: AppHandle, state: Arc<AppState>, server_id: String, log: String) {
    tokio::spawn(async move {
        let Ok(conn) = state.get_server(&server_id) else { return };
        if conn.moved_to.lock().unwrap().is_some() { return; }
        // Counted now: writing something during the wait below brings the outbox up to date too, and what is refused then counts as well.
        let had = refused(&log).map_or(0, |r| r.len());
        if conn.on_fallback.lock().unwrap().is_none() {
            crate::copies::hand_over(&conn, &server_id).await;
            if outbox(&log).is_ok_and(|p| p.exists()) { tokio::time::sleep(std::time::Duration::from_secs(8)).await; }
        }
        {
            let _chain = state.device_chain_lock.lock().await;
            if let Err(e) = bring_up_to_date(&state, &conn, &server_id, &log).await { eprintln!("[outbox] {server_id}: {e}"); }
        }
        tokio::spawn(crate::copies::share_held(Arc::clone(&state), Arc::clone(&conn), server_id.clone(), log.clone()));
        if refused(&log).map_or(0, |r| r.len()) > had { let _ = app.emit("held:refused", serde_json::json!({ "server_id": server_id })); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_again_the_words_keep_their_order_time_and_answers() {
        let (me, dev) = (Keypair::generate(), Keypair::generate());
        let say = |after: Option<&Event>, t: u64, text: &str, reply_to: Option<String>| Event::next(&dev, me.public_key(), "s".into(), after, 5, t, EventPayload::MessagePosted { channel_id: 1, content: text.into(), reply_to, attachments: vec![] });
        let head = say(None, 1, "known", None);
        let gone = say(Some(&head), 2, "refused", None);
        let one = say(Some(&gone), 3, "one", None);
        let two = say(Some(&one), 4, "two", Some(one.hash()));
        // The host had "one" from whoever kept it: only "two" is left to say, and it stays as it was signed.
        assert_eq!(after(&[one.clone(), two.clone()], &one).unwrap().iter().map(|e| e.hash()).collect::<Vec<_>>(), [two.hash()]);
        assert!(after(&[one.clone(), two.clone()], &two).unwrap().is_empty());
        assert!(after(&[one.clone(), two.clone()], &head).is_none());
        let mut chain = farder_e2ee_client::ChainState { next_seq: head.core.seq + 1, last_event_hash: Some(head.hash()), lamport: head.core.lamport };
        let new = chain_again(vec![one, two], &mut chain, &dev);
        assert_eq!((new[0].core.seq, new[0].core.prev.as_deref(), new[0].core.timestamp), (head.core.seq + 1, Some(head.hash().as_str()), 3));
        assert_eq!((new[1].core.seq, new[1].core.prev.as_deref(), new[1].core.timestamp), (head.core.seq + 2, Some(new[0].hash().as_str()), 4));
        assert!(matches!(&new[1].core.payload, EventPayload::MessagePosted { reply_to: Some(r), content, .. } if *r == new[0].hash() && content == "two"));
        assert!(new.iter().all(|e| e.verify(&dev.public_key()).is_ok()));
        assert_eq!((chain.next_seq, chain.last_event_hash), (new[1].core.seq + 1, Some(new[1].hash())));
    }
}

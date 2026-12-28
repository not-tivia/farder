//! A file of signed events waiting for the host (docs/modules/stand-in.md): what a stand-in took from others, and what an app
//! wrote that only a stand-in knows. Each event is on disk before anybody is told it was accepted.
//!
//! Layout: 4 bytes length (big endian), then the event as it was signed; one after the other.

use crate::event_log::Event;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

/// The events in the file, in the order they came. A last one that was cut off (power loss) does not count: it was never confirmed.
pub fn read(path: &Path) -> std::io::Result<Vec<Event>> { scan(path).map(|(events, _)| events) }

fn scan(path: &Path) -> std::io::Result<(Vec<Event>, u64)> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((vec![], 0)),
        Err(e) => return Err(e),
    };
    let (mut events, mut at) = (vec![], 0usize);
    while let Some(len) = bytes.get(at..at + 4) {
        let len = u32::from_be_bytes(len.try_into().unwrap()) as usize;
        let Some(event) = bytes.get(at + 4..(at + 4).saturating_add(len)).and_then(|b| Event::from_bytes(b).ok()) else { break };
        events.push(event);
        at += 4 + len;
    }
    Ok((events, at as u64))
}

/// Add one at the end, over whatever a cut-off write left there.
pub fn append(path: &Path, event: &Event) -> std::io::Result<()> {
    let end = scan(path)?.1;
    append_at(path, end, event).map(|_| ())
}

/// The same for a caller that knows where the good part ends. Returns the new end.
pub fn append_at(path: &Path, end: u64, event: &Event) -> std::io::Result<u64> {
    use std::io::{Seek, SeekFrom};
    let mut f = OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    f.set_len(end)?;
    f.seek(SeekFrom::Start(end))?;
    let one = framed(event);
    f.write_all(&one)?;
    f.sync_data()?;
    Ok(end + one.len() as u64)
}

/// Where the good part of the file ends.
pub fn end(path: &Path) -> std::io::Result<u64> { scan(path).map(|(_, end)| end) }

/// Put these in the place of what is there; none = no file.
pub fn replace(path: &Path, events: &[Event]) -> std::io::Result<()> {
    if events.is_empty() {
        return match std::fs::remove_file(path) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e), _ => Ok(()) };
    }
    let new = path.with_extension("new");
    let mut f = std::fs::File::create(&new)?;
    f.write_all(&events.iter().flat_map(framed).collect::<Vec<u8>>())?;
    f.sync_data()?;
    drop(f);
    std::fs::rename(&new, path)
}

fn framed(event: &Event) -> Vec<u8> {
    let b = event.to_bytes();
    let mut out = (b.len() as u32).to_be_bytes().to_vec();
    out.extend(b);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{event_log::EventPayload, identity::Keypair};

    #[test]
    fn events_come_back_in_order_and_a_cut_off_one_is_written_over() {
        let path = std::env::temp_dir().join(format!("farder-held-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let (me, dev) = (Keypair::generate(), Keypair::generate());
        let mut last = None;
        let e: Vec<Event> = (0..3).map(|i| {
            let e = Event::next(&dev, me.public_key(), "s".into(), last.as_ref(), i, 5, EventPayload::MessagePosted { channel_id: 1, content: format!("n{i}"), reply_to: None, attachments: vec![] });
            last = Some(e.clone());
            e
        }).collect();
        let hashes = |v: &[Event]| v.iter().map(|e| e.hash()).collect::<Vec<_>>();
        assert!(read(&path).unwrap().is_empty());
        append(&path, &e[0]).unwrap();
        append(&path, &e[1]).unwrap();
        let whole = std::fs::read(&path).unwrap();
        std::fs::write(&path, [&whole[..], &[0, 0, 1, 0, 7, 7]].concat()).unwrap();
        assert_eq!(hashes(&read(&path).unwrap()), hashes(&e[..2]));
        append(&path, &e[2]).unwrap();
        assert_eq!(hashes(&read(&path).unwrap()), hashes(&e));
        replace(&path, &e[1..]).unwrap();
        assert_eq!(hashes(&read(&path).unwrap()), hashes(&e[1..]));
        replace(&path, &[]).unwrap();
        assert!(!path.exists());
    }
}

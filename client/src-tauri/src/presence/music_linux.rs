//! What is playing, from the players themselves (MPRIS: Spotify, browsers, VLC and most others answer to it).
//! Only the title and the artist are read. See docs/modules/presence.md.

use farder_protocol::server::{Presence, PresenceKind};
use std::collections::HashMap;
use zbus::blocking::{fdo::DBusProxy, Connection, Proxy};
use zbus::zvariant::OwnedValue;

pub struct MusicSource;

impl super::PresenceSource for MusicSource {
    fn wanted(&self) -> bool { crate::commands::read_presence_music() }
    fn current(&self) -> Option<Presence> {
        // Waiting for an answer is not allowed on the thread that asks.
        std::thread::spawn(|| playing().ok().flatten()).join().ok().flatten()
    }
}

fn playing() -> zbus::Result<Option<Presence>> {
    let bus = zbus::blocking::connection::Builder::session()?.method_timeout(std::time::Duration::from_secs(1)).build()?;
    let mut names: Vec<_> = DBusProxy::new(&bus)?.list_names()?.into_iter().filter(|n| n.starts_with("org.mpris.MediaPlayer2.")).collect();
    names.sort();
    // One that does not answer must not hide the others.
    Ok(names.iter().find_map(|n| of(&bus, n.as_str()).ok().flatten()))
}

fn of(bus: &Connection, name: &str) -> zbus::Result<Option<Presence>> {
    let player = Proxy::new(bus, name, "/org/mpris/MediaPlayer2", "org.mpris.MediaPlayer2.Player")?;
    if player.get_property::<String>("PlaybackStatus")? != "Playing" { return Ok(None); }
    Ok(song(&player.get_property("Metadata")?))
}

fn song(about: &HashMap<String, OwnedValue>) -> Option<Presence> {
    let get = |k: &str| about.get(k).and_then(|v| v.try_clone().ok());
    let short = |s: String| s.trim().chars().take(200).collect::<String>();
    let title = short(String::try_from(get("xesam:title")?).ok()?);
    let artist = get("xesam:artist").and_then(|v| Vec::<String>::try_from(v).ok()).map(|a| short(a.join(", "))).filter(|a| !a.is_empty());
    (!title.is_empty()).then_some(Presence { kind: PresenceKind::Music, details: title, state: artist })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::Value;

    #[test]
    fn a_song_has_a_title_and_perhaps_an_artist() {
        let v = |v: Value<'static>| OwnedValue::try_from(v).unwrap();
        let mut m = HashMap::from([("xesam:artist".to_string(), v(Value::from(vec!["One", "Two"])))]);
        assert_eq!(song(&m), None);
        m.insert("xesam:title".into(), v(Value::from("  Tea  ")));
        assert_eq!(song(&m), Some(Presence { kind: PresenceKind::Music, details: "Tea".into(), state: Some("One, Two".into()) }));
        m.remove("xesam:artist");
        assert_eq!(song(&m).unwrap().state, None);
    }
}

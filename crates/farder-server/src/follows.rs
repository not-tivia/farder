//! Tells a channel about new videos on YouTube and about people who go live on Twitch (docs/modules/helpers.md).
//!
//! YouTube: the feed every channel has, which needs no account. Twitch: its official interface, with a key of whoever runs this server.
//! Only the server asks, so neither of them learns anything about the members. Both fail now and then for hours: nothing is said about that
//! in the channel, it is simply asked again.
use std::{sync::Arc, time::Duration};

use anyhow::{bail, Context, Result};
use farder_protocol::server::{FollowInfo, FollowService, NewFollow};
use rusqlite::{params, Connection, OptionalExtension};

use crate::{cards::{self, Answer}, db, events::BroadcastEvent, state::ServerState};

const MOST: i64 = 50;
const LONGEST: usize = 1000;
/// YouTube is asked for one channel at a time, each this often; Twitch for all at once, each round.
const YOUTUBE_EVERY: u64 = 10 * 60;
const ROUND: Duration = Duration::from_secs(60);
/// A video that is older than this when it turns up was hidden before, or its channel's feed was gone.
const FRESH: u64 = 2 * 86_400;
/// A stream that dropped and came back is the same evening.
const SAME_EVENING: u64 = 3600;
const LARGEST: usize = 2 * 1024 * 1024;

const YOUTUBE: &str = "https://www.youtube.com/feeds/videos.xml";
const TWITCH: &str = "https://api.twitch.tv/helix/streams";
const TWITCH_TOKEN: &str = "https://id.twitch.tv/oauth2/token";

pub struct Row { pub id: i64, pub service: FollowService, pub account: String, pub name: String, pub channel_id: u64, pub text: String, pub shorts: bool, pub since: u64, pub seen: Vec<String>, pub said_at: u64, pub looked_at: Option<u64>, pub trouble: Option<String> }

fn rows(conn: &Connection) -> Result<Vec<Row>> {
    let mut stmt = conn.prepare("SELECT id, service, account, name, channel_id, text, shorts, since, seen, said_at, looked_at, trouble FROM follows ORDER BY id")?;
    let mut found = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(r) = found.next()? {
        out.push(Row {
            id: r.get(0)?, service: if r.get::<_, String>(1)? == "twitch" { FollowService::Twitch } else { FollowService::YouTube }, account: r.get(2)?, name: r.get(3)?,
            channel_id: r.get::<_, i64>(4)? as u64, text: r.get(5)?, shorts: r.get(6)?, since: r.get::<_, i64>(7)? as u64, seen: serde_json::from_str(&r.get::<_, String>(8)?)?,
            said_at: r.get::<_, i64>(9)? as u64, looked_at: r.get::<_, Option<i64>>(10)?.map(|t| t as u64), trouble: r.get(11)?,
        });
    }
    Ok(out)
}

pub fn list(conn: &Connection) -> Result<Vec<FollowInfo>> {
    Ok(rows(conn)?.into_iter().map(|r| FollowInfo { id: r.id, service: r.service, account: r.account, name: r.name, channel_id: r.channel_id, text: r.text, shorts: r.shorts, looked_at: r.looked_at, trouble: r.trouble }).collect())
}

/// What somebody pasted, as the name the service knows: a channel id of YouTube, or a login of Twitch.
pub fn account_of(service: FollowService, pasted: &str) -> std::result::Result<String, String> {
    let s = pasted.trim().trim_end_matches('/');
    let last = |s: &str| s.split(['?', '#']).next().unwrap_or("").trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
    match service {
        FollowService::YouTube => {
            let id = match s.split_once("channel_id=") { Some((_, id)) => id.split('&').next().unwrap_or("").to_string(), None => match s.split_once("/channel/") { Some((_, rest)) => rest.split(['/', '?', '#']).next().unwrap_or("").to_string(), None => s.to_string() } };
            if id.len() == 24 && id.starts_with("UC") && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') { return Ok(id); }
            Err("that is not a channel ID of YouTube. It starts with UC and has 24 characters. On the channel's page: more, Share channel, Copy channel ID".into())
        }
        FollowService::Twitch => {
            let login = last(s).trim_start_matches('@').to_ascii_lowercase();
            if (3..=25).contains(&login.len()) && login.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') { return Ok(login); }
            Err("that is not a name on Twitch".into())
        }
    }
}

pub fn add(conn: &Connection, new: NewFollow, now: u64) -> Answer<()> {
    let account = match account_of(new.service, &new.account) { Ok(a) => a, Err(why) => return Ok(Err(why)) };
    let text = new.text.trim();
    if text.chars().count() > LONGEST { return Ok(Err(format!("a text can have at most {LONGEST} letters"))); }
    if !cards::open_to_the_server(conn, new.channel_id)? { return Ok(Err("the server can only write in an ordinary channel that is not encrypted".into())); }
    if new.service == FollowService::Twitch && twitch_key(conn)?.is_none() { return Ok(Err("Twitch needs a key first".into())); }
    let service = name_of(new.service);
    if conn.query_row("SELECT 1 FROM follows WHERE service = ?1 AND account = ?2 AND channel_id = ?3", params![service, account, new.channel_id as i64], |_| Ok(())).optional()?.is_some() { return Ok(Err("that channel is told about this one already".into())); }
    if conn.query_row("SELECT COUNT(*) FROM follows", [], |r| r.get::<_, i64>(0))? >= MOST { return Ok(Err(format!("this server follows {MOST} already: take one off first"))); }
    conn.execute(
        "INSERT INTO follows (service, account, name, channel_id, text, shorts, since) VALUES (?1, ?2, ?2, ?3, ?4, ?5, ?6)",
        params![service, account, new.channel_id as i64, text, new.shorts, now as i64],
    )?;
    Ok(Ok(()))
}

pub fn remove(conn: &Connection, id: i64) -> Result<bool> { Ok(conn.execute("DELETE FROM follows WHERE id = ?1", [id])? > 0) }

fn name_of(s: FollowService) -> &'static str { match s { FollowService::YouTube => "youtube", FollowService::Twitch => "twitch" } }

#[derive(Clone, PartialEq)]
pub struct Key { pub id: String, pub secret: String }

/// It never leaves the server again: not to an app, and not with a copy of the server (`snapshot.rs`).
pub fn twitch_key(conn: &Connection) -> Result<Option<Key>> {
    Ok(conn.query_row("SELECT client_id, secret FROM twitch_key", [], |r| Ok(Key { id: r.get(0)?, secret: r.get(1)? })).optional()?)
}

/// Two empty ones take it away.
pub fn set_twitch_key(conn: &Connection, id: &str, secret: &str) -> Answer<()> {
    let (id, secret) = (id.trim(), secret.trim());
    let fine = |s: &str| (10..=100).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric());
    if !(id.is_empty() && secret.is_empty() || fine(id) && fine(secret)) { return Ok(Err("a key of Twitch has a client ID and a client secret, both only letters and digits".into())); }
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM twitch_key", [])?;
    if !id.is_empty() { tx.execute("INSERT INTO twitch_key (client_id, secret) VALUES (?1, ?2)", params![id, secret])?; }
    tx.commit()?;
    Ok(Ok(()))
}

#[derive(Debug, Clone, PartialEq)]
pub struct News { pub id: String, pub name: String, pub title: String, pub link: String, pub game: String, pub at: u64 }

/// The entries of a feed of YouTube, newest first, and the name of its channel. Enough XML for that: the feed escapes every `<` in a text.
pub fn read_feed(xml: &str) -> Option<(String, Vec<News>)> {
    let part = |s: &str, tag: &str| -> Option<String> {
        let rest = &s[s.find(&format!("<{tag}>"))? + tag.len() + 2..];
        Some(plain(&rest[..rest.find(&format!("</{tag}>"))?]))
    };
    if !xml.contains("<feed") { return None; }
    let mut parts = xml.split("<entry>");
    let name = part(parts.next()?, "title")?;
    let news = parts.filter_map(|e| {
        let id = part(e, "yt:videoId")?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') { return None; }
        let short = e.contains(&format!("youtube.com/shorts/{id}\""));
        Some(News {
            link: if short { format!("https://www.youtube.com/shorts/{id}") } else { format!("https://www.youtube.com/watch?v={id}") },
            title: part(e, "title")?, at: seconds(&part(e, "published")?)?, name: name.clone(), id, game: String::new(),
        })
    }).collect();
    Some((name, news))
}

fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s.trim();
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.char_indices().take(12).find(|(_, c)| *c == ';').map(|(i, _)| i);
        let known = end.and_then(|end| Some((end, match &rest[1..end] {
            "amp" => '&', "lt" => '<', "gt" => '>', "quot" => '"', "apos" => '\'',
            code => char::from_u32(match code.strip_prefix("#x") { Some(h) => u32::from_str_radix(h, 16).ok()?, None => code.strip_prefix('#')?.parse().ok()? })?,
        })));
        match known { Some((end, c)) => { out.push(c); rest = &rest[end + 1..]; } None => { out.push('&'); rest = &rest[1..]; } }
    }
    out + rest
}

/// `2026-12-27T16:00:27+00:00` or `...Z`: both services always give it in this zone.
fn seconds(t: &str) -> Option<u64> {
    let t = t.strip_suffix("+00:00").or_else(|| t.strip_suffix('Z'))?;
    let (date, time) = t.split_once('T')?;
    let n = |s: &str| s.parse::<i64>().ok();
    let mut d = date.splitn(3, '-').map(n);
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut c = time.split('.').next()?.splitn(3, ':').map(n);
    let (h, min, s) = (c.next()??, c.next()??, c.next()??);
    if !(1970..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&day) || !(0..24).contains(&h) || !(0..60).contains(&min) || !(0..=60).contains(&s) { return None; }
    // Days since 1970, with a year that begins in March so that the odd day is its last.
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day - 1 - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + min * 60 + s).ok()
}

/// Who is live now, from an answer of Twitch.
pub fn read_streams(answer: &serde_json::Value) -> Option<Vec<(String, News)>> {
    Some(answer.get("data")?.as_array()?.iter().filter_map(|s| {
        let get = |k: &str| s.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
        let login = get("user_login").to_ascii_lowercase();
        if account_of(FollowService::Twitch, &login).ok().as_ref() != Some(&login) || get("type") != "live" { return None; }
        Some((login.clone(), News { id: get("id"), name: get("user_name"), title: get("title"), game: get("game_name"), link: format!("https://www.twitch.tv/{login}"), at: seconds(&get("started_at"))? }))
    }).collect())
}

fn words(row: &Row, n: &News) -> String {
    let short = |s: &str| s.chars().take(300).collect::<String>();
    let usual = match row.service { FollowService::YouTube => "{name} has a new video: {title}\n{link}", FollowService::Twitch => "{name} is live: {title}\n{link}" };
    crate::helpers::with_words(if row.text.is_empty() { usual } else { &row.text }, &[("{name}", &short(&n.name)), ("{title}", &short(&n.title)), ("{game}", &short(&n.game)), ("{link}", &n.link)])
}

/// Says what is new, and remembers it in the same transaction: each thing once, whatever happens.
fn tell(conn: &Connection, row: &Row, name: &str, news: Vec<News>, now: u64) -> Result<Vec<BroadcastEvent>> {
    let tx = conn.unchecked_transaction()?;
    let mut new: Vec<News> = news.into_iter().filter(|n| !row.seen.contains(&n.id)).collect();
    new.sort_by_key(|n| n.at);
    let mut seen = row.seen.clone();
    seen.extend(new.iter().map(|n| n.id.clone()));
    let seen = &seen[seen.len().saturating_sub(100)..];
    new.retain(|n| match row.service {
        FollowService::YouTube => n.at >= row.since.max(now.saturating_sub(FRESH)) && (row.shorts || !n.link.contains("/shorts/")),
        // Live already when it was added: that is not news.
        FollowService::Twitch => n.at >= row.since && now >= row.said_at.saturating_add(SAME_EVENING),
    });
    // Nothing to write down each minute.
    if new.is_empty() && seen.len() == row.seen.len().min(100) && row.trouble.is_none() && row.name == name && row.looked_at.is_some_and(|t| now < t + 600) { return Ok(vec![]); }
    let (mut events, mut said_at) = (Vec::new(), row.said_at);
    if cards::open_to_the_server(&tx, row.channel_id)? {
        for n in &new[new.len().saturating_sub(3)..] { let id = cards::say(&tx, row.channel_id, &words(row, n), "Farder")?; events.push(cards::shown(&tx, id)?); said_at = now; }
        tx.execute("UPDATE follows SET seen = ?2, name = ?3, said_at = ?4, looked_at = ?5, trouble = NULL WHERE id = ?1", params![row.id, serde_json::to_string(seen)?, name.chars().take(100).collect::<String>(), said_at as i64, now as i64])?;
    } else {
        tx.execute("UPDATE follows SET trouble = 'its channel is gone or encrypted' WHERE id = ?1", [row.id])?;
    }
    tx.commit()?;
    Ok(events)
}

fn failed(conn: &Connection, id: i64, why: &str) -> Result<()> { conn.execute("UPDATE follows SET trouble = ?2 WHERE id = ?1", params![id, why])?; Ok(()) }

async fn body(resp: reqwest::Response) -> Result<String> {
    let mut resp = resp;
    let mut all = Vec::new();
    while let Some(c) = resp.chunk().await? { if all.len() + c.len() > LARGEST { bail!("the answer is too large"); } all.extend_from_slice(&c); }
    Ok(String::from_utf8(all)?)
}

/// Where the services are. Another place only in tests, and in a test build with `FARDER_TEST_SERVICES`.
#[derive(Clone)]
pub struct Places { pub youtube: String, pub twitch: String, pub token: String }

impl Places {
    pub fn real() -> Places {
        #[cfg(debug_assertions)]
        if let Ok(at) = std::env::var("FARDER_TEST_SERVICES") { return Places::at(&at); }
        Places { youtube: YOUTUBE.into(), twitch: TWITCH.into(), token: TWITCH_TOKEN.into() }
    }
    pub fn at(base: &str) -> Places { Places { youtube: format!("{base}/feed"), twitch: format!("{base}/streams"), token: format!("{base}/token") } }
}

pub struct Watcher { http: reqwest::Client, places: Places, token: Option<(Key, String)>, next: std::collections::HashMap<String, u64>, quiet_until: u64 }

impl Watcher {
    pub fn new(places: Places) -> Result<Watcher> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(15)).redirect(reqwest::redirect::Policy::none()).user_agent("farder-server").build()?;
        Ok(Watcher { http, places, token: None, next: Default::default(), quiet_until: 0 })
    }

    /// One look at everything whose turn it is. No lock is held while the services are asked.
    pub async fn look(&mut self, state: &Arc<ServerState>, now: u64) -> Result<Vec<BroadcastEvent>> {
        let (all, key) = { let conn = state.db.lock().unwrap(); (rows(&conn)?, twitch_key(&conn)?) };
        let mut events = Vec::new();
        self.next.retain(|a, _| all.iter().any(|r| r.account == *a));
        let mut feeds: Vec<String> = all.iter().filter(|r| r.service == FollowService::YouTube).map(|r| r.account.clone()).collect();
        feeds.sort(); feeds.dedup();
        for account in feeds {
            if self.next.get(&account).is_some_and(|t| now < *t) { continue; }
            self.next.insert(account.clone(), now + YOUTUBE_EVERY);
            let found = self.feed(&account).await;
            let conn = state.db.lock().unwrap();
            // Read again: it may have been taken off meanwhile.
            for row in rows(&conn)?.iter().filter(|r| r.service == FollowService::YouTube && r.account == account) {
                match &found { Ok((name, news)) => events.extend(tell(&conn, row, name, news.clone(), now)?), Err(why) => failed(&conn, row.id, why)? }
            }
        }
        let mut logins: Vec<String> = all.iter().filter(|r| r.service == FollowService::Twitch).map(|r| r.account.clone()).collect();
        logins.sort(); logins.dedup();
        if !logins.is_empty() && now >= self.quiet_until {
            let found = match key { Some(key) => self.live(&key, &logins).await, None => Err("the key of Twitch is gone".into()) };
            if found.is_err() { self.quiet_until = now + 5 * 60; }
            let conn = state.db.lock().unwrap();
            for row in rows(&conn)?.iter().filter(|r| r.service == FollowService::Twitch && logins.contains(&r.account)) {
                match &found {
                    Ok(live) => {
                        let theirs: Vec<News> = live.iter().filter(|(l, _)| *l == row.account).map(|(_, n)| n.clone()).collect();
                        let name = theirs.first().map_or(row.name.clone(), |n| n.name.clone());
                        // While it lasts, so that an hour without a stream has to pass before the next is news.
                        let going_on = theirs.iter().any(|n| row.seen.contains(&n.id));
                        events.extend(tell(&conn, row, &name, theirs, now)?);
                        if going_on && now >= row.said_at + 600 { conn.execute("UPDATE follows SET said_at = ?2 WHERE id = ?1", params![row.id, now as i64])?; }
                    }
                    Err(why) => failed(&conn, row.id, why)?,
                }
            }
        }
        Ok(events)
    }

    async fn feed(&self, account: &str) -> std::result::Result<(String, Vec<News>), String> {
        let ask = async {
            let resp = self.http.get(&self.places.youtube).query(&[("channel_id", account)]).send().await?;
            let status = resp.status();
            Ok::<_, anyhow::Error>((status, if status.is_success() { body(resp).await? } else { String::new() }))
        };
        match ask.await {
            Ok((s, _)) if s == 404 => Err("YouTube does not know this channel, or its feed is not working just now".into()),
            Ok((s, text)) if s.is_success() => read_feed(&text).ok_or_else(|| "YouTube answered something else".to_string()),
            Ok((s, _)) => Err(format!("YouTube answered {}", s.as_u16())),
            Err(_) => Err("YouTube could not be reached".into()),
        }
    }

    async fn live(&mut self, key: &Key, logins: &[String]) -> std::result::Result<Vec<(String, News)>, String> {
        // A token that has run out is refused once; then with a new one.
        for _ in 0..2 {
            let token = match &self.token { Some((k, t)) if k == key => t.clone(), _ => { let t = self.new_token(key).await?; self.token = Some((key.clone(), t.clone())); t } };
            let who: Vec<(&str, &str)> = logins.iter().map(|l| ("user_login", l.as_str())).collect();
            let resp = self.http.get(&self.places.twitch).query(&who).bearer_auth(&token).header("Client-Id", &key.id).send().await.map_err(|_| "Twitch could not be reached")?;
            let status = resp.status();
            if status == 401 { self.token = None; continue; }
            if !status.is_success() { return Err(format!("Twitch answered {}", status.as_u16())); }
            let text = body(resp).await.map_err(|_| "Twitch could not be reached")?;
            return serde_json::from_str(&text).ok().and_then(|v| read_streams(&v)).ok_or_else(|| "Twitch answered something else".into());
        }
        Err("Twitch does not accept the key".into())
    }

    async fn new_token(&self, key: &Key) -> std::result::Result<String, String> {
        let ask = async {
            let resp = self.http.post(&self.places.token).form(&[("client_id", key.id.as_str()), ("client_secret", key.secret.as_str()), ("grant_type", "client_credentials")]).send().await?;
            let status = resp.status();
            if status.is_client_error() { return Ok(None); }
            if !status.is_success() { bail!("no answer"); }
            let v: serde_json::Value = serde_json::from_str(&body(resp).await?)?;
            Ok::<_, anyhow::Error>(Some(v["access_token"].as_str().context("no token")?.to_string()))
        };
        // Nothing of the error itself: the address or the form could be in it.
        match ask.await { Ok(Some(t)) => Ok(t), Ok(None) => Err("Twitch does not accept the key".into()), Err(_) => Err("Twitch could not be reached".into()) }
    }
}

pub fn spawn(state: Arc<ServerState>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut watcher = match Watcher::new(Places::real()) { Ok(w) => w, Err(e) => { tracing::warn!("alerts cannot start: {e}"); return; } };
        loop {
            match watcher.look(&state, db::now()).await {
                Ok(events) => for e in events { crate::connection::broadcast_event(&state, e.target, e.event).await; },
                Err(e) => tracing::warn!("alerts failed: {e}"),
            }
            // Something was added: look at once.
            tokio::select! { _ = tokio::time::sleep(ROUND) => {}, _ = state.follows_changed.notified() => {} }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use farder_protocol::server::{ChannelType, ServerEvent};
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const UC: &str = "UC0123456789abcdefghij-_";
    // 2026-12-27T16:00:27Z
    const T: u64 = 1_798_387_227;

    fn feed(videos: &[(&str, &str, &str, bool)]) -> String {
        let entries: String = videos.iter().map(|(id, title, at, short)| format!(
            "<entry>\n<id>yt:video:{id}</id>\n<yt:videoId>{id}</yt:videoId>\n<title>{title}</title>\n<link rel=\"alternate\" href=\"https://www.youtube.com/{}{id}\"/>\n<author><name>Somebody</name></author>\n<published>{at}</published>\n<updated>{at}</updated>\n<media:group><media:title>{title}</media:title></media:group>\n</entry>\n",
            if *short { "shorts/" } else { "watch?v=" })).collect();
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<feed xmlns:yt=\"x\">\n<title>Tom &amp; Jerry</title>\n<published>2010-01-01T00:00:00+00:00</published>\n{entries}</feed>")
    }

    #[test]
    fn times_and_texts_are_read_as_the_services_write_them() {
        assert_eq!(seconds("2026-12-27T16:00:27+00:00"), Some(T));
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2028-02-29T23:59:59Z").unwrap() + 1, seconds("2028-03-01T00:00:00Z").unwrap());
        for bad in ["", "2026-12-27", "2026-13-27T16:00:27Z", "2026-12-27T16:00:27+02:00", "xT1:2:3Z"] { assert_eq!(seconds(bad), None, "{bad}"); }
        assert_eq!(plain("a &lt;b&gt; &amp;amp; &#39;c&#x27; &quot; & d &nonsense; \u{e9}&"), "a <b> &amp; 'c' \" & d &nonsense; \u{e9}&");
        let (name, news) = read_feed(&feed(&[("abc-_1", "One &amp; two", "2026-12-27T16:00:27+00:00", false), ("short1", "S", "2026-12-26T16:00:27+00:00", true), ("bad id", "x", "2026-12-26T16:00:27+00:00", false)])).unwrap();
        assert_eq!((name.as_str(), news.len()), ("Tom & Jerry", 2));
        assert_eq!((news[0].title.as_str(), news[0].at, news[0].link.as_str()), ("One & two", T, "https://www.youtube.com/watch?v=abc-_1"));
        assert_eq!(news[1].link, "https://www.youtube.com/shorts/short1");
        assert!(read_feed("<html>sorry</html>").is_none());
    }

    #[test]
    fn what_people_paste_becomes_the_name_the_service_knows() {
        let y = |s: &str| account_of(FollowService::YouTube, s);
        for s in [UC.to_string(), format!(" https://www.youtube.com/channel/{UC}/videos?x=1 "), format!("https://www.youtube.com/feeds/videos.xml?channel_id={UC}&a=b")] { assert_eq!(y(&s).as_deref(), Ok(UC), "{s}"); }
        for s in ["", "https://www.youtube.com/@somebody", "UCshort", "UC0123456789abcdefghij&x"] { assert!(y(s).is_err(), "{s}"); }
        let t = |s: &str| account_of(FollowService::Twitch, s);
        for s in ["Some_Body", "@some_body", "https://www.twitch.tv/some_body?x=1", "twitch.tv/some_body/"] { assert_eq!(t(s).as_deref(), Ok("some_body"), "{s}"); }
        for s in ["", "a b", "x", "a&user_login=b"] { assert!(t(s).is_err(), "{s}"); }
    }

    /// A little server in the place of both services. It answers what `says` holds, and writes down what it was asked.
    #[derive(Default)]
    struct Fake { feed: String, streams: String, token: String, asked: Vec<String> }

    async fn fake() -> (Places, Arc<Mutex<Fake>>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (at, says) = (format!("http://{}", l.local_addr().unwrap()), Arc::new(Mutex::new(Fake::default())));
        let s = says.clone();
        tokio::spawn(async move {
            while let Ok((mut c, _)) = l.accept().await {
                let mut got = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let n = c.read(&mut buf).await.unwrap_or(0);
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).to_string();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else { if n == 0 { break } else { continue } };
                    let length = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ").and_then(|n| n.parse::<usize>().ok())).unwrap_or(0);
                    if body.len() >= length || n == 0 { break; }
                }
                let asked = String::from_utf8_lossy(&got).to_string();
                let answer = { let mut s = s.lock().unwrap(); s.asked.push(asked.clone()); if asked.contains(" /feed") { s.feed.clone() } else if asked.contains(" /streams") { if asked.to_ascii_lowercase().contains(&format!("bearer {}", s.token)) { s.streams.clone() } else { "401".into() } } else { format!("{{\"access_token\":\"{}\",\"expires_in\":5000000,\"token_type\":\"bearer\"}}", s.token) } };
                let (code, body) = if answer.len() == 3 { (answer.as_str(), "") } else { ("200", answer.as_str()) };
                let _ = c.write_all(format!("HTTP/1.1 {code} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
            }
        });
        (Places::at(&at), says)
    }

    fn said(events: &[BroadcastEvent]) -> Vec<String> { events.iter().filter_map(|e| match &e.event { ServerEvent::NewMessage { message } => Some(message.content.clone()), _ => None }).collect() }

    fn set_up() -> (Arc<ServerState>, u64) {
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let hall = crate::channels::create_channel(&state.db.lock().unwrap(), "hall", ChannelType::Text, None, 0).unwrap();
        (state, hall)
    }

    fn new(service: FollowService, account: &str, channel_id: u64, text: &str, shorts: bool) -> NewFollow { NewFollow { service, account: account.into(), channel_id, text: text.into(), shorts } }

    #[tokio::test]
    async fn a_new_video_is_told_once_and_an_hour_without_a_feed_is_not() {
        let (state, hall) = set_up();
        let (places, says) = fake().await;
        let mut w = Watcher::new(places).unwrap();
        add(&state.db.lock().unwrap(), new(FollowService::YouTube, UC, hall, "", false), T).unwrap().unwrap();
        assert!(add(&state.db.lock().unwrap(), new(FollowService::YouTube, UC, hall, "x", false), T).unwrap().is_err(), "twice");
        assert!(add(&state.db.lock().unwrap(), new(FollowService::YouTube, UC, 9999, "", false), T).unwrap().is_err());

        let old = ("old", "Before", "2026-12-20T10:00:00+00:00", false);
        says.lock().unwrap().feed = feed(&[old]);
        assert!(w.look(&state, T).await.unwrap().is_empty(), "what was there already is not news");
        let info = || list(&state.db.lock().unwrap()).unwrap().remove(0);
        assert_eq!((info().name.as_str(), info().looked_at, info().trouble), ("Tom & Jerry", Some(T), None));

        let (a, b) = (("new1", "First &lt;3", "2026-12-27T16:05:00+00:00", false), ("sh1", "Short", "2026-12-27T16:06:00+00:00", true));
        says.lock().unwrap().feed = feed(&[b, a, old]);
        assert!(w.look(&state, T + 60).await.unwrap().is_empty() && says.lock().unwrap().asked.len() == 1, "not asked every minute");
        assert_eq!(said(&w.look(&state, T + 600).await.unwrap()), ["Tom & Jerry has a new video: First <3\nhttps://www.youtube.com/watch?v=new1"]);
        assert!(w.look(&state, T + 1200).await.unwrap().is_empty(), "once");

        // As it is now and then, for hours. Afterwards nothing is lost and nothing comes twice, also after a restart.
        says.lock().unwrap().feed = "404".into();
        assert!(w.look(&state, T + 1800).await.unwrap().is_empty());
        assert!(info().trouble.unwrap().contains("not working just now"));
        says.lock().unwrap().feed = feed(&[("new2", "Second", "2026-12-27T16:20:00+00:00", false), b, a, old]);
        let mut w = Watcher::new(w.places.clone()).unwrap();
        assert_eq!(said(&w.look(&state, T + 2400).await.unwrap()).len(), 1);
        assert_eq!(info().trouble, None);
        // One that was hidden for a week and is shown now.
        says.lock().unwrap().feed = feed(&[("new3", "Late", "2026-12-28T16:20:00+00:00", false)]);
        assert!(w.look(&state, T + 8 * 86_400).await.unwrap().is_empty());
        // Many at once: the last three.
        let many: Vec<(String, String)> = (0..9).map(|i| (format!("m{i}"), format!("2027-01-10T16:0{i}:00+00:00"))).collect();
        says.lock().unwrap().feed = feed(&many.iter().map(|(id, at)| (id.as_str(), id.as_str(), at.as_str(), false)).collect::<Vec<_>>());
        let told = said(&w.look(&state, T + 14 * 86_400 + 3600).await.unwrap());
        assert!(told.len() == 3 && told[2].contains("watch?v=m8"), "{told:?}");

        crate::channels::hard_delete_channel(&state.db.lock().unwrap(), hall).unwrap();
        says.lock().unwrap().feed = feed(&[("new9", "Nobody hears it", "2027-01-11T16:20:00+00:00", false)]);
        assert!(w.look(&state, T + 15 * 86_400).await.unwrap().is_empty());
        assert!(info().trouble.unwrap().contains("channel is gone"));
        let id = info().id;
        assert!(remove(&state.db.lock().unwrap(), id).unwrap() && !remove(&state.db.lock().unwrap(), id).unwrap());
    }

    #[tokio::test]
    async fn going_live_is_told_once_an_evening_with_the_owners_key_and_a_token_that_ran_out_is_renewed() {
        let (state, hall) = set_up();
        let (places, says) = fake().await;
        let mut w = Watcher::new(places).unwrap();
        let live = |id: &str, at: &str| format!("{{\"data\":[{{\"id\":\"{id}\",\"user_login\":\"some_body\",\"user_name\":\"Some_Body\",\"game_name\":\"Chess\",\"type\":\"live\",\"title\":\"Hi {{game}}\",\"started_at\":\"{at}\"}}],\"pagination\":{{}}}}");
        {
            let conn = state.db.lock().unwrap();
            assert!(add(&conn, new(FollowService::Twitch, "some_body", hall, "", false), T).unwrap().unwrap_err().contains("key"));
            for bad in [("", "abcdefghijklmn"), ("abcdefghijklmn", ""), ("abc", "abc"), ("abcdefghijklmn", "abcdefg hijklm")] { assert!(set_twitch_key(&conn, bad.0, bad.1).unwrap().is_err()); }
            set_twitch_key(&conn, " clientid12345 ", "secret1234567").unwrap().unwrap();
            add(&conn, new(FollowService::Twitch, "https://twitch.tv/Some_Body", hall, "{name} plays {game}: {title} {link}", false), T).unwrap().unwrap();
            add(&conn, new(FollowService::Twitch, "other_one", hall, "", false), T).unwrap().unwrap();
        }
        { let mut s = says.lock().unwrap(); s.token = "tok1".into(); s.streams = live("1", "2026-12-27T15:00:00Z"); }
        assert!(w.look(&state, T).await.unwrap().is_empty(), "live already when it was added");
        {
            let asked = &says.lock().unwrap().asked;
            assert!(asked[0].contains("client_id=clientid12345&client_secret=secret1234567&grant_type=client_credentials"));
            assert!(asked[1].contains("user_login=other_one&user_login=some_body") && asked[1].to_ascii_lowercase().contains("client-id: clientid12345"), "{}", asked[1]);
        }
        says.lock().unwrap().streams = "{\"data\":[]}".into();
        assert!(w.look(&state, T + 60).await.unwrap().is_empty());

        // Another evening; and the token has run out meanwhile.
        { let mut s = says.lock().unwrap(); s.token = "tok2".into(); s.streams = live("2", "2026-12-28T19:00:00Z"); }
        let d = seconds("2026-12-28T19:01:00Z").unwrap();
        assert_eq!(said(&w.look(&state, d).await.unwrap()), ["Some_Body plays Chess: Hi {game} https://www.twitch.tv/some_body"]);
        assert!(w.look(&state, d + 60).await.unwrap().is_empty());
        // Three hours later it drops, and comes back as another stream.
        assert!(w.look(&state, d + 3 * 3600).await.unwrap().is_empty());
        says.lock().unwrap().streams = live("3", "2026-12-28T22:10:00Z");
        assert!(w.look(&state, d + 3 * 3600 + 600).await.unwrap().is_empty(), "the same evening");
        says.lock().unwrap().streams = live("4", "2026-12-29T19:00:00Z");
        assert_eq!(said(&w.look(&state, d + 86_400).await.unwrap()).len(), 1);

        // A key that is refused is said, asked for again only later, and never told.
        { let mut s = says.lock().unwrap(); s.token = "403".into(); s.streams = "401".into(); s.asked.clear(); }
        w.look(&state, d + 90_000).await.unwrap();
        let trouble = list(&state.db.lock().unwrap()).unwrap().remove(0).trouble.unwrap();
        assert!(trouble.contains("does not accept the key") && !trouble.contains("secret"), "{trouble}");
        let n = says.lock().unwrap().asked.len();
        w.look(&state, d + 90_060).await.unwrap();
        assert_eq!(says.lock().unwrap().asked.len(), n);
        set_twitch_key(&state.db.lock().unwrap(), "", "").unwrap().unwrap();
        assert!(twitch_key(&state.db.lock().unwrap()).unwrap().is_none());
    }

    #[test]
    fn the_key_is_not_printed_with_the_request() {
        let r = farder_protocol::server::ServerRequest::SetTwitchKey { client_id: "id".into(), secret: farder_protocol::server::Secret("hush".into()) };
        assert!(!format!("{r:?}").contains("hush"));
    }

    /// The real feed, as it is today: `cargo test -p farder-server --lib the_real_feed -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn the_real_feed_can_be_read() {
        let w = Watcher::new(Places { youtube: YOUTUBE.into(), twitch: TWITCH.into(), token: TWITCH_TOKEN.into() }).unwrap();
        let (name, news) = w.feed("UCBR8-60-B28hp2BmDPdntcQ").await.unwrap();
        assert!(!name.is_empty() && !news.is_empty() && news.iter().all(|n| n.at > T - 5 * 365 * 86_400 && n.link.starts_with("https://www.youtube.com/")));
        assert!(w.feed("UC0000000000000000000000").await.unwrap_err().contains("does not know"));
    }
}

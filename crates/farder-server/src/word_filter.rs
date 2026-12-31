//! What this server does not let its members write: words, links, invitations. Set by who manages the server.
//!
//! Only in channels the server can read. Encrypted channels, direct messages and group chats are left alone: the server sees
//! nothing there, and must not pretend to.
use crate::{channel_class, channels, db, permissions};
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::{server::WordFilter, server::ChannelType};
use rusqlite::Connection;

const KEY: &str = "word_filter";
const MOST: usize = 500;
const LONGEST: usize = 100;

pub fn get(conn: &Connection) -> Result<WordFilter> {
    Ok(db::get_setting(conn, KEY)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
}

/// Tidied up: trimmed, no doubles, nothing that could never match. `Err`: too much of it.
pub fn set(conn: &Connection, filter: WordFilter) -> Result<std::result::Result<WordFilter, String>> {
    let mut words: Vec<String> = Vec::new();
    for w in &filter.words {
        let w = w.trim().to_lowercase();
        if w.chars().count() > LONGEST { return Ok(Err(format!("a word in the filter can have at most {LONGEST} letters"))); }
        if !parts(&w).is_empty() && !words.contains(&w) { words.push(w); }
    }
    if words.len() > MOST { return Ok(Err(format!("the filter can hold at most {MOST} words"))); }
    let filter = WordFilter { words, ..filter };
    db::set_setting(conn, KEY, &serde_json::to_string(&filter)?)?;
    Ok(Ok(filter))
}

/// Characters nobody sees; put inside a word they would hide it.
fn unseen(c: char) -> bool { matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}') }

/// Languages written without spaces have no words to split at.
fn unspaced(s: &str) -> bool { s.chars().any(|c| matches!(c, '\u{e00}'..='\u{eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}')) }

fn plain(s: &str) -> String { s.chars().filter(|c| !unseen(*c)).flat_map(char::to_lowercase).collect() }

fn parts(s: &str) -> Vec<String> { plain(s).split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()).map(String::from).collect() }

fn has_word(text: &str, spoken: &[String], word: &str) -> bool {
    if unspaced(word) { return text.contains(plain(word).trim_end_matches('*')); }
    let (want, start) = (parts(word), word.trim_end().ends_with('*'));
    let Some((last, before)) = want.split_last() else { return false };
    spoken.windows(want.len()).any(|w| w[..before.len()] == *before && if start { w[before.len()].starts_with(last.as_str()) } else { w[before.len()] == *last })
}

fn has_invite(text: &str) -> bool {
    let farder = text.match_indices("farder://").any(|(i, m)| !["widget/", "channel/"].iter().any(|own| text[i + m.len()..].starts_with(own)));
    farder || ["farder.gg/join/", "farder.xyz/join/", "discord.gg/", "discord.com/invite/", "discordapp.com/invite/"].iter().any(|s| text.contains(s))
        || text.split("farder.xyz/").skip(1).any(|rest| rest.split_whitespace().next().is_some_and(|l| l.contains("/t#")))
}

fn has_link(text: &str) -> bool {
    text.contains("http://") || text.contains("https://") || text.split(|c: char| !(c.is_alphanumeric() || c == '.' || c == '-')).any(|w| w.starts_with("www.") && w.len() > 4)
}

/// Is one of these words in it? The same matching as the filter, for the rules (`rules.rs`).
pub fn matches(words: &[String], text: &str) -> bool {
    let (text, spoken) = (plain(text), parts(text));
    words.iter().any(|w| has_word(&text, &spoken, w))
}

pub fn can_match(word: &str) -> bool { !parts(word).is_empty() }

/// Why these words may not be written. It never says which word: that would hand out the list.
fn refuses(filter: &WordFilter, text: &str) -> Option<&'static str> {
    let text = plain(text);
    if (filter.invites || filter.links) && has_invite(&text) { return Some("invitations to other servers are not allowed here"); }
    if filter.links && has_link(&text) { return Some("links are not allowed on this server"); }
    let spoken = parts(&text);
    filter.words.iter().any(|w| has_word(&text, &spoken, w)).then_some("this has a word in it that is not allowed on this server")
}

/// May this person write these words in this channel? `Some`: no, and why. Not asked of the owner and of who moderates there.
pub fn not_allowed(conn: &Connection, who: &PublicKey, is_owner: bool, channel_id: u64, text: &str) -> Result<Option<String>> {
    if is_owner || text.is_empty() { return Ok(None); }
    let filter = get(conn)?;
    if filter == WordFilter::default() || channel_class::resolve(conn, channel_id).refuses_server_authored_content() { return Ok(None); }
    let Some(channel) = channels::get_channel(conn, channel_id)? else { return Ok(None) };
    if channel.channel_type == ChannelType::Dm { return Ok(None); }
    let Some(why) = refuses(&filter, text) else { return Ok(None) };
    let may = crate::handlers::resolve_member_perms_pub(conn, who, channel_id, false)?;
    Ok((!permissions::has(may, permissions::MANAGE_MESSAGES)).then(|| why.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no(words: &[&str], text: &str) -> bool { refuses(&WordFilter { words: words.iter().map(|w| w.to_string()).collect(), ..Default::default() }, text).is_some() }

    #[test]
    fn whole_words_in_any_case_and_hidden_letters_do_not_help() {
        assert!(no(&["ass"], "You ASS!") && no(&["ass"], "a\u{200b}ss") && no(&["ass"], "x,ass.y"));
        assert!(!no(&["ass"], "a class in the grass"), "not inside another word");
        assert!(no(&["spam*"], "spammers") && !no(&["spam*"], "antispam"));
        assert!(no(&["buy gold"], "BUY   gold now") && !no(&["buy gold"], "buy some gold"));
        assert!(no(&["\u{99ac}\u{9e7f}"], "\u{4f60}\u{99ac}\u{9e7f}\u{554a}"), "no spaces in this language");
        assert!(!no(&["*", ""], "anything at all"));
    }

    #[test]
    fn links_and_invitations() {
        let links = WordFilter { links: true, ..Default::default() };
        let invites = WordFilter { invites: true, ..Default::default() };
        for t in ["see HTTPS://example.com", "http://a.b", "(www.example.com)"] { assert!(refuses(&links, t).is_some() && refuses(&invites, t).is_none(), "{t}"); }
        for t in ["farder://relay/abc", "discord.gg/abc", "https://discord.com/invite/x", "farder.xyz/join/AbC", "https://farder.xyz/my-place/t#code"] { assert!(refuses(&invites, t).is_some() && refuses(&links, t).is_some(), "{t}"); }
        for t in ["farder://widget/poll/1/2", "farder://channel/3", "www. is short for", "1.5 or 2.0", "that is all.ok"] { assert!(refuses(&links, t).is_none() && refuses(&invites, t).is_none(), "{t}"); }
        assert!(refuses(&invites, "https://farder.xyz/").is_none());
    }
}

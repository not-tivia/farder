//! Dice and small games (docs/modules/games.md). They are commands every server has without setting anything up. The server throws the
//! dice and keeps the boards, so nobody can claim a result; what is shown is a card (`cards.rs`).
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{CardButton, CardInfo, CommandInfo};
use rand::Rng;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::{cards::{Answer, Body}, members};

/// The kind of these commands in `CommandInfo`.
pub const KIND: &str = "game";

/// Trigger, what it does, whether something can follow it.
const COMMANDS: [(&str, &str, bool); 6] = [
    ("coin", "Flip a coin", false),
    ("four", "Four in a row, for two people", false),
    ("pick", "Pick one of several: /pick pizza, soup, pasta", true),
    ("roll", "Roll dice: /roll 2d6+3", true),
    ("rps", "Rock, paper, scissors, for two people", false),
    ("tictactoe", "Tic-tac-toe, for two people", false),
];

pub fn commands() -> impl Iterator<Item = CommandInfo> {
    COMMANDS.iter().map(|(trigger, description, takes_arg)| CommandInfo { id: 0, trigger: (*trigger).into(), description: (*description).into(), takes_arg: *takes_arg, kind: KIND.into() })
}

/// Which of them this is, unless they are switched off.
pub fn command(conn: &Connection, trigger: &str) -> Result<Option<CommandInfo>> {
    Ok(if allowed(conn)? { commands().find(|c| c.trigger == trigger) } else { None })
}

pub fn allowed(conn: &Connection) -> Result<bool> { Ok(crate::helpers::get(conn)?.games.unwrap_or(true)) }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind { TicTacToe, Four, Rps }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum End { Won(usize), GaveUp(usize), Draw }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Game {
    pub kind: Kind,
    /// Who began first, and the other one once there is one.
    pub players: Vec<PublicKey>,
    /// A square is 0 while empty, else the number of the player from 1. From the top left. For `Rps` what each of the two has chosen.
    pub board: Vec<u8>,
    /// Whose turn it is.
    pub turn: usize,
    pub end: Option<End>,
}

const JOIN: u64 = 100;
const GIVE_UP: u64 = 101;
const AGAIN: u64 = 102;
const MARKS: [&str; 2] = ["X", "O"];
const HANDS: [&str; 3] = ["Rock", "Paper", "Scissors"];

impl Kind {
    fn name(self) -> &'static str { match self { Kind::TicTacToe => "Tic-tac-toe", Kind::Four => "Four in a row", Kind::Rps => "Rock, paper, scissors" } }
    fn empty(self) -> Vec<u8> { vec![0; match self { Kind::TicTacToe => 9, Kind::Four => WIDE * HIGH, Kind::Rps => 2 }] }
}

const WIDE: usize = 7;
const HIGH: usize = 6;

/// How many games a voice channel remembers: nobody can scroll there.
const IN_A_CALL: i64 = 3;

/// Takes the older ones away, and says which messages those were.
pub fn keep_newest(conn: &Connection, channel_id: u64) -> Result<Vec<u64>> {
    let mut old = conn.prepare("SELECT id, message_id FROM cards WHERE channel_id = ?1 ORDER BY id DESC LIMIT -1 OFFSET ?2")?;
    let old = old.query_map([channel_id as i64, IN_A_CALL], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for (card, message) in &old {
        conn.execute("DELETE FROM cards WHERE id = ?1", [card])?;
        crate::messages::delete_message(conn, *message as u64)?;
    }
    Ok(old.into_iter().map(|(_, m)| m as u64).collect())
}

/// What a command shows. `words`: what was typed after it.
pub fn begin(conn: &Connection, who: &PublicKey, trigger: &str, words: &str) -> Answer<Body> {
    let new = |kind: Kind| Ok(Ok(Body::Game(Game { kind, players: vec![who.clone()], board: kind.empty(), turn: 0, end: None })));
    let luck = |did: String, text: String| -> Answer<Body> { Ok(Ok(Body::Luck { title: format!("{} {did}", name(conn, who)?), text })) };
    let mut rng = rand::thread_rng();
    match trigger {
        "tictactoe" => new(Kind::TicTacToe),
        "four" => new(Kind::Four),
        "rps" => new(Kind::Rps),
        "coin" => luck("flipped a coin".into(), format!("**{}**", if rng.gen::<bool>() { "Heads" } else { "Tails" })),
        "roll" => {
            let Some(dice) = Dice::read(words) else { return Ok(Err("write how many dice and how many sides: /roll 2d6+3 (at most 20 dice with 1000 sides)".into())) };
            let thrown: Vec<i64> = (0..dice.many).map(|_| rng.gen_range(1..=dice.sides)).collect();
            luck(format!("rolled {}", dice.words()), dice.result(&thrown))
        }
        "pick" => {
            let split = |by: fn(char) -> bool| words.split(by).map(str::trim).filter(|w| !w.is_empty()).collect::<Vec<_>>();
            let of = if words.contains(',') { split(|c| c == ',') } else { split(char::is_whitespace) };
            if !(2..=20).contains(&of.len()) || words.chars().count() > 500 { return Ok(Err("write 2 to 20 things with commas between them: /pick pizza, soup, pasta".into())); }
            luck(format!("asked to pick from {}", of.len()), format!("{}\nPicked: **{}**", of.join(", "), of[rng.gen_range(0..of.len())]))
        }
        _ => Ok(Err("there is no such game".into())),
    }
}

#[derive(Debug, PartialEq)]
struct Dice { many: i64, sides: i64, more: i64 }

impl Dice {
    /// `2d6+3`, `d20`, `20`, or nothing for one ordinary die.
    fn read(words: &str) -> Option<Dice> {
        let w: String = words.to_lowercase().split_whitespace().collect();
        let (dice, more) = match w.find(['+', '-']) { Some(at) => (&w[..at], w[at..].parse().ok()?), None => (&w[..], 0) };
        let (many, sides) = match dice.split_once('d') { Some((n, s)) => (if n.is_empty() { 1 } else { n.parse().ok()? }, s.parse().ok()?), None if dice.is_empty() => (1, 6), None => (1, dice.parse().ok()?) };
        ((1..=20).contains(&many) && (2..=1000).contains(&sides) && (-1000..=1000).contains(&more)).then_some(Dice { many, sides, more })
    }

    fn words(&self) -> String { format!("{}d{}{}", self.many, self.sides, if self.more == 0 { String::new() } else { format!("{:+}", self.more) }) }

    fn result(&self, thrown: &[i64]) -> String {
        let sum = thrown.iter().sum::<i64>() + self.more;
        if thrown.len() == 1 && self.more == 0 { return format!("**{sum}**"); }
        let more = match self.more { 0 => String::new(), m if m > 0 => format!(" + {m}"), m => format!(" - {}", -m) };
        format!("{}{more} = **{sum}**", thrown.iter().map(i64::to_string).collect::<Vec<_>>().join(" + "))
    }
}

fn name(conn: &Connection, who: &PublicKey) -> Result<String> {
    Ok(members::get_member(conn, who)?.map(|m| m.display_name).unwrap_or_else(|| "somebody who left".into()))
}

pub fn info(conn: &Connection, g: &Game, blank: CardInfo) -> Result<CardInfo> {
    let names = g.players.iter().map(|p| name(conn, p)).collect::<Result<Vec<_>>>()?;
    let button = |id: u64, label: &str| CardButton { id, label: label.into(), count: None, colour: None, ask: vec![], staff: false };
    let both = g.players.len() == 2;
    // Who it is, with their mark.
    let is = |i: usize| if g.kind == Kind::Rps { names[i].clone() } else { format!("{} ({})", names[i], MARKS[i]) };
    let status = match g.end {
        Some(End::Won(i)) => format!("{} won", is(i)),
        Some(End::GaveUp(i)) => format!("{} gave up", is(i)),
        Some(End::Draw) => "Nobody won".into(),
        None if g.kind == Kind::Rps => match g.board.iter().position(|h| *h != 0) { Some(i) => format!("{} has chosen", names[i]), None => "Nobody has chosen yet".into() },
        None if !both => "Waiting for somebody to join".into(),
        None => format!("{} is next", is(g.turn)),
    };
    let mut text = String::new();
    let mut buttons = vec![];
    match g.kind {
        Kind::Rps if g.end.is_some() => text = (0..2).map(|i| format!("{}: {}", names[i], HANDS[g.board[i] as usize - 1])).collect::<Vec<_>>().join("\n"),
        Kind::Rps => buttons = HANDS.iter().enumerate().map(|(i, h)| button(i as u64 + 1, h)).collect(),
        _ if !both => buttons.push(button(JOIN, "Join")),
        Kind::TicTacToe => buttons = g.board.iter().enumerate().map(|(i, s)| button(i as u64 + 1, &if *s == 0 { (i + 1).to_string() } else { MARKS[*s as usize - 1].into() })).collect(),
        Kind::Four => {
            text = g.board.chunks(WIDE).map(|row| row.iter().map(|s| if *s == 0 { "-" } else { MARKS[*s as usize - 1] }).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n");
            if g.end.is_none() { buttons = (1..=WIDE as u64).map(|c| button(c, &c.to_string())).collect(); }
        }
    }
    if g.end.is_some() { buttons.push(button(AGAIN, "Play again")); } else if both && g.kind != Kind::Rps { buttons.push(button(GIVE_UP, "Give up")); }
    let title = if both { format!("{}: {} and {}", g.kind.name(), names[0], names[1]) } else { format!("{} with {}", g.kind.name(), names[0]) };
    let kind = match g.kind { Kind::TicTacToe => "tictactoe", Kind::Four => "four", Kind::Rps => "rps" };
    Ok(CardInfo { kind: kind.into(), title, text, status: Some(status), buttons, ..blank })
}

/// What this person has chosen: told to nobody else before both have.
pub fn mine(g: &Game, who: &PublicKey) -> Vec<u64> {
    if g.kind != Kind::Rps || g.end.is_some() { return vec![]; }
    g.players.iter().position(|p| p == who).map(|i| g.board[i] as u64).filter(|h| *h != 0).into_iter().collect()
}

/// The game after this press, or why it does not count.
pub fn press(g: &Game, who: &PublicKey, button: u64) -> std::result::Result<Game, &'static str> {
    let mut g = g.clone();
    let mut me = g.players.iter().position(|p| p == who);
    if g.kind == Kind::Rps && me.is_none() && g.players.len() == 1 && (1..=3).contains(&button) { g.players.push(who.clone()); me = Some(1); }
    if button == JOIN {
        if me.is_some() { return Err("somebody else has to join"); }
        if g.players.len() == 2 { return Err("two people are playing already"); }
        g.players.push(who.clone());
        return Ok(g);
    }
    let Some(me) = me else { return Err("only the two who play can do that: start your own game with a command") };
    if button == AGAIN {
        if g.end.is_none() { return Err("this game is not over yet"); }
        g.players.reverse();
        return Ok(Game { board: g.kind.empty(), turn: 0, end: None, ..g });
    }
    if g.end.is_some() { return Err("this game is over"); }
    if g.kind == Kind::Rps {
        if !(1..=3).contains(&button) { return Err("there is no such button"); }
        if g.board[me] != 0 { return Err("you have chosen already"); }
        g.board[me] = button as u8;
        if let [a, b] = g.board[..] { if a != 0 && b != 0 { g.end = Some(match (3 + a - b) % 3 { 0 => End::Draw, 1 => End::Won(0), _ => End::Won(1) }); } }
        return Ok(g);
    }
    if g.players.len() < 2 { return Err("somebody else has to join first"); }
    if button == GIVE_UP { g.end = Some(End::GaveUp(me)); return Ok(g); }
    if g.turn != me { return Err("it is not your turn"); }
    let (wide, line) = if g.kind == Kind::Four { (WIDE, 4) } else { (3, 3) };
    let at = match (g.kind, button as usize) {
        (Kind::Four, c @ 1..=WIDE) => (0..HIGH).rev().map(|row| row * WIDE + c - 1).find(|i| g.board[*i] == 0).ok_or("this column is full")?,
        (Kind::TicTacToe, n @ 1..=9) if g.board[n - 1] == 0 => n - 1,
        (Kind::TicTacToe, 1..=9) => return Err("this square is taken"),
        _ => return Err("there is no such button"),
    };
    g.board[at] = me as u8 + 1;
    g.turn = 1 - me;
    if in_line(&g.board, wide, line, me as u8 + 1) { g.end = Some(End::Won(me)); } else if !g.board.contains(&0) { g.end = Some(End::Draw); }
    Ok(g)
}

/// Has this player so many next to each other, in any direction?
fn in_line(board: &[u8], wide: usize, many: usize, player: u8) -> bool {
    let high = board.len() / wide;
    let is = |x: isize, y: isize| (0..wide as isize).contains(&x) && (0..high as isize).contains(&y) && board[y as usize * wide + x as usize] == player;
    (0..board.len()).any(|i| [(1, 0), (0, 1), (1, 1), (1, -1)].iter().any(|(dx, dy)| (0..many as isize).all(|n| is((i % wide) as isize + dx * n, (i / wide) as isize + dy * n))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use farder_crypto::identity::Keypair;

    fn people() -> (PublicKey, PublicKey, PublicKey) { (Keypair::generate().public_key(), Keypair::generate().public_key(), Keypair::generate().public_key()) }
    fn new(kind: Kind, a: &PublicKey) -> Game { Game { kind, players: vec![a.clone()], board: kind.empty(), turn: 0, end: None } }
    /// Both take turns; the last move is what comes back.
    fn play(mut g: Game, moves: &[u64]) -> Game { for m in moves { let who = g.players[g.turn].clone(); g = press(&g, &who, *m).unwrap(); } g }

    #[test]
    fn dice_are_read_and_added_up() {
        for (w, d) in [("", (1, 6, 0)), ("20", (1, 20, 0)), ("d20", (1, 20, 0)), ("2D6 + 3", (2, 6, 3)), ("20d1000-1000", (20, 1000, -1000))] { let (many, sides, more) = d; assert_eq!(Dice::read(w), Some(Dice { many, sides, more }), "{w}"); }
        for w in ["0d6", "21d6", "2d1", "d1001", "2d6+1001", "x", "d", "2d", "-3d6", "2d6+", "2d6+3+4", "9999999999999999999999d6"] { assert_eq!(Dice::read(w), None, "{w}"); }
        assert_eq!(Dice { many: 2, sides: 6, more: 3 }.result(&[4, 2]), "4 + 2 + 3 = **9**");
        assert_eq!(Dice { many: 1, sides: 6, more: -3 }.result(&[1]), "1 - 3 = **-2**");
        assert_eq!(Dice { many: 1, sides: 6, more: 0 }.result(&[5]), "**5**");
    }

    #[test]
    fn a_board_is_played_in_turn_by_two_people_to_its_end() {
        let (a, b, c) = people();
        let g = new(Kind::TicTacToe, &a);
        for (who, m) in [(&a, 1), (&a, JOIN), (&b, 1), (&a, AGAIN), (&a, GIVE_UP)] { assert!(press(&g, who, m).is_err(), "{m}"); }
        let g = press(&g, &b, JOIN).unwrap();
        for (who, m) in [(&c, JOIN), (&c, 1), (&b, 1), (&a, 0), (&a, 10), (&a, AGAIN), (&a, u64::MAX)] { assert!(press(&g, who, m).is_err(), "{m}"); }
        let one = press(&g, &a, 5).unwrap();
        assert!(press(&one, &a, 1).is_err() && press(&one, &b, 5).is_err());
        assert_eq!(play(g.clone(), &[1, 4, 2, 5, 3]).end, Some(End::Won(0)));
        assert_eq!(play(g.clone(), &[1, 3, 2, 5, 4, 7]).end, Some(End::Won(1)), "from corner to corner");
        assert_eq!(play(g.clone(), &[1, 2, 3, 5, 4, 6, 8, 7, 9]).end, Some(End::Draw));
        let over = press(&g, &b, GIVE_UP).unwrap();
        assert_eq!(over.end, Some(End::GaveUp(1)));
        assert!(press(&over, &a, 1).is_err() && press(&over, &c, AGAIN).is_err());
        assert_eq!(press(&over, &a, AGAIN).unwrap(), Game { players: vec![b, a], ..new(Kind::TicTacToe, &c) }, "the other one begins");
    }

    #[test]
    fn four_in_a_row_falls_down_and_does_not_go_round_the_edge() {
        let (a, b, _) = people();
        let g = press(&new(Kind::Four, &a), &b, JOIN).unwrap();
        assert_eq!(play(g.clone(), &[1, 2, 1, 2, 1, 2, 1]).end, Some(End::Won(0)), "upwards");
        assert_eq!(play(g.clone(), &[1, 1, 2, 2, 3, 3, 4]).end, Some(End::Won(0)), "along");
        assert_eq!(play(g.clone(), &[1, 2, 2, 3, 4, 3, 3, 4, 5, 4, 4]).end, Some(End::Won(0)), "slanting");
        let full = play(g.clone(), &[1, 1, 1, 1, 1, 1]);
        assert!(full.end.is_none() && press(&full, &a, 1).is_err() && full.board[0] != 0);
        // 5, 6, 7 of one line and 1 of the next are no line.
        let mut edge = Kind::Four.empty();
        for i in [4, 5, 6, 7] { edge[i] = 1; }
        assert!(!in_line(&edge, WIDE, 4, 1));
    }

    #[test]
    fn a_hand_stays_secret_until_both_have_chosen() {
        let conn = crate::db::open_in_memory().unwrap();
        let (a, b, c) = people();
        for (p, n) in [(&a, "Alice"), (&b, "Bob")] { members::register_member(&conn, p, n).unwrap(); }
        let blank = || CardInfo { id: 1, channel_id: 1, kind: String::new(), title: String::new(), text: String::new(), status: None, buttons: vec![], rev: 0 };
        let g = press(&new(Kind::Rps, &a), &b, 2).unwrap();
        assert_eq!((mine(&g, &b), mine(&g, &a), mine(&g, &c)), (vec![2], vec![], vec![]));
        let i = info(&conn, &g, blank()).unwrap();
        assert_eq!((i.status.as_deref(), i.text.as_str(), i.buttons.len()), (Some("Bob has chosen"), "", 3));
        assert!(press(&g, &b, 1).is_err() && press(&g, &c, 1).is_err() && press(&g, &a, 4).is_err());
        for (hand, end) in [(1, End::Won(1)), (2, End::Draw), (3, End::Won(0))] { assert_eq!(press(&g, &a, hand).unwrap().end, Some(end), "{hand} against paper"); }
        assert_eq!(info(&conn, &press(&g, &a, 3).unwrap(), blank()).unwrap().text, "Alice: Scissors\nBob: Paper");
    }
}

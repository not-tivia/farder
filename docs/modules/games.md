# Dice and small games

> **File(s):** `crates/farder-server/src/games.rs`, `client/src/components/GameBoard.tsx`, `client/src/components/GameSwitch.tsx`
> **Layer:** Server crate, Frontend component
> **Last reviewed:** 2026-12-30

## Purpose

`/roll 2d6+3`, `/coin`, `/pick a, b, c`, and three games for two people: `/tictactoe`, `/four` (four in a row) and `/rps` (rock, paper, scissors). Every server has them
without setting anything up. The server throws the dice and keeps the boards, so nobody can claim a result.

## How it works

- They are ordinary slash commands: `ListCommands` has them with the kind `game` and the id 0, and `RunCommand` starts them, so apps from before this can use them too.
  A command the server has made itself with the same name goes first. They have no row in `commands`, and the list in Server Settings -> Bots leaves them out.
- `handlers::play` runs in the connection loop after the checks every command goes through (`check_run_command_channel_auth`, five commands in 10 seconds). It also asks the word filter,
  the rules and slow mode. Only in ordinary channels: the result is a card of the server ([helpers.md](helpers.md)), and the server cannot write in encrypted ones; not in forums, nor where people count.
- `Body::Luck` is a card with nothing to press. `Body::Game` keeps the players, the board, whose turn it is and how it ended.
- `games::press` is a pure function: a game and a press give the next game, or the reason why it does not count. All moves go through `PressCard`.
- **Joining:** whoever starts plays with the first other person who presses Join; in rock, paper, scissors with the first who chooses. Only those two can press from then on.
  "Play again" starts anew in the same card, and the other one begins.
- **Rock, paper, scissors stays secret until both have chosen:** `info`, which everybody gets, only says who has chosen; `mine`, which goes to that person alone, says what.
- A game nobody finishes stays as it is. "Give up" ends it.

## Limits

Up to 20 dice with 2 to 1000 sides and up to 1000 added or taken away; 2 to 20 things to pick from, 500 characters in all.

## In the app

`CardInfo.kind` is `luck`, `tictactoe`, `four` or `rps`. `GameBoard` draws the two boards; the board of four in a row comes as text, six lines of `X`, `O` and `-`. An app that does not
know them shows the text and the buttons. Marks are letters and colours, and every square has a name for screen readers.

## Switching them off

`HelperChange::Games { on }` (MANAGE_SERVER, protocol 27, `MIN_VERSION_FOR_GAMES`), Server Settings -> Helpers -> Dice and games. `Helpers.games` is null from an older server.
Games that were started can be finished.

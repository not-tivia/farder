# Private calls

> **File(s):** `client/src/lib/calls.ts`, `client/src/hooks/useCalls.ts`, `client/src/components/CallBar.tsx`; server: `JoinChannelMedia` ... `SetMute` and `voice_audience`, `call_partners`, `call_over`, `out_of_calls`, `voice_refused` in `handlers.rs`, `cleanup_session` in `connection.rs`
> **Last reviewed:** 2026-12-27

A direct message is also a voice call between its two people, with the same engine and encryption as a voice channel. Buttons: under a person in
messenger mode, in their chat window, and in the header of a direct message in the main window.

## How it goes

1. **Call:** `join_voice` on the direct message's channel. The first one in makes the server send `StreamCallIncoming` to the other one.
2. **It rings:** `server:call_incoming` shows the bar in every window, a pop-up (or a line on the edge strip) and a sound; neither for a muted person, a silenced server, or with pop-ups off, and nothing but the bar while you are Busy (`announceCall`). No microphone is open yet.
3. **Answer:** `join_voice` at theirs. Each side starts the voice engine (`voice_join`) once BOTH are in.
4. **Hang up, give up, decline:** all are `leave_voice`; the server sends `StreamCallEnded` to the other one, also when the one who leaves never joined.
   45 seconds without an answer give up by themselves; a lost connection ends the call (`cleanup_session`).

Between two people who both allow it, the sound can go past the server: `direct-calls.md`.

## In a group chat

The same call between all people of a group; `CallView.group` is set and `name` is the group's name.

- The first one in rings everybody else, but nobody who blocked them or whom they blocked, and no app from before groups.
- **Declining stops only your own ringing.** The others hear nothing of it.
- **Coming in later:** the phone button says "Join" while others are in the call (`inGroupCall`, from the voice states of the group's channel, which
  `useCalls` asks for once and the server keeps up to date). Joining does not ring.
- **It is over when only one is left** (`call_over`): the last one is told, and it stops ringing wherever it still rang. So a caller who gives up before
  anybody came ends it too.
- Leaving the group, being taken out, or being kicked or banned from the server is leaving its call (`out_of_calls`): the server closes their sound and pictures at once.
- Test: the server's `a_group_call_rings_everybody_goes_on_without_one_and_ends_with_the_last_but_one`, self-test `groups`.

## One at a time

Only one call or voice channel at a time: a call leaves the channel, joining a channel ends the call (`endCallFirst`), and whoever is busy declines by itself.

## Rules

- **Nobody but the two is told.** Every voice event of a direct message goes to `voice_audience`, never to everybody.
- **Nothing is written down.** A private call is not in the activity log (`voice_activity_is_loggable`), and Farder keeps no list of missed calls.
- Blocked people cannot call each other. Only the two can join, listen to, or ask about the call.
- A server from before this refuses ("not a voice channel"); the app then says that the server needs an update.
- Mute follows the microphone (`voice://state-changed`), whoever changed it; with push-to-talk the bar shows the talk button (`voice-keys.md`).
- **Sharing the screen** (`CallShare.tsx`): the same as in a voice channel, one of the two at a time. The button is in the call bar of every window
  and asks there what to share (`useShareSetup`). `VoiceState.sharing` tells every window that something is shared. "Watch" is asked of the main window (`call:do`,
  `watch`); from a small window (`apart`) the picture opens in a window of its own, and closing that stops watching. When what is shared
  is closed, `voice://share-ended` ends the sharing.
- **Sharing only sound:** `CallView.soundOnly` is ours; `CallView.sharedVolume` is there while they share sound without a picture, and gives
  the slider in the call bar (`call:do`, `volume`, 0 to 2).

One state (`CallView` in `lib/calls.ts`) lives in the main window; the small windows get it with their own state (`BuddyState.call`, `ChatState.call`) and ask with `call:do`,
which `parseCallRequest` checks. Tests: `client/tests/calls.test.mjs`, the server's `a_direct_message_is_a_call_between_its_two_people_only`, self-test `messenger`.

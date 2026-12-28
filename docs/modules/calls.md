# Private calls

> **File(s):** `client/src/lib/calls.ts`, `client/src/hooks/useCalls.ts`, `client/src/components/CallBar.tsx`; server: `JoinChannelMedia` ... `SetMute` and `voice_audience`, `call_partner`, `call_over`, `voice_refused` in `handlers.rs`, `cleanup_session` in `connection.rs`
> **Last reviewed:** 2026-12-26

A direct message is also a voice call between its two people, with the same engine and encryption as a voice channel. Buttons: under a person in
messenger mode, in their chat window, and in the header of a direct message in the main window.

## How it goes

1. **Call:** `join_voice` on the direct message's channel. The first one in makes the server send `StreamCallIncoming` to the other one.
2. **It rings:** `server:call_incoming` shows the bar in every window, a pop-up (or a line on the edge strip) and a sound; neither for a muted person, a silenced server, or with pop-ups off, and nothing but the bar while you are Busy (`announceCall`). No microphone is open yet.
3. **Answer:** `join_voice` at theirs. Each side starts the voice engine (`voice_join`) once BOTH are in.
4. **Hang up, give up, decline:** all are `leave_voice`; the server sends `StreamCallEnded` to the other one, also when the one who leaves never joined.
   45 seconds without an answer give up by themselves; a lost connection ends the call (`cleanup_session`).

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

One state (`CallView` in `lib/calls.ts`) lives in the main window; the small windows get it with their own state (`BuddyState.call`, `ChatState.call`) and ask with `call:do`,
which `parseCallRequest` checks. Tests: `client/tests/calls.test.mjs`, the server's `a_direct_message_is_a_call_between_its_two_people_only`, self-test `messenger`.

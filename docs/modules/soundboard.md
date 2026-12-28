# Soundboard

> **File(s):** `client/src-tauri/src/soundboard.rs`, `client/src/components/Soundboard.tsx`, `client/src/lib/soundFile.ts`, `client/src-tauri/src/voice/{send,mixer,mod}.rs`
> **Last reviewed:** 2026-12-27

The button with the notes in a call plays a short sound for everybody. Settings > Voice > Soundboard has the same list, to listen alone.

- **Part of one's voice.** The send task mixes the sound into what the microphone sends (`Clip::next_sent`), so it is end-to-end encrypted,
  needs the right to talk and nothing new from the server, and older apps hear it. The other side of that: a listener cannot turn
  sounds down apart from the voice.
- **After the microphone clean-up**, which would take it for noise. It passes the noise gate, push-to-talk and mute; the microphone does
  not pass with it (test `a_sound_goes_out_without_the_microphone_unless_that_is_open`).
- **Not possible** for somebody who may only listen, and while one's own sound is off (deafened). It stops when either happens and
  when the call ends (`VoiceController::play_sound`). A new sound takes the place of the one that is playing.
- **One hears it too:** the mixer plays the same samples before the volume limit, so the loudness limit applies and echo removal knows them.
- **The sounds** are files of this computer: `soundboard/` in the data folder, `list.json` and one WAV each. At most 48, ten seconds each.
  They are brought to about the loudness of speech when they are added. The four to begin with are computed, not recorded.
- **From a file:** the page reads it (`decodeAudioData`: whatever the web view can play, also the sound of a video), makes it 48 kHz mono and
  cuts it at ten seconds.
- A listener who has switched on the clean-up of others may hear a sound damaged: it takes away what is not a voice.

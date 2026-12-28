# Cleaning up voices

> **File(s):** `client/src-tauri/src/voice/apm.rs`, `voice/send.rs`, `voice/recv.rs`, `client/src-tauri/src/audio.rs` (`Played`), `client/src/components/settings/SoundCleaningSettings.tsx`
> **Last reviewed:** 2026-12-27

Settings > Voice: background noise, echo and volume of the own microphone, a noise gate, and the same clean-up for what others send.

## The own microphone, in this order (`Cleaner`, 20 ms at a time)

1. **Echo** (`sonora`, WebRTC's AEC3 in Rust): takes away what the call plays on the speakers. It needs to know exactly that, in order and without holes: `Played` is written where the sound card asks for sound, silences included.
2. **Noise** (`nnnoiseless`, RNNoise in Rust): keeps voices. It also says how sure it is that this is a voice, and runs for that even when noise removal is off.
3. **The gate** (`Detector`) looks at the sound here, after noise removal and before automatic volume, so that the slider means the same for everyone. It stays open 300 ms after the last sound. By itself ("Automatic") it opens for what noise removal takes for a voice **and** what rises 3 dB above the quietest moment of the last ten seconds (`Floor`): noise removal alone takes one loud, steady hiss in four for a voice. For the same reason one long, even note of more than ten seconds can close it.
4. **Even volume** (`sonora`, AGC2, at most +30 dB). Before noise removal it would make the noise louder first.

Both libraries work in 10 ms steps at 48 kHz. Together they take about 2% of one processor core and add about 17 ms.
In development builds these crates are compiled with optimisation (`Cargo.toml`); without it they take more than half a core.

## The noise gate (`send.rs`)

- `auto` (default): sent when it sounds like a voice. `level`: when louder than the sensitivity slider. `always`: everything.
- Nothing at all is sent while it is shut. The 40 ms before it opens go first, so a word keeps its first letter; it opens and shuts with a short fade.
- Push-to-talk ignores it: there the key decides. What is said while muted or without the key is never kept for later.
- The speaking ring uses the same judgement. The bar in the settings is green exactly while sound is sent (`voice://input-level` `sent`).
- `seq` counts frames that are sent, not time: the listener's app fills a jump with 40 ms of made-up sound.

## What others send (`Incoming`, off by default)

Noise removal and the gate per person; between words the sound goes down by 20 dB instead of away. For people on an older Farder or with a noisy microphone.
Never for shared screens (`RecvTaskConfig.clean`): only voices would be left of a game.

## Delay

The queue to the speakers is 4 chunks, 80 ms (`PLAYBACK_QUEUE`). It was half a second, and always full, so everybody was heard that much later. The mixer and the send task run at a higher priority than ordinary programs, because a smaller queue forgives less.
So do the threads the sound card calls (`audio_cpal.rs` `Urgent`): measured on Windows with twice as many busy threads as the processor has, 3 to 5% of the sound was lost without that and none with it.

## Settings

`sound_cleaning` in `settings.json`: `{ noise, echo, auto_volume, send_when, incoming }`, read at the start of a call and applied at once when changed. The microphone test (`stop_recording` with `as_heard`) plays the recording back cleaned; voice messages are not cleaned.

## Limits

- Echo removal knows only what the call plays (voices and shared screens). Videos and voice messages in chat, notification sounds, a game or Discord's page on speakers are not removed as echo, and voices in them can open the gate.
- Talking while a friend talks (made speech): with headphones 85 to 99% gets through the gate and it is about 1 to 2 dB softer, with speakers about 94%, with loud speakers and a quiet voice about half.
  The `Hmm` headphone mode of `sonora` is used: about the same as `Legacy` with Windows' voices, clearly better in the unit test below (80 of 80 frames, not 53).
- Music is noise to RNNoise: it has to be switched off for that, and the gate set to "Always".
- Over a very loud fan the automatic gate let through 93% of the speech; with a normal fan, typing or a quiet microphone, more than 99%. (Before the rule for steady sound of `Floor`, which takes 1% of made speech without noise, 2 to 3% over hiss and 7% over loud hiss.)
- `Floor` is asked twice, before and after echo removal, and both must have gone up: echo removal turns a hiss down while the other one talks and lets it back afterwards, which opened the gate in about half of the cases.

## Tests

`apm.rs` and `send.rs`: noise, gate, volume, and an echo test through the real mixer and send task with 90 ms of room in between (it also checks that the echo is there without echo removal). Self-test `voice`: hiss is not sent, words are.
All of it with made speech: real voices, microphones and rooms still have to be tried by people.

# Universal volume control (master volume + loudness ceiling)

**What it is:** one place to say how loud Farder may ever be. Two sliders
(Settings -> Sound):

- **Volume** (0 to 150%): scales everything up or down.
- **Max loudness** (off, or -40 to -3 dB): a CEILING. Anything that would be
  louder is turned down until it is not, so a shout into a microphone or a loud
  clip cannot hurt, however high the volume is. Volume is applied FIRST, so
  raising it can never push sound past the ceiling.

## Where it applies

| Sound | Limited by | Notes |
|---|---|---|
| Voice calls, shared-screen audio | `audio_limit.rs`, the LAST step of `voice/mixer.rs` | Hard guarantee per sample; the echo canceller sees what actually plays |
| Videos and voice messages in chat | `lib/audioLimiter.ts` + `audioLimiterWorklet.ts` | An AudioWorklet running the SAME algorithm |
| Windows of other services (a Discord call), on Windows | `site_sound.rs`, see below | The page is not touched |
| YouTube / Spotify players (iframes) | not reachable | A page cannot process another origin's audio; they keep their own volume |

## The algorithm (identical in both places)
Ceiling as a linear level, `x = sample * master`, `gain = min(gain recovering
toward 1 over ~150 ms, ceiling / |x|, 1)`, `out = x * gain`. The single `min` is
both the instant attack and the guarantee: the gain used can never put a sample
over the ceiling (ceiling scaled by 0.9999 so rounding cannot poke through). With
no ceiling only the master applies, hard-held at full scale so nothing wraps.
Stereo is limited together so the balance does not wobble.

## The windows of other services (`client/src-tauri/src/site_sound.rs`)

Farder limits what comes out of the speakers and leaves the page alone: it turns the window down in the Windows mixer (to 0.1%), catches its
sound (process loopback, which is after that volume), makes it as loud again as it was, runs it through the same `Limiter`, and plays it on the
same output, in that output's own channel layout and rate (a change of rate after the limiter goes a little over the ceiling). Only while a volume or ceiling is set and the window plays. A volume the person
sets for the window in the Windows mixer is taken over.

**Windows remembers that volume per program file, and all WebView2 apps are one file.** Left down, other apps would start silent. It is
written back after every turn-down through a session of Farder's own window, and again when Farder or the window ends, because Windows writes
the volume of a program that ends once more. For a Farder that is killed there is a small second process (`--sound-guard`), and for
everything else the file `sound-hushed` in the data folder, which the next start acts on. The top of `site_sound.rs` has the list. Do not
change any of it without running `scripts/selftest/site-sound/ways-to-end.ps1` (kill, kill with children, windows first, everything at once, a crash of the audio process).

Known limits: the first second of the first sound plays before the copy takes over; a window on another output than Farder's own is not limited
(Settings, Sound says so: `AudioLimits.problem`); the copy is some 40 ms late.

The services must have a browser process of their own, or they cannot be told apart from Farder: `own_folder` in `web_chats/mod.rs` sees to it, also
for second accounts. The self-test keeps everything in one process, unless started with `FARDER_OWN_WEB_FOLDERS=1`.

## Safe by default
At 100% / no ceiling the web-view code touches no element at all. Settings from
outside (a file, a slider) are clamped; garbage means unchanged / off.

`attachLimiter` marks every player it is given (`data-farder-limit`), even at the
defaults. When a ceiling or volume is then set, `applyAudioLimits` routes the
players already on screen too, so an older voice message or video does not keep
playing at full loudness until the app is reloaded (bug found by the self-test,
fixed 2026-11-27).

## Tests
- Rust: `cargo test audio_limit` (9, incl. screams, square waves, noise, steps,
  frame boundaries, recovery) and `cargo test mixer` (the mixer itself holds a
  -12 dB ceiling on a full-scale peer at 3x gain; the same input unlimited does not).
- Web: `bash client/scripts/run-unit-tests.sh` runs the SHIPPED worklet source
  against the same properties.

- Windows: `node scripts/selftest/driver.mjs sound` (after `core`). A posts a
  full-scale tone as a voice message; B sets the ceiling in Settings > Sound and
  plays it, and a tap on everything connected to the speakers reads the real
  output: peak 0.063 at -24 dB and 0.501 at -6 dB (the file is 1.0). With the
  worklet told "no ceiling" the same check reads 1.0 and fails. A second run plays
  the message that was on screen before the ceiling was set (the bug above).

- Other services: `cargo test site_sound` (the copy is as the page played it, stops at the ceiling, is never a bang), and on Windows
  `scripts/selftest/site-sound/ways-to-end.ps1` with a stand-in page and an independent meter: bursts of 0.05 come out at 0.0100 under a -40 dB
  ceiling, and the volume Windows remembers is normal after every way Farder can end.

Still not checked: voice-call limiting by ear (the Rust side has its own tests); a real call in another service's window, and whether the others
hear an echo when somebody uses speakers.

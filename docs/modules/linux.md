# Farder on Linux

> **File(s):** `client/src-tauri/src/{linux,x11,wayland,screen_audio_pulse}.rs`, `presence/music_linux.rs`, `tauri.linux.conf.json`, `client/src/lib/system.ts`,
> `scripts/release/build-linux.sh`, `scripts/selftest/linux-{app.sh,app.mjs,wayland.mjs,looks.mjs,lib.mjs,package.sh}`
> **Layer:** Tauri app
> **Last reviewed:** 2026-12-30

## Purpose

The parts of the app that ask the computer something (screens, keys, idle time, games, music, the sound of one program) have a Linux
version next to the Windows one. Nothing made up is offered: the pretend screen, sound and program sound are only for tests
(`FARDER_DISPLAY_BACKEND=mock`, `FARDER_AUDIO_BACKEND=mock`). What a desktop cannot do says so in a plain sentence.

## What works where

| | X11 | Wayland |
|---|---|---|
| Share a screen or a window | yes, chosen in Farder; a covered window too, not a minimised one | yes, chosen in the desktop's own window. Needs `xdg-desktop-portal` and GStreamer's PipeWire plugin |
| Sound of one program, or of everything but Farder | yes (PulseAudio, or PipeWire's stand-in for it) | everything but Farder, or an output. Not "this window": the desktop does not tell which program it belongs to |
| Voice keys while another program is in front | yes | no: only in Farder's own window. `get_voice_keys().everywhere` is false and Settings says so |
| Away by itself | yes (screen saver extension) | GNOME. Others tell nobody; the switch says so (`auto_away_works`) |
| A program that fills the screen is noticed | yes | no |
| Names of who talks over a game | yes, also over a full-screen window | the desktop decides where the window goes |
| Game and music status | yes (`/proc`, Steam folders; MPRIS) | yes |
| Share the screen from the AppImage | yes | no: it says so |
| See shared screens and cameras | needs an H.264 decoder: `gstreamer1.0-libav` (Ubuntu, Debian), `gstreamer1-plugin-openh264` (Fedora). Without one the picture says so (`lib/picture.ts`) | the same |
| Own camera | no: WebKit has no encoder for it. The button says so; others' cameras show | no |
| Update from inside the app | no: Settings names farder.xyz | no |

Under Wayland Farder runs through XWayland (`linux::prepare` sets `GDK_BACKEND=x11` unless the person set it), because placing its small
windows, keeping them on top and hiding them from the taskbar is impossible for a Wayland program. `x11::real()` tells whether the X
server is the real one; the X functions for keys, idle time and screens are used only then.

## The files

- **`linux.rs`** - `prepare()` before the first window: the above, and no DMA-BUF drawing with NVIDIA's driver (WebKit shows an empty window
  otherwise). `first_copy()` holds a lock file in the data folder, `let_go()` frees it before Farder starts itself again.
  `over_games(win, on)` takes a hidden window away from the window manager, which keeps full-screen programs above everything it manages;
  such a window cannot be dragged or typed in, so it is given back while the person chooses its place. `lift(win)` puts it back on top.
- **`x11.rs`** - keys and side buttons (the state of the keyboard, asked every 10 ms during a call as on Windows; nothing is recorded or
  grabbed), idle time, the window in front, `X11DisplayBackend` (shared memory; Composite for a covered window; the mouse arrow; ends when the window closes).
- **`wayland.rs`** - idle time (GNOME, D-Bus) and `WaylandDisplayBackend`: one source, `wayland:ask`. `start_capture` opens the desktop's window and
  **returns only when the person has chosen**, so call it from a blocking thread. Pictures come from PipeWire through GStreamer, opened at the
  first use, so Farder starts without it. A still screen sends nothing new; the last picture is repeated so that who joins later sees it.
  Every time asks again (`PersistMode::DoNot`). It ends with the session ("stop sharing" in the desktop's bar, a screen or window that is gone). If the
  desktop's sharing service itself crashes, nothing tells Farder: viewers keep the last picture until the share is stopped.
- **`screen_audio_pulse.rs`** - the sound of a program and what it started, by process id; "everything but Farder" records each stream that is not Farder's.
- **`presence/music_linux.rs`** - what plays, from any player that speaks MPRIS.

**Pictures:** WebKit wants H.264 with lengths instead of start codes and the settings apart (`client/src/lib/avc.ts`); some decoders fail otherwise. Chromium gets them as they are.

## Building

`scripts/release/build-linux.sh [folder]` makes a `.deb`, an `.rpm` and an AppImage in an Ubuntu 22.04 container (Docker needed). Older systems do not have the C library it
needs. `libasound2t64` has to come before `libasound2` in the package's list: on Ubuntu 24.04 another package claims to be the latter, and Farder does
not start with it. Nothing is signed or put online. To build the app by hand on Ubuntu or Debian: `libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev
librsvg2-dev libasound2-dev libpulse-dev libssl-dev cmake nasm`.

**Recommend the `.deb` or `.rpm`; the AppImage is for systems that take neither.** It carries its own WebKit and media parts from Ubuntu 22.04, so:
- security updates of the computer do not reach them. Every new release has to be built again with the newest container, also when Farder did not change;
- it cannot share a Wayland screen (its GStreamer cannot load the computer's PipeWire part) and says so, and `farder://` links do not open it by themselves;
- among them are parts under the GPL (x264, x265, Xvid through FFmpeg). That goes together with Farder's own licence, but **whoever puts the file online has to
  offer the source of those parts too, and add the licence texts the bundler leaves out** (it copies only about twenty). Not done: do it before the first release.

`scripts/release/trim-appimage.py` takes out what is not needed, and puts `libwayland-client` and `-server` aside: they have to be the
computer's own where it has them.

`zbus` must not get its `tokio` feature: it counts for the whole program, and the file dialogs (`rfd`) then end it.

## Tests

`scripts/selftest/linux-app.sh x11|wayland|package` (containers, see the head of the file). Unit tests: `cargo test --lib` in `client/src-tauri`.

Run on 2026-12-29 and 30, two real apps with WebKit in containers: talking both ways, sharing a window, a screen and one program's sound, push-to-talk behind
another program, game and music status, idle time, the names over a full-screen window, a sound system that dies and comes back, all nine themes at two
sizes, moving and resizing, a chat window, a pop-up with a reply, the tray, a second start, a new account, a chat service's page (a page of our own),
sharing under Wayland with sway, the Signal helper up to the code to scan.

**UNVERIFIED:** a real computer with Linux: sound cards, microphones, graphics cards (NVIDIA above all), several screens, 125% scaling; GNOME's and KDE's
own windows for choosing what to share; the real websites of the chat services; X11 desktops other than openbox.

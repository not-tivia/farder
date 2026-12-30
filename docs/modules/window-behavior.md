# Tray, close-to-tray and start-minimised (`window_behavior.rs`, `autostart.rs`, `tray.rs`)

**Why:** Farder is meant to be left running like a messenger -- messages arrive, a
pop-up shows, you reply from it -- so closing the window must not mean "stop".

## Behaviour
- **Close (X / title-bar close):** with `close_to_tray` ON (default) the window hides
  and the app keeps running. The first time, a one-off Farder pop-up says so
  ("Farder is still running"). Off: closing quits properly -- hosted servers are
  stopped and the whole process exits (including the hidden notification window,
  which would otherwise keep it alive with no UI).
- **Tray:** left-click opens Farder; right-click shows Open / Quit. Quit is explicit
  (`quit_app`). The tray now has the app icon (without one the entry can be invisible).
- **Start minimised:** the main window is created hidden (`tauri.conf.json`
  `visible: false`) and shown during setup unless starting in the tray, so a hidden
  start never flashes a window.
- **Start with Windows (opt-in):** one value in the user's own `Run` key whose data is
  `"<exe>" --minimized`. Turning it off deletes that value. Only in an installed
  build (a dev build's path would break at the next sign-in). On Linux: the file `~/.config/autostart/farder.desktop`.
- **Tray on Linux** (`linux::tray_library`, `linux::tray_shown`): asked each time, because GNOME shows none by itself and the panel may start after Farder.
  A start in the tray shows the window after 20 seconds if no panel came.

## Safety rules (tested)
- No tray => never start hidden, never hide on close (`decide_close`,
  `should_start_hidden`): there would be no way back in.
- A real quit is never blocked by the close handler.
- The sign-in entry only ever touches `HKCU\...\Run` value `Farder`, with the path
  quoted so spaces cannot split it (the stored command was round-tripped through
  Windows on a throwaway key).

## One copy only (Windows, Linux)
`tauri-plugin-single-instance` (Tauri's own plugin, registered first; on Linux it needs the session bus, so the data folder
is locked as well: `linux::first_copy`). Launching Farder again while it is running -- typically from the shortcut while
it sits in the tray -- starts a process that exits at once and hands over to the first:

A copy started with the `FARDER_DATA` environment variable set is NOT folded into the first: that variable gives it a separate data folder, i.e. a separate identity, and `scripts/second-identity.ps1` uses it to run a second identity beside the first. (`FARDER_ONE_COPY` beside it takes the lock anyway: only the self-test sets it, to see an account switch hand it over.)

- the running window is shown (`plan_second_launch` / `on_second_launch`);
- a launch from the sign-in entry (`--minimized`) does NOT throw the window open;
- a `farder://` link the second launch was started with is forwarded to the running
  copy as the `deep-link` event (a link click starts a new process with the URL as an
  argument, so without this it would be silently dropped). Only `farder://` links are
  forwarded.

The dependency adds one crate (`tauri-plugin-single-instance` 2.4.5, tauri-apps,
Apache-2.0/MIT); everything it needs was already in the build. Not on phones.

## Verification status
Unit-tested: the close/start decisions, the registry argument shapes. UNVERIFIED until
run on Windows: the tray icon appearing, left-click opening, hide-on-close, a hidden
start, the first-time hint, and that a hidden window really stops its timers.

## Self-test windows (`test_window.rs`)
The self-test runs on a PC somebody is using, so its windows stay on the second monitor and never take the keyboard.
`scripts/selftest/start-pair.ps1` starts the apps with `FARDER_TEST_MONITOR=second`; nothing else sets it, and without it
the app behaves as described above.

- `plugin()` runs for every window the app creates: it moves the window to the monitor that is not the main one and makes
  it unfocusable. The buddy and chat windows are created hidden in this mode and shown after the move. The screen-share
  pop-out is opened by the page, so it can appear for an instant before it is moved.
- `quiet(context)`: the main window is created unfocused, which is what makes its first `show()` not take the keyboard
  (`set_focusable(false)` alone does not). The buddy and chat windows are built with `focused(false)`.
- The test build is a console program, so `start-pair.ps1` starts it with `CREATE_NO_WINDOW`: otherwise each app also
  opens a black console window on the main monitor.
- `overlay_monitor(app)`: the monitor for the pop-up and the edge strip (the main one in a normal run).
- `focus(win)`: `set_focus`, skipped in the self-test.
- With only one monitor on, `test-screen.ps1` refuses, unless `FARDER_TEST_SCREEN` names that monitor's model (say
  `VG27A`: the one set aside for tests while the other is off) and nobody has used the PC for ten minutes. The apps then
  run with `FARDER_TEST_MONITOR=only`, and end as soon as somebody touches the mouse or keyboard. `-Monitor primary`
  allows the main one outright.
- Proof: `watch-monitor.ps1` looks at every window of both apps ten times a second for the whole run. `run-selftest.ps1`
  and `ubuntu-suite.sh` fail if one touched the main monitor.
- What this gives up: the self-test sees the pop-up and the strip at the second monitor's scale, not the main one's, and
  does not exercise real keyboard focus.

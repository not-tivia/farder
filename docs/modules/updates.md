# Module: updates (`client/src-tauri/src/updater.rs`)

**Purpose:** find a newer Farder, and install it only when it is all right to. Windows, installed copies only.

## Two lists, two kinds of release
| file on farder.xyz | who sees it |
|---|---|
| `/updates/latest.json` | **pushed**: every copy finds it by itself, as its owner's setting allows |
| `/updates/optional.json` | **not pushed**: only "Check now" in Settings > Updates shows it, marked optional, and only a click installs it, whatever the setting |

Both have the format of the Tauri updater's static file: `version`, `notes`, `platforms.windows-x86_64.{url,signature}`.

## The person's choice (`update_mode` in settings.json)
| setting | by itself | at quit |
|---|---|---|
| Automatic (default) | looks 1 min after start and every 6 h, downloads and checks | installs, does not start Farder again |
| Ask me | looks, says so (`UpdateBanner`), downloads nothing | nothing |
| Off | **no request at all** | nothing |

Farder never restarts by itself. "Restart now" / "Update now" installs and opens Farder again.
The rules are the pure functions `channels`, `may_download` and `may_install_at_quit`.

## Public surface
- Commands: `get_update_status() -> UpdateStatus`, `set_update_mode(mode)`, `check_for_updates()`, `install_update(version)`.
- Event `update:status` (an `UpdateStatus`) to every window when anything changes; read with `useUpdateStatus`.
- `updater::start(app)` (the background look) and `updater::install_at_quit(app)` (called by `quit_app`).

## What is trusted
- The installer AND the version it was made for are signed (minisign; `requireSignedVersion`), checked against the
  public key in `tauri.conf.json`. A changed file, another key, or an old release dressed up as a new one is refused.
- An older version is never offered.
- **The two lists are not signed.** So nothing in them can make the app do more by itself. Whoever controls
  farder.xyz can at worst withhold updates, or offer a genuine newer release (an optional one as a pushed one).
- farder.xyz sees the address of a computer that asks, and nothing else: no version, name or id is in the address.
  GitHub is never asked.
- A list that is missing or cannot be read does not hide the other one; Check now reports the error only when it found nothing.
- A copy that was not installed (no `uninstall.exe` beside it), and every development build, never asks or installs.

## Gotchas
- The installer ends the app with `process::exit`, so `RunEvent::Exit` never runs: `on_before_exit` stops hosted
  servers, or their program file stays locked.
- `quit_app` is the only quit that installs. When Windows shuts down it does not, so an install is not cut short.
- The installer starts the new version without this process's environment. The test build therefore has its data
  folder built in (`FARDER_BUILD_TEST_DATA`, read at build time only).

## Making a release
1. Raise `version` in `client/src-tauri/tauri.conf.json`.
2. On Windows: `scripts\release\build-installer.ps1 -KeyFile ... -PasswordFile ...` (keys: `~/farder-release-keys`
   on the owner's PC, never in the repository or on GitHub; **if they are lost, no installed copy can ever be updated
   again**).
3. `python3 scripts/release/make_manifest.py <installer> [--optional] [--notes ...]`.
4. Put the installer and then the `.json` in `/updates/` on farder.xyz. Nothing does this by itself.

The installer is not signed for Windows itself (that needs a paid certificate), so SmartScreen warns on first download.

## Tests
- `cargo test --lib updater` in `client/src-tauri`: the rules, and that the committed settings are the safe ones.
- `scripts\selftest\update-test.ps1`: builds two versions of a test Farder, installs, updates and uninstalls for real.

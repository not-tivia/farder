#!/bin/bash
# The browser page on the REAL public site (https://farder.xyz): a throwaway server on this machine registers at the public
# relay, and headless browsers open its links on the site: chat, then a call. No window appears.
#   bash scripts/selftest/guest-live.sh             SHORT=1 skips the call's 60 s wait; GUEST_SITE / GUEST_RELAY_AT override
# Uses 127.0.0.1:8480 for the fixture's owner; stops what it starts. The throwaway server is gone from the relay afterwards.
set -u
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"; cd "$ROOT"
TMP="${SELFTEST_TMP:-/tmp/farder-guest-live}"; mkdir -p "$TMP"
export GUEST_SITE="${GUEST_SITE:-https://farder.xyz}"
# The first relay of the list: ("ip:port", "fingerprint").
FIRST=$(grep -m1 -oE '^    \("[0-9.]+:[0-9]+", "[0-9a-f]{64}"\)' crates/farder-protocol/src/default_relay.rs | sed -E 's/^ *\("([^"]+)", "([^"]+)"\)$/\1,fp=\2/')
export GUEST_RELAY_AT="${GUEST_RELAY_AT:-$FIRST}"
[ -n "$GUEST_RELAY_AT" ] || { echo "no relay address found"; exit 1; }
cargo build -q -p farder-server || exit 1
cargo build -q -p farder-gateway --example guest_fixture || exit 1
( cd scripts/selftest/voice-peer && CMAKE_POLICY_VERSION_MINIMUM=3.5 cargo build -q --target-dir ../../../target/voice-peer ) || exit 1
[ -d scripts/selftest/node_modules/playwright-core ] || (cd scripts/selftest && npm ci --silent) || exit 1
for b in "${BROWSER_EXE:-}" /usr/bin/chromium /usr/bin/chromium-browser /usr/bin/google-chrome; do [ -x "$b" ] && { export BROWSER_EXE="$b"; break; }; done
setsid target/debug/examples/guest_fixture > "$TMP/fixture.log" 2>&1 &
FIX=$!
trap 'kill -- -$FIX 2>/dev/null' EXIT   # its own group (setsid): the fixture and the server it started, nothing else
for _ in $(seq 1 60); do grep -q GUEST_READY "$TMP/fixture.log" && break; sleep 1; done
grep -q GUEST_READY "$TMP/fixture.log" || { echo "fixture did not start"; cat "$TMP/fixture.log"; exit 1; }
NAME=$(grep -oP ' server=\K\S+' "$TMP/fixture.log"); CODE=$(grep -oP ' code=\K\S+' "$TMP/fixture.log")
SHOTS="$TMP" node scripts/selftest/guest-browser.mjs "$GUEST_SITE/$NAME/t#$CODE"; RC=$?
FIXTURE_LOG="$TMP/fixture.log" node scripts/selftest/guest-voice.mjs || RC=1
exit $RC

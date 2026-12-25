#!/bin/bash
# Browser voice in a real headless Chromium (Linux) or Edge (Windows: BROWSER_CHANNEL=msedge) against the real server + gateway.
#   (builds farder-server and the guest_fixture example itself)
#   GUEST_RELAY=1 bash scripts/selftest/guest-voice.sh   the server is behind a real relay, reached under its 64-hex id
#   bash scripts/selftest/guest-voice.sh            SHORT=1 skips the 60 s wait; BROWSER_EXE=/path/to/chromium overrides the browser
# Uses 127.0.0.1:8480 (gateway) and a free port for the page; stops what it starts. No window appears (headless).
set -u
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
TMP="${SELFTEST_TMP:-/tmp/farder-guest-voice}"; mkdir -p "$TMP"
cd "$ROOT"
cargo build -q -p farder-server -p farder-relay || exit 1
cargo build -q -p farder-gateway --example guest_fixture || exit 1
# The app's side of the call (audiopus builds libopus with cmake; a newer cmake needs the policy variable).
( cd scripts/selftest/voice-peer && CMAKE_POLICY_VERSION_MINIMUM=3.5 cargo build -q --target-dir ../../../target/voice-peer ) || exit 1
[ -d scripts/selftest/node_modules/playwright-core ] || (cd scripts/selftest && npm ci --silent) || exit 1
node --test scripts/selftest/voice-core.test.mjs 2>&1 | grep -E "^ℹ (pass|fail)"
setsid target/debug/examples/guest_fixture > "$TMP/fixture.log" 2>&1 &
FIX=$!
for _ in $(seq 1 60); do grep -q GUEST_READY "$TMP/fixture.log" 2>/dev/null && break; sleep 1; done
grep -q GUEST_READY "$TMP/fixture.log" || { echo "fixture did not start"; cat "$TMP/fixture.log"; kill $FIX; exit 1; }
FIXTURE_LOG="$TMP/fixture.log" node scripts/selftest/guest-voice.mjs
RC=$?
kill -- -$FIX 2>/dev/null   # its own group (setsid): the fixture and the server it started, nothing else
exit $RC

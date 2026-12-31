#!/bin/bash
# The real app, twice, on invisible Linux screens, and scenarios of driver.mjs on it (see invisible-pair.mjs for what that does not cover).
#   bash scripts/selftest/invisible-pair.sh "core dm helpers forum"
# Set XVFB, WEBDRIVER and CHROMIUM when they are not where the system keeps them, and MIC for microphones that say something.
# Order matters as in run-selftest.ps1: `core` first, `dm` before `marks`, `direct` before `unread` and `forward`.
# Not possible here: buddy, messenger, connectors, popup, strip, tray (small windows), voice, accounts (restarts the app), and those for ubuntu-suite.sh.
set -u -o pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"; OUT="${XV:-$(mktemp -d)}"; T="${CARGO_TARGET_DIR:-$ROOT/target}/debug"
cd "$ROOT/client" && npx vite build > "$OUT/build.txt" 2>&1 && echo '<!doctype html><title>bridge</title>' > dist/bridge.html || { tail "$OUT/build.txt"; exit 1; }
touch src-tauri/src/lib.rs   # the pages are part of the program
(cd "$ROOT" && cargo build -p farder-server && cd client/src-tauri && cargo build --features tauri/custom-protocol) >> "$OUT/build.txt" 2>&1 || { tail -20 "$OUT/build.txt"; exit 1; }
mkdir -p "$OUT/bin"; cp "$T/farder-client" "$T/farder-server" "$OUT/bin/"
cd "$ROOT"
# No file of several GB for a crash: the program's own words say where it was.
XV="$OUT" FARDER_BIN="$OUT/bin/farder-client" DIST="$ROOT/client/dist" prlimit --core=1:1 node scripts/selftest/invisible-pair.mjs > "$OUT/pair.out" 2>&1 &
PAIR=$!; trap 'kill $PAIR 2>/dev/null' EXIT
for _ in $(seq 90); do grep -q READY "$OUT/pair.out" && break; kill -0 $PAIR 2>/dev/null || break; sleep 1; done
grep -q READY "$OUT/pair.out" || { tail "$OUT/pair.out"; exit 1; }
bad=0
for s in ${1:-core}; do
  echo "== $s"; STATE="$OUT/state.json" DATAROOT="$OUT" RESULTS="$OUT/r-$s.json" SHOTS="$OUT/shots" timeout 900 node scripts/selftest/driver.mjs "$s" 2>&1 | cut -c1-400 || bad=$((bad+1))
done
echo "pictures and logs: $OUT"; exit $((bad > 0))

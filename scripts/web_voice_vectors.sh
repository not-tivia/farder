#!/bin/bash
# Builds the browser guest WebAssembly (scripts/build_guest_web.sh) and runs the voice crypto in Node:
# the fixed cross vectors, a round trip, the refusals, and "no key and no counter exposed".
# Needs node (no npm packages). Exit code is non-zero on any failure.
set -e
cd "$(dirname "$0")/.."
bash scripts/build_guest_web.sh > /dev/null
node --no-warnings scripts/web_voice_vectors.mjs

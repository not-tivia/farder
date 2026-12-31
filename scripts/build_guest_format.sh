#!/bin/bash
# Makes website/guest/format.js, which the guest page uses, from the app's own client/src/lib/format.ts. The page is served as it is, so run this and
# commit the result with every change of format.ts or spoiler.ts. With --check it only says whether that was done.
set -e
cd "$(dirname "$0")/../client"
out=../website/guest/format.js
[ "$1" = --check ] && { out=$(mktemp); trap 'rm -f "$out"' EXIT; }
npx esbuild src/lib/format.ts --bundle --format=esm --charset=utf8 --log-level=error --banner:js="// Made from client/src/lib/format.ts by scripts/build_guest_format.sh. Do not edit." --outfile="$out" --allow-overwrite
[ "$1" != --check ] || cmp "$out" ../website/guest/format.js

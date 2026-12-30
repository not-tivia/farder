#!/bin/bash
# Makes the Linux app: a .deb (Ubuntu, Debian, Mint), an .rpm (Fedora, openSUSE) and an AppImage (one file, for the others).
#   scripts/release/build-linux.sh [output folder]
# Needs Docker, and Node on this computer for the pages. Everything else happens in a container with an old Ubuntu (22.04): a program
# runs only where the C library is at least as new as where it was built. Nothing is signed or put online. See docs/modules/linux.md.
set -e
ROOT=$(cd "$(dirname "$0")/../.." && pwd); OUT=$(realpath -m "${1:-$ROOT/target/linux}"); CACHE=${CACHE:-$HOME/.cache/farder-linux-build}
mkdir -p "$OUT" "$CACHE"/{cargo,target,home}
(cd "$ROOT/client" && npm run build)
docker build -q -t farder-linux-build - <<'D'
FROM ubuntu:22.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends build-essential cmake nasm pkg-config curl file wget ca-certificates git python3 xdg-utils \
  libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libasound2-dev libssl-dev libxdo-dev libpulse-dev patchelf squashfs-tools \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav gstreamer1.0-tools
D
docker run --rm -u "$(id -u):$(id -g)" ${CPUS:+--cpus $CPUS} ${MEMORY:+--memory $MEMORY} -e HOME=/cache/home -e CARGO_HOME=/cache/cargo -e RUSTUP_HOME=/cache/rustup -e CARGO_TARGET_DIR=/cache/target \
  -e APPIMAGE_EXTRACT_AND_RUN=1 -e CARGO_BUILD_JOBS="${JOBS:-}" -v "$CACHE":/cache -v "$ROOT":/farder -v "$(realpath "$ROOT/client/node_modules")":/node_modules:ro -w /farder farder-linux-build bash -ec '
  export PATH=/cache/cargo/bin:/cache/node/bin:$PATH
  [ -x /cache/cargo/bin/cargo ] || curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none --no-modify-path
  [ -x /cache/node/bin/node ] || { mkdir -p /cache/node; curl -sSfL https://nodejs.org/dist/v22.22.0/node-v22.22.0-linux-x64.tar.xz -o /cache/node.tar.xz; python3 -c "import tarfile; tarfile.open(\"/cache/node.tar.xz\").extractall(\"/cache/node.new\")"; mv /cache/node.new/*/* /cache/node/; }
  # Pinned: the same source gives the same program, and tauri-build does not yet know the folders of the newest Cargo.
  rustup toolchain install 1.94.1 --profile minimal; export RUSTUP_TOOLCHAIN=1.94.1
  cargo build --release --locked -p farder-server
  mkdir -p client/src-tauri/binaries; cp /cache/target/release/farder-server client/src-tauri/binaries/farder-server-x86_64-unknown-linux-gnu
  rm -rf /cache/target/release/bundle
  cd client/src-tauri
  # The pages are made already.
  node /node_modules/@tauri-apps/cli/tauri.js build --config "{\"build\":{\"beforeBuildCommand\":\"\"}}" -- --locked
  # The one file gets smaller, and rid of what does not work elsewhere; then it is packed again.
  cd /cache/target/release/bundle/appimage; F=$(ls *.AppImage); rm -f "$F"; python3 /farder/scripts/release/trim-appimage.py Farder.AppDir
  ARCH=x86_64 OUTPUT="$F" LDAI_OUTPUT="$F" "$HOME/.cache/tauri/linuxdeploy-plugin-appimage.AppImage" --appdir Farder.AppDir; [ -s "$F" ]'
rm -f "$OUT"/Farder*; cp "$CACHE"/target/release/bundle/deb/*.deb "$CACHE"/target/release/bundle/rpm/*.rpm "$CACHE"/target/release/bundle/appimage/*.AppImage "$OUT/"; (cd "$OUT" && sha256sum Farder* | tee SHA256SUMS); ls -la "$OUT"

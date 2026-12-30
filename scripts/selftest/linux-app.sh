#!/bin/bash
# The Linux app in containers, on desktops nobody sees. No window, sound or microphone of this computer is used.
#   scripts/selftest/linux-app.sh x11|wayland|package <file> [image]
# x11 (Ubuntu 24.04) and wayland (Fedora 43, sway) need the app built with `--features tauri/custom-protocol` on a system no newer than theirs:
#   BIN=<folder with farder-client and farder-server>
# package: installs a .deb or .rpm, or unpacks an AppImage, in a clean system of that image, and starts it there (linux-package.sh).
#   With FEATURES=x11|wayland the tests above are run with that installed program instead (wayland: image farder-linux-fedora).
set -e
HERE=$(cd "$(dirname "$0")" && pwd); OUT=$(realpath -m "${OUT:-/tmp/farder-linux-out}"); rm -rf "$OUT"; mkdir -p "$OUT"
NODE=$(dirname "$(realpath "$(command -v node)")")
# Each part begins with new people, so in a folder of its own.
N=0
run() { local img=$1 kit=$2; shift 2; N=$((N+1)); local O=$OUT/$N-${kit%.mjs}; mkdir -p "$O"
  docker run --rm --init -u 1000:1000 --cpus 6 --memory 6g --shm-size 1g -e HOME=/tmp/h -e OUT="$O" --tmpfs /tmp/h:uid=1000 -v "$O":"$O" -v "$HERE":/kit:ro -v "$NODE":/node:ro "$@" "$img" \
    timeout 540 prlimit --core=1:1 /node/node "/kit/$kit"; }
case "$1" in
x11) docker build -q -t farder-linux-try - >/dev/null <<'D'
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends xvfb xauth x11-utils xdotool openbox imagemagick dbus dbus-x11 pulseaudio pulseaudio-utils libasound2-plugins alsa-utils procps python3 fonts-dejavu-core fonts-liberation ca-certificates xterm sox python3-dbus python3-gi wmctrl
RUN apt-get install -y --no-install-recommends libwebkit2gtk-4.1-0 webkit2gtk-driver libayatana-appindicator3-1 gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav
D
  run farder-linux-try linux-app.mjs -e APP="$BIN/farder-client" -v "$BIN":"$BIN":ro
  # The looks and the small windows; then the window of a chat service. The pictures are in $OUT.
  run farder-linux-try linux-looks.mjs -e APP="$BIN/farder-client" -v "$BIN":"$BIN":ro
  # Only a test build (cargo build without --release) takes the page of ours for the service; a real one would open the real page: TEST_BUILD=1.
  [ -z "$TEST_BUILD" ] || run farder-linux-try linux-looks.mjs -e WEB=1 -e APP="$BIN/farder-client" -v "$BIN":"$BIN":ro ;;
wayland) docker build -q -t farder-linux-fedora - >/dev/null <<'D'
FROM fedora:43
RUN dnf -y install --setopt=install_weak_deps=False /usr/bin/WebKitWebDriver webkit2gtk4.1 sway swaybg xorg-x11-server-Xwayland xorg-x11-server-Xvfb openbox xterm xdotool xdg-desktop-portal xdg-desktop-portal-wlr pipewire pipewire-pulseaudio wireplumber pipewire-gstreamer \
  gstreamer1-plugins-base gstreamer1-plugins-good gstreamer1-plugins-bad-free grim pulseaudio-utils sox ImageMagick procps-ng dbus-daemon dbus-tools libayatana-appindicator-gtk3 alsa-plugins-pulseaudio python3-dbus python3-gobject dejavu-sans-fonts util-linux glib2 which && dnf clean all
# The bus wants to know its user; the packaged sway asks for a right that a container does not give.
RUN useradd -u 1000 -M farder && cp /usr/bin/sway /usr/local/bin/sway
D
  run farder-linux-fedora linux-wayland.mjs -e APP="$BIN/farder-client" -v "$BIN":"$BIN":ro ;;
package) F=$(realpath "$2"); IMG=${3:-ubuntu:22.04}; chmod 777 "$OUT"
  docker run --rm --init --ulimit core=1:1 -e FEATURES="$FEATURES" -e NO_DECODER="$NO_DECODER" --cpus 6 --memory 6g --shm-size 1g -e OUT="$OUT" -v "$OUT":"$OUT" -v "$HERE":/kit:ro -v "$NODE":/node:ro -v "$F":"/pkg/$(basename "$F")":ro "$IMG" bash /kit/linux-package.sh "/pkg/$(basename "$F")" ;;
*) sed -n 2,7p "$0"; exit 2 ;;
esac

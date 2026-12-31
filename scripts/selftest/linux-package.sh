#!/bin/bash
# In a clean system, as root: installs the package with nothing but what it asks for itself, then uses it as an ordinary person.
#   linux-package.sh /pkg/<file>.deb|.rpm|.AppImage      (see linux-app.sh)
# FEATURES=x11|wayland: not that, but the big test of that name with the installed program (calls, sharing, ...), with what a desktop has.
P=$1; export DEBIAN_FRONTEND=noninteractive; fail=0
say() { if [ "$1" = 0 ]; then echo "PASS $2"; else echo "FAIL $2"; fail=1; fi; }
. /etc/os-release; echo "== $PRETTY_NAME, $(basename "$P")"
if command -v apt-get >/dev/null; then
  apt-get update >/dev/null 2>&1
  case $P in *.deb) apt-get install -y --no-install-recommends "$P" >"$OUT/install.txt" 2>&1; say $? "it installs, with everything it needs"; dpkg -s farder 2>/dev/null | grep -E "^(Package|Version|Depends)";; esac
  apt-get install -y --no-install-recommends xvfb xauth xdotool openbox imagemagick dbus x11-utils procps curl libgl1 libegl1 xdg-utils wmctrl >/dev/null 2>&1
else
  dnf -y install --setopt=install_weak_deps=False xorg-x11-server-Xvfb xdotool openbox ImageMagick dbus-daemon xprop procps-ng curl mesa-libGL mesa-libEGL libglvnd-gles alsa-lib xdg-utils wmctrl which >/dev/null 2>&1
  case $P in *.rpm) dnf -y install --setopt=install_weak_deps=False "$P" >"$OUT/install.txt" 2>&1; say $? "it installs, with everything it needs"; rpm -qR farder | grep -v rpmlib | sort -u | tr '\n' ' '; echo;; esac
fi
useradd -m tester 2>/dev/null; chmod 777 "$OUT"
case $P in
*.deb|*.rpm) APP=/usr/bin/farder-client; D=$(grep -l "farder-client" /usr/share/applications/*.desktop)
  [ -n "$D" ] && grep -q "x-scheme-handler/farder" "$D"; say $? "its entry in the menu opens farder:// links"; cat "$D"
  [ -x /usr/bin/farder-server ]; say $? "the server for hosting is there" ;;
*) # What every desktop has, and an AppImage therefore leaves out.
  command -v apt-get >/dev/null && { apt-get install -y --no-install-recommends libasound2t64 libgles2 || apt-get install -y --no-install-recommends libasound2 libgles2; } >/dev/null 2>&1
  cd /home/tester && cp "$P" Farder.AppImage && chmod 755 Farder.AppImage && chown tester Farder.AppImage; APP=/home/tester/Farder.AppImage; export APPIMAGE_EXTRACT_AND_RUN=1 ;;
esac
if [ -n "$FEATURES" ]; then
  if command -v apt-get >/dev/null; then
    apt-get install -y --no-install-recommends pulseaudio pulseaudio-utils libasound2-plugins alsa-utils dbus-x11 xterm sox python3 python3-dbus python3-gi webkit2gtk-driver fonts-dejavu-core >/dev/null 2>&1
    [ -n "$NO_DECODER" ] || apt-get install -y --no-install-recommends gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav >/dev/null 2>&1
  fi
  case $P in *.AppImage) cd /opt && "$P" --appimage-extract >/dev/null 2>&1; chmod -R a+rX squashfs-root; APP=/opt/squashfs-root/AppRun;; esac
  kit=linux-app.mjs; [ "$FEATURES" = wayland ] && kit=linux-wayland.mjs
  exec su tester -c "mkdir -p /tmp/h; HOME=/tmp/h OUT=$OUT APP=$APP NO_DECODER=$NO_DECODER ONE_FILE=$([ -d /opt/squashfs-root ] && echo 1) timeout 540 prlimit --core=1:1 /node/node /kit/$kit"
fi
cat > /tmp/person.sh <<'S'
APP=$1; export XDG_RUNTIME_DIR=/tmp/rt DISPLAY=:9 LIBGL_ALWAYS_SOFTWARE=1; mkdir -p /tmp/rt; chmod 700 /tmp/rt; cd ~
say() { if [ "$1" = 0 ]; then echo "PASS $2"; else echo "FAIL $2"; fi; }
Xvfb :9 -screen 0 1400x900x24 >/dev/null 2>&1 & sleep 2; openbox >/dev/null 2>&1 & sleep 1
$APP > $OUT/app.txt 2>&1 & sleep 25
W=$(for w in $(xdotool search --onlyvisible --name '^Farder$'); do [ $(xdotool getwindowgeometry --shell $w | sed -n 's/WIDTH=//p') -gt 700 ] && echo $w; done | head -1); [ -n "$W" ]; say $? "the window opens"
import -window root $OUT/start.png; C=$(convert $OUT/start.png -format %k info:); [ "$C" -gt 40 ]; say $? "a page is drawn in it ($C colours)"
N=$(pgrep -xc farder-client); timeout 40 $APP farder://relay/x/y/z > $OUT/second.txt 2>&1; R=$?; [ $R = 0 ] && [ "$(pgrep -xc farder-client)" -le "$N" ]; say $? "a second start (a farder:// link) hands over to the first and ends (code $R)"
sleep 2; import -window root $OUT/link.png
xdotool windowmove $W 60 60; wmctrl -i -c $(printf "0x%08x" $W); sleep 5; ! pgrep -x farder-client >/dev/null; say $? "without a tray, closing the window ends Farder"
S
su tester -c "OUT=$OUT APPIMAGE_EXTRACT_AND_RUN=$APPIMAGE_EXTRACT_AND_RUN dbus-run-session -- bash /tmp/person.sh $APP" 2>/dev/null | tee /tmp/r; grep -q ^FAIL /tmp/r && fail=1
grep -iE "panicked|error" "$OUT/app.txt" | head -5
exit $fail

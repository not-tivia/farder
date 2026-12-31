#!/usr/bin/env python3
"""Makes the folder of the AppImage smaller before it is packed (build-linux.sh).

1. The two Wayland libraries the graphics driver uses itself step aside: with ours beside a newer driver the page stays empty (seen on Fedora 43).
   They are only used where the computer has none.
2. Of GStreamer's parts only those stay that play what people send each other and show a shared screen.
3. Every library nobody asks for any more goes too.
"""
import os, re, subprocess, sys
KEEP = """app audioconvert audioparsers audioresample audiofx audiobuffersplit autodetect coreelements deinterlace gio isomp4 libav matroska mpg123 ogg openh264 opengl
opus opusparse playback pulseaudio soup typefindfunctions videoconvert videofilter videoparsersbad videorate videoscale volume vorbis vpx wavparse flac id3demux
interleave audiorate videocrop""".split()
root = sys.argv[1]; lib = os.path.join(root, "usr/lib"); gst = os.path.join(lib, "gstreamer-1.0")
size = lambda: sum(os.lstat(os.path.join(d, f)).st_size for d, _, fs in os.walk(root) for f in fs) // 2**20
before = size()
for f in os.listdir(gst):
    if f.endswith(".so") and f[len("libgst"):-3] not in KEEP: os.remove(os.path.join(gst, f))
def needs(path):
    out = subprocess.run(["readelf", "-d", path], capture_output=True, text=True).stdout
    return set(re.findall(r"\(NEEDED\).*\[(.+?)\]", out))
here = {f for f in os.listdir(lib) if ".so" in f and not os.path.isdir(os.path.join(lib, f))}
for n in ("client", "server"):
    f = f"libwayland-{n}.so.0"
    if f in here: os.makedirs(os.path.join(root, "usr/spare", n)); os.rename(os.path.join(lib, f), os.path.join(root, "usr/spare", n, f)); here.discard(f)
with open(os.path.join(root, "apprun-hooks/linuxdeploy-plugin-gtk.sh"), "a") as h:
    h.write("""
for n in client server; do
  { ldconfig -p 2>/dev/null || /sbin/ldconfig -p; } | grep -q "libwayland-$n.so.0" || export LD_LIBRARY_PATH="${LD_LIBRARY_PATH:+$LD_LIBRARY_PATH:}$APPDIR/usr/spare/$n"
done
""")
# What starts the asking: every program and everything loaded by name. Those lie in folders of their own; the few beside the others are named.
asked, todo = set(), [os.path.join(d, f) for d, _, fs in os.walk(root) for f in fs if d != lib and not os.path.islink(os.path.join(d, f))]
BY_NAME = ("libayatana-appindicator3", "libgstreamer-1.0", "libgstapp-1.0", "libssl", "libnss", "libsoftokn", "libfreebl", "libcups")
todo += [os.path.join(lib, f) for f in here if f.startswith(BY_NAME)]; asked |= {f for f in here if f.startswith(BY_NAME)}
while todo:
    p = todo.pop()
    with open(p, "rb") as h:
        if h.read(4) != b"\x7fELF": continue
    for n in needs(p) & here - asked: asked.add(n); todo.append(os.path.join(lib, n))
for f in here - asked: os.remove(os.path.join(lib, f))
print(f"{before} MB -> {size()} MB; {len(asked)} libraries, {len(os.listdir(gst))} parts of GStreamer")

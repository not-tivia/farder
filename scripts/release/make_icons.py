#!/usr/bin/env python3
"""Draws Farder's mark (website/favicon.svg) as the app icon and the installer's pictures. Needs Pillow and client/node_modules."""
import pathlib, subprocess, tempfile
from PIL import Image, ImageDraw

ROOT = pathlib.Path(__file__).resolve().parents[2]
TAURI = ROOT / "client/src-tauri"
TOP, END, EDGE = (0x33, 0x89, 0xFF), (0x00, 0x58, 0xE6), (0x00, 0x3C, 0x74)


def shade(w, h, top=TOP, end=END):
    img = Image.new("RGB", (w, h))
    for y in range(h):
        img.paste(tuple(round(a + (b - a) * y / max(h - 1, 1)) for a, b in zip(top, end)), (0, y, w, y + 1))
    return img


def mark(size):
    """The 64x64 drawing, larger and smooth."""
    n = 4096; k = n / 64
    img, tile = Image.new("RGBA", (n, n)), Image.new("L", (n, n))
    ImageDraw.Draw(img).rounded_rectangle([1 * k, 1 * k, 63 * k, 63 * k], 11 * k, fill=EDGE)
    ImageDraw.Draw(tile).rounded_rectangle([3 * k, 3 * k, 61 * k, 61 * k], 9 * k, fill=255)
    img.paste(shade(n, n), (0, 0), tile)
    ImageDraw.Draw(img).polygon([(x * k, y * k) for x, y in [(22, 16), (44, 16), (44, 25), (31, 25), (31, 33), (42, 33), (42, 42), (31, 42), (31, 53), (22, 53)]], fill="white")
    return img.resize((size, size), Image.LANCZOS)


with tempfile.TemporaryDirectory() as t:
    mark(1024).save(f"{t}/mark.png")
    subprocess.run(["npx", "tauri", "icon", f"{t}/mark.png", "-o", f"{t}/out"], cwd=ROOT / "client", check=True, capture_output=True)
    for old in (TAURI / "icons").iterdir():
        new = pathlib.Path(t, "out", old.name)
        if new.exists(): old.write_bytes(new.read_bytes())
        else: print("not made:", old.name)

side = shade(164, 314, TOP, EDGE); m = mark(96); side.paste(m, (34, 60), m)
side.save(TAURI / "installer/sidebar.bmp")
head = Image.new("RGB", (150, 57), "white"); m = mark(41); head.paste(m, (101, 8), m)
head.save(TAURI / "installer/header.bmp")

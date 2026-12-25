#!/usr/bin/env python3
"""Write the list the app reads to find a new version, next to a signed installer. Publishes nothing.

  make_manifest.py <Farder_x.y.z_x64-setup.exe> [--optional] [--notes TEXT] [--base https://farder.xyz/updates]

latest.json   = pushed to everybody, as each person's setting allows.
optional.json = NOT pushed: only "Check now" in Settings > Updates shows it, and only a click installs it.
"""
import argparse, base64, json, pathlib, re, sys


def manifest(installer: pathlib.Path, notes: str, base: str) -> dict:
    sig = pathlib.Path(str(installer) + ".sig").read_text().strip()
    signed = re.search(r"\tversion:(\S+)", base64.b64decode(sig).decode())
    if not signed:
        sys.exit("this signature does not say which version it is for; the app would refuse it")
    if f"_{signed[1]}_" not in installer.name:
        sys.exit(f"the installer's name and its signed version ({signed[1]}) disagree")
    url = f"{base.rstrip('/')}/{installer.name.replace(' ', '%20')}"
    return {"version": signed[1], "notes": notes, "platforms": {"windows-x86_64": {"url": url, "signature": sig}}}


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("installer", type=pathlib.Path)
    p.add_argument("--optional", action="store_true")
    p.add_argument("--notes", default="")
    p.add_argument("--base", default="https://farder.xyz/updates")
    a = p.parse_args()
    out = a.installer.with_name("optional.json" if a.optional else "latest.json")
    out.write_text(json.dumps(manifest(a.installer, a.notes, a.base), indent=2) + "\n")
    print(out)

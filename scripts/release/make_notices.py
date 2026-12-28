#!/usr/bin/env python3
"""Write the licences of everything that is inside Farder's Windows app into client/public/licenses/ (Settings > About shows them).

  make_notices.py            write third-party.txt and farder.txt (needs the crates and client/node_modules on this computer)
  make_notices.py --check    fail when a lock file names other packages than third-party.txt was made from (reads files only)

Covers the app and the server beside it, npm packages and the emoji pictures. Not covered: tools that only build it.
"""
import collections, hashlib, json, os, pathlib, re, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
OUT = ROOT / "client/public/licenses"
TEXTS = pathlib.Path(__file__).parent / "texts"
LOCKS = ["Cargo.lock", "client/src-tauri/Cargo.lock", "client/package-lock.json"]
NAMES = re.compile(r"^(licen[cs]e|copying|notice|unlicense|copyright|patents)", re.I)
SKIP = {"target", "node_modules", "tests", "test", "examples", "benches", ".git"}
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the
"Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to
the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""
BSD = """Redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following disclaimer.
2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following disclaimer in the
   documentation and/or other materials provided with the distribution.
%s
THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED
TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR
CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO,
PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF
LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE."""
THIRD = "3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote products derived from this\n   software without specific prior written permission.\n"


def stamp():
    """Which packages, at which versions, the lock files name."""
    h = hashlib.sha256()
    for lock in LOCKS:
        h.update((ROOT / lock).read_bytes().replace(b"\r\n", b"\n"))
    return h.hexdigest()


def crates(manifest):
    """The crates linked into the program of this manifest on Windows: normal dependencies, not those that only build it."""
    meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked", "--offline", "--filter-platform", "x86_64-pc-windows-msvc",
                                      "--manifest-path", str(ROOT / manifest)], check=True, capture_output=True, text=True).stdout)
    packages, nodes = {p["id"]: p for p in meta["packages"]}, {n["id"]: n for n in meta["resolve"]["nodes"]}
    here = str((ROOT / manifest).resolve())
    todo, seen = [p["id"] for p in meta["packages"] if p["manifest_path"] == here], set()
    while todo:
        i = todo.pop()
        if i in seen: continue
        seen.add(i)
        todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    return [packages[i] for i in seen if packages[i]["source"]]


def files(folder, deep=True):
    found = []
    for at, dirs, names in os.walk(folder):
        dirs[:] = sorted(d for d in dirs if deep and d.lower() not in SKIP)
        found += [pathlib.Path(at, n) for n in sorted(names) if NAMES.match(n) and not n.endswith((".rs", ".js", ".py", ".html", ".toml"))]
    return [t for t in dict.fromkeys(f.read_text("utf-8", "replace").replace("\r\n", "\n").strip() for f in found) if t]


def fallback(name, licence, authors):
    """The package ships no licence file: the text its own description names."""
    who = f"Copyright (c) {', '.join(re.sub(r' *<[^>]*>', '', a) for a in authors) or f'the {name} authors'}\n\n"
    has = lambda x: re.search(rf"(?<![\w-]){re.escape(x)}(?![\w-])", licence)
    if has("MIT"): return who + MIT
    if has("Apache-2.0"): return (TEXTS / "Apache-2.0.txt").read_text().strip()
    if has("BSD-3-Clause"): return who + BSD % THIRD
    if has("BSD-2-Clause"): return who + BSD % ""
    for x in ("MPL-2.0", "CC0-1.0"):
        if has(x): return (TEXTS / f"{x}.txt").read_text().strip()
    sys.exit(f"{name}: no licence file, and no text here for '{licence}'")


def collect():
    parts = {}
    for manifest in ("client/src-tauri/Cargo.toml", "crates/farder-server/Cargo.toml"):
        for p in crates(manifest):
            licence = p["license"] or ""
            texts = files(os.path.dirname(p["manifest_path"])) or [fallback(p["name"], licence, p["authors"])]
            parts[f"{p['name']} {p['version']}"] = (licence, p["repository"] or f"https://crates.io/crates/{p['name']}", texts)
    for path, p in json.loads((ROOT / "client/package-lock.json").read_text())["packages"].items():
        if not path or p.get("dev") or p.get("optional"): continue
        name, folder = path.split("node_modules/")[-1], ROOT / "client" / path
        about = json.loads((folder / "package.json").read_text())
        repo = about.get("repository") or {}
        repo = repo if isinstance(repo, str) else repo.get("url", "")
        author = about.get("author") or ""
        author = author if isinstance(author, str) else author.get("name", "")
        parts[f"{name} {p['version']} (npm)"] = (p.get("license", ""), repo or f"https://www.npmjs.com/package/{name}", files(folder) or [fallback(name, p.get("license", ""), [author] if author else [])])
    parts["Twemoji 15 (emoji pictures)"] = ("CC-BY-4.0", "https://github.com/jdecked/twemoji", ["Copyright (c) Twitter, Inc and other contributors. Unchanged.\n\n" + (TEXTS / "CC-BY-4.0.txt").read_text().strip()])
    return parts


def main():
    out = OUT / "third-party.txt"
    if "--check" in sys.argv:
        ok = out.exists() and f"Made from: {stamp()}" in out.read_text("utf-8") and (OUT / "farder.txt").read_text().split() == (ROOT / "LICENSE").read_text().split()
        print("NOTICES CHECK PASSED" if ok else "NOTICES CHECK FAILED: a lock file changed; run python3 scripts/release/make_notices.py")
        sys.exit(not ok)
    parts, texts = collect(), collections.defaultdict(list)
    for name, (_, _, own) in sorted(parts.items(), key=lambda x: x[0].lower()):
        for t in own: texts[t].append(name)
    lines = ["Farder is made with the work of many other people. This is all of it, and the licence each part comes with.",
             "The source code of every part is at the address beside its name.", "", f"Made from: {stamp()}", ""]
    lines += [f"{n}  -  {licence}  -  {url}" for n, (licence, url, _) in sorted(parts.items(), key=lambda x: x[0].lower())]
    for t, names in texts.items(): lines += ["", "=" * 100, "For: " + ", ".join(names), "", t]
    OUT.mkdir(parents=True, exist_ok=True)
    out.write_text("\n".join(lines) + "\n", "utf-8", newline="\n")
    (OUT / "farder.txt").write_bytes((ROOT / "LICENSE").read_bytes())
    print(f"{len(parts)} parts, {len(texts)} texts, {out.stat().st_size // 1024} KB")


main()

#!/usr/bin/env python3
"""Looks up past fixes when a message sounds like a bug report (UserPromptSubmit hook).

Searches the places listed in SOURCES and shows the closest matches. Only ever ADDS context: it always exits 0 and
never blocks a message. Matching is by keyword, so results are hints, not answers.
Test: echo '{"prompt":"deleted messages come back"}' | python3 .claude/hooks/recall-solutions.py
"""
import sys, os, json, re, math, subprocess

LOG = "docs/solutions.md"          # the bug log every fix is written to
# (label, kind, path, pattern, how many to show)
#   sections: each heading that matches the pattern, with its text;  blocks: each bullet or heading that names a cause or fix
#   commits: git commits that mention a fix;  notes: Claude's own notes about this project on this computer, if there are any
SOURCES = [
    ("solutions.md", "sections", "docs/solutions.md", "## ", 3),
    ("commit", "commits", "", "", 4),
    ("note", "notes", "", "(reference|feedback)_.*\\.md", 2),
]
BUG = re.compile(r"\b(bugs?|bugged|glitch\w*|broken?|breaks|fail\w*|wrong|(is|are|does|did|wo|ca|was)n'?t|cannot|stuck|crash\w*|"
                 r"error\w*|exception|hangs?|freez\w*|frozen|lag\w*|slow|stale|missing|disappear\w*|invisible|blank|regress\w*|mis-?\w+|"
                 r"not\s+\w+ing|never|keeps?|again|still|duplicat\w*|twice|infinite|why\s+(is|are|did|does|do)|fix|nothing|"
                 r"no\s+\w+\s+(ever\s+)?(happens?|appears?|starts?|shows?)|stops?|stopped|cut\s*off|clip(s|ped|ping)|overlap\w*|"
                 r"flicker\w*|weird|wonky|unstyled|(come|came|coming)s?\s+back|reappear\w*|gone|lost|(got|gets?|gives?|pays?|paid)\s+(no|0|nothing)|off\s+the\s+screen|couldn'?t|"
                 r"don'?t\s+(work|give|show|save|load|open|get|appear|send|connect|count|move|play|update|sell|buy)\w*)\b", re.I)
STOP = set("the and but for with from this that these those your you our are was were will have has had not now then than into "
           "onto over under just like when what why how did does doesn didn isn aren wasn won can cant dont doesnt didnt isnt "
           "still again keeps keep only also same some any all its about after before while which where there here their them "
           "they get got make made use using used one two code please fix fixed bug broken wrong never see seems bot".split())
CAUSE = re.compile(r"\bcauses?\b|\bfix(ed|es)?\b|symptom|\bbug\b", re.I)

def stem(w):
    if len(w) == 4 and w[-1] == "s" and w[-2] != "s": return w[:3]
    for s in ("ing", "ed", "es", "s"):
        if w.endswith(s) and len(w) - len(s) >= 4: return w[:-len(s)]
    return w
def toks(s): return {stem(w) for w in re.findall(r"[a-z0-9]{3,}", s.lower()) if w not in STOP}
def text(p):
    try: return open(p, encoding="utf-8", errors="replace").read()
    except OSError: return ""
def short(s, n=170):
    s = re.sub(r"[*`#]+", "", " ".join(s.split())).strip(" -"); return s if len(s) <= n else s[:n].rsplit(" ", 1)[0] + "..."
def git(root, *a): return subprocess.run(["git", "-C", root, *a], capture_output=True, text=True, errors="replace", timeout=5).stdout

def load(kind, path, pat, root):
    """Yields (where, title, title text, body text)."""
    if kind == "commits":
        for c in git(root, "log", "--no-merges", "-i", "--grep=fix", "--format=%h%x1f%ad%x1f%s%x1f%b%x1e", "--date=short").split("\x1e"):
            p = c.strip().split("\x1f")
            if len(p) == 4: yield f"{p[0]} ({p[1]})", p[2], p[2], p[3][:3000]
        return
    if kind == "notes":
        main = os.path.dirname(git(root, "rev-parse", "--path-format=absolute", "--git-common-dir").strip()) or root
        d = os.path.join(os.path.expanduser("~/.claude/projects"), re.sub(r"[^A-Za-z0-9]", "-", main), "memory")
        for f in sorted(os.listdir(d)) if os.path.isdir(d) else []:
            if re.match(pat, f):
                t = text(os.path.join(d, f)); m = re.search(r"^description:\s*(.+)$", t, re.M)
                yield os.path.join(d, f), (m[1] if m else f), f + " " + (m[1] if m else ""), t[:4000]
        return
    ls = text(os.path.join(root, path)).split("\n")
    if kind == "sections": at = [i for i, l in enumerate(ls) if re.match(pat, l)]
    else: at = [i for i, l in enumerate(ls) if re.match(r"#{1,4} |\s{0,3}(-|\d+\.) ", l)]
    for a, b in zip(at, at[1:] + [len(ls)]):
        body = " ".join(ls[a+1:min(b, a + 60)])
        if kind == "blocks" and not CAUSE.search(ls[a] + body): continue
        yield f"line {a+1}", ls[a] + ("" if len(ls[a]) > 90 or kind == "sections" else " " + body[:120]), ls[a], body[:4000]

def main():
    prompt = (json.loads(sys.stdin.read() or "{}").get("prompt") or "")[:4000]
    if not BUG.search(prompt): return
    words = toks(prompt)
    if not words: return
    root = os.environ.get("CLAUDE_PROJECT_DIR") or os.getcwd()
    docs = []
    for label, kind, path, pat, n in SOURCES:
        try: docs += [(label, w, t, toks(tt), toks(b)) for w, t, tt, b in load(kind, path, pat, root)]
        except Exception: pass   # one unreadable source must not hide the others
    if not docs: return
    df = {w: sum(w in d[3] or w in d[4] for d in docs) for w in words}
    idf = {w: math.log(1 + len(docs) / (1 + df[w])) for w in words if df[w]}
    out = [f"[past fixes] This sounds like a bug. BEFORE forming a theory, open any match below that fits and search {LOG} for the "
           "symptom. If it was fixed before, say so and check whether that fix is still in place. Matches are by keyword only, "
           "so they may not be relevant."]
    for label, kind, path, pat, n in SOURCES:
        r = []
        for l, where, title, tw, bw in docs:
            if l != label: continue
            hit = [w for w in idf if w in tw or w in bw]
            if len(hit) < (1 if len(words) <= 3 else 2): continue
            r.append((sum(idf[w] * (3 if w in tw else 1) for w in hit), where, title))
        for sc, where, title in sorted(r, key=lambda x: -x[0])[:n]: out.append(f"  - {label}, {where}: {short(title)}")
    if len(out) == 1: out.append("  (No keyword match: search by symptom with other words.)")
    print(json.dumps({"hookSpecificOutput": {"hookEventName": "UserPromptSubmit", "additionalContext": "\n".join(out)}}))

if __name__ == "__main__":
    try: main()
    except Exception: pass
    sys.exit(0)

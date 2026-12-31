"""Welcomes who is new, says hello back, and plays a sound of yours in a voice channel.

    python3 greeter.py path/to/farder-program "https://farder.xyz/join/..." doorbell.wav

The invite link is needed only the first time ("" after that)."""
import json, subprocess, sys

program, invite, sound = sys.argv[1:4]
start = [program, "--dir", "greeter", "--name", "Greeter"] + (["--invite", invite] if invite else [])
farder = subprocess.Popen(start, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8")


def do(what, **more):
    print(json.dumps({"do": what, **more}), file=farder.stdin, flush=True)


for line in farder.stdout:
    it = json.loads(line)
    if it["event"] == "message" and not it["from"]["program"]:
        if it["text"] == "!hello":
            do("say", channel=it["channel"], text=f"Hello, {it['from']['name']}!", reply_to=it["message"])
        elif it["text"].startswith("!ring "):
            do("join", channel=it["text"][6:])
            do("play", file=sound)
    elif it["event"] == "joined":
        do("say", channel="general", text=f"Welcome, {it['who']['name']}!")
    elif it["event"] == "played":
        do("leave")
    elif it["event"] == "answer" and not it["ok"]:
        print("not done:", it["why"], file=sys.stderr)

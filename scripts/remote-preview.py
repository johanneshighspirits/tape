#!/usr/bin/env python3
"""Preview the phone remote without Tejp: serves remote.html from disk (edits
show on reload) and pretends to be the deck, so buttons and the counter move.

    python3 scripts/remote-preview.py      # then open http://localhost:7490/?k=dev
"""
import json
import pathlib
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

ROOT = pathlib.Path(__file__).resolve().parent.parent
PAGE = ROOT / "crates/tape-engine/src/remote.html"
FILES = {"/icon.png": (ROOT / "web/public/apple-touch-icon.png", "image/png"),
         "/awake.mp4": (ROOT / "assets/awake.mp4", "video/mp4")}
RATE = 48_000
WIND = 12  # winding speed, × play speed
deck = {"pos": 0.0, "state": "stopped", "at": time.monotonic(), "l": 4 * RATE, "r": 200 * RATE,
        "len": 212 * RATE, "points": [31 * RATE, None, 96 * RATE, None], "rec": True, "song": "first-takes",
        "held": None, "until": 0.0, "start": None,
        "armed": [False] * 8, "names": ["Kick", "", "El.Bass", "", "Vocal", "", "Keys", ""], "stereo": [6]}


def advance():
    now = time.monotonic()
    dt, deck["at"] = now - deck["at"], now
    if deck["held"] is not None and now > deck["until"]:
        deck["held"], deck["state"] = None, "stopped"
    speed = {"playing": 1, "recording": 1, "rewinding": -WIND, "forwarding": WIND}.get(deck["state"], 0)
    if deck["held"] is not None:
        speed = deck["held"]
    deck["pos"] = max(0.0, deck["pos"] + speed * dt * RATE)
    if deck["state"] == "recording":
        deck["len"] = max(deck["len"], deck["pos"])
    if deck["pos"] == 0 and deck["state"] == "rewinding":
        deck["state"] = "stopped"


def stop_to():
    """Like Tejp's stop key: back to where play started, then the marker before."""
    s, pos, start = deck["state"], int(deck["pos"]), deck["start"]
    if s != "stopped":
        return None
    if start is not None and start < pos:
        return (start, "back")
    marks = [(deck["l"], "to L")] + [(p, f"to {i + 1}") for i, p in enumerate(deck["points"]) if p is not None]
    marks += [(deck["r"], "to R"), (0, "to zero")]
    before = [m for m in marks if m[0] < pos]
    return max(before, key=lambda m: m[0]) if before else None


def command(c):
    advance()
    s = deck["state"]
    go = lambda pos: deck.update(pos=float(pos))  # noqa: E731
    if c[:1] == "w" and s != "recording":
        v = int(c[1:]) / 100
        if v == 0:
            if deck["held"] is not None:
                deck["held"], deck["state"] = None, "stopped"
        else:
            deck["held"], deck["until"] = v, time.monotonic() + 0.5
            deck["state"] = "rewinding" if v < 0 else "forwarding"
        print("cmd", c, "->", deck["state"], flush=True)
        return
    if c not in ("rec", "out") and c[:3] != "set":
        deck["held"] = None
    if c == "play" and s != "recording":
        if s == "stopped":
            deck["start"] = int(deck["pos"])
        deck["state"] = "playing"
    elif c == "stop" and s != "stopped":
        deck["state"] = "stopped"
    elif c == "stop":
        to = stop_to()
        if to:
            go(to[0])
    elif c == "rew":
        deck["state"] = "rewinding"
    elif c == "ff":
        deck["state"] = "forwarding"
    elif c == "rec" and deck["rec"] and any(deck["armed"]):
        if s == "stopped":
            deck["start"] = int(deck["pos"])
        deck["state"] = "recording"
    elif c == "out" and s == "recording":
        deck["state"] = "playing"
    elif c[:1] == "a" and c[1:].isdigit():
        t = int(c[1:]) - 1
        on = not deck["armed"][t]
        for u in (t, t + 1) if t in deck["stereo"] else (t,):
            deck["armed"][u] = on
    elif c == "pause":
        if s == "stopped":
            deck["start"] = int(deck["pos"])
        deck["state"] = "stopped" if s != "stopped" else "playing"
    elif c[:2] == "at":
        go(int(c[2:]))
    elif c in ("set1", "set2", "set3", "set4"):
        deck["points"][int(c[3]) - 1] = int(deck["pos"])
    elif c in ("setl", "setr"):
        deck[c[3]] = int(deck["pos"])
    elif c == "zero":
        go(0)
    elif c in ("l", "r"):
        go(deck[c])
    elif c[:1] == "p" and c[1:].isdigit() and deck["points"][int(c[1:]) - 1] is not None:
        go(deck["points"][int(c[1:]) - 1])
    print("cmd", c, "->", deck["state"], flush=True)


def signal(t):
    """Made-up sound on a track, 0-3, as Tejp sends it: an armed track hears
    its input (a voice coming and going), the others play while the tape
    rolls, each with its own rhythm; track 8 stays silent."""
    import math, time
    now = time.time()
    if deck["armed"][t]:
        level = 0.5 + 0.5 * math.sin(now * 1.3 + t)
    elif deck["state"] in ("playing", "recording") and t < 7:
        level = 0.55 + 0.45 * math.sin(now * (2 + t * 0.7) + t * 1.9)
    else:
        return 0
    return 3 if level > 0.8 else 2 if level > 0.4 else 1 if level > 0.12 else 0


class Handler(BaseHTTPRequestHandler):
    def send(self, code, kind, body=b""):
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        url = urlparse(self.path)
        if url.path == "/":
            self.send(200, "text/html; charset=utf-8", PAGE.read_bytes())
        elif url.path == "/state":
            advance()
            state = {"pos": int(deck["pos"]), "rate": RATE, "state": deck["state"], "song": deck["song"],
                     "points": deck["points"], "l": deck["l"], "r": deck["r"], "len": int(deck["len"]),
                     "stop": (stop_to() or (None, None))[1],
                     "tracks": [{"t": t + 1, "label": f"{t + 1} + {t + 2}" if t in deck["stereo"] else str(t + 1),
                                 "name": deck["names"][t], "armed": deck["armed"][t], "sig": signal(t)}
                                for t in range(8) if t - 1 not in deck["stereo"]],
                     "rec": deck["rec"]}
            self.send(200, "application/json", json.dumps(state).encode())
        elif url.path in FILES:
            path, kind = FILES[url.path]
            self.send(200, kind, path.read_bytes())
        else:
            self.send(404, "text/plain", b"not here")

    def do_POST(self):
        url = urlparse(self.path)
        if url.path == "/cmd":
            command(parse_qs(url.query).get("c", [""])[0])
            self.send(204, "text/plain")
        else:
            self.send(404, "text/plain", b"not here")

    def log_message(self, *args):
        pass


if __name__ == "__main__":
    print("Phone remote preview on http://localhost:7490/?k=dev", flush=True)
    ThreadingHTTPServer(("127.0.0.1", 7490), Handler).serve_forever()

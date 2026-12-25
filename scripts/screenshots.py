#!/usr/bin/env python3
"""Make the README's pictures in docs/: Tejp's own screens with a made-up song
(crates/tape-tui/src/shots.rs), each in a dark theme people use in Ghostty,
iTerm2 and other terminals. And the phone remote, its real page with
remote-preview.py's made-up deck.

    scripts/screenshots.py

Needs Google Chrome (draws the pictures) and Ghostty (its theme files).
"""
import html, importlib.util, json, os, pathlib, re, subprocess, sys, tempfile, threading
from concurrent.futures import ThreadPoolExecutor

ROOT = pathlib.Path(__file__).resolve().parent.parent
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
THEMES = pathlib.Path("/Applications/Ghostty.app/Contents/Resources/ghostty/themes")

SHOTS = {  # screen: theme
    "recording": "Ghostty Default Style Dark",
    "mixing": "iTerm2 Default",
    "songs": "Catppuccin Mocha",
    "track": "TokyoNight",
    "settings": "Gruvbox Dark",
    "share": "Dracula",
}

CW, CH, SIZE = 9, 19, 15  # a cell, and the font size, in points
PAD, BAR = 16, 34         # around the screen, and the title bar
NAMES = ["Black", "Red", "Green", "Yellow", "Blue", "Magenta", "Cyan", "Gray",
         "DarkGray", "LightRed", "LightGreen", "LightYellow", "LightBlue", "LightMagenta", "LightCyan", "White"]


def theme(name):
    colors = {}
    for line in (THEMES / name).read_text().splitlines():
        if m := re.match(r"palette\s*=\s*(\d+)=(#\w+)", line):
            if int(m[1]) < 16:
                colors[NAMES[int(m[1])]] = m[2]
        elif m := re.match(r"(background|foreground)\s*=\s*(#?\w+)", line):
            colors[m[1]] = "#" + m[2].lstrip("#")
    return colors


def mix(a, b, part):
    """`part` of color a over b."""
    rgb = lambda c: [int(c[i:i + 2], 16) for i in (1, 3, 5)]
    return "#" + "".join(f"{round(x * part + y * (1 - part)):02x}" for x, y in zip(rgb(a), rgb(b)))


def block(ch):
    """Block characters as rectangles (x, y, w, h in cells), so they join up
    the way terminals draw them."""
    n = ord(ch)
    if ch == "▀":
        return 0, 0, 1, .5
    if 0x2581 <= n <= 0x2588:
        h = (n - 0x2580) / 8
        return 0, 1 - h, 1, h
    if 0x2589 <= n <= 0x258F:
        return 0, 0, (0x2590 - n) / 8, 1
    if ch == "▐":
        return .5, 0, .5, 1
    if ch == "▕":
        return 7 / 8, 0, 1 / 8, 1
    if ch in "▘▝▖▗":
        return .5 * (ch in "▝▗"), .5 * (ch in "▖▗"), .5, .5


LINES = {"─": "lr", "│": "ud", "├": "udr", "┤": "udl", "┬": "lrd", "┴": "lru", "┼": "lrud", "└": "ur", "┘": "ul", "┌": "dr", "┐": "dl",
         "╴": "l", "╶": "r"}
ROUND = {"╭": (1, 1), "╮": (-1, 1), "╰": (1, -1), "╯": (-1, -1)}


def svg(rows, colors, title):
    w, h = len(rows[0]) * CW + 2 * PAD, len(rows) * CH + BAR + PAD
    bg, fg = colors["background"], colors["foreground"]
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" font-family="Menlo" font-size="{SIZE}">',
           f'<rect width="{w}" height="{h}" rx="10" fill="{bg}"/>']
    for i, c in enumerate(["#ff5f57", "#febc2e", "#28c840"]):
        out.append(f'<circle cx="{18 + 20 * i}" cy="17" r="6" fill="{c}"/>')
    out.append(f'<text x="{w / 2}" y="21.5" text-anchor="middle" font-size="12" fill="{mix(fg, bg, .55)}">{title}</text>')
    fills, marks = [], []
    for y, row in enumerate(rows):
        for x, (ch, f, b, mods) in enumerate(row):
            f, b = fg if f == "Reset" else colors[f], bg if b == "Reset" else colors[b]
            if "r" in mods:
                f, b = b, f
            if "d" in mods:
                f = mix(f, b, .5)
            px, py = PAD + x * CW, BAR + y * CH
            if b != bg:
                fills.append(f'<rect x="{px}" y="{py}" width="{CW}" height="{CH}" fill="{b}"/>')
            if not ch.strip():
                continue
            mx, my = px + CW / 2, py + CH / 2
            if r := block(ch):
                marks.append(f'<rect x="{px + r[0] * CW}" y="{py + r[1] * CH}" width="{r[2] * CW}" height="{r[3] * CH}" fill="{f}"/>')
            elif ch in LINES:
                ends = {"l": (px, my), "r": (px + CW, my), "u": (mx, py), "d": (mx, py + CH)}
                d = "".join(f"M{mx} {my}L{ends[e][0]} {ends[e][1]}" for e in LINES[ch])
                marks.append(f'<path d="{d}" stroke="{f}" fill="none"/>')
            elif ch in ROUND:
                sx, sy = ROUND[ch]
                d = f"M{mx + sx * CW / 2} {my}Q{mx} {my} {mx} {my + sy * CW / 2}V{my + sy * CH / 2}"
                marks.append(f'<path d="{d}" stroke="{f}" fill="none"/>')
            else:
                bold = ' font-weight="bold"' if "b" in mods else ""
                marks.append(f'<text x="{mx}" y="{py + 14.5}" text-anchor="middle" fill="{f}"{bold}>{html.escape(ch)}</text>')
    return w, h, "\n".join(out + ['<g shape-rendering="crispEdges">'] + fills + ["</g>"] + marks + ["</svg>"])


def shoot(tmp, name, w, h, body, *options):
    """Draw a page of w x h points and save it as docs/<name>.png."""
    page = pathlib.Path(tmp, name + ".html")
    page.write_text(f'<!doctype html><meta charset="utf-8"><style>body{{margin:0}}svg{{display:block}}</style>{body}')
    subprocess.run([CHROME, "--headless", f"--user-data-dir={tmp}/chrome-{name}", "--hide-scrollbars",
                    "--default-background-color=00000000", "--force-device-scale-factor=2", *options,
                    f"--window-size={w},{h}", f"--screenshot={ROOT / 'docs' / name}.png", page.as_uri()],
                   check=True, stderr=subprocess.DEVNULL, timeout=60)


def phone(tmp):
    """The phone remote, playing with the vocal armed, in a phone's outline."""
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("preview", ROOT / "scripts/remote-preview.py")
    preview = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(preview)
    preview.deck.update(pos=63.6 * preview.RATE, state="playing", start=31 * preview.RATE)
    preview.deck["armed"][4] = True
    preview.advance = lambda: None
    preview.signal = lambda t: [3, 0, 2, 0, 2, 0, 1, 0][t]
    server = preview.ThreadingHTTPServer(("127.0.0.1", 0), preview.Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    # A frame, since Chrome's own window can't be as narrow as a phone; its
    # color-scheme makes the page dark.
    shoot(tmp, "phone", 520, 868,
          f'<iframe src="http://127.0.0.1:{server.server_port}/?k=dev" style="display:block;margin:0 auto;width:390px;'
          'height:844px;border:12px solid #2b2e2d;border-radius:52px;color-scheme:dark"></iframe>',
          "--virtual-time-budget=2000")
    server.shutdown()
    return "docs/phone.png  the phone remote"


def main():
    (ROOT / "docs").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        subprocess.run(["cargo", "test", "-q", "-p", "tape-tui", "--bin", "tejp", "readme_", "--", "--ignored"],
                       cwd=ROOT, env={**os.environ, "TEJP_SHOTS": tmp}, check=True, stdout=subprocess.DEVNULL)

        def draw(shot):
            name, theme_name = shot
            rows = json.loads(pathlib.Path(tmp, name + ".json").read_text())
            w, h, picture = svg(rows, theme(theme_name), "tejp")
            shoot(tmp, name, w, h, picture)
            return f"docs/{name}.png  {theme_name}"

        with ThreadPoolExecutor(3) as pool:
            remote = pool.submit(phone, tmp)
            for line in pool.map(draw, SHOTS.items()):
                print(line)
            print(remote.result())


if __name__ == "__main__":
    main()

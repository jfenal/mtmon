#!/usr/bin/env python3
"""Capture an mtmon session in a pty and render it to a PNG.

A small SGR-aware terminal emulator (cursor addressing, erase, the 16-colour
and 256-colour palettes, truecolour, bold/reverse) plus a PIL renderer. The
kitty graphics protocol payloads are counted but not decoded, so a session
with pixel graphics renders its text fallback.

Usage: shot.py <out.png> <cols> <rows> <wait-secs> [keys...]
Keys are written after the first render, then the screen is captured.

Requires Pillow (pip install pillow) for the PNG renderer; the pty capture
half is stdlib-only. Env: MTMON_BIN (binary to run), SHOT_FONT, SHOT_SIZE,
SHOT_PAD.
"""
import os, pty, re, select, struct, sys, termios, time, fcntl
from PIL import Image, ImageDraw, ImageFont

OUT = sys.argv[1]
COLS = int(sys.argv[2])
ROWS = int(sys.argv[3])
WAIT = float(sys.argv[4])
KEYS = sys.argv[5:]

FONT = os.environ.get("SHOT_FONT", "/home/jfenal/.fonts/h/Hack_Regular.ttf")
FONT_SIZE = int(os.environ.get("SHOT_SIZE", "18"))
PAD = int(os.environ.get("SHOT_PAD", "14"))
BG = (24, 24, 28)
FG_DEFAULT = (208, 208, 212)

# ---------------------------------------------------------------- palette
def _xterm256(n):
    if n < 16:
        base = [
            (0, 0, 0), (205, 49, 49), (13, 188, 121), (229, 229, 16),
            (36, 114, 200), (188, 63, 188), (17, 168, 205), (229, 229, 229),
            (99, 99, 123), (205, 49, 49), (13, 188, 121), (229, 229, 16),
            (36, 114, 200), (188, 63, 188), (17, 168, 205), (229, 229, 229),
        ]
        return base[n]
    if n < 232:
        i = n - 16
        r, g, b = i // 36, (i // 6) % 6, i % 6
        conv = lambda v: 0 if v == 0 else 55 + v * 40
        return (conv(r), conv(g), conv(b))
    g = 8 + (n - 232) * 10
    return (g, g, g)

ANSI16 = [
    (0, 0, 0), (170, 0, 0), (0, 170, 0), (170, 85, 0),
    (0, 0, 170), (170, 0, 170), (0, 170, 170), (170, 170, 170),
    (85, 85, 85), (255, 85, 85), (85, 255, 85), (255, 255, 85),
    (85, 85, 255), (255, 85, 255), (85, 255, 255), (255, 255, 255),
]


class Cell:
    __slots__ = ("ch", "fg", "bg", "bold", "rev")

    def __init__(self):
        self.ch = " "
        self.fg = None
        self.bg = None
        self.bold = False
        self.rev = False


class Term:
    def __init__(self, cols, rows):
        self.cols, self.rows = cols, rows
        self.grid = [[Cell() for _ in range(cols)] for _ in range(rows)]
        self.x = self.y = 0
        self.fg = self.bg = None
        self.bold = self.rev = False
        self.pending = bytearray()   # incomplete utf-8 tail
        self.graphics = 0             # kitty graphics payloads seen

    # ---- attribute state ----
    def sgr(self, params):
        if not params:
            params = [0]
        i = 0
        while i < len(params):
            p = params[i]
            if p == 0:
                self.fg = self.bg = None
                self.bold = self.rev = False
            elif p == 1:
                self.bold = True
            elif p == 2:
                pass
            elif p == 22:
                self.bold = False
            elif p == 7:
                self.rev = True
            elif p == 27:
                self.rev = False
            elif 30 <= p <= 37:
                self.fg = ANSI16[p - 30]
            elif p == 39:
                self.fg = None
            elif 40 <= p <= 47:
                self.bg = ANSI16[p - 40]
            elif p == 49:
                self.bg = None
            elif 90 <= p <= 97:
                self.fg = ANSI16[p - 90 + 8]
            elif 100 <= p <= 107:
                self.bg = ANSI16[p - 100 + 8]
            elif p == 38 and i + 1 < len(params):
                if params[i + 1] == 5 and i + 2 < len(params):
                    self.fg = _xterm256(params[i + 2]); i += 2
                elif params[i + 1] == 2 and i + 4 < len(params):
                    self.fg = (params[i + 2], params[i + 3], params[i + 4]); i += 4
            elif p == 48 and i + 1 < len(params):
                if params[i + 1] == 5 and i + 2 < len(params):
                    self.bg = _xterm256(params[i + 2]); i += 2
                elif params[i + 1] == 2 and i + 4 < len(params):
                    self.bg = (params[i + 2], params[i + 3], params[i + 4]); i += 4
            i += 1

    def put(self, ch):
        if self.y >= self.rows or self.x >= self.cols:
            return
        c = self.grid[self.y][self.x]
        c.ch = ch
        c.fg = self.fg
        c.bg = self.bg
        c.bold = self.bold
        c.rev = self.rev
        self.x += 1

    # ---- input ----
    def feed(self, b):
        b = bytes(self.pending) + b
        self.pending = bytearray()
        i = 0
        n = len(b)
        while i < n:
            ch = b[i]
            if ch == 0x1b:
                if i + 1 >= n:
                    self.pending = b[i:]; break
                nxt = b[i + 1:i + 2]
                if nxt == b"[":
                    m = re.match(rb"\x1b\[([0-9;?]*)([@-~])", b[i:])
                    if not m:
                        i += 1; continue
                    self.csi(m.group(1).decode("latin1"), m.group(2).decode("latin1"))
                    i += m.end(); continue
                if nxt == b"]":
                    m = re.match(rb"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)", b[i:])
                    i += m.end() if m else 2; continue
                if nxt == b"_":                      # APC: kitty graphics
                    m = re.match(rb"\x1b_.*?(?:\x1b\\|\x07)", b[i:], re.S)
                    if m:
                        self.graphics += 1
                        i += m.end(); continue
                    i += 1; continue
                if nxt in (b"=", b">", b"(" , b")"):
                    i += 3 if nxt in (b"(", b")") else 2; continue
                i += 2; continue
            if ch == 0x0d:
                self.x = 0; i += 1; continue
            if ch == 0x0a:
                self.y = min(self.y + 1, self.rows - 1); i += 1; continue
            if ch == 0x08:
                self.x = max(self.x - 1, 0); i += 1; continue
            if ch == 0x09:
                self.x = min((self.x // 8 + 1) * 8, self.cols - 1); i += 1; continue
            if ch == 0x07:
                i += 1; continue
            if ch < 0x20:
                i += 1; continue
            # utf-8
            size = 1 if ch < 0x80 else (2 if ch < 0xE0 else (3 if ch < 0xF0 else 4))
            if i + size > n:
                self.pending = b[i:]; break
            try:
                s = b[i:i + size].decode("utf-8")
            except UnicodeDecodeError:
                s = "?"
            self.put(s)
            i += size

    def csi(self, params, final):
        priv = params.startswith("?")
        p = [int(x) for x in re.findall(r"\d+", params)] if not priv else []
        if final == "H" or final == "f":
            self.y = (p[0] - 1) if len(p) > 0 else 0
            self.x = (p[1] - 1) if len(p) > 1 else 0
            self.y = max(0, min(self.y, self.rows - 1))
            self.x = max(0, min(self.x, self.cols - 1))
        elif final == "A":
            self.y = max(self.y - (p[0] if p else 1), 0)
        elif final == "B":
            self.y = min(self.y + (p[0] if p else 1), self.rows - 1)
        elif final == "C":
            self.x = min(self.x + (p[0] if p else 1), self.cols - 1)
        elif final == "D":
            self.x = max(self.x - (p[0] if p else 1), 0)
        elif final == "J":
            mode = p[0] if p else 0
            if mode == 2 or mode == 3:
                self.grid = [[Cell() for _ in range(self.cols)] for _ in range(self.rows)]
            elif mode == 0:
                self._erase_line_end()
                for r in range(self.y + 1, self.rows):
                    self.grid[r] = [Cell() for _ in range(self.cols)]
            elif mode == 1:
                self._erase_line_start()
                for r in range(0, self.y):
                    self.grid[r] = [Cell() for _ in range(self.cols)]
        elif final == "K":
            mode = p[0] if p else 0
            if mode == 0:
                self._erase_line_end()
            elif mode == 1:
                self._erase_line_start()
            else:
                self.grid[self.y] = [Cell() for _ in range(self.cols)]
        elif final == "m":
            self.sgr(p)
        # everything else (cursor style, modes, scroll regions) is ignored

    def _erase_line_end(self):
        for c in range(self.x, self.cols):
            self.grid[self.y][c] = Cell()

    def _erase_line_start(self):
        for c in range(0, self.x + 1):
            self.grid[self.y][c] = Cell()

    def text(self):
        return "\n".join("".join(c.ch for c in row).rstrip() for row in self.grid)


# ---------------------------------------------------------------- render
def render(term, path):
    font = ImageFont.truetype(FONT, FONT_SIZE)
    asc, desc = font.getmetrics()
    cw = int(round(font.getlength("M")))
    chh = asc + desc + 2
    w = term.cols * cw + PAD * 2
    h = term.rows * chh + PAD * 2
    img = Image.new("RGB", (w, h), BG)
    d = ImageDraw.Draw(img)
    for ry, row in enumerate(term.grid):
        # merge runs sharing colour+attribute so each glyph is drawn once
        run = []
        cur = None
        for cx, cell in enumerate(row):
            key = (cell.fg, cell.bg, cell.bold, cell.rev)
            if key != cur:
                if run and cur is not None:
                    _draw_run(d, run, cur, ry, cw, chh, font)
                run, cur = [], key
            run.append((cx, cell))
        if run and cur is not None:
            _draw_run(d, run, cur, ry, cw, chh, font)
    img.save(path)
    return w, h


def _draw_run(d, run, key, ry, cw, chh, font):
    fg, bg, bold, rev = key
    if bg is not None:
        x0 = run[0][0] * cw
        x1 = (run[-1][0] + 1) * cw
        d.rectangle([PAD + x0, PAD + ry * chh, PAD + x1 - 1, PAD + (ry + 1) * chh - 1], fill=bg)
    colour = fg if fg is not None else FG_DEFAULT
    if bold:
        colour = tuple(min(255, int(v * 1.25) + 30) for v in colour)
    if rev:
        colour = BG if fg is None else fg
    baseline = PAD + ry * chh + 1
    for cx, cell in run:
        if cell.ch != " ":
            d.text((PAD + cx * cw, baseline), cell.ch, font=font, fill=colour)


# ---------------------------------------------------------------- capture
def drain(fd, term, t):
    end = time.time() + t
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.05)
        if r:
            try:
                d = os.read(fd, 65536)
            except OSError:
                return
            if not d:
                return
            term.feed(d)


_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.environ.get("MTMON_BIN", os.path.join(_ROOT, "target", "debug", "mtmon"))
pid, fd = pty.fork()
if pid == 0:
    fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
    os.environ["TERM"] = "xterm-256color"
    os.execv(BIN, [BIN, "-i", "1"])
    os._exit(1)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))

term = Term(COLS, ROWS)
drain(fd, term, WAIT)
for k in KEYS:
    os.write(fd, k.encode())
    drain(fd, term, 1.2)
drain(fd, term, 0.6)

w, h = render(term, OUT)
print(f"{OUT}  {w}x{h}px  graphics-payloads={term.graphics}")
os.write(fd, b"q")
time.sleep(0.3)
try:
    os.close(fd)
except OSError:
    pass
try:
    os.waitpid(pid, 0)
except ChildProcessError:
    pass
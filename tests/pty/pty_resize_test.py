#!/usr/bin/env python3
"""PTY checks for issue #19 (fixed panel heights): the terminal resize event
is handled — the stack re-clips on resize without waiting for the next
sampling tick, panel heights stay fixed, and scroll state never reflows
siblings.

The program runs with a 6 s interval so the only way the screen can change
within 2 s of a resize is the Event::Resize handling (a tick-driven repaint
could not arrive that fast). The Screen grid is resized in place because
ratatui re-emits only changed cells after a resize: unchanged cells (like
the breadcrumb prefix) stay valid, new cells arrive for the new area."""
import os, pty, re, select, struct, termios, time, fcntl, sys

_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BIN = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(_ROOT, "target", "debug", "mtmon"))
COLS, ROWS = 80, 16
INTERVAL = 6  # seconds; long enough that a resize repaint is unambiguous


class Screen:
    def __init__(self, cols, rows):
        self.cols, self.rows = cols, rows
        self.g = [[" "] * cols for _ in range(rows)]
        self.y = self.x = 0

    def feed(self, b):
        i = 0
        while i < len(b):
            ch = b[i:i + 1]
            if ch == b"\x1b":
                m = re.match(rb"\x1b\[([0-9;?<>]*)([~A-Za-z@])", b[i:])
                if m:
                    self.csi(m.group(1).decode(), m.group(2).decode())
                    i += m.end()
                    continue
                m = re.match(rb"\x1b\][^\x07\x1b]*(\x07|\x1b\\)", b[i:])
                if m:
                    i += m.end()
                    continue
                m = re.match(rb"\x1b[_PBX][^\x1b]*\x1b\\?", b[i:])
                if m:
                    i += m.end()
                    continue
                i += 1
                continue
            if ch == b"\r":
                self.x = 0
            elif ch == b"\n":
                self.y = min(self.y + 1, self.rows - 1)
            elif b[i] >= 0x80:
                n = 1 if b[i] < 0xC0 else (2 if b[i] < 0xE0 else (3 if b[i] < 0xF0 else 4))
                try:
                    s = b[i:i + n].decode("utf-8")
                except UnicodeDecodeError:
                    s = "?"
                if self.x < self.cols:
                    self.g[self.y][self.x] = s
                self.x += 1
                i += n
                continue
            elif 0x20 <= b[i] < 0x7f:
                if self.x < self.cols:
                    self.g[self.y][self.x] = ch.decode()
                self.x += 1
            i += 1

    def csi(self, params, final):
        p = [int(x) for x in params.split(";") if x.isdigit()]
        if final == "H":
            self.y = (p[0] - 1) if len(p) > 0 else 0
            self.x = (p[1] - 1) if len(p) > 1 else 0
        elif final == "J":
            for r in range(self.rows):
                for c in range(self.cols):
                    if (r, c) > (self.y, self.x) or (p and p[0] == 2):
                        self.g[r][c] = " "
        elif final == "K":
            for c in range(self.x, self.cols):
                self.g[self.y][c] = " "
        elif final in "ABCD":
            pass

    def resize(self, cols, rows):
        if rows > self.rows:
            for _ in range(rows - self.rows):
                self.g.append([" "] * cols)
        else:
            self.g = self.g[:rows]
        self.cols, self.rows = cols, rows

    def row(self, r):
        return "".join(self.g[r]).rstrip()

    def text(self):
        return "\n".join("".join(r).rstrip() for r in self.g)


SCR = Screen(COLS, ROWS)


def drain(fd, t=0.4):
    out = b""
    end = time.time() + t
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.05)
        if r:
            try:
                d = os.read(fd, 65536)
            except OSError:
                break
            if not d:
                break
            out += d
            SCR.feed(d)
    return out


def wait_for(pred, fd, timeout, step=0.25):
    """Drain until `pred()` holds or the timeout passes. Drains before the
    first check: a repaint has to arrive on the wire before the Screen can
    show it."""
    end = time.time() + timeout
    while True:
        drain(fd, step)
        if pred():
            return True
        if time.time() >= end:
            return False


def panel_drawn(name):
    """True when a panel's title is drawn below the header row: the
    breadcrumb on row 0 always lists every enabled panel, so only rows >= 1
    prove the panel itself reached the screen (the footer is lowercase)."""
    return any(name in SCR.row(r) for r in range(1, SCR.rows))


def check(name, cond, extra=""):
    CHECKS.append((name, cond, extra))
    print(("PASS " if cond else "FAIL ") + name + (("  " + extra) if extra and not cond else ""))


pid, fd = pty.fork()
if pid == 0:
    fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
    os.execv(BIN, [BIN, "-i", str(INTERVAL)])
    os._exit(1)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))

CHECKS = []

# --- first draw (interval-driven; the loop paints once per tick) -------
ok = wait_for(lambda: "CPU" in SCR.row(0), fd, INTERVAL + 4)
check("first draw appears after one interval", ok, SCR.row(0))

# --- stack a second panel at 16 rows: it does not fit, so it clips -----
os.write(fd, b"m")   # add the memory panel (22 reserved rows)
os.write(fd, b" ")   # force an immediate repaint so the check is prompt
drain(fd, 1.0)
check("clipped panel counted in breadcrumb", "▼1" in SCR.row(0), SCR.row(0))
check("clipped panel title not drawn", not panel_drawn("memory"))

# --- grow the terminal: the resize repaints within 2 s, well inside the
#     6 s sampling interval, and the memory panel reappears unreflowed ----
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, COLS, 0, 0))
SCR.resize(COLS, 40)
ok = wait_for(lambda: panel_drawn("memory"), fd, 2.0)
check("grow repaints within 2 s (no tick wait)", ok)
check("grown stack shows both panels", "CPU MEMORY" in SCR.row(0), SCR.row(0))
check("clipped count cleared", "▼" not in SCR.row(0), SCR.row(0))
cpu_h = 12  # View::Cpu.rows()
mem = next((r for r in range(1, SCR.rows) if "memory" in SCR.row(r)), None)
check("memory panel sits below the cpu panel", mem is not None and mem > cpu_h,
      f"mem title row {mem}")

# --- shrink again: the memory panel clips and the count returns ---------
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
SCR.resize(COLS, ROWS)
ok = wait_for(lambda: "▼1" in SCR.row(0) and not panel_drawn("memory"), fd, 2.0)
check("shrink repaints within 2 s and re-clips memory", ok, SCR.row(0))

# --- scroll state lives on the panel and survives a resize -------------
os.write(fd, b"m")           # drop memory, back to cpu-only
os.write(fd, b"p")           # add processes: cpu 12 + proc 10 > 14, so it clips
os.write(fd, b" ")
drain(fd, 1.0)
os.write(fd, b"\x1b[6~")     # PageDown: proc panel never drew (proc_rows=0),
drain(fd, 0.5)               # so this scrolls it by exactly one row
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, COLS, 0, 0))
SCR.resize(COLS, 40)
ok = wait_for(
    lambda: re.search(r"processes \(by cpu, [2-9]\d*-\d+\)", SCR.text()) is not None,
    fd, 2.0,
)
check("proc scroll survives the resize (range title starts at row 2)", ok)
check("stack order unchanged after resize", "CPU PROCESSES" in SCR.row(0), SCR.row(0))

os.kill(pid, 9)
os.waitpid(pid, 0)
os.close(fd)

bad = [c for c in CHECKS if not c[1]]
print(f"\n{len(CHECKS) - len(bad)}/{len(CHECKS)} checks passed")
sys.exit(1 if bad else 0)
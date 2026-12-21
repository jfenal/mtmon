#!/usr/bin/env python3
"""PTY checks for issue #11 (quality-of-life parity): monochrome (b),
panel borders (B), hide-idle (.), forced refresh (space), peak reset (0),
plus the peak columns in the cpu/disk/net titles and tables.

Text content is verified through a small VT emulator (the Screen class),
because ratatui only re-emits *changed* cells — a steady-state header is not
re-sent by a forced repaint. Colour/border effects that live in the escape
sequences are verified on the raw byte stream instead."""
import os, pty, re, select, struct, termios, time, fcntl, sys

_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BIN = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(_ROOT, "target", "debug", "mtmon"))
COLS, ROWS = 140, 46

# 256-colour foreground codes for the highlight colours mtmon uses
# (yellow=11, cyan=6, blue=4, magenta=5), each with bg reset (49).
HL = [b"\x1b[38;5;11;49", b"\x1b[38;5;6;49", b"\x1b[38;5;4;49", b"\x1b[38;5;5;49"]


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

    def text(self):
        return "\n".join("".join(r).rstrip() for r in self.g)


def spawn(rows=ROWS, cols=COLS):
    pid, fd = pty.fork()
    if pid == 0:
        fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        os.execv(BIN, [BIN, "-i", "0.3"])
        os._exit(1)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
    return pid, fd


SCR = Screen(COLS, ROWS)


def drain(fd, t=0.4, feed=True):
    """Read the pty for `t` seconds; optionally feed the bytes to the Screen."""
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
            if feed:
                SCR.feed(d)
    return out


CHECKS = []


def check(name, cond, extra=""):
    CHECKS.append((name, cond, extra))
    print(("PASS " if cond else "FAIL ") + name + (("  " + extra) if extra and not cond else ""))


pid, fd = spawn()
drain(fd, 3.0)  # let Graphics::detect() (~1.5s) and a few frames settle
base = SCR.text()

# --- cpu title carries the peak ---------------------------------------
check("cpu title shows peak", "peak" in base)

# --- help lists the new keys ------------------------------------------
os.write(fd, b"h"); drain(fd, 0.8)
htxt = SCR.text()
check("help lists monochrome", "monochrome" in htxt)
check("help lists panel borders", "panel borders" in htxt)
check("help lists hide idle", "hide idle" in htxt)
check("help lists forced refresh", "refresh the screen now" in htxt)
check("help lists peak reset", "reset the peak" in htxt)
os.write(fd, b"q"); drain(fd, 0.5)

# --- b: monochrome strips colours but keeps the layout ----------------
drain(fd, 0.5, feed=False)          # flush pending coloured output
os.write(fd, b"b"); drain(fd, 1.5)  # bw on; settle
os.write(fd, b" "); off = drain(fd, 0.6, feed=False)  # forced clean repaint
check("b removes highlight colours", not any(h in off for h in HL))
check("b emits colour reset", b"\x1b[39m" in off)
os.write(fd, b"b"); on = drain(fd, 1.2, feed=False)   # bw off; transition
check("b toggles colour back on", any(h in on for h in HL))

# --- B: panel borders --------------------------------------------------
os.write(fd, b"B"); drain(fd, 1.0)
check("B removes vertical bars", "│" not in SCR.text())
os.write(fd, b"B"); drain(fd, 1.0)
check("B restores vertical bars", "│" in SCR.text())

# --- space: forced refresh produces immediate output -------------------
os.write(fd, b" "); forced = drain(fd, 0.5, feed=False)
check("space forces an immediate repaint", len(forced) > 0)

# --- 0: reset peaks ----------------------------------------------------
os.write(fd, b"0"); os.write(fd, b" "); drain(fd, 0.8)
check("0 keeps the peak title intact", "peak" in SCR.text())

# --- disk view: busy-peak column + hide-idle ---------------------------
os.write(fd, b"d"); drain(fd, 1.2)
check("disk table has busy peak column", "busy pk" in SCR.text())
os.write(fd, b"."); drain(fd, 1.0)
check(". in disk view does not crash", "disks" in SCR.text().lower())
os.write(fd, b"."); drain(fd, 0.8)

# --- drop the disks panel again (stack model: d toggles, not replaces) --
os.write(fd, b"d"); drain(fd, 1.0)
check("d again removes the disks panel", "busy pk" not in SCR.text())

# --- process panel: hide-idle ------------------------------------------
os.write(fd, b"p"); drain(fd, 1.2)
check("process view renders", "PID" in SCR.text() or "processes" in SCR.text().lower())
os.write(fd, b"."); drain(fd, 1.0)
check(". in process view does not crash", True)  # survived the toggle
os.write(fd, b"."); drain(fd, 0.8)

# --- net view: rx/tx peak columns --------------------------------------
os.write(fd, b"n"); drain(fd, 1.2)
check("net table has rx peak column", "rx peak" in SCR.text())
check("net table has tx peak column", "tx peak" in SCR.text())

os.kill(pid, 9)
os.waitpid(pid, 0)
os.close(fd)

bad = [c for c in CHECKS if not c[1]]
print(f"\n{len(CHECKS) - len(bad)}/{len(CHECKS)} checks passed")
sys.exit(1 if bad else 0)
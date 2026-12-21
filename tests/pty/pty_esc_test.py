#!/usr/bin/env python3
"""Esc key contract: Esc must NOT quit mtmon, but it still closes the help
modal; q remains the quit key. Regression guard for the removal of Esc from
the quit path (q only)."""
import os, pty, re, select, struct, termios, time, fcntl, sys

_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BIN = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(_ROOT, "target", "debug", "mtmon"))
COLS, ROWS = 140, 46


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

    def text(self):
        return "\n".join("".join(r).rstrip() for r in self.g)


def spawn():
    pid, fd = pty.fork()
    if pid == 0:
        fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
        os.execv(BIN, [BIN, "-i", "0.3"])
        os._exit(1)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
    return pid, fd


SCR = Screen(COLS, ROWS)


def drain(fd, t=0.4, feed=True):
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


def alive(pid):
    """True while the child is still running (WNOHANG poll)."""
    try:
        w, _ = os.waitpid(pid, os.WNOHANG)
    except ChildProcessError:
        return False
    return w == 0


CHECKS = []


def check(name, cond, extra=""):
    CHECKS.append((name, cond))
    print(("PASS" if cond else "FAIL"), "-", name, ("" if cond or not extra else "  " + extra))


pid, fd = spawn()
drain(fd, 3.0)  # outlast the ~1.5s graphics-probe deadline; a few frames settle
base = SCR.text()
check("app rendered panels", "CPU" in base and "mem" in base.lower())

# --- Esc on the main screen must NOT quit ------------------------------
os.write(fd, b"\x1b")
drain(fd, 1.0)
check("Esc does not quit the app", alive(pid))
t = SCR.text()
check("screen still shows panels after Esc", "CPU" in t)

# --- Esc still closes the help modal -----------------------------------
os.write(fd, b"h")
drain(fd, 0.8)
check("help opens", "mtmon help" in SCR.text())
os.write(fd, b"\x1b")
drain(fd, 0.8)
t = SCR.text()
check("Esc closes the help modal", "mtmon help" not in t)
check("app still alive after closing help", alive(pid))
check("panels visible again after help closes", "CPU" in t)

# --- Esc inside help does not leak into a quit -------------------------
# (open help, press Esc twice: second Esc lands on the main screen)
os.write(fd, b"h")
drain(fd, 0.6)
os.write(fd, b"\x1b")
drain(fd, 0.3)
os.write(fd, b"\x1b")
drain(fd, 0.5)
check("double Esc still does not quit", alive(pid))

# --- q remains the quit key --------------------------------------------
os.write(fd, b"q")
drain(fd, 0.5)
time.sleep(0.3)
check("q quits the app", not alive(pid))

try:
    os.close(fd)
except OSError:
    pass
try:
    os.waitpid(pid, 0)
except (ChildProcessError, OSError):
    pass

bad = [n for n, ok in CHECKS if not ok]
print(f"\n{len(CHECKS) - len(bad)}/{len(CHECKS)} passed")
sys.exit(1 if bad else 0)
#!/usr/bin/env python3
"""PTY checks for the CPU view: wide mode (C), long-term averages (l),
and the steal/guest breakdown line."""
import os, pty, re, select, struct, subprocess, sys, termios, time, fcntl, tty

_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BIN = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(_ROOT, "target", "debug", "mtmon"))
COLS, ROWS = 140, 38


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
        return ["".join(r).rstrip() for r in self.g]


def spawn(rows=ROWS, cols=COLS):
    pid, fd = pty.fork()
    if pid == 0:
        fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        os.execv(BIN, [BIN, "-i", "0.3"])
        os._exit(1)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
    return pid, fd


def drain(fd, t=0.35):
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
    return out


CHECKS = []


def check(name, cond, extra=""):
    CHECKS.append((name, cond, extra))
    print(("PASS " if cond else "FAIL ") + name + (("  " + extra) if extra and not cond else ""))


pid, fd = spawn()
scr = Screen(COLS, ROWS)
scr.feed(drain(fd, 3.0))  # Graphics::detect() blocks ~1.5s
base = "\n".join(scr.text())

# --- default cpu view -------------------------------------------------
check("cpu view is default", "cpu" in base.lower() and "cores" in base)
check("breakdown line: user", "user" in base and "idle" in base)
check("breakdown line: steal", "steal" in base)
check("breakdown line: guest", "guest" in base)
check("breakdown line: iowait", "iowait" in base)
check("no long averages by default", " 1m " not in base)
check("no wide title by default", "wide" not in base)
check("cores listed as cpu0", "cpu0" in base)

# --- l: long-term averages -------------------------------------------
os.write(fd, b"l"); scr.feed(drain(fd, 1.2))
t = "\n".join(scr.text())
check("l shows 1m/5m/15m totals", all(x in t for x in ("1m", "5m", "15m")))
check("l adds per-core avg column", "avg" in t)

# --- C: wide view -----------------------------------------------------
os.write(fd, b"C"); scr.feed(drain(fd, 1.2))
t = "\n".join(scr.text())
check("C shows wide title", "cpu wide" in t)
check("wide shows core count", re.search(r"cpu wide\s+\d+ cores", t) is not None)
check("wide keeps long averages", " 1m " in t and " 5m " in t)
# bar marks only appear when some core is busy; an idle box shows blanks
busy = any(int(x) > 0 for x in re.findall(r"\b\d{1,3}\b", t))
check("wide has bar cells", ("#" in t or "." in t) or not busy)
check("wide drops cpuN labels", "cpu0 " not in t)
wide = t

# --- C again: back to list -------------------------------------------
os.write(fd, b"C"); scr.feed(drain(fd, 1.2))
t = "\n".join(scr.text())
check("C toggles back to list", "cpu0 " in t and "cpu wide" not in t)

# --- l again: averages off -------------------------------------------
os.write(fd, b"l"); scr.feed(drain(fd, 1.2))
t = "\n".join(scr.text())
check("l toggles averages off", "avg" not in t and " 1m " not in t)

# --- wide alone (averages off) ---------------------------------------
os.write(fd, b"C"); scr.feed(drain(fd, 1.2))
t = "\n".join(scr.text())
check("wide without averages", "cpu wide" in t and "avg" not in t)
check("wide shows percentages", re.search(r"\b\d{1,3}\b", t) is not None)

# --- panel toggles: m stacks memory, c removes/re-adds the cpu panel ----
os.write(fd, b"C"); scr.feed(drain(fd, 0.8))  # back to list
os.write(fd, b"m"); scr.feed(drain(fd, 1.0))
t = "\n".join(scr.text())
check("m stacks the memory panel", "memory" in t.lower())
os.write(fd, b"C"); scr.feed(drain(fd, 1.0))
t = "\n".join(scr.text())
check("C outside cpu-only view does not crash", "memory" in t.lower())
os.write(fd, b"c"); scr.feed(drain(fd, 1.0))
t = "\n".join(scr.text())
check("c removes the cpu panel", "cores" not in t and "MEMORY" in t)
os.write(fd, b"c"); scr.feed(drain(fd, 1.0))
t = "\n".join(scr.text())
check("c re-adds the cpu panel", "cores" in t)

# --- narrow terminal --------------------------------------------------
os.write(fd, b"m"); scr.feed(drain(fd, 0.6))
os.kill(pid, 9)
os.waitpid(pid, 0)
os.close(fd)

pid, fd = spawn(rows=24, cols=80)
scr = Screen(80, 24)
scr.feed(drain(fd, 3.0))
os.write(fd, b"C"); scr.feed(drain(fd, 1.2))
t = "\n".join(scr.text())
check("narrow: wide view renders", "cpu wide" in t)
os.write(fd, b"l"); scr.feed(drain(fd, 1.2))
t = "\n".join(scr.text())
check("narrow: wide + averages renders", "cpu wide" in t and "1m" in t)
os.write(fd, b"C"); scr.feed(drain(fd, 1.2))
t = "\n".join(scr.text())
check("narrow: list view renders", "cpu0" in t)
os.kill(pid, 9)
os.waitpid(pid, 0)
os.close(fd)

bad = [c for c in CHECKS if not c[1]]
print(f"\n{len(CHECKS) - len(bad)}/{len(CHECKS)} checks passed")
sys.exit(1 if bad else 0)
#!/usr/bin/env python3
"""PTY checks for issue #22 (mouse boundary resize): SGR mouse events drive
the panel-boundary drag — press starts, drag moves the boundary live, release
ends it — with clamping at the minimum panel height, the capture sequences on
the wire at startup and on exit, and the keyboard paths unaffected.

Mouse input is synthesized as SGR sequences (`CSI < b;x;y M/m`, 1-based):
button code 0 = left press, 32 = left drag, 3 = left release. crossterm
parses them unconditionally, so no terminal emulation is needed beyond the
output side (the Screen grid). The program runs with a 6 s interval so the
only prompt repaints come from the mouse handling itself (a drag sets the
force flag), never from a sampling tick."""
import os, pty, re, select, struct, termios, time, fcntl, sys

_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BIN = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(_ROOT, "target", "debug", "mtmon"))
COLS, ROWS = 80, 60
INTERVAL = 6  # seconds; long enough that a drag repaint is unambiguous

CPU_H = 12    # View::Cpu.rows()
MIN_H = 3     # MIN_PANEL_H in ui.rs
X = 41        # SGR column: mid-panel, well inside the stack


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
RAW = bytearray()  # every byte the program wrote, for the capture checks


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
            RAW.extend(d)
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


def panel_row(name):
    """Row of a panel's title below the header, or None. The breadcrumb on
    row 0 lists every enabled panel in UPPERCASE and the footer never spells
    a panel name out, so the first lowercase match at row >= 1 is the panel's
    own title line."""
    return next((r for r in range(1, SCR.rows) if name in SCR.row(r)), None)


def check(name, cond, extra=""):
    CHECKS.append((name, cond, extra))
    print(("PASS " if cond else "FAIL ") + name + (("  " + extra) if extra and not cond else ""))


def sgr(code, col, row):
    """SGR mouse press (code 0), drag (32) or release (3) sequence."""
    return f"\x1b[<{code};{col};{row}M".encode() if code != 3 else \
           f"\x1b[<{code};{col};{row}m".encode()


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
check("mouse capture enabled at startup (?1006h)", b"?1006h" in bytes(RAW))

# --- stack the memory panel: cpu (12) on top, memory (22) below --------
os.write(fd, b"m")   # add the memory panel
os.write(fd, b" ")   # force an immediate repaint
ok = wait_for(lambda: panel_row("memory") is not None, fd, 2.0)
check("keyboard still works with capture on (memory panel added)", ok)
mem0 = panel_row("memory")
check("boundary sits on the memory title row", mem0 == 1 + CPU_H,
      f"mem title row {mem0}, expected {1 + CPU_H}")

# --- press + drag the boundary down 4 rows: cpu grows, memory shrinks --
os.write(fd, sgr(0, X, mem0 + 1))    # left press on the boundary row
os.write(fd, sgr(32, X, mem0 + 5))   # drag 4 rows down
os.write(fd, sgr(3, X, mem0 + 5))    # release
ok = wait_for(lambda: panel_row("memory") == mem0 + 4, fd, 2.0)
check("drag moves the boundary and both panels live", ok,
      f"mem title row {panel_row('memory')}, expected {mem0 + 4}")

# --- drag back up past the minimum: cpu clamps at MIN_PANEL_H ----------
os.write(fd, sgr(0, X, mem0 + 5))    # press on the moved boundary
os.write(fd, sgr(32, X, 2))          # drag far above the start
os.write(fd, sgr(3, X, 2))           # release
ok = wait_for(lambda: panel_row("memory") == 1 + MIN_H, fd, 2.0)
check("drag clamps at the minimum panel height", ok,
      f"mem title row {panel_row('memory')}, expected {1 + MIN_H}")

# --- after release, a bare drag sequence is inert ----------------------
os.write(fd, sgr(32, X, 10))         # drag with no button held
drain(fd, 1.0)
check("drag without a press does nothing", panel_row("memory") == 1 + MIN_H,
      f"mem title row {panel_row('memory')}")

# --- keyboard is still in charge: 'm' removes the panel ---------------
os.write(fd, b"m")
os.write(fd, b" ")
ok = wait_for(lambda: panel_row("memory") is None, fd, 2.0)
check("keyboard still removes the panel after mouse use", ok)

# --- quit restores the terminal: capture disabled on the way out ------
os.write(fd, b"q")
end = time.time() + 3
exited = False
while time.time() < end:
    drain(fd, 0.2)
    done, _ = os.waitpid(pid, os.WNOHANG)
    if done == pid:
        exited = True
        break
if not exited:
    os.kill(pid, 9)
    os.waitpid(pid, 0)
check("program exits cleanly on q", exited)
check("mouse capture disabled on exit (?1006l)", b"?1006l" in bytes(RAW))
os.close(fd)

bad = [c for c in CHECKS if not c[1]]
print(f"\n{len(CHECKS) - len(bad)}/{len(CHECKS)} checks passed")
sys.exit(1 if bad else 0)
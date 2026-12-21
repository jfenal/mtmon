#!/usr/bin/env python3
"""PTY checks for issue #21 (multi-column stacks): `|` splits the panel
stack into 2 or 3 equal-width columns, Ctrl+Left/Right moves the selected
panel between them, and a narrow terminal falls back to a single column.
Column placement is read off the `+`-corner of each panel border, since the
row-0 breadcrumb lists stack order only and does not change with columns.

The program runs with a 6 s interval so the only prompt repaints come from
the actions themselves, never from a sampling tick.
breadcrumb on row 0 lists the stack in order, a left-drag on a panel body
the output side (the Screen grid). Ctrl+arrows are synthesized as the
CSI 1;5 C / CSI 1;5 D sequences crossterm parses into Right/Left with the
CONTROL modifier."""
import os, pty, re, select, struct, termios, time, fcntl, sys

_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BIN = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(_ROOT, "target", "debug", "mtmon"))
COLS, ROWS = 200, 60
INTERVAL = 6  # seconds; long enough that an action repaint is unambiguous

CPU_H = 12    # View::Cpu.rows()
MEM_H = 22    # View::Mem.rows()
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


def bc():
    """The header breadcrumb (row 0): the enabled panels in stack order,
    UPPERCASE, space-joined. The view-sentinel hazard does not apply here --
    row 0 is the breadcrumb alone."""
    return SCR.row(0)


def check(name, cond, extra=""):
    CHECKS.append((name, cond, extra))
    print(("PASS " if cond else "FAIL ") + name + (("  " + extra) if extra and not cond else ""))


def sgr(code, col, row):
    """SGR mouse press (code 0), drag (32) or release (3) sequence."""
    return f"\x1b[<{code};{col};{row}M".encode() if code != 3 else \
           f"\x1b[<{code};{col};{row}m".encode()



def panel_col(title):
    """Screen column of the box corner that opens the panel titled `title`,
    or None when the panel is not on screen. The corner column is the panel's
    x, which is exactly what distinguishes one column from another."""
    needle = "\u250c " + title
    for r in range(SCR.rows):
        i = SCR.row(r).find(needle)
        if i >= 0:
            return i
    return None


def stack():
    """The row-0 breadcrumb: enabled panels in stack order, UPPERCASE."""
    return SCR.row(0)


pid, fd = pty.fork()
if pid == 0:
    fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
    os.execv(BIN, [BIN, "-i", str(INTERVAL)])
    os._exit(1)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))

CHECKS = []

# --- first draw, then stack memory + mhz under cpu ----------------------
ok = wait_for(lambda: "CPU" in stack(), fd, INTERVAL + 4)
check("first draw appears after one interval", ok, stack())
os.write(fd, b"m")   # memory
os.write(fd, b"M")   # mhz
os.write(fd, b" ")   # toggles do not force a repaint; space does
ok = wait_for(lambda: "CPU MEMORY MHz" in stack(), fd, 2.5)
check("three panels stacked in one column", ok, stack())

# --- single column is the default: every panel starts at column 0 ------
check("cpu panel at column 0", panel_col("cpu") == 0, str(panel_col("cpu")))
check("memory panel at column 0", panel_col("memory") == 0, str(panel_col("memory")))
check("mhz panel at column 0", panel_col("MHz") == 0, str(panel_col("MHz")))

# --- `|` splits the stack: 3 panels over 2 columns -> [cpu mem] [mhz] --
os.write(fd, b"|")
ok = wait_for(lambda: panel_col("MHz") is not None and panel_col("MHz") > 0, fd, 2.5)
check("| splits into two columns", ok, str(panel_col("MHz")))
check("cpu stays in the first column", panel_col("cpu") == 0, str(panel_col("cpu")))
check("memory stays in the first column", panel_col("memory") == 0, str(panel_col("memory")))
check("second column starts at half the width", panel_col("MHz") == COLS // 2,
      str(panel_col("MHz")))
check("columns do not change the stack order", "CPU MEMORY MHz" in stack(), stack())

# --- Ctrl+Right moves the selected panel into the next column ----------
# Tab selects the first panel (cpu); if the selection did not take, the
# column move below is a no-op and the check fails.
os.write(fd, b"\t")
os.write(fd, b"\x1b[1;5C")  # Ctrl+Right
ok = wait_for(lambda: panel_col("cpu") != 0, fd, 2.5)
check("Ctrl+Right moves cpu into the second column", ok, str(panel_col("cpu")))
check("cpu lands in the second column", panel_col("cpu") == COLS // 2,
      str(panel_col("cpu")))
check("mhz keeps the second column", panel_col("MHz") == COLS // 2,
      str(panel_col("MHz")))
check("memory keeps the first column", panel_col("memory") == 0, str(panel_col("memory")))
check("stack order survives the column move", "CPU MEMORY MHz" in stack(), stack())

# --- at the right edge the move is a no-op -----------------------------
os.write(fd, b"\x1b[1;5C")
drain(fd, 1.0)
check("Ctrl+Right at the last column is a no-op", panel_col("cpu") == COLS // 2,
      str(panel_col("cpu")))

# --- Ctrl+Left walks it back -------------------------------------------
os.write(fd, b"\x1b[1;5D")
ok = wait_for(lambda: panel_col("cpu") == 0, fd, 2.5)
check("Ctrl+Left moves cpu back to the first column", ok, str(panel_col("cpu")))
os.write(fd, b"\x1b[1;5D")
drain(fd, 1.0)
check("Ctrl+Left at the first column is a no-op", panel_col("cpu") == 0,
      str(panel_col("cpu")))

# --- `|` again: three columns, one panel each --------------------------
os.write(fd, b"|")
third = (COLS // 3) * 2   # the last column absorbs the rounding remainder
ok = wait_for(lambda: panel_col("MHz") == third, fd, 2.5)
check("| splits into three columns", ok, str(panel_col("MHz")))
check("cpu in the first column", panel_col("cpu") == 0, str(panel_col("cpu")))
check("memory in the second column", panel_col("memory") == COLS // 3,
      str(panel_col("memory")))
check("mhz in the third column", panel_col("MHz") == third, str(panel_col("MHz")))

# --- `|` once more cycles back to a single column ----------------------
os.write(fd, b"|")
ok = wait_for(lambda: panel_col("MHz") == 0, fd, 2.5)
check("| cycles back to one column", ok, str(panel_col("MHz")))
check("every panel full width again",
      panel_col("cpu") == 0 and panel_col("memory") == 0 and panel_col("MHz") == 0,
      f"{panel_col('cpu')} {panel_col('memory')} {panel_col('MHz')}")

# --- clean exit --------------------------------------------------------
os.write(fd, b"q")
exited = False
end = time.time() + 3
while time.time() < end:
    drain(fd, 0.2)
    p, st = os.waitpid(pid, os.WNOHANG)
    if p == pid:
        exited = True
        break
if not exited:
    os.kill(pid, 9)
    os.waitpid(pid, 0)
check("program exits cleanly on q", exited)
os.close(fd)

# ===== narrow terminal: the requested columns do not fit ===============
NARROW = 100   # 100 / 60 = 1 column, so three requested columns collapse
pid2, fd2 = pty.fork()
if pid2 == 0:
    fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, NARROW, 0, 0))
    os.execv(BIN, [BIN, "-i", str(INTERVAL)])
    os._exit(1)
fcntl.ioctl(fd2, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, NARROW, 0, 0))
SCR.__init__(NARROW, ROWS)   # reuse the grid for the second session
drain(fd2, 3.0)
for k in [b"m", b"M", b"|", b"|", b" "]:
    os.write(fd2, k)
ok = wait_for(lambda: "CPU MEMORY MHz" in stack(), fd2, 2.5)
check("narrow terminal: toggles landed", ok, stack())
check("narrow terminal: three panels still stacked", "CPU MEMORY MHz" in stack(), stack())
check("narrow terminal: cpu at column 0", panel_col("cpu") == 0, str(panel_col("cpu")))
check("narrow terminal: memory at column 0", panel_col("memory") == 0,
      str(panel_col("memory")))
check("narrow terminal: mhz at column 0", panel_col("MHz") == 0, str(panel_col("MHz")))
check("narrow terminal: panels span the full width",
      "\u250c" in SCR.row(1) and len(SCR.row(1)) >= NARROW - 2,
      f"len={len(SCR.row(1))} {SCR.row(1)[:40]}")
os.write(fd2, b"q")
end = time.time() + 3
while time.time() < end:
    drain(fd2, 0.2)
    p, st = os.waitpid(pid2, os.WNOHANG)
    if p == pid2:
        break
os.close(fd2)

bad = [c for c in CHECKS if not c[1]]
print(f"\n{len(CHECKS) - len(bad)}/{len(CHECKS)} checks passed")
sys.exit(1 if bad else 0)

import os, pty, time, select, struct, fcntl, termios, re, sys

_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BIN = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(_ROOT, "target", "debug", "mtmon"))

class Screen:
    """Minimal VT emulator: enough for ratatui/crossterm output (CUP, ED, EL, text)."""
    def __init__(self, rows, cols):
        self.rows, self.cols = rows, cols
        self.grid = [[" "] * cols for _ in range(rows)]
        self.cy, self.cx = 0, 0

    def feed(self, data):
        s = data.decode("utf-8", "ignore")
        i = 0
        while i < len(s):
            c = s[i]
            if c == "\x1b":
                m = re.match(r"\x1b\[([0-9;?]*)([a-zA-Z@`{}~])", s[i:])
                if m:
                    self.csi(m.group(1), m.group(2)); i += m.end(); continue
                m = re.match(r"\x1b[\]_][\s\S]*?(\x1b\\|\x07)", s[i:])  # OSC/APC/PM
                if m:
                    i += m.end(); continue
                m = re.match(r"\x1b[PX^][\s\S]*?(\x1b\\|\x07)", s[i:])  # DCS
                if m:
                    i += m.end(); continue
                m = re.match(r"\x1b[()][0-9A-B]", s[i:])  # charset
                if m:
                    i += 2; continue
                if s[i:i+1] in ("=", ">", "7", "8", "M", "D", "E", "c"):
                    i += 2; continue
                i += 1; continue
            if c == "\r":
                self.cx = 0; i += 1; continue
            if c == "\n":
                self.cy = min(self.cy + 1, self.rows - 1); i += 1; continue
            if c < " ":
                i += 1; continue
            if self.cx >= self.cols:
                self.cx = 0; self.cy = min(self.cy + 1, self.rows - 1)
            self.grid[self.cy][self.cx] = c
            self.cx += 1
            i += 1

    def csi(self, params, final):
        nums = [int(p) for p in params.split(";") if p.isdigit()]
        if final in ("H", "f"):
            r = (nums[0] - 1) if nums else 0
            c = (nums[1] - 1) if len(nums) > 1 else 0
            self.cy = max(0, min(r, self.rows - 1))
            self.cx = max(0, min(c, self.cols - 1))
        elif final == "J":
            mode = nums[0] if nums else 0
            if mode == 2:
                self.grid = [[" "] * self.cols for _ in range(self.rows)]
                self.cy, self.cx = 0, 0
            elif mode == 0:
                for x in range(self.cx, self.cols): self.grid[self.cy][x] = " "
                for y in range(self.cy + 1, self.rows): self.grid[y] = [" "] * self.cols
        elif final == "K":
            mode = nums[0] if nums else 0
            if mode == 2:
                self.grid[self.cy] = [" "] * self.cols
            else:
                for x in range(self.cx, self.cols): self.grid[self.cy][x] = " "

    def text(self):
        return "\n".join("".join(row).rstrip() for row in self.grid)

def spawn(rows, cols):
    pid, fd = pty.fork()
    if pid == 0:
        os.execv(BIN, ["mtmon", "-i", "0.3"])
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
    return pid, fd

def drain(fd, t=0.6):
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

def stop(pid, fd):
    os.write(fd, b"q"); time.sleep(0.3)
    try: os.close(fd)
    except OSError: pass
    try: os.waitpid(pid, 0)
    except ChildProcessError: pass

checks = []
def check(name, ok):
    checks.append((name, ok))
    print(("PASS" if ok else "FAIL"), "-", name)

# ===== Standard viewport: memory panel on the stack =====
# 120 cols so the header's breadcrumb survives the long hostname; 40 rows so
# CPU (12) + memory (22) both fit the stack without clipping and the 40-entry
# help (42 rows with its borders) renders fully for the "help" check below.
ROWS, COLS = 44, 120
pid, fd = spawn(ROWS, COLS)
scr = Screen(ROWS, COLS)
scr.feed(drain(fd, 2.5))  # outlast the ~1.5s graphics-probe deadline

os.write(fd, b"m"); scr.feed(drain(fd, 1.0))
t = scr.text()
check("m stacks the memory panel", "MEMORY" in t)
check("memory shows Used", "Used" in t)
check("memory shows SReclaimable", "SReclaimable" in t)
check("memory shows SUnreclaim", "SUnreclaim" in t)
check("memory shows Dirty", "Dirty" in t)
check("memory shows Writeback", "Writeback" in t)
check("memory shows Commit_AS", "Commit_AS" in t)
check("memory shows PageTables", "PageTables" in t)
check("memory shows paging section", "paging" in t)
check("paging shows read/write rates", "read" in t and "write" in t and "KB/s" in t)
check("paging shows scan/steal", "scan" in t and "steal" in t and "pg/s" in t)


def row_of(needle, screen):
    for y, row in enumerate(screen.grid):
        if needle in "".join(row):
            return y
    return -1


# Cache is barred separately from used: on a cache-heavy host the two tell
# opposite stories, and "cache" (lowercase) matches only the bar label.
check("memory shows a cache bar", "cache" in t)

# At this width the detail grid runs in two columns, so Total and Used share
# a line.
check("memory detail grid uses two columns",
      any("Total" in "".join(r) and "Used" in "".join(r) for r in scr.grid))

# Paging rates precede the grid, so a clipped panel loses gauges, not rates.
check("paging precedes the detail grid",
      row_of("paging", scr) < row_of("Total", scr))

# H hides the history graph: dropping its row pulls the used bar up by one.
check("history graph sits above the used bar",
      row_of("used  ", scr) - row_of(" memory ", scr) == 2)
os.write(fd, b"H"); scr.feed(drain(fd, 0.8))
check("H hides the history graph",
      row_of("used  ", scr) - row_of(" memory ", scr) == 1)
os.write(fd, b"H"); scr.feed(drain(fd, 0.8))
check("H shows the history graph again",
      row_of("used  ", scr) - row_of(" memory ", scr) == 2)

# digits must not switch panels
os.write(fd, b"3"); scr.feed(drain(fd, 0.6))
t = scr.text()
check("digit 3 does not add panels", "MEMORY" in t and "PROCESSES" not in t)

# c removes the cpu panel from the stack
os.write(fd, b"c"); scr.feed(drain(fd, 0.6))
t = scr.text()
check("c drops the cpu panel", "CPU" not in t.split("\n")[0] and "MEMORY" in t)

# ===== M: per-core MHz panel joins the stack =====
os.write(fd, b"M"); scr.feed(drain(fd, 1.0))
t = scr.text()
check("M stacks the MHz panel", "MHz" in t.split("\n")[0])
check("MHz panel lists cores", "cpu0" in t)
check("MHz panel shows mhz values", " MHz" in t)
check("MHz panel shows max freq", "/ " in t and "MHz" in t)
check("footer advertises M:MHz", "M:MHz" in t)

# m toggles memory off the stack and back on again
os.write(fd, b"m"); scr.feed(drain(fd, 0.6))
check("m removes memory from the stack", "MEMORY" not in scr.text())
os.write(fd, b"m"); scr.feed(drain(fd, 0.6))
check("m adds memory back", "MEMORY" in scr.text())

# help lists the new key
os.write(fd, b"h"); scr.feed(drain(fd, 1.0))
t = scr.text()
check("help lists M key", "per-core MHz panel" in t)
check("help renders fully at this size", "└" in t and "--cycle" in t)
stop(pid, fd)

# ===== Short viewport: stack clips, lone panel takes the screen =====
ROWS, COLS = 14, 80
pid, fd = spawn(ROWS, COLS)
scr = Screen(ROWS, COLS)
scr.feed(drain(fd, 2.5))
os.write(fd, b"m"); scr.feed(drain(fd, 1.0))
t = scr.text()
check("short viewport: clipped panel flagged", "▼1" in t and "CPU" in t)
os.write(fd, b"c"); scr.feed(drain(fd, 1.0))
t = scr.text()
check("short viewport: lone memory takes the screen", "memory" in t and "Used" in t)
os.write(fd, b"M"); scr.feed(drain(fd, 1.0))
t = scr.text()
check("short viewport: re-stacking still flags clipping", "▼1" in t)
stop(pid, fd)

failed = [n for n, ok in checks if not ok]
print(f"\n{len(checks) - len(failed)}/{len(checks)} checks passed")
sys.exit(1 if failed else 0)
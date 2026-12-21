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

def spawn(rows, cols, extra=None):
    pid, fd = pty.fork()
    if pid == 0:
        argv = ["mtmon", "-i", "0.3"] + (extra or [])
        os.execv(BIN, argv)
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

# ===== Standard viewport: disk view columns + map/groups toggles =====
# 120 cols so the header's view name survives the long hostname. 28 rows so
# the 3-panel stack (cpu + disks + map/groups, 8+10+6) is never clipped.
ROWS, COLS = 30, 120
pid, fd = spawn(ROWS, COLS)
scr = Screen(ROWS, COLS)
scr.feed(drain(fd, 2.5))  # outlast the ~1.5s graphics-probe deadline

# d: disk view with the new columns
os.write(fd, b"d"); scr.feed(drain(fd, 1.0))
t = scr.text()
check("d opens disk view", "DISKS" in t)
check("disk view has xfer/s column", "xfer/s" in t)
check("disk view has await column", "await" in t)
check("disk view has queue column", "queue" in t)
check("disk view lists nvme0n1", "nvme0n1" in t)
check("disk view shows await in ms", "ms" in t)
check("disk view shows read/write sparkline titles", "read total" in t and "write total" in t)

# digits must not switch views
os.write(fd, b"3"); scr.feed(drain(fd, 0.6))
check("digit 3 does not switch views in disk", "DISKS" in scr.text())

# o: disk %busy map
os.write(fd, b"o"); scr.feed(drain(fd, 1.0))
t = scr.text()
check("o opens disk map", "disk %busy map" in t)
check("map shows key legend", "@=90" in t and "_=0%" in t)
check("map shows disk count", "Disks=1" in t)
check("map shows ruler", "0123456789" in t)

# o again toggles back to the disk view
os.write(fd, b"o"); scr.feed(drain(fd, 0.8))
check("o toggles back to disk view", "DISKS" in scr.text() and "%busy map" not in scr.text())

# G without -g: friendly message
os.write(fd, b"G"); scr.feed(drain(fd, 0.8))
t = scr.text()
check("G without -g shows message", "no disk groups configured" in t)
check("G without -g mentions -g auto", "-g auto" in t)

# G again toggles back
os.write(fd, b"G"); scr.feed(drain(fd, 0.8))
check("G toggles back to disk view", "DISKS" in scr.text())

# footer + help advertise the new keys
check("footer shows o:map and G:groups", "o:map" in t and "G:groups" in scr.text())
os.write(fd, b"h"); scr.feed(drain(fd, 1.0))
t = scr.text()
check("help lists o key", "disk %busy map" in t)
check("help lists G key", "disk groups" in t)
check("help total is 40", "/40" in t)
stop(pid, fd)

# ===== -g auto: one group per whole disk =====
pid, fd = spawn(ROWS, COLS, ["-g", "auto"])
scr = Screen(ROWS, COLS)
scr.feed(drain(fd, 2.5))
os.write(fd, b"G"); scr.feed(drain(fd, 1.0))
t = scr.text()
check("-g auto opens groups view", "disk groups" in t)
check("-g auto lists nvme0n1 group", "nvme0n1" in t)
check("-g auto shows GROUPS=1", "GROUPS=1" in t)
check("-g auto shows TOTALS line", "TOTALS" in t and "avg busy" in t)
check("-g auto shows blk KB column", "blk KB" in t)
stop(pid, fd)

# ===== -g <file>: named groups, missing members tolerated =====
with open("/tmp/mtmon_dgroups_test.txt", "w") as fh:
    fh.write("# test groups\nall nvme0n1\nmissing sda sdb\n")
pid, fd = spawn(ROWS, COLS, ["-g", "/tmp/mtmon_dgroups_test.txt"])
scr = Screen(ROWS, COLS)
scr.feed(drain(fd, 2.5))
os.write(fd, b"G"); scr.feed(drain(fd, 1.0))
t = scr.text()
check("-g file shows named group", "all" in t and "missing" in t)
check("-g file counts present members", "all" in t and re.search(r"all\s+1\b", t) is not None)
check("-g file missing group has 0 members", re.search(r"missing\s+0\b", t) is not None)
check("-g file shows GROUPS=2", "GROUPS=2" in t)
check("-g file no negative zeros", "-0.0" not in t and "-0." not in t)
stop(pid, fd)

# ===== bad -g file / missing value: verified directly (exit 2 + message) =====

failed = [n for n, ok in checks if not ok]
print(f"\n{len(checks) - len(failed)}/{len(checks)} checks passed")
sys.exit(1 if failed else 0)
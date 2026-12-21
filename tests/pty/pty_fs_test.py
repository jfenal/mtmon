import os, pty, time, select, struct, fcntl, termios, re, sys

_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BIN = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(_ROOT, "target", "debug", "mtmon"))
ROWS, COLS = 34, 120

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

def spawn():
    pid, fd = pty.fork()
    if pid == 0:
        os.execv(BIN, ["mtmon", "-i", "0.3"])
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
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

checks = []
def check(name, ok):
    checks.append((name, ok))
    print(("PASS" if ok else "FAIL"), "-", name)

pid, fd = spawn()
scr = Screen(ROWS, COLS)
scr.feed(drain(fd, 2.5))  # outlast the ~1.5s graphics-probe deadline

# --- filesystem view via j ---
os.write(fd, b"j"); scr.feed(drain(fd, 1.2))
t = scr.text()
check("j opens filesystem view", "FILESYSTEMS" in t)
check("fs table column headers", all(x in t for x in ("Size", "Used", "Avail", "Use%", "IUsed", "Type", "Mount point")))
check("fs shows a real fstype", any(x in t for x in ("btrfs", "ext4", "tmpfs", "vfat", "xfs", "overlay", "zfs", "ext3", "ext2")))

# --- digits no longer switch views ---
os.write(fd, b"3"); scr.feed(drain(fd, 1.0))   # used to switch to network
check("digit 3 does not switch view (cpu stays)", "CPU" in scr.text() and "NETWORK" not in scr.text())
def crumb(line):
    # header is " host up X  load a b c  interval Ns  BREADCRUMB"; host/uptime/load
    # are dynamic, so keep only the panel breadcrumb after "interval Ns".
    if "interval" in line:
        after = line.split("interval", 1)[1]
        i = after.find("s")
        return after[i + 1:].strip() if i >= 0 else after.strip()
    return line
hdr = crumb(scr.text().split("\n")[0])
os.write(fd, b"7"); scr.feed(drain(fd, 1.0))   # used to switch to filesystem
check("digit 7 does not change the stack", crumb(scr.text().split("\n")[0]) == hdr)

# --- digits still sort inside the process view ---
os.write(fd, b"p"); scr.feed(drain(fd, 1.0))
check("p opens process view", "PROCESSES" in scr.text())
os.write(fd, b"4"); scr.feed(drain(fd, 1.0))
check("digit 4 sorts by memory in proc view", "processes (by memory)" in scr.text())
os.write(fd, b"3"); scr.feed(drain(fd, 1.0))
check("digit 3 sorts by cpu in proc view", "processes (by cpu)" in scr.text())

# --- j returns to filesystem from anywhere ---
os.write(fd, b"j"); scr.feed(drain(fd, 1.0))
check("j removes the filesystem panel", "FILESYSTEMS" not in scr.text())
os.write(fd, b"j"); scr.feed(drain(fd, 1.0))
check("j adds the filesystem panel back", "FILESYSTEMS" in scr.text())

# --- help documents j and the panel-local sort keys ---
os.write(fd, b"h"); scr.feed(drain(fd, 0.8))
t = scr.text()
check("help documents j filesystem panel", "toggle the filesystem panel" in t)
check("help documents panel-local sort keys", "1 3 4 5" in t)
check("help no longer advertises digit view keys", "c / 1" not in t and "j / 7" not in t)

os.write(fd, b"q")
time.sleep(0.3)
try: os.close(fd)
except OSError: pass
try: os.waitpid(pid, 0)
except ChildProcessError: pass

fails = [n for n, ok in checks if not ok]
print("FAILURES:", fails if fails else "none")
sys.exit(1 if fails else 0)
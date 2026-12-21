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

# ===== Short viewport: help overflows, must scroll cleanly =====
ROWS, COLS = 12, 100
pid, fd = spawn(ROWS, COLS)
scr = Screen(ROWS, COLS)
scr.feed(drain(fd, 2.5))  # outlast the ~1.5s graphics-probe deadline

os.write(fd, b"h"); scr.feed(drain(fd, 1.0))
t = scr.text()
check("help opens on short viewport", "mtmon help" in t)
check("scroll position shown at top", "1-10/40" in t)
check("first shortcut visible at top", "toggle the cpu panel" in t)

os.write(fd, b"\x1b[F"); scr.feed(drain(fd, 1.0))  # End -> bottom
t = scr.text()
check("End reaches last shortcut", "--cycle <secs>" in t)
check("End shows bottom range", "31-40/40" in t)
check("bottom shows multiple rows (no blank void)", "Ctrl-C" in t)
check("top shortcut scrolled away", "toggle the cpu panel" not in t)

os.write(fd, b"\x1b[H"); scr.feed(drain(fd, 1.0))  # Home -> top
t = scr.text()
check("Home returns to top", "1-10/40" in t and "toggle the cpu panel" in t)

os.write(fd, b"\x1b[6~"); scr.feed(drain(fd, 1.0))  # PgDn
check("PgDn pages down", "11-20/40" in scr.text())
os.write(fd, b"\x1b[5~"); scr.feed(drain(fd, 1.0))  # PgUp
check("PgUp pages back up", "1-10/40" in scr.text())

os.write(fd, b"\x1b[B"); scr.feed(drain(fd, 0.8))  # Down -> 2nd row
check("Down scrolls one line", "2-11/40" in scr.text())

stop(pid, fd)

# ===== Tall viewport: everything fits, no range indicator =====
ROWS2, COLS2 = 46, 100
pid2, fd2 = spawn(ROWS2, COLS2)
scr2 = Screen(ROWS2, COLS2)
scr2.feed(drain(fd2, 2.5))

os.write(fd2, b"h"); scr2.feed(drain(fd2, 1.0))
t = scr2.text()
check("help opens on tall viewport", "mtmon help" in t)
check("no range when everything fits", "1-40/40" not in t and "/40" not in t)
check("all shortcuts fit (first and last)", "toggle the cpu panel" in t and "--cycle <secs>" in t)
check("nfs shortcut listed", "toggle the nfs panel" in t)

stop(pid2, fd2)

fails = [n for n, ok in checks if not ok]
print("FAILURES:", fails if fails else "none")
sys.exit(1 if fails else 0)
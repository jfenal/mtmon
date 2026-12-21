import os, pty, time, select, struct, fcntl, termios, re, sys

_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BIN = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(_ROOT, "target", "debug", "mtmon"))
ROWS, COLS = 30, 120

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
                    i += m.end(); continue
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

os.write(fd, b"p"); scr.feed(drain(fd, 1.2))
t = scr.text()
check("proc view header columns", all(x in t for x in ("PRI", "NI", "ST", "CPU%", "MEM", "IO", "COMMAND")))
check("proc title by cpu", "processes (by cpu)" in t)

os.write(fd, b"4"); scr.feed(drain(fd, 1.0))
check("digit 4 sorts by memory", "processes (by memory)" in scr.text())
os.write(fd, b"5"); scr.feed(drain(fd, 1.0))
check("digit 5 sorts by i-o", "processes (by i/o)" in scr.text())
os.write(fd, b"1"); scr.feed(drain(fd, 1.0))
check("digit 1 sorts by nice", "processes (by nice)" in scr.text())
os.write(fd, b"3"); scr.feed(drain(fd, 1.0))
check("digit 3 sorts by cpu", "processes (by cpu)" in scr.text())

os.write(fd, b"s"); scr.feed(drain(fd, 1.0))
check("s cycles sort to memory", "processes (by memory)" in scr.text())

os.write(fd, b"u"); scr.feed(drain(fd, 1.0))
t = scr.text()
check("u switches to args mode", "PID" in t and "CPU%" in t and "COMMAND" in t and "NI" not in t)
os.write(fd, b"u"); scr.feed(drain(fd, 1.0))
check("u toggles back to columns", "NI" in scr.text())

os.write(fd, b"\x1b[F"); scr.feed(drain(fd, 1.0))  # End
check("End scroll shows range in title", bool(re.search(r"processes \(by memory, \d+-\d+\)", scr.text())))
os.write(fd, b"\x1b[H"); scr.feed(drain(fd, 1.0))  # Home
check("Home returns to top", "processes (by memory)" in scr.text() and not re.search(r"processes \(by memory, \d+-\d+\)", scr.text()))

os.write(fd, b"\x1b[B"); scr.feed(drain(fd, 1.0))  # Down
check("Down scrolls one row", bool(re.search(r"processes \(by memory, 2-\d+\)", scr.text())))
os.write(fd, b"\x1b[6~"); scr.feed(drain(fd, 1.0))  # PageDown
m = re.search(r"processes \(by memory, (\d+)-\d+\)", scr.text())
check("PageDown scrolls a page", bool(m) and int(m.group(1)) > 2)

os.write(fd, b"3"); scr.feed(drain(fd, 1.0))
t = scr.text()
check("digit 3 sorts, does not add panels", "processes (by cpu)" in t and "NETWORK" not in t)
os.write(fd, b"c"); scr.feed(drain(fd, 1.0))   # used to return to the cpu view
t = scr.text()
hdr = t.split("\n")[0]
check("c drops the cpu panel, proc list stays", "CPU" not in hdr and "PROCESSES" in hdr and "processes (by cpu)" in t)
os.write(fd, b"c"); scr.feed(drain(fd, 1.0))
check("c adds the cpu panel back", "CPU" in scr.text().split("\n")[0])

os.write(fd, b"h"); scr.feed(drain(fd, 0.8))
t = scr.text()
check("help documents digit sort keys", "1 3 4 5" in t)
check("help documents u args mode", "command lines" in t)

os.write(fd, b"q")
time.sleep(0.3)
try: os.close(fd)
except OSError: pass
try: os.waitpid(pid, 0)
except ChildProcessError: pass

fails = [n for n, ok in checks if not ok]
print("FAILURES:", fails if fails else "none")
sys.exit(1 if fails else 0)

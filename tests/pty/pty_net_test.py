import os, pty, time, select, struct, fcntl, termios, re, sys

_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BIN = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(_ROOT, "target", "debug", "mtmon"))
ROWS, COLS = 44, 120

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

# --- n opens the network view ---
os.write(fd, b"n"); scr.feed(drain(fd, 1.2))
t = scr.text()
check("n opens network view", " network " in t)
check("net iface table header", "iface" in t and "rx" in t and "tx" in t)
check("net tcp/udp panel present", " tcp/udp/sockets " in t)
check("tcp/udp shows TCP estab line", "TCP   estab" in t)
check("tcp/udp shows UDP line", "UDP   in" in t)
check("tcp/udp shows sockets line", "socks used" in t)

# --- digits do not switch views (net view stays) ---
os.write(fd, b"3"); scr.feed(drain(fd, 1.0))
check("digit 3 does not switch view (net stays)", " network " in scr.text())
os.write(fd, b"7"); scr.feed(drain(fd, 1.0))
check("digit 7 does not switch view (net stays)", " network " in scr.text())

# --- N opens the NFS view (inactive on this host) ---
os.write(fd, b"N"); scr.feed(drain(fd, 1.2))
t = scr.text()
check("N opens nfs view", " NFS operations per second " in t)
check("nfs inactive fallback shown", "NFS is not active on this host." in t)
check("nfs inactive explains source", "/proc/net/rpc/nfs and nfsd" in t)

# --- digits still do not switch views in the NFS view ---
os.write(fd, b"3"); scr.feed(drain(fd, 1.0))
check("digit 3 does not switch view (nfs stays)", " NFS operations per second " in scr.text())

# --- letter switching still works from NFS ---
os.write(fd, b"n"); scr.feed(drain(fd, 1.0))
check("n removes the network panel from the stack", " network " not in scr.text())
os.write(fd, b"n"); scr.feed(drain(fd, 1.0))
check("n adds the network panel back", " network " in scr.text())

# --- footer + help document the N key ---
os.write(fd, b"h"); scr.feed(drain(fd, 0.8))
t = scr.text()
check("help documents N nfs panel", "toggle the nfs panel" in t)

os.write(fd, b"q")
time.sleep(0.3)
try: os.close(fd)
except OSError: pass
try: os.waitpid(pid, 0)
except ChildProcessError: pass

fails = [n for n, ok in checks if not ok]
print("FAILURES:", fails if fails else "none")
sys.exit(1 if fails else 0)
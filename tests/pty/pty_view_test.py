#!/usr/bin/env python3
"""PTY checks for issue #17: --view <name> start view, --cycle <secs>
auto-advance, the v toggle, timer reset on manual switch, help-screen
entries, and the --help CLI text.

Like the other harnesses, text is verified through the Screen VT emulator
(ratatui only re-emits changed cells) and cycle timing uses generous
polling windows because Graphics::detect() (~1.5s) delays the event loop."""
import os, pty, re, select, struct, termios, time, fcntl, sys, subprocess

_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BIN = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(_ROOT, "target", "debug", "mtmon"))
COLS, ROWS = 140, 30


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
        return "\n".join("".join(r).rstrip() for r in self.g)


class Session:
    def __init__(self, args, rows=ROWS, cols=COLS):
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
            os.execv(BIN, [BIN] + args)
            os._exit(1)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        self.scr = Screen(cols, rows)

    def drain(self, t=0.4, feed=True):
        out = b""
        end = time.time() + t
        while time.time() < end:
            r, _, _ = select.select([self.fd], [], [], 0.05)
            if r:
                try:
                    d = os.read(self.fd, 65536)
                except OSError:
                    break
                if not d:
                    break
                out += d
                if feed:
                    self.scr.feed(d)
        return out

    def wait_for(self, text, timeout=9.0):
        end = time.time() + timeout
        while time.time() < end:
            self.drain(0.3)
            if text in self.scr.text():
                return True
        return False

    def wait_for_re(self, pattern, timeout=9.0):
        rx = re.compile(pattern)
        end = time.time() + timeout
        while time.time() < end:
            self.drain(0.3)
            if rx.search(self.scr.text()):
                return True
        return False

    def kill(self):
        try:
            os.kill(self.pid, 9)
        except ProcessLookupError:
            pass
        try:
            os.waitpid(self.pid, 0)
        except ChildProcessError:
            pass
        os.close(self.fd)


CHECKS = []


def check(name, cond, extra=""):
    CHECKS.append((name, cond, extra))
    print(("PASS " if cond else "FAIL ") + name + (("  " + extra) if extra and not cond else ""))


def run_exit(args, timeout=4.0):
    """Run mtmon to exit; return (output, exit_code)."""
    pid, fd = pty.fork()
    if pid == 0:
        os.execv(BIN, [BIN] + args)
        os._exit(1)
    out = b""
    end = time.time() + timeout
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.1)
        if r:
            try:
                d = os.read(fd, 65536)
            except OSError:
                break
            if not d:
                break
            out += d
    _, status = os.waitpid(pid, 0)
    os.close(fd)
    code = os.WEXITSTATUS(status) if os.WIFEXITED(status) else -1
    return out, code


# --- default start is the cpu view --------------------------------------
s = Session(["-i", "0.3"])
s.drain(3.0)
t = s.scr.text()
check("default starts on cpu view", "peak" in t and "NETWORK" not in t)
s.kill()

# --- --view starts on the named view ------------------------------------
s = Session(["-i", "0.3", "--view", "net"])
check("--view net starts on NETWORK", s.wait_for("NETWORK", 6))
s.kill()

s = Session(["-i", "0.3", "--view", "disk map"])
check("--view 'disk map' (spaced alias) starts on DISK MAP", s.wait_for("DISK MAP", 6))
s.kill()

# --- bad arguments exit 2 with a message --------------------------------
out, code = run_exit(["--view", "bogus"])
check("--view bogus exits 2", code == 2 and b"unknown view" in out)
out, code = run_exit(["--view"])
check("--view without value exits 2", code == 2 and b"requires a view name" in out)
out, code = run_exit(["--cycle", "0"])
check("--cycle 0 exits 2", code == 2 and b"at least 1 second" in out)
out, code = run_exit(["--cycle", "abc"])
check("--cycle abc exits 2", code == 2 and b"number of seconds" in out)

# --- --cycle 3 auto-advances through the views --------------------------
s = Session(["-i", "0.3", "--cycle", "3"])
check("--cycle 3 advances cpu -> memory", s.wait_for("MEMORY", 9))
# "MHz" alone is NOT a view sentinel: the footer hint ("M:MHz") and the help
# table mention it on every view. Per-core rows ("  2400 /  3600 MHz") are the
# only place a digit precedes "MHz", so r"\d+ MHz" identifies the mhz view.
check("--cycle 3 advances memory -> mhz", s.wait_for_re(r"\d+ MHz", 9))
s.kill()

# --- v toggles cycling off, then back on --------------------------------
s = Session(["-i", "0.3", "--cycle", "3"])
check("v test: reaches MEMORY", s.wait_for("MEMORY", 9))
os.write(s.fd, b"v")   # cycling off
s.drain(4.5)           # longer than the period: a live cycle would advance
check("v stops cycling (stays on MEMORY)",
      "MEMORY" in s.scr.text() and not re.search(r"\d+ MHz", s.scr.text()))
os.write(s.fd, b"v")   # cycling back on
check("v resumes cycling", s.wait_for_re(r"\d+ MHz", 9))
s.kill()

# --- a manual view switch restarts the cycle timer ----------------------
# Period 4s: press n at ~2.5s. If the timer restarted, the next advance is
# ~6.5s; if not, the startup advance (~4.5s) would already show NFS at 6s.
s = Session(["-i", "0.3", "--cycle", "4"])
for _ in range(5):
    s.drain(0.5)
os.write(s.fd, b"n")
for _ in range(7):
    s.drain(0.5)
t = s.scr.text()
check("manual switch resets the cycle timer", "NETWORK" in t and "NFS" not in t)
check("cycling continues after the reset", s.wait_for("NFS", 8))
s.kill()

# --- help screen lists the new key and flags (tall viewport: all fit) ---
s = Session(["-i", "0.3"], rows=50)
s.drain(3.0)
os.write(s.fd, b"h")
s.drain(0.8)
t = s.scr.text()
check("help lists v (auto cycling)", "auto cycling" in t)
check("help lists --view flag", "--view <name>" in t)
check("help lists --cycle flag", "--cycle <secs>" in t)
s.kill()

# --- --help CLI text -----------------------------------------------------
out = subprocess.run([BIN, "--help"], capture_output=True, text=True, timeout=10).stdout
check("--help lists --view", "--view <name>" in out)
check("--help lists --cycle", "--cycle <secs>" in out)
check("--help lists v key", "toggle auto cycling" in out)

bad = [c for c in CHECKS if not c[1]]
print(f"\n{len(CHECKS) - len(bad)}/{len(CHECKS)} checks passed")
sys.exit(1 if bad else 0)
# mtmon

**Modern Terminal Monitor** — a TUI system monitor in Rust, practically scoped as
*nmon with better graphics*.

mtmon stacks the panels you care about into a single scrolling screen, keeps nmon's
feature set and its capture file format, and adds optional **pixel graphics** through
the [kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/) where
the terminal supports it.

**Text is the baseline.** Every panel is fully readable as plain characters, so mtmon
works identically over SSH, inside tmux, on xterm, or on a terminal with no image
support at all. Graphics are an enhancement, never a requirement — and when the
terminal can't take them, mtmon doesn't degrade, it just doesn't upgrade.

## Screenshots

| | |
|---|---|
| ![Default stack](docs/cpu.png)<br>Default stack: CPU history, memory, load | ![Panel stack](docs/stack.png)<br>Disks and filesystems stacked |
| ![Two columns](docs/columns.png)<br>Two columns: CPU, memory, per-core MHz | ![Processes](docs/proc.png)<br>CPU and the process list |

## Contents

- [Screenshots](#screenshots)
- [Install](#install)
- [Running](#running)
- [Keys](#keys)
- [Capture (nmon-compatible CSV)](#capture-nmon-compatible-csv)
- [Terminal graphics](#terminal-graphics)
- [Development](#development)
- [Credits](#credits)

## Install

### From source

`ratatui-graphics` is a **git submodule**, so a plain clone gives you an empty
directory and a build error. Clone with submodules:

```sh
git clone --recurse-submodules https://github.com/jfenal/mtmon
cd mtmon
cargo install --path .
```

Already cloned? Pull the submodule in:

```sh
git submodule update --init
```

### Makefile

```sh
make            # cargo build --release
make install    # installs to ~/.cargo/bin (override with PREFIX=)
make uninstall
make rpm        # builds the RPM spec via rpmbuild
```

`make install` defaults to `PREFIX ?= $(HOME)/.cargo` — no sudo required. It honours
`DESTDIR` for packaging.

### Packages

- **RPM** — `mtmon.spec` is the source of truth; binary RPMs are built by
  [COPR](https://copr.fedorainfracloud.org/). `make rpm` builds locally.
- **Debian/Ubuntu** — no `.deb` is built here; packaging is left to distro packagers.

### Toolchain note

mtmon uses **Rust 2024 edition**. Use a rustup-managed stable toolchain:

```sh
rustup update stable
```

Some system compilers (notably Fedora's packaged `rustc` 1.100.1) have a mismatched
metadata format that breaks `cargo clippy` with `E0514`. If you hit that, put the
rustup toolchain first on `PATH`:

```sh
export PATH="$HOME/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin:$PATH"
```

## Running

```sh
mtmon                    # start, 1s interval
mtmon -i 0.5             # sample every 500ms
mtmon --view mem         # solo a panel at startup
mtmon --cycle 30         # auto-cycle: solo each panel every 30s
mtmon --graphics         # start with pixel graphics when supported
mtmon --help             # full flag list
```

Panels are **toggled, not switched** — the keys add and remove panels from a stack,
nmon-style, so you can watch CPU and disks together. The breadcrumb in the header
always lists what is currently stacked.

Panels: `cpu` `memory` `mhz` (per core) `network` `nfs` `disks` (with %busy map and
groups) `filesystems` `processes` `kernel`.

## Keys

`h` or `?` opens the same table in-app (scrollable).

### Panels

| Key | Panel |
|---|---|
| `c` | cpu |
| `m` | memory |
| `M` | mhz (per core) |
| `n` | network |
| `N` | nfs |
| `d` | disks |
| `o` | disk %busy map |
| `G` | disk groups (needs `-g <file>` or `-g auto`) |
| `j` | filesystems |
| `p` / `t` | processes |
| `k` | kernel |
| `g` | pixel graphics (kitty protocol) |

### Panel stack

| Key | Action |
|---|---|
| `Tab` / `Shift+Tab` | select the next / previous panel |
| `[` / `]` | move the selected panel up / down the stack |
| `\|` | split the stack into 2 or 3 columns (cycles) |
| `Ctrl+Left` / `Ctrl+Right` | move the selected panel between columns |
| mouse drag (body) | reorder the panel |
| mouse drag (border row) | resize the boundary |

Columns are opt-in and start at 1. The column count is clamped by the number of
stacked panels (no column is left empty) and by the terminal width (no column
narrower than 60 characters), so a narrow terminal simply keeps one column.

### CPU view

| Key | Action |
|---|---|
| `C` | wide view: one bar per core, all cores on screen |
| `l` | long-term 1/5/15 minute averages |

### Memory view

| Key | Action |
|---|---|
| `H` | show or hide the rolling memory-usage history |

The panel bars `used`, `cache` and `swap` separately. `cache` is buffers + page
cache + reclaimable slab, the part the kernel hands back on demand: on a
cache-heavy host `used` alone reads as idle while most of RAM is in fact held
by page cache.

Paging rates (`read`/`write`, `swapin`/`swapout`, `scan`/`steal`) sit above the
detail grid, so a panel clipped at the bottom loses gauges rather than the
numbers that move every sample. The grid runs in two columns when the panel is
at least 52 characters wide and falls back to the six key gauges below that.

### Disk groups

```sh
mtmon -g auto              # one group per whole disk
mtmon -g mygroups.txt      # nmon group file: 'name disk1 disk2 ...' per line
```

### Process view

| Key | Action |
|---|---|
| `s` | cycle sort: nice, cpu, memory, i-o |
| `1` `3` `4` `5` | sort by nice, cpu, memory, i-o |
| `u` | show full command lines instead of columns |
| `Up`/`Down`, `PgUp`/`PgDn`, `Home`/`End` | scroll the list |

The `1`–`5` keys only act on the **process panel**. Elsewhere they do nothing, so
they can't yank you out of whatever you were looking at.

### Quality of life

| Key | Action |
|---|---|
| `b` | monochrome: strip colours (calmer on slow links) |
| `B` | toggle panel borders |
| `.` | hide idle disks (%busy < 1) and processes (%CPU < 0.1) |
| `space` | refresh the screen now |
| `0` | reset the peak values |
| `v` | toggle auto cycling: solo each panel in turn |
| `+` / `=` | slower sampling (interval x2) |
| `-` | faster sampling (interval / 2) |
| `q` | quit (or close the help) |
| `Esc` | close the help |
| `Ctrl-C` | quit |

## Capture (nmon-compatible CSV)

mtmon records nmon-style capture files: an `AAA,` metadata preamble followed by a CSV
schema row and one row per snapshot.

```sh
mtmon -c                     # record to <HHMM>.nmon, 288 snapshots
mtmon -c 600                 # 600 snapshots
mtmon -c myrun.nmon          # named output file
mtmon -s 10 -c 360           # 10s interval, 6 hours of data
mtmon -m /var/log/mtmon      # auto-named files in a directory
mtmon --headless -c 360      # capture with no UI at all
```

Defaults: 288 snapshots (4 hours at 1s) — the same window nmon's `-c` uses.

Columns written:

```
date,time,host,uptime_s,load_1,load_5,load_15,cpu_pct,
mem_total_kb,mem_used_kb,mem_avail_kb,swap_used_kb,
rx_bytes_s,tx_bytes_s,disk_read_bytes_s,disk_write_bytes_s
```

## Terminal graphics

Press `g` (or pass `--graphics`) to draw the CPU history as a pixel graph behind the
text, using the kitty graphics protocol. Images are placed *under* the cell grid, so
the text stays fully legible and the whole UI remains usable when graphics are off.

### Why mtmon probes instead of checking terminal names

Terminal name tables go stale, and support is uneven even among terminals that claim
it. So mtmon **asks the terminal** at startup, the way the protocol spec describes:

```
<ESC>_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA<ESC>\<ESC>[c
```

A query for a 1×1 black pixel, followed by a primary device attributes request as an
arrival barrier. If the graphics query answers, the terminal supports the protocol; if
the device attributes answer arrives without it, it doesn't. The whole probe has a
1.5 second deadline, and terminals that discard unknown sequences (tmux, xterm, VTE)
fail in a single round trip.

Name-based detection can't be right here:

- **Kitty graphics** — APC-based, true 24/32-bit RGBA, per-cell placement, animation.
  Support is partial and uneven even among terminals that advertise it.
- **Sixel** — a 1970s DEC bitmapped format, palette-limited and DCS-based. Still the
  fallback on foot, xterm, and Windows Terminal.
- **iTerm2 inline images** — an `OSC 1337` sequence native to macOS terminals; useless
  on Linux.
- **Contour** — speaks *both* sixel and kitty graphics, so keying off its name
  misclassifies what it can actually do.

### Support matrix

Verified against the [kitty documentation](https://sw.kovidgoyal.net/kitty/graphics-protocol/)
and each project's own trackers. **The only reliable answer is the runtime probe.**

| Terminal | Kitty graphics | Notes |
|---|---|---|
| kitty | yes | Reference implementation |
| Ghostty | yes | Listed by the kitty docs |
| iTerm2 | yes | Listed by the kitty docs |
| Contour | yes | Speaks kitty graphics *and* sixel |
| Konsole | partial | Payloads, placements, deletion work; animation does not |
| WezTerm | disputed | Listed by the kitty docs, but its own tracking issue is still open and its docs only describe the iTerm2 protocol |
| foot | no | Sixel only |
| alacritty | no | No image protocol at all |
| GNOME Terminal / VTE | no | Sixel is experimental and stripped from stable releases |
| xterm | no | Discards APC strings; sixel only via `xterm -ti 340` |
| Windows Terminal | no | Sixel since 1.22; kitty support is an open, unmerged PR |
| VS Code terminal | no | Uses xterm.js: iTerm2 inline images and sixel, not kitty graphics |
| tmux | passthrough only | Since tmux 3.3, sequences pass through only inside a `DCS tmux;` envelope with `allow-passthrough on` (off by default). Bare APCs are dropped. GNU screen has no equivalent |
| mosh | no | Re-emulates the terminal rather than forwarding it, so there is no graphics channel |

### Over SSH

The protocol is plain escape sequences on stdout, so **plain SSH is transparent** — the
kitty docs define a "remote client" mode for exactly this, where pixel data is
base64-encoded and chunked to 4096 bytes with no shared filesystem or shared memory.

What breaks it is anything that *re-emulates* instead of forwards: tmux (unless
passthrough is enabled), screen (no passthrough at all), and mosh. In all of those,
mtmon's probe fails and the UI stays text — which is the normal mtmon experience
anyway.

## Development

```sh
cargo build --workspace
cargo test  --workspace
cargo clippy --workspace -- -D warnings
cargo fmt --check
```

Use the rustup stable toolchain (see the note above). The TUI can't run from a
sandboxed shell — without a controlling tty, `enable_raw_mode()` fails with `ENXIO` —
so the live UI is exercised through a pty harness (`pty.fork` + `TIOCSWINSZ`).
The harnesses live in `tests/pty/`; `make pty-test` builds a debug binary and
runs them all (development-only, not part of CI).

### Layout

| Path | What |
|---|---|
| `src/main.rs` | CLI, run loop, event handling |
| `src/ui.rs` | panel stack, layout, text rendering |
| `src/capture.rs` | nmon-compatible CSV capture |
| `src/metrics/` | system samplers |
| `ratatui-graphics/` | graphics library crate (kitty protocol probe/encode/transmit) — **git submodule** |

The graphics crate never depends on mtmon. Changes to it are made in
[`jfenal/ratatui-graphics`](https://github.com/jfenal/ratatui-graphics), pushed there
first, and then landed in mtmon by advancing the submodule pointer.

## Credits

- **[nmon](https://nmon.sourceforge.io/pmwiki.php)** — *Nigel's Performance Monitor*,
  by Nigel Griffiths. The feature set, the panel vocabulary, and the capture file
  format mtmon is compatible with all come from nmon. This project modernises what
  nmon established and stands on its work.
- **[maki](https://github.com/jfenal/maki)** — the CLI coding agent used to build
  mtmon.
- **Model** — mtmon was written with maki driven by a Qwen3-35B-A3B model.
- **Strata** — credit for Strata's contribution is still to be written up; this
  section will be updated when that lands.

## License

MIT.
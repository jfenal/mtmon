use mtmon::{capture, metrics, ui};

use std::{
    io, panic,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use ratatui::{
    Terminal,
    crossterm::{
        event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers},
        execute,
        terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
    },
    layout::Rect,
};
use ratatui_graphics::Graphics;
use ui::Ui;

/// Default snapshot count when `-c` is given without an explicit count
/// (nmon-compatible default, also documented in --help).
const DEFAULT_CAPTURE_COUNT: u64 = 288;
/// Sample interval bounds in milliseconds; matches the 0.2-10 s range in --help.
const MIN_INTERVAL_MS: u64 = 200;
const MAX_INTERVAL_MS: u64 = 10_000;
/// Auto-cycle period used when `v` enables cycling without `--cycle`.
const DEFAULT_CYCLE_MS: u64 = 60_000;
/// Input poll timeout in the run loop; keeps keys/mouse/resize responsive
/// between sampling ticks without busy-waiting.
const EVENT_POLL_MS: u64 = 50;

/// Parse a seconds-valued CLI argument, exiting with a usage error on
/// non-numeric input (the interval is range-clamped by the caller).
fn parse_interval_arg(v: &str, flag: &str) -> u64 {
    match v.parse::<f64>() {
        Ok(secs) => (secs * 1000.0) as u64,
        Err(_) => {
            eprintln!("mtmon: {flag} requires a number of seconds");
            std::process::exit(2);
        }
    }
}

fn main() {
    panic::set_hook(Box::new(|info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), DisableMouseCapture, LeaveAlternateScreen);
        eprintln!("mtmon: {info}");
    }));

    let mut interval_ms: u64 = 1000;
    let mut capture_file: Option<String> = None;
    let mut capture_count: u64 = 0;
    let mut capture_dir: Option<String> = None;
    let mut headless = false;
    let mut graphics = false;
    let mut disk_groups: Vec<metrics::disk::DiskGroup> = Vec::new();
    let mut disk_groups_auto = false;
    let mut start_view = ui::View::Cpu;
    let mut cycle_ms: Option<u64> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-i" | "--interval" => {
                let Some(v) = args.next() else {
                    eprintln!("mtmon: --interval requires a value in seconds");
                    std::process::exit(2);
                };
                interval_ms = parse_interval_arg(&v, "--interval");
            }
            "-s" => {
                let Some(v) = args.next() else {
                    eprintln!("mtmon: -s requires a value in seconds");
                    std::process::exit(2);
                };
                interval_ms = parse_interval_arg(&v, "-s");
            }
            "-c" => {
                let next = args.next();
                match next {
                    None => capture_count = DEFAULT_CAPTURE_COUNT,
                    Some(v) => {
                        if v.chars().all(|c| c.is_ascii_digit()) && !v.is_empty() {
                            capture_count = match v.parse() {
                                Ok(n) => n,
                                Err(_) => {
                                    eprintln!("mtmon: capture count '{v}' is too large");
                                    std::process::exit(2);
                                }
                            };
                        } else {
                            capture_file = Some(v);
                            capture_count = DEFAULT_CAPTURE_COUNT;
                        }
                    }
                }
            }
            "-m" => {
                let Some(v) = args.next() else {
                    eprintln!("mtmon: -m requires a directory");
                    std::process::exit(2);
                };
                capture_dir = Some(v);
            }
            "--view" => {
                let Some(v) = args.next() else {
                    eprintln!("mtmon: --view requires a view name");
                    std::process::exit(2);
                };
                start_view = match ui::View::from_name(&v) {
                    Some(view) => view,
                    None => {
                        eprintln!(
                            "mtmon: unknown view '{v}' (valid: cpu, mem, mhz, net, nfs, disk, \
                             diskmap, diskgroups, filesystem, proc, kernel)"
                        );
                        std::process::exit(2);
                    }
                };
            }
            "--cycle" => {
                let Some(v) = args.next() else {
                    eprintln!("mtmon: --cycle requires a value in seconds");
                    std::process::exit(2);
                };
                let secs: f64 = match v.parse() {
                    Ok(secs) => secs,
                    Err(_) => {
                        eprintln!("mtmon: --cycle requires a number of seconds");
                        std::process::exit(2);
                    }
                };
                if secs.is_nan() || secs < 1.0 {
                    eprintln!("mtmon: --cycle must be at least 1 second");
                    std::process::exit(2);
                }
                cycle_ms = Some((secs * 1000.0) as u64);
            }
            "--headless" => headless = true,
            "--graphics" => graphics = true,
            "-g" => {
                let Some(v) = args.next() else {
                    eprintln!("mtmon: -g requires a value: 'auto' or a group file");
                    std::process::exit(2);
                };
                if v == "auto" {
                    disk_groups_auto = true;
                } else {
                    let text = match std::fs::read_to_string(&v) {
                        Ok(text) => text,
                        Err(e) => {
                            eprintln!("mtmon: cannot read disk group file '{v}': {e}");
                            std::process::exit(2);
                        }
                    };
                    disk_groups = metrics::disk::parse_group_file(&text);
                }
            }
            "-h" | "--help" => {
                print!(
                    "mtmon 0.1.0 - Modern Terminal Monitor

-i, --interval <secs>   sample interval in seconds (default 1, range {}-{})

panels (nmon-style stack; keys toggle panels on and off):
  c      cpu          m      memory       M      mhz (per core)
  n      network      N      nfs          d      disks
  o      disk %busy map         G         disk groups
  j      filesystems  p / t    processes  k      kernel
  g      pixel graphics (kitty protocol)

panel stack:
  Tab    select the next panel (Shift+Tab: previous)
  [ ]    move the selected panel up / down in the stack
  |      split the stack into 2 or 3 columns (cycles)
  Ctrl+Left / Ctrl+Right  move the selected panel between columns
  mouse  drag a panel to reorder it; drag a border row to resize

cpu view:
  C      wide view: one bar per core, all cores on screen
  l      long-term 1/5/15 minute averages

disk groups (-g):
  -g auto              one group per whole disk
  -g <file>            nmon group file: 'name disk1 disk2 ...' per line

process view (p or t):
  s       cycle sort: nice, cpu, memory, i-o
  1/3/4/5 sort processes: nice, cpu, memory, i-o
  u       show full command lines instead of columns
  Up/Down, PgUp/PgDn, Home/End: scroll the list

quality of life:
  b       monochrome: strip colours (calmer on slow links)
  B       toggle panel borders
  .       hide idle disks (%busy < 1) and processes (%CPU < 0.1)
  space   refresh the screen now
  0       reset the peak values
  v       toggle auto cycling: solo each panel in turn
          (period: --cycle, default {}s)

other:
  --graphics         start with pixel graphics when supported
  --view <name>      solo a panel at startup: cpu, mem, mhz, net, nfs,
                     disk, diskmap, diskgroups, filesystem, proc, kernel
  --cycle <secs>     auto-cycle: solo each panel every N seconds
                     (starts cycling immediately; v toggles)
  + / =  slower sampling (interval x2)
  -      faster sampling (interval /2)
  q      quit

capture (nmon-compatible):
  -c [file|count]       record CSV; -c <file> names the output file,
                        -c <count> sets snapshot count, -c alone uses both
                        defaults (default count {DEFAULT_CAPTURE_COUNT})
  -s <secs>             capture interval in seconds (nmon semantics)
  -m <dir>              output directory for auto-named capture files
  --headless            run capture without the live UI
",
                    MIN_INTERVAL_MS as f64 / 1000.0,
                    MAX_INTERVAL_MS / 1000,
                    DEFAULT_CYCLE_MS / 1000
                );
                return;
            }
            other => {
                eprintln!("mtmon: unknown argument '{other}' (try --help)");
                std::process::exit(2);
            }
        }
    }
    interval_ms = interval_ms.clamp(MIN_INTERVAL_MS, MAX_INTERVAL_MS);

    let capturing = capture_count > 0 || capture_file.is_some() || capture_dir.is_some();
    let count = if capture_count == 0 {
        DEFAULT_CAPTURE_COUNT
    } else {
        capture_count
    };
    if headless && !capturing {
        eprintln!("mtmon: --headless requires -c");
        std::process::exit(2);
    }

    let dgroups = (disk_groups, disk_groups_auto);
    let view_opts = ViewOpts {
        start: start_view,
        cycle_ms,
    };
    let result = if capturing {
        if headless {
            run_headless(
                interval_ms,
                capture_file.as_deref(),
                capture_dir.as_deref(),
                count,
            )
        } else {
            run(
                interval_ms,
                capture_file.as_deref(),
                capture_dir.as_deref(),
                count,
                graphics,
                dgroups,
                view_opts,
            )
        }
    } else if headless {
        Ok(())
    } else {
        run(interval_ms, None, None, 0, graphics, dgroups, view_opts)
    };
    if let Err(e) = result {
        eprintln!("mtmon: {e}");
        std::process::exit(1);
    }
}

fn run_headless(
    interval_ms: u64,
    file: Option<&str>,
    dir: Option<&str>,
    count: u64,
) -> io::Result<()> {
    let mut cap = capture::Capture::new(file, dir, interval_ms / 1000, count)?;
    eprintln!("mtmon: capturing to {} ({} snapshots)", cap.path(), count);

    let shared: Arc<Mutex<Option<metrics::Snapshot>>> = Arc::new(Mutex::new(None));
    let interval = Arc::new(AtomicU64::new(interval_ms));
    std::thread::Builder::new().name("sampler".into()).spawn({
        let (shared, interval) = (shared.clone(), interval.clone());
        move || metrics::sampler_loop(interval, shared)
    })?;

    while !cap.done() {
        std::thread::sleep(Duration::from_millis(interval_ms));
        if let Some(snap) = shared.lock().expect("metrics lock").clone() {
            cap.write_snapshot(&snap);
        }
    }
    eprintln!("mtmon: capture complete: {}", cap.path());
    Ok(())
}

/// Startup view options: `--view <name>` and `--cycle <secs>`.
#[derive(Clone, Copy)]
struct ViewOpts {
    /// Initial view; defaults to CPU.
    start: ui::View,
    /// Auto-cycle period in ms; `None` starts with cycling off, and the `v`
    /// key then toggles it at a 60 s default period.
    cycle_ms: Option<u64>,
}

fn run(
    interval_ms: u64,
    file: Option<&str>,
    dir: Option<&str>,
    count: u64,
    graphics: bool,
    dgroups: (Vec<metrics::disk::DiskGroup>, bool),
    opts: ViewOpts,
) -> io::Result<()> {
    let mut cap = match count {
        0 => None,
        _ => Some(capture::Capture::new(file, dir, interval_ms / 1000, count)?),
    };

    enable_raw_mode()?;
    // Probe before the event loop starts: detection reads stdin directly.
    let support = Graphics::detect();
    if graphics && !support.inline {
        eprintln!(
            "mtmon: terminal does not support the kitty graphics protocol; using text rendering"
        );
    }
    let mut gfx = Graphics::new(support);
    let mut gfx_on = gfx.is_some() && graphics;
    let mut gfx_drew = false;

    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    // Mouse capture for panel-boundary resizing (issue #22). Terminals that
    // do not support it simply never report mouse events; every keyboard
    // path keeps working, so a failure here is not fatal.
    let _ = execute!(stdout, EnableMouseCapture);
    let mut term = Terminal::new(ratatui::backend::CrosstermBackend::new(stdout))?;

    let shared: Arc<Mutex<Option<metrics::Snapshot>>> = Arc::new(Mutex::new(None));
    let interval = Arc::new(AtomicU64::new(interval_ms));

    std::thread::Builder::new().name("sampler".into()).spawn({
        let (shared, interval) = (shared.clone(), interval.clone());
        move || metrics::sampler_loop(interval, shared)
    })?;

    let mut ui = Ui::new(interval.clone());
    ui.graphics = gfx_on;
    ui.disk_groups = dgroups.0;
    ui.disk_groups_auto = dgroups.1;
    ui.solo(opts.start);
    let mut last_draw = Instant::now();
    // Set by `space` (and by the visual toggles below) to redraw immediately
    // instead of waiting for the next sampling interval.
    let mut force = false;
    // Auto view cycling: `--cycle` starts it enabled; `v` toggles it with a
    // 60 s default period when the flag was not given.
    let cycle_period_ms = opts.cycle_ms.unwrap_or(DEFAULT_CYCLE_MS);
    let mut cycling = opts.cycle_ms.is_some();
    let mut next_cycle_at =
        cycling.then(|| Instant::now() + Duration::from_millis(cycle_period_ms));

    loop {
        // Issue #19: a resize needs no layout work — panel heights are fixed
        // reservations and the stack re-clips on the next draw — but it does
        // need an immediate redraw, so the screen is not left stale until
        // the next sampling tick.
        let mut key = None;
        if event::poll(Duration::from_millis(EVENT_POLL_MS))? {
            match event::read()? {
                Event::Key(k) => key = Some(k),
                Event::Resize(_, _) => force = true,
                // Issue #22: mouse events drive the panel-boundary drag;
                // `ui.mouse` ignores them while the modal help screen is up.
                Event::Mouse(m) => force |= ui.mouse(m),
                _ => {}
            }
        }
        if let Some(key) = key {
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                break;
            }
            if ui.show_help {
                match key.code {
                    KeyCode::Char('h') | KeyCode::Char('?') | KeyCode::Char('q') => {
                        ui.show_help = false;
                    }
                    KeyCode::Esc => ui.show_help = false,
                    KeyCode::Down => ui.help_scroll = ui.help_scroll.saturating_add(1),
                    KeyCode::Up => ui.help_scroll = ui.help_scroll.saturating_sub(1),
                    KeyCode::PageDown => {
                        ui.help_scroll = ui.help_scroll.saturating_add(ui.help_rows.max(1) as u16)
                    }
                    KeyCode::PageUp => {
                        ui.help_scroll = ui.help_scroll.saturating_sub(ui.help_rows.max(1) as u16)
                    }
                    KeyCode::Home => ui.help_scroll = 0,
                    KeyCode::End => ui.help_scroll = u16::MAX,
                    _ => {}
                }
                continue;
            }
            let panels_before = ui.views();
            match key.code {
                KeyCode::Char('q') => break,
                KeyCode::Char('h') | KeyCode::Char('?') => {
                    ui.show_help = true;
                    ui.help_scroll = 0;
                }
                // Panel keys toggle panels on and off, nmon style; the stack
                // always keeps at least one panel.
                KeyCode::Char('c') => ui.toggle_panel(ui::View::Cpu),
                KeyCode::Char('C') => ui.cpu_wide = !ui.cpu_wide,
                KeyCode::Char('l') => ui.long_avg = !ui.long_avg,
                KeyCode::Char('m') => ui.toggle_panel(ui::View::Mem),
                KeyCode::Char('H') => ui.mem_history = !ui.mem_history,
                KeyCode::Char('M') => ui.toggle_panel(ui::View::Mhz),
                KeyCode::Char('n') => ui.toggle_panel(ui::View::Net),
                KeyCode::Char('N') => ui.toggle_panel(ui::View::Nfs),
                KeyCode::Char('d') => ui.toggle_panel(ui::View::Disk),
                KeyCode::Char('o') => ui.toggle_panel(ui::View::Diskmap),
                KeyCode::Char('G') => ui.toggle_panel(ui::View::DiskGroups),
                KeyCode::Char('j') => ui.toggle_panel(ui::View::Filesystem),
                KeyCode::Char('p') | KeyCode::Char('t') => ui.toggle_panel(ui::View::Proc),
                KeyCode::Char('k') => ui.toggle_panel(ui::View::Kernel),
                // Panel selection and keyboard reorder (issue #23): Tab walks
                // the selection ring, `[`/`]` move the selected panel. The
                // mouse reorder drags a panel body; these are the fallback for
                // terminals without mouse reporting.
                KeyCode::Tab => {
                    if ui.select_next() {
                        force = true;
                    }
                }
                KeyCode::BackTab => {
                    if ui.select_prev() {
                        force = true;
                    }
                }
                KeyCode::Char('[') => {
                    if ui.move_active(true) {
                        force = true;
                    }
                }
                KeyCode::Char(']') => {
                    if ui.move_active(false) {
                        force = true;
                    }
                }
                // Multi-column stacks (issue #21): `|` splits the stack into
                // 2 or 3 equal columns, Ctrl+Left/Right moves the selected
                // panel between them. Digits stay panel-local; the arrows are
                // only bound with Ctrl so plain navigation is untouched.
                KeyCode::Char('|') => {
                    if ui.cycle_columns() {
                        force = true;
                    }
                }
                KeyCode::Left if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if ui.move_active_column(false) {
                        force = true;
                    }
                }
                KeyCode::Right if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if ui.move_active_column(true) {
                        force = true;
                    }
                }
                // digits are panel-local actions, never panel toggles;
                // with the process panel in the stack they are nmon's sort
                // keys
                KeyCode::Char('1') if ui.has(ui::View::Proc) => {
                    set_sort(&mut ui, ui::ProcSort::Nice)
                }
                KeyCode::Char('3') if ui.has(ui::View::Proc) => {
                    set_sort(&mut ui, ui::ProcSort::Cpu)
                }
                KeyCode::Char('4') if ui.has(ui::View::Proc) => {
                    set_sort(&mut ui, ui::ProcSort::Mem)
                }
                KeyCode::Char('5') if ui.has(ui::View::Proc) => set_sort(&mut ui, ui::ProcSort::Io),
                KeyCode::Char('s') => {
                    let next = ui.sort_mode.next();
                    set_sort(&mut ui, next);
                }
                KeyCode::Char('u') if ui.has(ui::View::Proc) => {
                    ui.args_mode = !ui.args_mode;
                    ui.set_proc_scroll(0);
                }
                KeyCode::Up if ui.has(ui::View::Proc) => {
                    ui.set_proc_scroll(ui.proc_scroll().saturating_sub(1))
                }
                KeyCode::Down if ui.has(ui::View::Proc) => {
                    ui.set_proc_scroll(ui.proc_scroll().saturating_add(1))
                }
                KeyCode::PageUp if ui.has(ui::View::Proc) => {
                    ui.set_proc_scroll(ui.proc_scroll().saturating_sub(ui.proc_rows.max(1)))
                }
                KeyCode::PageDown if ui.has(ui::View::Proc) => {
                    ui.set_proc_scroll(ui.proc_scroll().saturating_add(ui.proc_rows.max(1)))
                }
                KeyCode::Home if ui.has(ui::View::Proc) => ui.set_proc_scroll(0),
                KeyCode::End if ui.has(ui::View::Proc) => ui.set_proc_scroll(usize::MAX),
                KeyCode::Char('g') => {
                    if gfx.is_some() {
                        gfx_on = !gfx_on;
                        ui.graphics = gfx_on;
                        if !gfx_on && let Some(g) = gfx.as_mut() {
                            let _ = g.clear();
                        }
                    }
                }
                // visual toggles: repaint now so the change is immediate
                KeyCode::Char('b') => {
                    ui.bw = !ui.bw;
                    force = true;
                }
                KeyCode::Char('B') => {
                    ui.no_box = !ui.no_box;
                    force = true;
                }
                KeyCode::Char('.') => {
                    ui.busy_only = !ui.busy_only;
                    ui.set_proc_scroll(0);
                    force = true;
                }
                KeyCode::Char(' ') => force = true,
                KeyCode::Char('0') => ui.peaks.reset(),
                KeyCode::Char('v') => {
                    cycling = !cycling;
                    next_cycle_at =
                        cycling.then(|| Instant::now() + Duration::from_millis(cycle_period_ms));
                    force = true;
                }
                KeyCode::Char('+') | KeyCode::Char('=') => bump_interval(&interval, 2.0),
                KeyCode::Char('-') => bump_interval(&interval, 0.5),
                _ => {}
            }
            // A manual panel toggle restarts the cycle timer so the choice is
            // not immediately replaced by the next auto-advance.
            if cycling && ui.views() != panels_before {
                next_cycle_at = Some(Instant::now() + Duration::from_millis(cycle_period_ms));
            }
        }
        // Auto cycling: when the period elapses, solo the panel after the
        // last one in the stack. Tracking the stack's tail instead of a
        // separate index means a manual toggle moves the walk along with it.
        // While the help screen is up, the cycle stays paused and does not go
        // overdue. The stack is never empty after `Ui::new`, so the `Cpu`
        // fallback below is purely defensive.
        if cycling {
            if ui.show_help {
                next_cycle_at = Some(Instant::now() + Duration::from_millis(cycle_period_ms));
            } else if let Some(at) = next_cycle_at
                && Instant::now() >= at
            {
                let last = ui.panels.last().map(|p| p.view).unwrap_or(ui::View::Cpu);
                ui.solo(last.next());
                next_cycle_at = Some(Instant::now() + Duration::from_millis(cycle_period_ms));
                force = true;
            }
        }
        if force || last_draw.elapsed() >= Duration::from_millis(interval.load(Ordering::Relaxed)) {
            let snap = shared.lock().expect("metrics lock").clone();
            let mut cap_done = false;
            // A forced repaint only redraws the current sample; it does not
            // advance the history or the capture, which stay interval-driven.
            if !force {
                ui.push_history(&snap);
                if let (Some(cap), Some(s)) = (cap.as_mut(), snap.as_ref()) {
                    cap.write_snapshot(s);
                    cap_done = cap.done();
                }
            }
            term.draw(|f| {
                ui.set_capture(cap.as_ref());
                ui.draw(f, &snap);
            })?;
            let drew = gfx_on && ui.has(ui::View::Cpu);
            let rect = ui.graph_rect;
            if drew
                && let Some(g) = gfx.as_mut()
                && rect.width > 0
                && rect.height > 0
            {
                let pixels = cpu_graph_pixels(&ui.cpu_history(), rect);
                let _ = g.draw(&pixels, rect.width, rect.height, rect);
            } else if gfx_drew && let Some(g) = gfx.as_mut() {
                let _ = g.clear();
            }
            gfx_drew = drew;
            last_draw = Instant::now();
            force = false;
            if cap_done {
                break;
            }
        }
    }

    disable_raw_mode()?;
    let _ = execute!(term.backend_mut(), DisableMouseCapture);
    execute!(term.backend_mut(), LeaveAlternateScreen)?;
    Ok(())
}

fn bump_interval(interval: &AtomicU64, factor: f64) {
    let cur = interval.load(Ordering::Relaxed) as f64;
    interval.store(
        ((cur * factor) as u64).clamp(MIN_INTERVAL_MS, MAX_INTERVAL_MS),
        Ordering::Relaxed,
    );
}

fn set_sort(ui: &mut Ui, sort: ui::ProcSort) {
    ui.sort_mode = sort;
    ui.set_proc_scroll(0);
}

/// Renders CPU history as an RGBA bar graph, one pixel column per cell
/// column of `at`, one pixel row per cell row. Empty space is transparent
/// so the terminal background shows through.
fn cpu_graph_pixels(hist: &[u64], at: Rect) -> Vec<u8> {
    let (w, h) = (at.width as usize, at.height as usize);
    let mut buf = vec![0u8; w * h * 4];
    if hist.is_empty() || w == 0 || h == 0 {
        return buf;
    }
    for x in 0..w {
        let pct = hist[(x * hist.len()) / w].min(100) as u32;
        let filled = (pct * h as u32).div_ceil(100);
        let (r, g, b) = heat(pct as f64 / 100.0);
        for row in 0..h {
            let y = h - 1 - row; // row 0 is the bottom
            let off = (y * w + x) * 4;
            buf[off] = r;
            buf[off + 1] = g;
            buf[off + 2] = b;
            buf[off + 3] = if row < filled as usize { 255 } else { 0 };
        }
    }
    buf
}

/// Utilization color ramp: dark slate -> green -> yellow -> red.
fn heat(t: f64) -> (u8, u8, u8) {
    const STOPS: [(f64, (u8, u8, u8)); 4] = [
        (0.0, (45, 50, 70)),
        (0.5, (60, 180, 90)),
        (0.8, (225, 200, 65)),
        (1.0, (235, 75, 55)),
    ];
    let t = t.clamp(0.0, 1.0);
    for pair in STOPS.windows(2) {
        let (t0, c0) = pair[0];
        let (t1, c1) = pair[1];
        if t <= t1 {
            let k = if t1 > t0 { (t - t0) / (t1 - t0) } else { 0.0 };
            let mix = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * k) as u8;
            return (mix(c0.0, c1.0), mix(c0.1, c1.1), mix(c0.2, c1.2));
        }
    }
    STOPS[3].1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_at(buf: &[u8], w: usize, x: usize, y: usize) -> u8 {
        buf[(y * w + x) * 4 + 3]
    }

    #[test]
    fn filled_rows_are_opaque_empty_rows_transparent() {
        // 3 columns x 4 rows: 100%, 50%, 0% utilization.
        let buf = cpu_graph_pixels(&[100, 50, 0], Rect::new(0, 0, 3, 4));
        assert_eq!(buf.len(), 3 * 4 * 4);
        for y in 0..4 {
            assert_eq!(alpha_at(&buf, 3, 0, y), 255, "100% column must be opaque");
        }
        // 50% of 4 rows fills rows 0 and 1 (counted from the bottom).
        for row in 0..2 {
            let y = 4 - 1 - row;
            assert_eq!(
                alpha_at(&buf, 3, 1, y),
                255,
                "filled row {row} must be opaque"
            );
        }
        for row in 2..4 {
            let y = 4 - 1 - row;
            assert_eq!(
                alpha_at(&buf, 3, 1, y),
                0,
                "empty row {row} must be transparent"
            );
        }
        for y in 0..4 {
            assert_eq!(alpha_at(&buf, 3, 2, y), 0, "0% column must be transparent");
        }
    }

    #[test]
    fn empty_history_and_zero_area_yield_transparent_buffer() {
        let buf = cpu_graph_pixels(&[], Rect::new(0, 0, 4, 4));
        assert!(buf.iter().all(|&b| b == 0));
        let buf = cpu_graph_pixels(&[50], Rect::new(0, 0, 0, 4));
        assert!(buf.is_empty());
        let buf = cpu_graph_pixels(&[50], Rect::new(0, 0, 4, 0));
        assert!(buf.is_empty());
    }

    #[test]
    fn heat_clamps_and_hits_endpoints() {
        assert_eq!(heat(0.0), (45, 50, 70));
        assert_eq!(heat(1.0), (235, 75, 55));
        assert_eq!(heat(-1.0), heat(0.0));
        assert_eq!(heat(2.0), heat(1.0));
        assert_eq!(heat(0.5), (60, 180, 90));
    }
}

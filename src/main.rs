mod capture;
mod metrics;
mod ui;

use std::{
    io,
    panic,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use ratatui::{
    crossterm::{
        event::{self, Event, KeyCode, KeyModifiers},
        execute,
        terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
    },
    layout::Rect,
    Terminal,
};
use ratatui_graphics::Graphics;
use ui::Ui;

fn main() {
    panic::set_hook(Box::new(|info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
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
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-i" | "--interval" => {
                let v = args.next().unwrap_or_else(|| {
                    eprintln!("mtmon: --interval requires a value in seconds");
                    std::process::exit(2);
                });
                interval_ms = (v.parse::<f64>().unwrap_or(1.0) * 1000.0) as u64;
            }
            "-s" => {
                let v = args.next().unwrap_or_else(|| {
                    eprintln!("mtmon: -s requires a value in seconds");
                    std::process::exit(2);
                });
                interval_ms = (v.parse::<f64>().unwrap_or(1.0) * 1000.0) as u64;
            }
            "-c" => {
                let next = args.next();
                match next {
                    None => capture_count = 288,
                    Some(v) => {
                        if v.chars().all(|c| c.is_ascii_digit()) && !v.is_empty() {
                            capture_count = v.parse().unwrap_or(288);
                        } else {
                            capture_file = Some(v);
                            capture_count = 288;
                        }
                    }
                }
            }
            "-m" => {
                capture_dir = Some(
                    args.next()
                        .unwrap_or_else(|| {
                            eprintln!("mtmon: -m requires a directory");
                            std::process::exit(2);
                        }),
                );
            }
            "--headless" => headless = true,
            "--graphics" => graphics = true,
            "-g" => {
                let v = args.next().unwrap_or_else(|| {
                    eprintln!("mtmon: -g requires a value: 'auto' or a group file");
                    std::process::exit(2);
                });
                if v == "auto" {
                    disk_groups_auto = true;
                } else {
                    let text = std::fs::read_to_string(&v).unwrap_or_else(|e| {
                        eprintln!("mtmon: cannot read disk group file '{v}': {e}");
                        std::process::exit(2);
                    });
                    disk_groups = metrics::disk::parse_group_file(&text);
                }
            }
            "-h" | "--help" => {
                print!(
                    "mtmon 0.1.0 - Modern Terminal Monitor

-i, --interval <secs>   sample interval in seconds (default 1, range 0.2-10)

views:
  c      cpu          m      memory       M      mhz (per core)
  n      network      N      nfs          d      disks
  o      disk %busy map (toggle)   G   disk groups (toggle)
  j      filesystems  p / t  processes    k      kernel
  g      pixel graphics (kitty protocol)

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

other:
  --graphics         start with pixel graphics when supported
  + / =  slower sampling (interval x2)
  -      faster sampling (interval /2)
  q      quit

capture (nmon-compatible):
  -c [file|count]       record CSV; -c <file> names the output file,
                        -c <count> sets snapshot count, -c alone uses both
                        defaults (default count 288)
  -s <secs>             capture interval in seconds (nmon semantics)
  -m <dir>              output directory for auto-named capture files
  --headless            run capture without the live UI
"
                );
                return;
            }
            other => {
                eprintln!("mtmon: unknown argument '{other}' (try --help)");
                std::process::exit(2);
            }
        }
    }
    interval_ms = interval_ms.clamp(200, 10_000);

    let capturing = capture_count > 0 || capture_file.is_some() || capture_dir.is_some();
    let count = if capture_count == 0 { 288 } else { capture_count };
    if headless && !capturing {
        eprintln!("mtmon: --headless requires -c");
        std::process::exit(2);
    }

    let dgroups = (disk_groups, disk_groups_auto);
    let result = if capturing {
        if headless {
            run_headless(interval_ms, capture_file.as_deref(), capture_dir.as_deref(), count)
        } else {
            run(
                interval_ms,
                capture_file.as_deref(),
                capture_dir.as_deref(),
                count,
                graphics,
                dgroups,
            )
        }
    } else if headless {
        Ok(())
    } else {
        run(interval_ms, None, None, 0, graphics, dgroups)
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
    std::thread::Builder::new()
        .name("sampler".into())
        .spawn({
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

fn run(
    interval_ms: u64,
    file: Option<&str>,
    dir: Option<&str>,
    count: u64,
    graphics: bool,
    dgroups: (Vec<metrics::disk::DiskGroup>, bool),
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
    let mut term = Terminal::new(ratatui::backend::CrosstermBackend::new(stdout))?;

    let shared: Arc<Mutex<Option<metrics::Snapshot>>> = Arc::new(Mutex::new(None));
    let interval = Arc::new(AtomicU64::new(interval_ms));

    std::thread::Builder::new()
        .name("sampler".into())
        .spawn({
            let (shared, interval) = (shared.clone(), interval.clone());
            move || metrics::sampler_loop(interval, shared)
        })?;

    let mut ui = Ui::new(interval.clone());
    ui.graphics = gfx_on;
    ui.disk_groups = dgroups.0;
    ui.disk_groups_auto = dgroups.1;
    let mut last_draw = Instant::now();
    // Set by `space` (and by the visual toggles below) to redraw immediately
    // instead of waiting for the next sampling interval.
    let mut force = false;

    loop {
        if event::poll(Duration::from_millis(50))?
            && let Event::Key(key) = event::read()? {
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
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => break,
                    KeyCode::Char('h') | KeyCode::Char('?') => {
                        ui.show_help = true;
                        ui.help_scroll = 0;
                    }
                    KeyCode::Char('c') => set_view(&mut ui, ui::View::Cpu),
                    KeyCode::Char('C') => ui.cpu_wide = !ui.cpu_wide,
                    KeyCode::Char('l') => ui.long_avg = !ui.long_avg,
                    KeyCode::Char('m') => set_view(&mut ui, ui::View::Mem),
                    KeyCode::Char('M') => set_view(&mut ui, ui::View::Mhz),
                    KeyCode::Char('n') => set_view(&mut ui, ui::View::Net),
                    KeyCode::Char('N') => set_view(&mut ui, ui::View::Nfs),
                    KeyCode::Char('d') => set_view(&mut ui, ui::View::Disk),
                    KeyCode::Char('o') => {
                        let v = if ui.view == ui::View::Diskmap {
                            ui::View::Disk
                        } else {
                            ui::View::Diskmap
                        };
                        set_view(&mut ui, v);
                    }
                    KeyCode::Char('G') => {
                        let v = if ui.view == ui::View::DiskGroups {
                            ui::View::Disk
                        } else {
                            ui::View::DiskGroups
                        };
                        set_view(&mut ui, v);
                    }
                    KeyCode::Char('j') => set_view(&mut ui, ui::View::Filesystem),
                    KeyCode::Char('p') | KeyCode::Char('t') => set_view(&mut ui, ui::View::Proc),
                    KeyCode::Char('k') => set_view(&mut ui, ui::View::Kernel),
                    // digits are panel-local actions, never view switches;
                    // in the process view they are nmon's sort keys
                    KeyCode::Char('1') if ui.view == ui::View::Proc => {
                        set_sort(&mut ui, ui::ProcSort::Nice)
                    }
                    KeyCode::Char('3') if ui.view == ui::View::Proc => {
                        set_sort(&mut ui, ui::ProcSort::Cpu)
                    }
                    KeyCode::Char('4') if ui.view == ui::View::Proc => {
                        set_sort(&mut ui, ui::ProcSort::Mem)
                    }
                    KeyCode::Char('5') if ui.view == ui::View::Proc => {
                        set_sort(&mut ui, ui::ProcSort::Io)
                    }
                    KeyCode::Char('s') => {
                        let next = ui.sort_mode.next();
                        set_sort(&mut ui, next);
                    }
                    KeyCode::Char('u') if ui.view == ui::View::Proc => {
                        ui.args_mode = !ui.args_mode;
                        ui.proc_scroll = 0;
                    }
                    KeyCode::Up if ui.view == ui::View::Proc => {
                        ui.proc_scroll = ui.proc_scroll.saturating_sub(1)
                    }
                    KeyCode::Down if ui.view == ui::View::Proc => {
                        ui.proc_scroll = ui.proc_scroll.saturating_add(1)
                    }
                    KeyCode::PageUp if ui.view == ui::View::Proc => {
                        ui.proc_scroll = ui.proc_scroll.saturating_sub(ui.proc_rows.max(1))
                    }
                    KeyCode::PageDown if ui.view == ui::View::Proc => {
                        ui.proc_scroll = ui.proc_scroll.saturating_add(ui.proc_rows.max(1))
                    }
                    KeyCode::Home if ui.view == ui::View::Proc => ui.proc_scroll = 0,
                    KeyCode::End if ui.view == ui::View::Proc => ui.proc_scroll = usize::MAX,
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
                        ui.proc_scroll = 0;
                        force = true;
                    }
                    KeyCode::Char(' ') => force = true,
                    KeyCode::Char('0') => ui.peaks.reset(),
                    KeyCode::Char('+') | KeyCode::Char('=') => bump_interval(&interval, 2.0),
                    KeyCode::Char('-') => bump_interval(&interval, 0.5),
                    _ => {}
                }
            }
        if force
            || last_draw.elapsed() >= Duration::from_millis(interval.load(Ordering::Relaxed))
        {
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
            let drew = gfx_on && ui.view == ui::View::Cpu;
            let rect = ui.graph_rect;
            if drew && let Some(g) = gfx.as_mut() && rect.width > 0 && rect.height > 0 {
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
    execute!(term.backend_mut(), LeaveAlternateScreen)?;
    Ok(())
}

fn bump_interval(interval: &AtomicU64, factor: f64) {
    let cur = interval.load(Ordering::Relaxed) as f64;
    interval.store(((cur * factor) as u64).clamp(200, 10_000), Ordering::Relaxed);
}

fn set_view(ui: &mut Ui, view: ui::View) {
    ui.view = view;
    ui.proc_scroll = 0;
}

fn set_sort(ui: &mut Ui, sort: ui::ProcSort) {
    ui.sort_mode = sort;
    ui.proc_scroll = 0;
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
            buf[off + 3] = u8::from(row < filled as usize);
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
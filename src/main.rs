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
    Terminal,
};
use ui::Ui;

fn main() {
    panic::set_hook(Box::new(|_| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }));

    let mut interval_ms: u64 = 1000;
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
            "-h" | "--help" => {
                print!(
                    "mtmon 0.1.0 - a practical, modern tty monitor

-i, --interval <secs>   sample interval in seconds (default 1, range 0.2-10)

views:
  c / 1  cpu        m / 2  memory     n / 3  network
  d / 4  disks      p / 5  processes  k / 6  kernel
  s      sort processes by memory instead of cpu

other:
  + / =  slower sampling (interval x2)
  -      faster sampling (interval /2)
  q      quit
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

    if let Err(e) = run(interval_ms) {
        eprintln!("mtmon: {e}");
        std::process::exit(1);
    }
}

fn run(interval_ms: u64) -> io::Result<()> {
    enable_raw_mode()?;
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
    let mut last_draw = Instant::now();

    loop {
        if event::poll(Duration::from_millis(50))? {
            if let Event::Key(key) = event::read()? {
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
                    KeyCode::Char('c') => ui.view = ui::View::Cpu,
                    KeyCode::Char('m') => ui.view = ui::View::Mem,
                    KeyCode::Char('n') => ui.view = ui::View::Net,
                    KeyCode::Char('d') => ui.view = ui::View::Disk,
                    KeyCode::Char('p') | KeyCode::Char('t') => ui.view = ui::View::Proc,
                    KeyCode::Char('k') => ui.view = ui::View::Kernel,
                    KeyCode::Char('1') => ui.view = ui::View::Cpu,
                    KeyCode::Char('2') => ui.view = ui::View::Mem,
                    KeyCode::Char('3') => ui.view = ui::View::Net,
                    KeyCode::Char('4') => ui.view = ui::View::Disk,
                    KeyCode::Char('5') => ui.view = ui::View::Proc,
                    KeyCode::Char('6') => ui.view = ui::View::Kernel,
                    KeyCode::Char('s') => ui.sort_by_mem = !ui.sort_by_mem,
                    KeyCode::Char('+') | KeyCode::Char('=') => bump_interval(&interval, 2.0),
                    KeyCode::Char('-') => bump_interval(&interval, 0.5),
                    _ => {}
                }
            }
        }
        if last_draw.elapsed() >= Duration::from_millis(interval.load(Ordering::Relaxed)) {
            let snap = shared.lock().expect("metrics lock").clone();
            ui.push_history(&snap);
            term.draw(|f| ui.draw(f, &snap))?;
            last_draw = Instant::now();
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
#[derive(Clone, Debug)]
pub struct ProcRaw {
    pub name: String,
    pub state: char,
    pub rss_kb: u64,
    pub ticks: u64,
    pub cmd: String,
}

#[derive(Clone, Debug)]
pub struct ProcInfo {
    pub pid: u32,
    pub name: String,
    pub state: char,
    pub cpu_pct: f64,
    pub rss_kb: u64,
    pub cmd: String,
}

pub fn read() -> Vec<(u32, ProcRaw)> {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return vec![];
    };
    let mut out = Vec::new();
    for entry in dir.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Some(raw) = read_proc(pid) else { continue };
        out.push((pid, raw));
    }
    out
}

fn read_proc(pid: u32) -> Option<ProcRaw> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let name = stat[open + 1..close].to_string();
    let f: Vec<&str> = stat[close + 1..].split_whitespace().collect();
    if f.len() < 13 {
        return None;
    }
    let state = f[0].chars().next()?;
    let utime: u64 = f[11].parse().unwrap_or(0);
    let stime: u64 = f[12].parse().unwrap_or(0);
    let ticks = utime + stime;
    let rss_kb = std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        })
        .unwrap_or(0);
    let cmd = std::fs::read_to_string(format!("/proc/{pid}/cmdline"))
        .ok()
        .map(|c| {
            let c = c.replace('\0', " ").trim().to_string();
            if c.is_empty() {
                name.clone()
            } else {
                c
            }
        })
        .unwrap_or_else(|| name.clone());
    Some(ProcRaw {
        name,
        state,
        rss_kb,
        ticks,
        cmd,
    })
}

pub fn pct(prev_ticks: u64, cur_ticks: u64, dt: f64, hz: u64) -> f64 {
    if hz == 0 || dt <= 0.0 {
        return 0.0;
    }
    (100.0 * (cur_ticks.saturating_sub(prev_ticks)) as f64 / (hz as f64 * dt)).min(6400.0)
}
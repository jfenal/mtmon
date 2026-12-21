#[derive(Clone, Debug)]
pub struct ProcRaw {
    pub name: String,
    pub state: char,
    pub priority: u32,
    pub nice: i64,
    pub rss_kb: u64,
    pub ticks: u64,
    pub io_bytes: u64,
    pub cmd: String,
}

#[derive(Clone, Debug)]
pub struct ProcInfo {
    pub pid: u32,
    pub name: String,
    pub state: char,
    pub priority: u32,
    pub nice: i64,
    pub cpu_pct: f64,
    pub rss_kb: u64,
    pub io_bytes: u64,
    pub cmd: String,
}

pub fn read() -> Vec<(u32, ProcRaw)> {
    read_at("/proc")
}

/// Walk `root` for numeric pid directories. Split out from `read()` so the
/// collector can be exercised against a checked-in fixture tree in `tests/`.
pub fn read_at(root: &str) -> Vec<(u32, ProcRaw)> {
    let Ok(dir) = std::fs::read_dir(root) else {
        return vec![];
    };
    let mut out = Vec::new();
    for entry in dir.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Some(raw) = read_proc(root, pid) else {
            continue;
        };
        out.push((pid, raw));
    }
    out
}

fn read_proc(root: &str, pid: u32) -> Option<ProcRaw> {
    let stat = std::fs::read_to_string(format!("{root}/{pid}/stat")).ok()?;
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let name = stat[open + 1..close].to_string();
    // Fields after `(comm)`; f[i] is proc(5) field i+3: [0]=state,
    // [11]=utime, [12]=stime, [15]=priority, [16]=nice. Thirteen reach stime.
    let f: Vec<&str> = stat[close + 1..].split_whitespace().collect();
    if f.len() < 13 {
        return None;
    }
    let state = f[0].chars().next()?;
    let utime: u64 = f[11].parse().unwrap_or(0);
    let stime: u64 = f[12].parse().unwrap_or(0);
    let ticks = utime + stime;
    let priority: u32 = f.get(15).and_then(|v| v.parse().ok()).unwrap_or(0);
    let nice: i64 = f.get(16).and_then(|v| v.parse().ok()).unwrap_or(0);
    let rss_kb = std::fs::read_to_string(format!("{root}/{pid}/status"))
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        })
        .unwrap_or(0);
    let cmd = std::fs::read_to_string(format!("{root}/{pid}/cmdline"))
        .ok()
        .map(|c| {
            let c = c.replace('\0', " ").trim().to_string();
            if c.is_empty() { name.clone() } else { c }
        })
        .unwrap_or_else(|| name.clone());
    Some(ProcRaw {
        name,
        state,
        priority,
        nice,
        rss_kb,
        ticks,
        io_bytes: read_io(root, pid),
        cmd,
    })
}

/// Sum of the process's real disk I/O (block-layer bytes from
/// `/proc/PID/io`). Zero when unreadable — other users' processes require
/// root, the same limitation as nmon's I/O sort.
fn read_io(root: &str, pid: u32) -> u64 {
    std::fs::read_to_string(format!("{root}/{pid}/io"))
        .ok()
        .map(|s| parse_io(&s))
        .unwrap_or(0)
}

fn parse_io(s: &str) -> u64 {
    let mut total = 0u64;
    for line in s.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if matches!(key, "read_bytes" | "write_bytes")
            && let Ok(v) = value.trim().parse::<u64>()
        {
            total += v;
        }
    }
    total
}

pub fn pct(prev_ticks: u64, cur_ticks: u64, dt: f64, hz: u64) -> f64 {
    if hz == 0 || dt <= 0.0 {
        return 0.0;
    }
    (100.0 * (cur_ticks.saturating_sub(prev_ticks)) as f64 / (hz as f64 * dt)).min(6400.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_io_sums_disk_bytes() {
        let s = "rchar: 100\nread_bytes: 4096\nwrite_bytes: 8192\ncancelled_write_bytes: 0\n";
        assert_eq!(parse_io(s), 4096 + 8192);
    }

    #[test]
    fn parse_io_ignores_non_disk_fields() {
        assert_eq!(parse_io("rchar: 100\nwchar: 50\nsyscr: 1\n"), 0);
    }

    #[test]
    fn parse_io_malformed_is_ignored() {
        assert_eq!(parse_io("read_bytes: not-a-number\nwrite_bytes: 7\n"), 7);
    }
}

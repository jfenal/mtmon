#[derive(Clone, Copy, Debug, Default)]
pub struct DiskCounters {
    pub rsect: u64,
    pub wsect: u64,
    pub busy_ms: u64,
}

#[derive(Clone, Debug)]
pub struct DiskDev {
    pub name: String,
    pub read_bps: f64,
    pub write_bps: f64,
    pub busy_pct: f64,
}

pub fn read() -> Vec<(String, DiskCounters)> {
    let Ok(text) = std::fs::read_to_string("/proc/diskstats") else {
        return vec![];
    };
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 13 {
                return None;
            }
            let name = f[2];
            if !is_whole_disk(name) {
                return None;
            }
            Some((
                name.to_string(),
                DiskCounters {
                    rsect: f[5].parse().ok()?,
                    wsect: f[9].parse().ok()?,
                    busy_ms: f[12].parse().ok()?,
                },
            ))
        })
        .collect()
}

fn is_whole_disk(name: &str) -> bool {
    if name.starts_with("loop")
        || name.starts_with("ram")
        || name.starts_with("zram")
        || name.starts_with("dm-")
        || name.starts_with("sr")
    {
        return false;
    }
    if let Some(rest) = name.strip_prefix("nvme").or_else(|| name.strip_prefix("mmcblk")) {
        return !rest.contains('p');
    }
    for prefix in ["sd", "vd", "xvd", "hd"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            return !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphabetic());
        }
    }
    false
}
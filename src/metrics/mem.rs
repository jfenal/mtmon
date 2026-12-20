#[derive(Clone, Copy, Debug, Default)]
pub struct MemSample {
    pub total_kb: u64,
    pub avail_kb: u64,
    pub used_kb: u64,
    pub buffers_kb: u64,
    pub cached_kb: u64,
    pub swap_total_kb: u64,
    pub swap_free_kb: u64,
    pub swap_used_kb: u64,
}

pub fn read() -> MemSample {
    let mut s = MemSample::default();
    let Ok(text) = std::fs::read_to_string("/proc/meminfo") else {
        return s;
    };
    for line in text.lines() {
        let mut f = line.split_whitespace();
        let (Some(k), Some(v)) = (f.next(), f.next()) else {
            continue;
        };
        let Ok(v) = v.parse::<u64>() else { continue };
        match k {
            "MemTotal:" => s.total_kb = v,
            "MemAvailable:" => s.avail_kb = v,
            "Buffers:" => s.buffers_kb = v,
            "Cached:" => s.cached_kb = v,
            "SwapTotal:" => s.swap_total_kb = v,
            "SwapFree:" => s.swap_free_kb = v,
            _ => {}
        }
    }
    s.used_kb = s.total_kb.saturating_sub(s.avail_kb);
    s.swap_used_kb = s.swap_total_kb.saturating_sub(s.swap_free_kb);
    s
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Counters {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl Counters {
    fn total(&self) -> u64 {
        self.user
            + self.nice
            + self.system
            + self.idle
            + self.iowait
            + self.irq
            + self.softirq
            + self.steal
    }

    fn idle_all(&self) -> u64 {
        self.idle + self.iowait
    }
}

#[derive(Clone, Debug, Default)]
pub struct CpuSample {
    pub total: f64,
    pub per_core: Vec<f64>,
}

pub fn read() -> Vec<Counters> {
    let Ok(text) = std::fs::read_to_string("/proc/stat") else {
        return vec![];
    };
    text.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let label = f.next()?;
            if !label.starts_with("cpu") {
                return None;
            }
            let v: Vec<u64> = f.filter_map(|x| x.parse().ok()).collect();
            if v.len() < 8 {
                return None;
            }
            Some(Counters {
                user: v[0],
                nice: v[1],
                system: v[2],
                idle: v[3],
                iowait: v[4],
                irq: v[5],
                softirq: v[6],
                steal: v[7],
            })
        })
        .collect()
}

pub fn pct(prev: &Counters, cur: &Counters) -> f64 {
    let dt = cur.total().saturating_sub(prev.total());
    if dt == 0 {
        return 0.0;
    }
    let idle = cur.idle_all().saturating_sub(prev.idle_all());
    (1.0 - idle as f64 / dt as f64).clamp(0.0, 1.0) * 100.0
}
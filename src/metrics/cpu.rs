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
    /// Time running a virtual CPU for a guest (kvm). Already counted in
    /// `user`, so deliberately excluded from `total()`.
    pub guest: u64,
    /// Guest time spent on nice'd tasks; also already in `user`/`guest`.
    pub guest_nice: u64,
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
    /// Aggregate percentage split of the whole machine (see `Parts`).
    pub parts: Parts,
}

/// Percentage breakdown of one interval, mirroring nmon's `c` detail
/// columns. Every field is a share of the interval total, so they sum to
/// 100 (guest/guest_nice are informational: they are subsets of `user`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Parts {
    pub user: f64,
    pub nice: f64,
    pub system: f64,
    pub irq: f64,
    pub softirq: f64,
    pub iowait: f64,
    pub steal: f64,
    pub guest: f64,
    pub guest_nice: f64,
    pub idle: f64,
}

pub fn read() -> Vec<Counters> {
    let Ok(text) = std::fs::read_to_string("/proc/stat") else {
        return vec![];
    };
    parse(&text)
}

/// Parse the `cpu` lines of `/proc/stat`: index 0 is the aggregate, the rest
/// are per-core. Non-cpu lines and short lines are skipped, so a partial or
/// hand-trimmed file still yields what it can.
pub fn parse(text: &str) -> Vec<Counters> {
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
                // present since linux 2.6.24; absent on older kernels
                guest: v.get(8).copied().unwrap_or(0),
                guest_nice: v.get(9).copied().unwrap_or(0),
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

/// Percentage split of the interval between two counter sets. Every field
/// shares the same `total()` denominator as `pct()`. Note `idle` here is
/// pure idle: `pct()` treats iowait as idle, so `100 - idle - iowait`
/// reproduces `pct()` exactly.
pub fn parts(prev: &Counters, cur: &Counters) -> Parts {
    let dt = cur.total().saturating_sub(prev.total());
    if dt == 0 {
        return Parts::default();
    }
    let d = |a: u64, b: u64| (b.saturating_sub(a)) as f64 * 100.0 / dt as f64;
    Parts {
        user: d(prev.user, cur.user),
        nice: d(prev.nice, cur.nice),
        system: d(prev.system, cur.system),
        irq: d(prev.irq, cur.irq),
        softirq: d(prev.softirq, cur.softirq),
        iowait: d(prev.iowait, cur.iowait),
        steal: d(prev.steal, cur.steal),
        guest: d(prev.guest, cur.guest),
        guest_nice: d(prev.guest_nice, cur.guest_nice),
        idle: d(prev.idle, cur.idle),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fields in `/proc/stat` order: user nice system idle iowait irq
    /// softirq steal. guest/guest_nice default to zero.
    fn c(v: [u64; 8]) -> Counters {
        Counters {
            user: v[0],
            nice: v[1],
            system: v[2],
            idle: v[3],
            iowait: v[4],
            irq: v[5],
            softirq: v[6],
            steal: v[7],
            ..Default::default()
        }
    }

    #[test]
    fn pct_ignores_guest_time() {
        // guest is already accounted for in user, so it must not inflate the
        // interval total (that would deflate every percentage).
        // total delta 500, idle delta 400 → 20% busy
        let prev = c([100, 0, 0, 300, 0, 0, 0, 0]);
        let mut cur = c([200, 0, 0, 700, 0, 0, 0, 0]);
        assert!((pct(&prev, &cur) - 20.0).abs() < 1e-9);
        cur.guest = 5000;
        cur.guest_nice = 1000;
        assert!((pct(&prev, &cur) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn pct_no_delta_is_zero() {
        let a = c([10, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(pct(&a, &a), 0.0);
        assert_eq!(parts(&a, &a), Parts::default());
    }

    #[test]
    fn parts_split_sums_to_total() {
        let prev = c([0; 8]);
        // total = 50 user + 10 nice + 20 sys + 500 idle + 10 io + 5 irq
        //         + 3 sirq + 2 steal = 600
        let cur = c([50, 10, 20, 500, 10, 5, 3, 2]);
        let p = parts(&prev, &cur);
        let sum: f64 = p.user + p.nice + p.system + p.irq + p.softirq + p.iowait + p.steal + p.idle;
        assert!((sum - 100.0).abs() < 1e-9, "sum was {sum}");
        assert!((p.user - 50.0 / 6.0).abs() < 1e-9);
        assert!((p.steal - 2.0 / 6.0).abs() < 1e-9);
        // pct() folds iowait into idle, so the busy share excludes it
        let busy = sum - p.idle - p.iowait;
        assert!((busy - pct(&prev, &cur)).abs() < 1e-9, "busy was {busy}");
    }

    #[test]
    fn parts_steal_and_guest_are_reported_separately() {
        let prev = Counters::default();
        // total = 50 user + 50 idle = 100; guest/guest_nice are subsets of
        // user in the kernel's own accounting and must not change that
        let cur = Counters {
            user: 50,
            idle: 50,
            steal: 0,
            guest: 25,
            guest_nice: 5,
            ..Default::default()
        };
        let p = parts(&prev, &cur);
        assert!((p.user - 50.0).abs() < 1e-9);
        assert!((p.guest - 25.0).abs() < 1e-9);
        assert!((p.guest_nice - 5.0).abs() < 1e-9);
        assert!((p.user + p.nice + p.system - 50.0).abs() < 1e-9);
    }
}

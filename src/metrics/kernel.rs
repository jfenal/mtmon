#[derive(Clone, Copy, Debug, Default)]
pub struct KernelCounters {
    pub ctxt: u64,
    pub processes: u64,
    pub procs_running: u64,
    pub procs_blocked: u64,
    pub intr: u64,
    pub pgpgin: u64,
    pub pgpgout: u64,
    pub pgmajfault: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct KernelSample {
    pub ctxt_per_sec: f64,
    pub intr_per_sec: f64,
    pub forks_per_sec: f64,
    pub procs_running: u64,
    pub procs_blocked: u64,
    /// KB/s — vmstat pgpgin/pgpgout are already reported in kilobytes.
    pub pgpgin_per_sec: f64,
    pub pgpgout_per_sec: f64,
    pub pgmajfault_per_sec: f64,
}

pub fn read() -> KernelCounters {
    let text = match std::fs::read_to_string("/proc/stat") {
        Ok(t) => t,
        Err(_) => return KernelCounters::default(),
    };
    let mut c = KernelCounters::default();
    for line in text.lines() {
        let mut f = line.split_whitespace();
        let key = f.next().unwrap_or("");
        let mut num = || f.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        match key {
            "ctxt" => c.ctxt = num(),
            "processes" => c.processes = num(),
            "procs_running" => c.procs_running = num(),
            "procs_blocked" => c.procs_blocked = num(),
            "intr" => c.intr = f.skip(1).filter_map(|v| v.parse::<u64>().ok()).sum(),
            _ => {}
        }
    }
    c.pgpgin = read_vmstat("pgpgin");
    c.pgpgout = read_vmstat("pgpgout");
    c.pgmajfault = read_vmstat("pgmajfault");
    c
}

fn read_vmstat(key: &str) -> u64 {
    std::fs::read_to_string("/proc/vmstat")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                let mut f = l.split_whitespace();
                (f.next()? == key).then(|| f.next()?.parse().ok())?
            })
        })
        .unwrap_or(0)
}

pub fn rate(prev: &KernelCounters, cur: &KernelCounters, dt: f64) -> KernelSample {
    KernelSample {
        ctxt_per_sec: cur.ctxt.saturating_sub(prev.ctxt) as f64 / dt,
        intr_per_sec: cur.intr.saturating_sub(prev.intr) as f64 / dt,
        forks_per_sec: cur.processes.saturating_sub(prev.processes) as f64 / dt,
        procs_running: cur.procs_running,
        procs_blocked: cur.procs_blocked,
        pgpgin_per_sec: cur.pgpgin.saturating_sub(prev.pgpgin) as f64 / dt,
        pgpgout_per_sec: cur.pgpgout.saturating_sub(prev.pgpgout) as f64 / dt,
        pgmajfault_per_sec: cur.pgmajfault.saturating_sub(prev.pgmajfault) as f64 / dt,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_divides_vmstat_counters_by_dt() {
        let prev = KernelCounters {
            ctxt: 100,
            intr: 50,
            processes: 10,
            pgpgin: 2000,
            pgpgout: 3000,
            pgmajfault: 40,
            ..Default::default()
        };
        let cur = KernelCounters {
            ctxt: 300,
            intr: 150,
            processes: 14,
            pgpgin: 4000,
            pgpgout: 7000,
            pgmajfault: 80,
            ..Default::default()
        };
        let r = rate(&prev, &cur, 2.0);
        assert!((r.ctxt_per_sec - 100.0).abs() < 1e-9);
        assert!((r.intr_per_sec - 50.0).abs() < 1e-9);
        assert!((r.forks_per_sec - 2.0).abs() < 1e-9);
        // pgpgin/pgpgout are already in KB: 2000 KB delta over 2s = 1000 KB/s.
        assert!((r.pgpgin_per_sec - 1000.0).abs() < 1e-9);
        assert!((r.pgpgout_per_sec - 2000.0).abs() < 1e-9);
        assert!((r.pgmajfault_per_sec - 20.0).abs() < 1e-9);
    }

    #[test]
    fn rate_saturates_on_counter_reset() {
        let prev = KernelCounters {
            pgpgin: 5000,
            ..Default::default()
        };
        let cur = KernelCounters::default();
        let r = rate(&prev, &cur, 1.0);
        assert!(r.pgpgin_per_sec.abs() < 1e-9);
        assert!(r.pgpgout_per_sec.abs() < 1e-9);
    }
}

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
    pub pgpgin_per_sec: u64,
    pub pgpgout_per_sec: u64,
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
        pgpgin_per_sec: cur.pgpgin.saturating_sub(prev.pgpgin),
        pgpgout_per_sec: cur.pgpgout.saturating_sub(prev.pgpgout),
        pgmajfault_per_sec: cur.pgmajfault.saturating_sub(prev.pgmajfault) as f64,
    }
}

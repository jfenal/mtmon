/// Gauges from /proc/meminfo (nmon `m` view).
#[derive(Clone, Copy, Debug, Default)]
pub struct MemSample {
    pub total_kb: u64,
    pub free_kb: u64,
    pub avail_kb: u64,
    pub used_kb: u64,
    pub buffers_kb: u64,
    pub cached_kb: u64,
    pub dirty_kb: u64,
    pub writeback_kb: u64,
    pub mapped_kb: u64,
    pub shmem_kb: u64,
    pub slab_kb: u64,
    pub sreclaim_kb: u64,
    pub sunreclaim_kb: u64,
    pub committed_as_kb: u64,
    pub pagetables_kb: u64,
    pub swap_total_kb: u64,
    pub swap_free_kb: u64,
    pub swap_used_kb: u64,
    pub huge_total: u64,
    pub huge_free: u64,
    pub huge_rsvd: u64,
    pub huge_size_kb: u64,
}

/// Cumulative page counters from /proc/vmstat, for paging rates.
#[derive(Clone, Copy, Debug, Default)]
pub struct VmstatCounters {
    pub pgpgin: u64,
    pub pgpgout: u64,
    pub pswpin: u64,
    pub pswpout: u64,
    /// pgscan_kswapd + pgscan_direct.
    pub pgscan: u64,
    /// pgsteal_kswapd + pgsteal_direct.
    pub pgsteal: u64,
}

/// Per-second paging rates. Page counters are converted with the system
/// page size; scan/steal stay in pages per second.
#[derive(Clone, Copy, Debug, Default)]
pub struct VmstatSample {
    pub pgpgin_kb: f64,
    pub pgpgout_kb: f64,
    pub pswpin_kb: f64,
    pub pswpout_kb: f64,
    pub pgscan_ps: f64,
    pub pgsteal_ps: f64,
}

/// Current and maximum core frequency for the `M` view (nmon `-M`).
#[derive(Clone, Copy, Debug, Default)]
pub struct CoreFreq {
    pub mhz: u64,
    pub max_mhz: u64,
}

impl MemSample {
    /// Reclaimable memory: buffers + page cache + reclaimable slab. `Cached`
    /// already includes `Shmem`, and `SReclaimable` is the slab half of it,
    /// so the three sum without double counting. This is the part of memory
    /// the kernel hands back on demand — on a busy file server it dwarfs
    /// `used_kb`, which is why the memory panel bars it on its own row.
    pub fn cache_kb(&self) -> u64 {
        self.buffers_kb
            .saturating_add(self.cached_kb)
            .saturating_add(self.sreclaim_kb)
    }
}

pub fn read() -> MemSample {
    let mut s = std::fs::read_to_string("/proc/meminfo")
        .map(|t| parse_meminfo(&t))
        .unwrap_or_default();
    s.used_kb = s.total_kb.saturating_sub(s.avail_kb);
    s.swap_used_kb = s.swap_total_kb.saturating_sub(s.swap_free_kb);
    s
}

pub fn parse_meminfo(text: &str) -> MemSample {
    let mut s = MemSample::default();
    for line in text.lines() {
        let mut f = line.split_whitespace();
        let (Some(k), Some(v)) = (f.next(), f.next()) else {
            continue;
        };
        let Ok(v) = v.parse::<u64>() else { continue };
        match k {
            "MemTotal:" => s.total_kb = v,
            "MemFree:" => s.free_kb = v,
            "MemAvailable:" => s.avail_kb = v,
            "Buffers:" => s.buffers_kb = v,
            "Cached:" => s.cached_kb = v,
            "Dirty:" => s.dirty_kb = v,
            "Writeback:" => s.writeback_kb = v,
            "Mapped:" => s.mapped_kb = v,
            "Shmem:" => s.shmem_kb = v,
            "Slab:" => s.slab_kb = v,
            "SReclaimable:" => s.sreclaim_kb = v,
            "SUnreclaim:" => s.sunreclaim_kb = v,
            "Committed_AS:" => s.committed_as_kb = v,
            "PageTables:" => s.pagetables_kb = v,
            "SwapTotal:" => s.swap_total_kb = v,
            "SwapFree:" => s.swap_free_kb = v,
            "HugePages_Total:" => s.huge_total = v,
            "HugePages_Free:" => s.huge_free = v,
            "HugePages_Rsvd:" => s.huge_rsvd = v,
            "Hugepagesize:" => s.huge_size_kb = v,
            _ => {}
        }
    }
    s
}

pub fn read_vmstat() -> VmstatCounters {
    std::fs::read_to_string("/proc/vmstat")
        .map(|t| parse_vmstat(&t))
        .unwrap_or_default()
}

pub fn parse_vmstat(text: &str) -> VmstatCounters {
    let mut c = VmstatCounters::default();
    for line in text.lines() {
        let mut f = line.split_whitespace();
        let (Some(k), Some(v)) = (f.next(), f.next()) else {
            continue;
        };
        let Ok(v) = v.parse::<u64>() else { continue };
        match k {
            "pgpgin" => c.pgpgin = v,
            "pgpgout" => c.pgpgout = v,
            "pswpin" => c.pswpin = v,
            "pswpout" => c.pswpout = v,
            "pgscan_kswapd" | "pgscan_direct" => c.pgscan += v,
            "pgsteal_kswapd" | "pgsteal_direct" => c.pgsteal += v,
            _ => {}
        }
    }
    c
}

pub fn vmstat_rate(
    prev: &VmstatCounters,
    cur: &VmstatCounters,
    dt: f64,
    page_kb: u64,
) -> VmstatSample {
    let d = |p: u64, c: u64| (c.saturating_sub(p)) as f64 / dt;
    VmstatSample {
        // pgpgin/pgpgout are already reported by the kernel in kilobytes;
        // only the swap counters are genuine page counts needing conversion.
        pgpgin_kb: d(prev.pgpgin, cur.pgpgin),
        pgpgout_kb: d(prev.pgpgout, cur.pgpgout),
        pswpin_kb: d(prev.pswpin, cur.pswpin) * page_kb as f64,
        pswpout_kb: d(prev.pswpout, cur.pswpout) * page_kb as f64,
        pgscan_ps: d(prev.pgscan, cur.pgscan),
        pgsteal_ps: d(prev.pgsteal, cur.pgsteal),
    }
}

/// Base page size in kB, for converting vmstat page counters.
pub fn page_kb() -> u64 {
    // SAFETY: `sysconf(_SC_PAGESIZE)` takes no pointers and only queries
    // the configured page size; the return is checked for positivity below.
    let sz = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if sz > 0 { (sz as u64) / 1024 } else { 4 }
}

/// Per-core frequencies from sysfs cpufreq, falling back to /proc/cpuinfo.
pub fn read_freqs() -> Vec<CoreFreq> {
    let base = "/sys/devices/system/cpu";
    let mut cores: Vec<u32> = match std::fs::read_dir(base) {
        Ok(rd) => rd
            .filter_map(|e| {
                let name = e.ok()?.file_name().to_string_lossy().into_owned();
                let id = name.strip_prefix("cpu")?.parse::<u32>().ok()?;
                Some(id)
            })
            .collect(),
        Err(_) => return Vec::new(),
    };
    cores.sort_unstable();

    let mut out: Vec<CoreFreq> = Vec::with_capacity(cores.len());
    for id in cores {
        let p = format!("{base}/cpu{id}/cpufreq");
        let cur = read_khz_file(&format!("{p}/scaling_cur_freq"));
        let max = read_khz_file(&format!("{p}/cpuinfo_max_freq"))
            .or_else(|| read_khz_file(&format!("{p}/scaling_max_freq")));
        if let (Some(cur), Some(max)) = (cur, max) {
            out.push(CoreFreq {
                mhz: cur / 1000,
                max_mhz: max / 1000,
            });
        }
    }
    if out.is_empty()
        && let Ok(text) = std::fs::read_to_string("/proc/cpuinfo")
    {
        out = parse_cpuinfo_mhz(&text);
    }
    out
}

fn read_khz_file(path: &str) -> Option<u64> {
    std::fs::read_to_string(path)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
}

/// `cpu MHz` lines from /proc/cpuinfo, in MHz, in processor order.
pub fn parse_cpuinfo_mhz(text: &str) -> Vec<CoreFreq> {
    let mut out: Vec<CoreFreq> = Vec::new();
    let mut cur: Option<u64> = None;
    for line in text.lines() {
        if line.starts_with("processor") {
            if let Some(mhz) = cur.take() {
                out.push(CoreFreq { mhz, max_mhz: 0 });
            }
        } else if let Some(v) = line.strip_prefix("cpu MHz")
            && let Some(mhz) = v
                .split(':')
                .nth(1)
                .and_then(|s| s.trim().parse::<f64>().ok())
        {
            cur = Some(mhz as u64);
        }
    }
    if let Some(mhz) = cur {
        out.push(CoreFreq { mhz, max_mhz: 0 });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEMINFO: &str = "\
MemTotal:       32547036 kB
MemFree:         1024000 kB
MemAvailable:   20480000 kB
Buffers:          512000 kB
Cached:          8192000 kB
Dirty:               2032 kB
Writeback:              0 kB
Mapped:          1024000 kB
Shmem:            256000 kB
Slab:            2296556 kB
SReclaimable:    1592388 kB
SUnreclaim:       704168 kB
Committed_AS:   12345678 kB
PageTables:        32768 kB
SwapTotal:       2097148 kB
SwapFree:        2097148 kB
HugePages_Total:       0
HugePages_Free:        0
HugePages_Rsvd:        0
Hugepagesize:       2048 kB
";

    #[test]
    fn parses_meminfo_fields() {
        let s = parse_meminfo(MEMINFO);
        assert_eq!(s.total_kb, 32547036);
        assert_eq!(s.free_kb, 1024000);
        assert_eq!(s.avail_kb, 20480000);
        assert_eq!(s.buffers_kb, 512000);
        assert_eq!(s.cached_kb, 8192000);
        assert_eq!(s.dirty_kb, 2032);
        assert_eq!(s.writeback_kb, 0);
        assert_eq!(s.mapped_kb, 1024000);
        assert_eq!(s.shmem_kb, 256000);
        assert_eq!(s.slab_kb, 2296556);
        assert_eq!(s.sreclaim_kb, 1592388);
        assert_eq!(s.sunreclaim_kb, 704168);
        assert_eq!(s.committed_as_kb, 12345678);
        assert_eq!(s.pagetables_kb, 32768);
        assert_eq!(s.swap_total_kb, 2097148);
        assert_eq!(s.swap_free_kb, 2097148);
        assert_eq!(s.huge_total, 0);
        assert_eq!(s.huge_size_kb, 2048);
    }

    #[test]
    fn cache_kb_sums_buffers_cache_and_reclaimable_slab() {
        let s = parse_meminfo(MEMINFO);
        assert_eq!(s.cache_kb(), 512000 + 8192000 + 1592388);
    }

    #[test]
    fn read_derives_used_and_swap() {
        // read() layers derivations on top of the parse; emulate here.
        let mut s = parse_meminfo(MEMINFO);
        s.used_kb = s.total_kb.saturating_sub(s.avail_kb);
        s.swap_used_kb = s.swap_total_kb.saturating_sub(s.swap_free_kb);
        assert_eq!(s.used_kb, 32547036 - 20480000);
        assert_eq!(s.swap_used_kb, 0);
    }

    const VMSTAT: &str = "\
pgpgin 818917712
pgpgout 216747237
pswpin 1255758
pswpout 3838669
pgscan_kswapd 241913794
pgscan_direct 321198580
pgsteal_kswapd 205617691
pgsteal_direct 222227841
pgfault 123456789
pgmajfault 4567
nr_dirty 1234
nr_slab_reclaimable 398097
";

    #[test]
    fn parses_vmstat_fields() {
        let c = parse_vmstat(VMSTAT);
        assert_eq!(c.pgpgin, 818917712);
        assert_eq!(c.pgpgout, 216747237);
        assert_eq!(c.pswpin, 1255758);
        assert_eq!(c.pswpout, 3838669);
        assert_eq!(c.pgscan, 241913794 + 321198580);
        assert_eq!(c.pgsteal, 205617691 + 222227841);
    }

    #[test]
    fn vmstat_rate_scales_only_swap_page_counters() {
        let prev = parse_vmstat(VMSTAT);
        let mut cur = parse_vmstat(VMSTAT);
        cur.pgpgin += 1000; // 1000 KB in 2s — already KB, no page conversion
        cur.pswpout += 4; // 4 pages in 2s — genuine page counts
        let r = vmstat_rate(&prev, &cur, 2.0, 4);
        assert!((r.pgpgin_kb - 500.0).abs() < 1e-9);
        assert!((r.pgpgout_kb).abs() < 1e-9);
        assert!((r.pswpout_kb - 8.0).abs() < 1e-9);
        assert!(r.pgscan_ps.abs() < 1e-9);
    }

    const CPUINFO: &str = "\
processor	: 0
cpu MHz		: 1292.623
model name	: 12th Gen Intel(R) Core(TM) i7-1270P

processor	: 1
cpu MHz		: 1500.000
model name	: 12th Gen Intel(R) Core(TM) i7-1270P
";

    #[test]
    fn parses_cpuinfo_mhz() {
        let v = parse_cpuinfo_mhz(CPUINFO);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].mhz, 1292);
        assert_eq!(v[1].mhz, 1500);
    }

    #[test]
    fn page_size_is_sane() {
        assert!(matches!(page_kb(), 4 | 8 | 16 | 64));
    }
}

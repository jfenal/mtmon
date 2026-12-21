/// Counters from /proc/diskstats for one whole disk.
///
/// Field order (nmon `proc_diskstats`): reads, rmerge, rsect, rmsec, writes,
/// wmerge, wsect, wmsec, inflight, ms_doing_io, weighted_ms (weighted added
/// in kernel 4.18; absent on older lines).
#[derive(Clone, Copy, Debug, Default)]
pub struct DiskCounters {
    pub rsect: u64,
    pub wsect: u64,
    pub busy_ms: u64,
    pub reads: u64,
    pub writes: u64,
    pub rmsec: u64,
    pub wmsec: u64,
    pub inflight: u64,
    pub weighted_ms: u64,
}

#[derive(Clone, Debug)]
pub struct DiskDev {
    pub name: String,
    pub read_bps: f64,
    pub write_bps: f64,
    pub busy_pct: f64,
    pub iops: f64,
    pub await_ms: f64,
    pub queue: f64,
}

pub fn read() -> Vec<(String, DiskCounters)> {
    let Ok(text) = std::fs::read_to_string("/proc/diskstats") else {
        return vec![];
    };
    parse(&text)
}

/// Parse /proc/diskstats. Column positions (whitespace-split, diskstats(5)):
/// [2]=name, [3]=reads, [5]=sectors read, [6]=ms reading, [7]=writes,
/// [9]=sectors written, [10]=ms writing, [11]=in-flight, [12]=ms doing io,
/// [13]=weighted ms (kernels >= 4.18). Thirteen fields reach busy_ms.
pub fn parse(text: &str) -> Vec<(String, DiskCounters)> {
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
                    reads: f[3].parse().ok()?,
                    rsect: f[5].parse().ok()?,
                    rmsec: f[6].parse().ok()?,
                    writes: f[7].parse().ok()?,
                    wsect: f[9].parse().ok()?,
                    wmsec: f[10].parse().ok()?,
                    inflight: f[11].parse().ok()?,
                    busy_ms: f[12].parse().ok()?,
                    // Weighted ms doing io exists only on kernels >= 4.18.
                    weighted_ms: f.get(13).and_then(|v| v.parse().ok()).unwrap_or(0),
                },
            ))
        })
        .collect()
}

/// Mean service time per completed io, in ms. Prefers the weighted-io-ms
/// field (iostat's await); falls back to ms_reading + ms_writing on kernels
/// that do not report it.
pub fn await_ms(pc: &DiskCounters, cur: &DiskCounters) -> f64 {
    let xfers = (cur.reads + cur.writes).saturating_sub(pc.reads + pc.writes);
    if xfers == 0 {
        return 0.0;
    }
    let w = cur.weighted_ms.saturating_sub(pc.weighted_ms);
    let m = (cur.rmsec + cur.wmsec).saturating_sub(pc.rmsec + pc.wmsec);
    (if w > 0 { w } else { m }) as f64 / xfers as f64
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
    if let Some(rest) = name
        .strip_prefix("nvme")
        .or_else(|| name.strip_prefix("mmcblk"))
    {
        return !rest.contains('p');
    }
    for prefix in ["sd", "vd", "xvd", "hd"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            return !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphabetic());
        }
    }
    false
}

/// A user-defined disk group (nmon `-g`): a name and its member disks.
#[derive(Clone, Debug)]
pub struct DiskGroup {
    pub name: String,
    pub disks: Vec<String>,
}

/// nmon group-file format: one group per line, `name disk1 disk2 ...`,
/// `#` comments and blank lines ignored.
pub fn parse_group_file(text: &str) -> Vec<DiskGroup> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut it = line.split_whitespace();
        let Some(name) = it.next() else { continue };
        out.push(DiskGroup {
            name: name.to_string(),
            disks: it.map(|d| d.to_string()).collect(),
        });
    }
    out
}

/// `-g auto` (nmon generates one group per disk from lsblk; we already know
/// the whole-disk list from diskstats, so no external command is needed).
pub fn auto_groups(names: &[String]) -> Vec<DiskGroup> {
    names
        .iter()
        .map(|n| DiskGroup {
            name: n.clone(),
            disks: vec![n.clone()],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISKSTATS: &str = "\
  8       0 sda 990 2325 4764 6860 9 3 12 417 0 6003 7277 8900
  8       1 sda1 3264 4356 12 12
 259       0 nvme0n1 100 0 2000 50 200 0 4000 80 1 200 90 100
  8      16 loop0 5 0 8 1 2 0 16 2 0 3 4
";

    #[test]
    fn parses_full_diskstats_line() {
        let v = parse(DISKSTATS);
        let sda = v.iter().find(|(n, _)| n == "sda").unwrap().1;
        assert_eq!(sda.reads, 990);
        assert_eq!(sda.rsect, 4764);
        assert_eq!(sda.rmsec, 6860);
        assert_eq!(sda.writes, 9);
        assert_eq!(sda.wsect, 12);
        assert_eq!(sda.wmsec, 417);
        assert_eq!(sda.inflight, 0);
        assert_eq!(sda.busy_ms, 6003);
        assert_eq!(sda.weighted_ms, 7277);
        let nvme = v.iter().find(|(n, _)| n == "nvme0n1").unwrap().1;
        assert_eq!(nvme.reads, 100);
        assert_eq!(nvme.writes, 200);
        assert_eq!(nvme.inflight, 1);
        // Partitions, loops and 4-token lines are filtered out.
        assert_eq!(v.len(), 2);
        assert!(v.iter().all(|(n, _)| n != "sda1" && n != "loop0"));
    }

    #[test]
    fn parses_legacy_line_without_weighted_field() {
        // 13 tokens: no weighted ms column (kernel < 4.18).
        let v = parse("  8 0 sda 1 2 3 4 5 6 7 8 0 9\n");
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].1.weighted_ms, 0);
        assert_eq!(v[0].1.busy_ms, 9);
    }

    #[test]
    fn await_prefers_weighted_and_falls_back() {
        let pc = DiskCounters {
            reads: 100,
            writes: 50,
            weighted_ms: 1000,
            rmsec: 300,
            wmsec: 200,
            ..Default::default()
        };
        let mut cur = pc;
        cur.reads += 10;
        cur.writes += 5;
        cur.weighted_ms += 1500; // 1500ms over 15 xfers = 100ms
        cur.rmsec += 100;
        cur.wmsec += 50;
        assert!((await_ms(&pc, &cur) - 100.0).abs() < 1e-9);

        // No weighted field: fall back to ms_reading + ms_writing.
        cur.weighted_ms = pc.weighted_ms;
        assert!((await_ms(&pc, &cur) - 10.0).abs() < 1e-9); // 150/15

        // No traffic: 0.
        assert_eq!(await_ms(&pc, &pc), 0.0);
    }

    const GROUPS: &str = "\
# comment line
fast nvme0n1 sda
backup sdb

";

    #[test]
    fn parses_group_file() {
        let g = parse_group_file(GROUPS);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].name, "fast");
        assert_eq!(g[0].disks, vec!["nvme0n1", "sda"]);
        assert_eq!(g[1].name, "backup");
        assert_eq!(g[1].disks, vec!["sdb"]);
    }

    #[test]
    fn auto_groups_are_one_per_disk() {
        let names: Vec<String> = ["nvme0n1", "sda"].iter().map(|s| s.to_string()).collect();
        let g = auto_groups(&names);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].name, "nvme0n1");
        assert_eq!(g[0].disks, vec!["nvme0n1"]);
    }
}

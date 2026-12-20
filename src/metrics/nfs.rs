//! NFS client/server operation counters from /proc/net/rpc/nfs and
//! /proc/net/rpc/nfsd — the data behind nmon's `N` view. Operation names
//! follow nmon's nfs_v2_names/nfs_v3_names arrays.

/// NFS v2 operation names (nmon's nfs_v2_names).
pub const V2_NAMES: [&str; 18] = [
    "null",
    "getattr",
    "setattr",
    "root",
    "lookup",
    "readlink",
    "read",
    "wrcache",
    "write",
    "create",
    "remove",
    "rename",
    "link",
    "symlink",
    "mkdir",
    "rmdir",
    "readdir",
    "fsstat",
];

/// NFS v3 operation names (nmon's nfs_v3_names).
pub const V3_NAMES: [&str; 22] = [
    "null",
    "getattr",
    "setattr",
    "lookup",
    "access",
    "readlink",
    "read",
    "write",
    "create",
    "mkdir",
    "symlink",
    "mknod",
    "remove",
    "rmdir",
    "rename",
    "link",
    "readdir",
    "readdirplus",
    "fsstat",
    "fsinfo",
    "pathconf",
    "commit",
];

/// Cumulative per-operation counters from one sample of the rpc files.
/// Empty vectors mean the corresponding section was not present.
#[derive(Clone, Debug, Default)]
pub struct NfsRaw {
    pub v2c: Vec<u64>,
    pub v2s: Vec<u64>,
    pub v3c: Vec<u64>,
    pub v3s: Vec<u64>,
    /// v4 client ops from the nfs `proc4` line (count varies by kernel).
    pub v4c: Vec<u64>,
    /// v4 server ops from the nfsd `proc4ops` line.
    pub v4s: Vec<u64>,
}

impl NfsRaw {
    pub fn v2_active(&self) -> bool {
        !self.v2c.is_empty() || !self.v2s.is_empty()
    }

    pub fn v3_active(&self) -> bool {
        !self.v3c.is_empty() || !self.v3s.is_empty()
    }
}

/// Per-operation rates (ops/sec) between two samples, for display.
#[derive(Clone, Debug, Default)]
pub struct NfsSample {
    pub v2c: Vec<f64>,
    pub v2s: Vec<f64>,
    pub v3c: Vec<f64>,
    pub v3s: Vec<f64>,
    pub v2_active: bool,
    pub v3_active: bool,
    pub v4c_active: bool,
    pub v4s_active: bool,
    pub v4c_rate: f64,
    pub v4s_rate: f64,
    pub v4c_ops: usize,
    pub v4s_ops: usize,
}

pub fn read() -> NfsRaw {
    let client = std::fs::read_to_string("/proc/net/rpc/nfs").unwrap_or_default();
    let server = std::fs::read_to_string("/proc/net/rpc/nfsd").unwrap_or_default();
    let mut raw = parse(&client, false);
    let srv = parse(&server, true);
    raw.v2s = srv.v2s;
    raw.v3s = srv.v3s;
    raw.v4s = srv.v4s;
    raw
}

/// Parses one rpc stats file. Lines look like `proc2 18 n n ... n`,
/// `proc3 22 n n ...`, `proc4 35 n n ...` (client) or `proc4ops 40 n ...`
/// (server); the second token is the expected value count. Other lines
/// (net, rpc, rc, fh, io, th, ra) are ignored.
pub fn parse(text: &str, server: bool) -> NfsRaw {
    let mut raw = NfsRaw::default();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let Some(tag) = it.next() else { continue };
        let Some(count) = it.next().and_then(|v| v.parse::<usize>().ok()) else {
            continue;
        };
        let mut vals: Vec<u64> = it.filter_map(|v| v.parse().ok()).collect();
        vals.truncate(count);
        match (tag, server) {
            ("proc2", false) => raw.v2c = vals,
            ("proc3", false) => raw.v3c = vals,
            ("proc4", false) => raw.v4c = vals,
            ("proc2", true) => raw.v2s = vals,
            ("proc3", true) => raw.v3s = vals,
            ("proc4ops", true) => raw.v4s = vals,
            _ => {}
        }
    }
    raw
}

fn delta_rates(prev: &[u64], cur: &[u64], dt: f64) -> Vec<f64> {
    cur.iter()
        .enumerate()
        .map(|(i, cv)| {
            prev.get(i)
                .map(|pv| cv.saturating_sub(*pv) as f64 / dt)
                .unwrap_or(0.0)
        })
        .collect()
}

pub fn rate(prev: &NfsRaw, cur: &NfsRaw, dt: f64) -> NfsSample {
    NfsSample {
        v2c: delta_rates(&prev.v2c, &cur.v2c, dt),
        v2s: delta_rates(&prev.v2s, &cur.v2s, dt),
        v3c: delta_rates(&prev.v3c, &cur.v3c, dt),
        v3s: delta_rates(&prev.v3s, &cur.v3s, dt),
        v2_active: cur.v2_active(),
        v3_active: cur.v3_active(),
        v4c_active: !cur.v4c.is_empty(),
        v4s_active: !cur.v4s.is_empty(),
        v4c_rate: delta_rates(&prev.v4c, &cur.v4c, dt).iter().sum(),
        v4s_rate: delta_rates(&prev.v4s, &cur.v4s, dt).iter().sum(),
        v4c_ops: cur.v4c.len(),
        v4s_ops: cur.v4s.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIENT: &str = concat!(
        "net 0 0 0 0\n",
        "rpc 70137 0 0\n",
        "proc2 18 100 0 50 0 0 0 200 0 300 0 0 0 0 0 0 0 0 7\n",
        "proc3 22 0 27364 0 32 828 22 40668 0 1 0 0 0 0 0 0 0 0 1212 6 2 1 0\n",
        "proc4 35 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34 35\n",
    );

    const SERVER: &str = concat!(
        "rc 0 0 0\n",
        "fh 0 0 0 0 0\n",
        "io 0 0\n",
        "th 4 0 0.000 0.000 0.000 0.000 0.000 0.000 0.000 0.000 0.000\n",
        "ra 32 0 0 0 0 0 0 0 0 0 0 0\n",
        "net 0 0 0 0\n",
        "rpc 0 0 0 0 0\n",
        "proc2 18 10 0 5 0 0 0 20 0 30 0 0 0 0 0 0 0 0 1\n",
        "proc3 22 0 100 0 1 2 3 4 0 0 0 0 0 0 0 0 0 0 500 6 2 1 0\n",
        "proc4 2 0 0\n",
        "proc4ops 40 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50\n",
    );

    #[test]
    fn parses_client_sections() {
        let raw = parse(CLIENT, false);
        assert_eq!(raw.v2c.len(), 18);
        assert_eq!(raw.v2c[0], 100);
        assert_eq!(raw.v2c[6], 200);
        assert_eq!(raw.v2c[17], 7);
        assert_eq!(raw.v3c.len(), 22);
        assert_eq!(raw.v3c[1], 27364);
        assert_eq!(raw.v4c.len(), 35);
        assert_eq!(raw.v4c[34], 35);
        assert!(raw.v2_active() && raw.v3_active());
        // server-side sections untouched by a client parse
        assert!(raw.v2s.is_empty() && raw.v3s.is_empty() && raw.v4s.is_empty());
    }

    #[test]
    fn parses_server_sections() {
        let raw = parse(SERVER, true);
        assert_eq!(raw.v2s.len(), 18);
        assert_eq!(raw.v2s[0], 10);
        assert_eq!(raw.v3s.len(), 22);
        assert_eq!(raw.v3s[17], 500);
        // proc4ops feeds v4s; the nfsd "proc4" line is ignored
        assert_eq!(raw.v4s.len(), 40);
        assert_eq!(raw.v4s[0], 11);
        assert!(raw.v2_active() && raw.v3_active());
    }

    #[test]
    fn missing_file_yields_inactive() {
        let raw = parse("", false);
        assert!(!raw.v2_active() && !raw.v3_active());
        assert!(raw.v2c.is_empty() && raw.v3c.is_empty() && raw.v4c.is_empty());
    }

    #[test]
    fn rates_are_per_second_deltas() {
        let mut cur = parse(CLIENT, false);
        cur.v2c[6] += 500; // reads
        cur.v2c[0] += 100;
        cur.v3c[17] += 60; // readdirplus
        let prev = parse(CLIENT, false);
        let s = rate(&prev, &cur, 2.0);
        assert_eq!(s.v2c[6], 250.0);
        assert_eq!(s.v2c[0], 50.0);
        assert_eq!(s.v3c[17], 30.0);
        assert!(s.v2_active && s.v3_active && s.v4c_active);
        assert!(!s.v4s_active);
    }

    #[test]
    fn first_sample_rates_are_zero() {
        let cur = parse(CLIENT, false);
        let prev = NfsRaw::default();
        let s = rate(&prev, &cur, 1.0);
        assert_eq!(s.v2c.iter().sum::<f64>(), 0.0);
        assert_eq!(s.v4c_rate, 0.0);
        assert_eq!(s.v4c_ops, 35);
    }
}
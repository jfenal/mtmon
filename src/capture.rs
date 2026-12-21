use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::metrics::Snapshot;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub struct Capture {
    file: BufWriter<File>,
    path: String,
    host: String,
    boot_epoch: u64,
    count: u64,
    written: u64,
    err: bool,
}

impl Capture {
    pub fn new(
        path: Option<&str>,
        dir: Option<&str>,
        interval_secs: u64,
        count: u64,
    ) -> io::Result<Capture> {
        let host = hostname();
        let (epoch, hhmm) = nmon_stamp();
        let boot_epoch = epoch.saturating_sub(read_uptime() as u64);
        let path = match path {
            Some(p) => p.to_string(),
            None => {
                let dir = dir
                    .map(|d| d.trim_end_matches('/').to_string())
                    .unwrap_or_default();
                let name = format!("{hhmm}.nmon");
                if dir.is_empty() {
                    name
                } else {
                    fs::create_dir_all(&dir)?;
                    format!("{dir}/{name}")
                }
            }
        };
        let mut file = BufWriter::new(File::create(&path)?);
        writeln!(file, "AAA,progname,mtmon")?;
        writeln!(file, "AAA,host,{host}")?;
        writeln!(file, "AAA,runname,{host}")?;
        writeln!(file, "AAA,interval,{}", interval_secs as f64)?;
        writeln!(file, "AAA,snapshots,{count}")?;
        writeln!(
            file,
            "schema,date,time,host,uptime_s,load_1,load_5,load_15,cpu_pct,mem_total_kb,mem_used_kb,mem_avail_kb,swap_used_kb,rx_bytes_s,tx_bytes_s,disk_read_bytes_s,disk_write_bytes_s"
        )?;
        Ok(Capture {
            file,
            path,
            host,
            boot_epoch,
            count,
            written: 0,
            err: false,
        })
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    pub fn total(&self) -> u64 {
        self.count
    }

    pub fn failed(&self) -> bool {
        self.err
    }

    pub fn done(&self) -> bool {
        self.written >= self.count
    }

    pub fn write_snapshot(&mut self, s: &Snapshot) {
        let secs = self.boot_epoch + s.uptime_secs as u64;
        let row = format!(
            "{},{},{},{:.1},{:.2},{:.2},{:.2},{:.1},{},{},{},{},{:.0},{:.0},{:.0},{:.0}\n",
            fmt_date(secs),
            fmt_time(secs),
            self.host,
            s.uptime_secs,
            s.load[0],
            s.load[1],
            s.load[2],
            s.cpu.total * 100.0,
            s.mem.total_kb,
            s.mem.used_kb,
            s.mem.avail_kb,
            s.mem.swap_used_kb,
            s.net.iter().map(|d| d.rx_bps).sum::<f64>(),
            s.net.iter().map(|d| d.tx_bps).sum::<f64>(),
            s.disk.iter().map(|d| d.read_bps).sum::<f64>(),
            s.disk.iter().map(|d| d.write_bps).sum::<f64>(),
        );
        if let Err(e) = self
            .file
            .write_all(row.as_bytes())
            .and_then(|_| self.file.flush())
            && !self.err
        {
            self.err = true;
            eprintln!("mtmon: capture write failed: {e}");
        }
        self.written += 1;
    }
}

/// Seconds since boot; 0.0 when /proc/uptime is unreadable. Only used as
/// capture-file metadata, so the best-effort fallback is acceptable.
fn read_uptime() -> f64 {
    std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse().ok()))
        .unwrap_or(0.0)
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unknown".to_string())
}

fn nmon_stamp() -> (u64, String) {
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let host = hostname();
    let (y, mo, d) = civil_from_days((epoch / 86_400) as i64);
    (
        epoch,
        format!(
            "{host}_{y:04}{mo:02}{d:02}_{:02}{:02}",
            (epoch % 86_400) / 3600,
            (epoch % 3600) / 60
        ),
    )
}

// days since 1970-01-01 -> civil date; Hinnant's civil_from_days
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn fmt_date(secs: u64) -> String {
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    let mon = MONTHS[(m - 1) as usize];
    format!("{y:04}-{mon}-{d:02}")
}

fn fmt_time(secs: u64) -> String {
    let s = secs % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

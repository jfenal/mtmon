use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub mod cpu;
pub mod disk;
pub mod filesystem;
pub mod kernel;
pub mod mem;
pub mod net;
pub mod nfs;
pub mod proc;
pub mod sock;

use cpu::Counters;
use disk::DiskCounters;
use kernel::KernelCounters;
use net::NetCounters;
use nfs::NfsRaw;
use sock::{SockStat, TcpUdpRaw};

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub cpu: cpu::CpuSample,
    pub mem: mem::MemSample,
    pub vmstat: mem::VmstatSample,
    pub freqs: Vec<mem::CoreFreq>,
    pub net: Vec<net::NetDev>,
    pub disk: Vec<disk::DiskDev>,
    pub fs: Vec<filesystem::FsInfo>,
    pub procs: Vec<proc::ProcInfo>,
    pub uptime_secs: f64,
    pub load: [f64; 3],
    pub kernel: kernel::KernelSample,
    pub nfs: nfs::NfsSample,
    pub tcpudp: sock::TcpUdpSample,
    pub sockstat: SockStat,
}

#[derive(Default)]
struct Prev {
    cpus: Vec<Counters>,
    vmstat: mem::VmstatCounters,
    net: Vec<(String, NetCounters)>,
    disk: Vec<(String, DiskCounters)>,
    procs: HashMap<u32, u64>,
    kernel: KernelCounters,
    nfs: NfsRaw,
    tcpudp: TcpUdpRaw,
    at: Option<Instant>,
}

#[derive(Default)]
struct Raw {
    cpus: Vec<Counters>,
    mem: mem::MemSample,
    vmstat: mem::VmstatCounters,
    freqs: Vec<mem::CoreFreq>,
    net: Vec<(String, NetCounters)>,
    disk: Vec<(String, DiskCounters)>,
    fs: Vec<filesystem::FsInfo>,
    procs: Vec<(u32, proc::ProcRaw)>,
    uptime: f64,
    load: [f64; 3],
    kernel: KernelCounters,
    nfs: NfsRaw,
    tcpudp: TcpUdpRaw,
    sockstat: SockStat,
}

pub fn sampler_loop(interval: Arc<AtomicU64>, out: Arc<Mutex<Option<Snapshot>>>) {
    let hz = clk_tck();
    let mut prev = Prev::default();
    loop {
        let raw = collect();
        let snap = build(Some(&prev), &raw, hz);
        *out.lock().expect("metrics output lock") = Some(snap);
        prev = Prev {
            cpus: raw.cpus,
            vmstat: raw.vmstat,
            net: raw.net,
            disk: raw.disk,
            procs: raw.procs.iter().map(|(pid, p)| (*pid, p.ticks)).collect(),
            kernel: raw.kernel,
            nfs: raw.nfs,
            tcpudp: raw.tcpudp,
            at: Some(Instant::now()),
        };
        std::thread::sleep(Duration::from_millis(interval.load(Ordering::Relaxed)));
    }
}

/// User-clock tick rate. `getconf CLK_TCK` is the portable query; the 100
/// default is the POSIX minimum (and what nmon assumes), used when getconf
/// is absent or its output is unexpected.
fn clk_tck() -> u64 {
    std::process::Command::new("getconf")
        .arg("CLK_TCK")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(100)
}

fn collect() -> Raw {
    let (tcpudp, sockstat) = sock::read();
    Raw {
        cpus: cpu::read(),
        mem: mem::read(),
        vmstat: mem::read_vmstat(),
        freqs: mem::read_freqs(),
        net: net::read(),
        disk: disk::read(),
        fs: filesystem::read(),
        procs: proc::read(),
        uptime: read_uptime(),
        load: read_loadavg(),
        kernel: kernel::read(),
        nfs: nfs::read(),
        tcpudp,
        sockstat,
    }
}

fn build(prev: Option<&Prev>, raw: &Raw, hz: u64) -> Snapshot {
    let dt = prev
        .and_then(|p| p.at)
        .map(|t| t.elapsed().as_secs_f64())
        .filter(|d| *d > 0.0)
        .unwrap_or(1.0);

    let (total, per_core, parts) = match prev {
        Some(p) if p.cpus.len() == raw.cpus.len() && !raw.cpus.is_empty() => {
            let total = cpu::pct(&p.cpus[0], &raw.cpus[0]);
            let parts = cpu::parts(&p.cpus[0], &raw.cpus[0]);
            let cores: Vec<f64> = raw
                .cpus
                .iter()
                .skip(1)
                .enumerate()
                .map(|(i, c)| p.cpus.get(i + 1).map(|pc| cpu::pct(pc, c)).unwrap_or(0.0))
                .collect();
            (total, cores, parts)
        }
        _ => (
            0.0,
            vec![0.0; raw.cpus.len().saturating_sub(1)],
            cpu::Parts::default(),
        ),
    };

    let net: Vec<net::NetDev> = raw
        .net
        .iter()
        .map(|(name, cur)| {
            let prev_c = prev
                .and_then(|p| p.net.iter().find(|(n, _)| n == name))
                .map(|(_, c)| c);
            match prev_c {
                Some(pc) => net::NetDev {
                    name: name.clone(),
                    rx_bps: cur.rx.saturating_sub(pc.rx) as f64 / dt,
                    tx_bps: cur.tx.saturating_sub(pc.tx) as f64 / dt,
                    errs: cur.into(),
                },
                None => net::NetDev {
                    name: name.clone(),
                    rx_bps: 0.0,
                    tx_bps: 0.0,
                    errs: cur.into(),
                },
            }
        })
        .collect();

    let disk: Vec<disk::DiskDev> = raw
        .disk
        .iter()
        .map(|(name, cur)| {
            let prev_c = prev
                .and_then(|p| p.disk.iter().find(|(n, _)| n == name))
                .map(|(_, c)| c);
            match prev_c {
                Some(pc) => disk::DiskDev {
                    name: name.clone(),
                    read_bps: cur.rsect.saturating_sub(pc.rsect) as f64 * 512.0 / dt,
                    write_bps: cur.wsect.saturating_sub(pc.wsect) as f64 * 512.0 / dt,
                    busy_pct: ((cur.busy_ms.saturating_sub(pc.busy_ms)) as f64 / (dt * 1000.0)
                        * 100.0)
                        .clamp(0.0, 100.0),
                    iops: (cur.reads + cur.writes).saturating_sub(pc.reads + pc.writes) as f64 / dt,
                    await_ms: disk::await_ms(pc, cur),
                    queue: cur.inflight as f64,
                },
                None => disk::DiskDev {
                    name: name.clone(),
                    read_bps: 0.0,
                    write_bps: 0.0,
                    busy_pct: 0.0,
                    iops: 0.0,
                    await_ms: 0.0,
                    queue: 0.0,
                },
            }
        })
        .collect();

    let mut procs: Vec<proc::ProcInfo> = raw
        .procs
        .iter()
        .map(|(pid, pr)| proc::ProcInfo {
            pid: *pid,
            name: pr.name.clone(),
            state: pr.state,
            priority: pr.priority,
            nice: pr.nice,
            cpu_pct: prev
                .and_then(|p| p.procs.get(pid))
                .map(|t| proc::pct(*t, pr.ticks, dt, hz))
                .unwrap_or(0.0),
            rss_kb: pr.rss_kb,
            io_bytes: pr.io_bytes,
            cmd: pr.cmd.clone(),
        })
        .collect();
    procs.sort_by(|a, b| b.cpu_pct.total_cmp(&a.cpu_pct));
    procs.truncate(512);

    let kernel = match prev {
        Some(p) => kernel::rate(&p.kernel, &raw.kernel, dt),
        None => kernel::KernelSample::default(),
    };

    // prev.at is None on the very first sample: skip rate derivation so
    // cumulative counters are not reported as one-second rates.
    let vmstat = match prev {
        Some(p) if p.at.is_some() => mem::vmstat_rate(&p.vmstat, &raw.vmstat, dt, mem::page_kb()),
        _ => mem::VmstatSample::default(),
    };
    let tcpudp = match prev {
        Some(p) if p.at.is_some() => sock::rate(&p.tcpudp, &raw.tcpudp, dt),
        _ => sock::TcpUdpSample {
            raw: raw.tcpudp,
            ..Default::default()
        },
    };
    let nfs = match prev {
        Some(p) => nfs::rate(&p.nfs, &raw.nfs, dt),
        None => nfs::NfsSample::default(),
    };

    Snapshot {
        cpu: cpu::CpuSample {
            total,
            per_core,
            parts,
        },
        mem: raw.mem,
        vmstat,
        freqs: raw.freqs.clone(),
        net,
        disk,
        fs: raw.fs.clone(),
        procs,
        uptime_secs: raw.uptime,
        load: raw.load,
        kernel,
        nfs,
        tcpudp,
        sockstat: raw.sockstat,
    }
}

fn read_uptime() -> f64 {
    std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse().ok())
        .unwrap_or(0.0)
}

fn read_loadavg() -> [f64; 3] {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| {
            let mut f = s.split_whitespace();
            Some([
                f.next()?.parse().ok()?,
                f.next()?.parse().ok()?,
                f.next()?.parse().ok()?,
            ])
        })
        .unwrap_or([0.0; 3])
}

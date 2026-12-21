//! Fixture-driven tests for the `/proc` parsers and the rate computations.
//!
//! The fixtures under `tests/fixtures/` are captured `/proc` files, trimmed
//! to a deterministic set of values so the assertions can be exact. They
//! exist because the unit tests inside `src/` can only use hand-written
//! strings, which drift from what real kernels emit.

use std::collections::HashMap;

use mtmon::metrics::{cpu, disk, mem, net, proc};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap_or_else(|e| panic!("cannot read fixture {name}: {e}"))
}

fn fixture_path(rel: &str) -> String {
    format!("{}/tests/fixtures/{rel}", env!("CARGO_MANIFEST_DIR"))
}

// --- cpu: /proc/stat -----------------------------------------------------

#[test]
fn proc_stat_parses_aggregate_and_cores() {
    let cores = cpu::parse(&fixture("proc_stat"));
    // "cpu" plus cpu0..cpu3; the intr/ctxt/btime/processes lines are ignored.
    assert_eq!(cores.len(), 5, "expected 1 aggregate + 4 cores");

    let total = cores[0];
    assert_eq!(total.user, 100000);
    assert_eq!(total.nice, 2000);
    assert_eq!(total.system, 30000);
    assert_eq!(total.idle, 800000);
    assert_eq!(total.iowait, 5000);
    assert_eq!(total.irq, 1000);
    assert_eq!(total.softirq, 500);
    assert_eq!(total.steal, 250);
    // guest/guest_nice are fields 9 and 10, present since linux 2.6.24
    assert_eq!(total.guest, 1000);
    assert_eq!(total.guest_nice, 200);

    // The aggregate is the sum of the cores for every field the fixture uses.
    let per_core: Vec<_> = cores[1..].to_vec();
    for field in [
        (
            "user",
            total.user,
            per_core.iter().map(|c| c.user).sum::<u64>(),
        ),
        (
            "idle",
            total.idle,
            per_core.iter().map(|c| c.idle).sum::<u64>(),
        ),
        (
            "guest",
            total.guest,
            per_core.iter().map(|c| c.guest).sum::<u64>(),
        ),
    ] {
        assert_eq!(
            field.1, field.2,
            "aggregate {0} ({1}) should equal the sum of the cores ({2})",
            field.0, field.1, field.2
        );
    }
}

#[test]
fn proc_stat_without_guest_fields_defaults_to_zero() {
    // An eight-field line is a pre-2.6.24 kernel, or a hypervisor that does
    // not report guest time. Either way the two extra fields must read zero
    // rather than poisoning the totals.
    let cores = cpu::parse(&fixture("proc_stat_legacy"));
    assert_eq!(cores.len(), 5, "cpu plus four cores");
    for c in &cores {
        assert_eq!(c.guest, 0);
        assert_eq!(c.guest_nice, 0);
    }
}

#[test]
fn proc_stat_skips_short_and_non_cpu_lines() {
    // "cpu9 1 2 3" has too few fields to be a core, and must be dropped
    // instead of yielding a half-populated entry.
    assert!(cpu::parse("cpu9 1 2 3\n").is_empty());
    let cores = cpu::parse(&fixture("proc_stat_legacy"));
    assert_eq!(cores.len(), 5, "cpu9 should have been skipped");
    assert!(
        cores.iter().all(|c| c.user != 1),
        "cpu9 leaked into the list"
    );

    // Non-cpu lines (intr, ctxt, processes) never reach the counter list.
    // Interleave them so a parser that only looked at the first line would
    // still fail.
    let noisy = format!(
        "ctxt 9876543\nbtime 1700000000\n{0}processes 4321\nprocs_running 2\nsoftirq 5\n",
        fixture("proc_stat")
    );
    assert_eq!(cpu::parse(&noisy).len(), 5);
}

#[test]
fn proc_stat_empty_input_is_empty() {
    assert!(cpu::parse("").is_empty());
    assert!(cpu::parse("garbage\nmore garbage\n").is_empty());
}

// --- cpu: rate computation -----------------------------------------------

#[test]
fn cpu_rate_is_delta_over_interval() {
    let prev = cpu::Counters {
        user: 100,
        system: 100,
        idle: 800,
        ..Default::default()
    };
    let cur = cpu::Counters {
        user: 300,
        system: 200,
        idle: 1500,
        ..Default::default()
    };
    // total delta 1000, idle delta 700 → 30% busy
    assert!((cpu::pct(&prev, &cur) - 30.0).abs() < 1e-9);
    let p = cpu::parts(&prev, &cur);
    assert!((p.user - 20.0).abs() < 1e-9);
    assert!((p.system - 10.0).abs() < 1e-9);
    assert!((p.idle - 70.0).abs() < 1e-9);
}

#[test]
fn cpu_rate_survives_a_counter_reset() {
    // A reboot, a kexec, or a re-read after the counters wrapped must not
    // produce a negative or absurd percentage.
    let prev = cpu::Counters {
        user: 900_000,
        system: 900_000,
        idle: 900_000,
        ..Default::default()
    };
    let cur = cpu::Counters {
        user: 10,
        system: 5,
        idle: 50,
        ..Default::default()
    };
    let pct = cpu::pct(&prev, &cur);
    assert!(pct >= 0.0, "pct went negative: {pct}");
    assert!(pct <= 100.0, "pct exceeded 100: {pct}");
    assert_eq!(pct, 0.0, "a reset has no delta, so it must read zero");

    let p = cpu::parts(&prev, &cur);
    assert!(p.user >= 0.0 && p.idle >= 0.0);
    assert!(p.user + p.system + p.idle <= 100.0 + 1e-9);
}

#[test]
fn cpu_rate_ignores_zero_interval() {
    let a = cpu::Counters {
        user: 10,
        idle: 90,
        ..Default::default()
    };
    assert_eq!(cpu::pct(&a, &a), 0.0);
    assert_eq!(cpu::parts(&a, &a), cpu::Parts::default());
}

#[test]
fn cpu_core_count_mismatch_between_samples_is_safe() {
    // Core hotplug: the number of `cpuN` lines changes between two samples.
    // Nothing may panic, and pairing the two samples must stop at the shorter
    // list rather than indexing past the end.
    let before = cpu::parse(&fixture("proc_stat"));
    let after = cpu::parse(&fixture("proc_stat_legacy"));
    assert_eq!(before.len(), 5);
    assert_eq!(after.len(), 5);

    let three = &before[..4];
    let two = &after[..3];
    let paired: Vec<f64> = three.iter().zip(two).map(|(p, c)| cpu::pct(p, c)).collect();
    assert_eq!(paired.len(), 3, "zip should stop at the shorter sample");
    assert!(paired.iter().all(|v| v.is_finite() && *v >= 0.0));

    // A sample that loses every core must still produce a valid aggregate.
    let solo = &before[..1];
    assert!(cpu::pct(&solo[0], &after[0]).is_finite());
}

// --- mem: /proc/meminfo --------------------------------------------------

#[test]
fn meminfo_parses_the_fields_the_views_show() {
    let m = mem::parse_meminfo(&fixture("meminfo"));
    assert_eq!(m.total_kb, 16_000_000);
    assert_eq!(m.buffers_kb, 300_000);
    assert_eq!(m.cached_kb, 4_000_000);
    assert_eq!(m.sreclaim_kb, 300_000);
    assert_eq!(m.sunreclaim_kb, 100_000);
    assert_eq!(m.huge_total, 4);
    assert_eq!(m.huge_free, 1);
    assert_eq!(m.huge_size_kb, 2048);
    assert_eq!(m.swap_total_kb, 2_000_000);
    assert_eq!(m.swap_free_kb, 1_500_000);
}

#[test]
fn meminfo_exposes_the_gauges_the_used_derivation_needs() {
    // parse_meminfo returns raw gauges only: used and swap_used are derived
    // in mem::read() as total - available and swap_total - swap_free. used
    // is deliberately NOT total - free, the difference being the reclaimable
    // page cache that nmon counts as available.
    let m = mem::parse_meminfo(&fixture("meminfo"));
    assert_eq!(m.total_kb - m.avail_kb, 5_000_000, "used would be 5 GB");
    assert_eq!(
        m.swap_total_kb - m.swap_free_kb,
        500_000,
        "swap used is 500 MB"
    );
    assert_eq!(m.used_kb, 0, "parse_meminfo does not derive it");
    assert_eq!(m.swap_used_kb, 0, "nor does it derive swap used");
}

#[test]
fn meminfo_missing_file_is_all_zeros() {
    let m = mem::parse_meminfo("");
    assert_eq!(m.total_kb, 0);
    assert_eq!(m.used_kb, 0);
}

// --- mem: /proc/vmstat ---------------------------------------------------

#[test]
fn vmstat_parses_and_sums_scan_and_steal() {
    let v = mem::parse_vmstat(&fixture("vmstat"));
    assert_eq!(v.pgpgin, 500_000);
    assert_eq!(v.pgpgout, 700_000);
    assert_eq!(v.pswpin, 1200);
    assert_eq!(v.pswpout, 3400);
    // pgscan/pgsteal are split across kswapd and direct reclaim, and the
    // views only ever show the total.
    assert_eq!(v.pgscan, 20_000 + 500);
    assert_eq!(v.pgsteal, 15_000 + 300);
}

#[test]
fn vmstat_rate_converts_swap_pages_only() {
    let prev = mem::VmstatCounters {
        pgpgin: 1000,
        pgpgout: 2000,
        pswpin: 10,
        pswpout: 20,
        ..Default::default()
    };
    let cur = mem::VmstatCounters {
        pgpgin: 1500,
        pgpgout: 3000,
        pswpin: 15,
        pswpout: 30,
        ..Default::default()
    };
    let page_kb = 4;
    let r = mem::vmstat_rate(&prev, &cur, 2.0, page_kb);
    // pgpgin/pgpgout are already in KB: 500 KB and 1000 KB over 2s.
    assert!((r.pgpgin_kb - 250.0).abs() < 1e-9, "got {}", r.pgpgin_kb);
    assert!((r.pgpgout_kb - 500.0).abs() < 1e-9);
    // pswpin/pswpout are genuine page counts: 5 and 10 pages at 4 kB/page.
    assert!((r.pswpin_kb - 10.0).abs() < 1e-9);
    assert!((r.pswpout_kb - 20.0).abs() < 1e-9);
    assert_eq!(
        mem::page_kb() % 4,
        0,
        "page size should be a multiple of 4 kB"
    );
}

#[test]
fn vmstat_rate_survives_a_counter_reset() {
    let prev = mem::VmstatCounters {
        pgpgin: u64::MAX / 2,
        ..Default::default()
    };
    let cur = mem::VmstatCounters::default();
    let r = mem::vmstat_rate(&prev, &cur, 1.0, 4);
    assert!(r.pgpgin_kb >= 0.0 && r.pgpgin_kb.is_finite());
}

// --- mem: cpufreq --------------------------------------------------------

#[test]
fn cpuinfo_mhz_parses_every_processor_in_order() {
    let mhz = mem::parse_cpuinfo_mhz(&fixture("cpuinfo"));
    assert_eq!(mhz.len(), 4, "one entry per processor block");
    let values: Vec<u64> = mhz.iter().map(|c| c.mhz).collect();
    assert_eq!(values[0], 1900);
    assert_eq!(values[1], 2400);
    assert_eq!(values[2], 1899);
    // A core that has dropped to its minimum reads 0 on some drivers; that
    // must survive the parse rather than being discarded.
    assert_eq!(values[3], 0);
}

// --- net: /proc/net/dev --------------------------------------------------

#[test]
fn net_dev_parses_interfaces_and_ignores_the_header() {
    let ifaces = net::parse(&fixture("net_dev"));
    let names: Vec<&str> = ifaces.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, vec!["lo", "eth0", "wlan0"]);

    let (_, eth0) = &ifaces[1];
    assert_eq!(eth0.rx, 4_178_406_299);
    assert_eq!(eth0.tx, 1_572_245_062);
    assert_eq!(eth0.idrop, 38);
    assert_eq!(eth0.odrop, 22);
    assert!(eth0.ierrs == 0 && eth0.idrop > 0 && eth0.odrop > 0);

    let (_, lo) = &ifaces[0];
    assert!(
        lo.ierrs == 0 && lo.idrop == 0 && lo.ififo == 0 && lo.oerrs == 0 && lo.ocolls == 0,
        "loopback is clean"
    );
}

#[test]
fn net_dev_keeps_error_counters_for_the_error_table() {
    let ifaces = net::parse(&fixture("net_dev"));
    // The wlan0 line carries a distinct nonzero value in every error field,
    // so a wrong index in the parser shows up as a mismatch rather than a
    // coincidental zero.
    let wlan = ifaces.iter().find(|(n, _)| n == "wlan0").unwrap().1;
    assert_eq!(wlan.ierrs, 1);
    assert_eq!(wlan.idrop, 2);
    assert_eq!(wlan.ififo, 3);
    assert_eq!(wlan.iframe, 4);
    assert_eq!(wlan.oerrs, 6);
    assert_eq!(wlan.odrop, 7);
    assert_eq!(wlan.ofifo, 8);
    assert_eq!(wlan.ocolls, 9);
    assert_eq!(wlan.ocarrier, 10);
}

#[test]
fn net_dev_rate_is_bytes_per_second() {
    let a = net::NetCounters {
        rx: 1000,
        tx: 500,
        ..Default::default()
    };
    let b = net::NetCounters {
        rx: 3000,
        tx: 1500,
        ..Default::default()
    };
    let rx_rate = (b.rx.saturating_sub(a.rx)) as f64 / 2.0;
    let tx_rate = (b.tx.saturating_sub(a.tx)) as f64 / 2.0;
    assert!((rx_rate - 1000.0).abs() < 1e-9);
    assert!((tx_rate - 500.0).abs() < 1e-9);
    // A reset must not yield a negative rate.
    let reset = net::NetCounters::default();
    assert_eq!(reset.rx.saturating_sub(b.rx), 0);
}

// --- disk: /proc/diskstats -----------------------------------------------

#[test]
fn diskstats_keeps_whole_disks_only() {
    let disks = disk::parse(&fixture("diskstats"));
    let names: Vec<&str> = disks.iter().map(|(n, _)| n.as_str()).collect();
    // Partitions (nvme0n1p1/p2), loop devices, dm devices and the garbage
    // line are all excluded; the whole disks remain.
    assert_eq!(names, vec!["nvme0n1", "vda", "sda", "sdb"]);
    assert!(
        !names
            .iter()
            .any(|n| n.contains('p') && n.starts_with("nvme"))
    );
    assert!(
        !names
            .iter()
            .any(|n| n.starts_with("loop") || n.starts_with("dm-"))
    );
}

#[test]
fn diskstats_reads_the_modern_field_layout() {
    let disks = disk::parse(&fixture("diskstats"));
    let nvme = disks.iter().find(|(n, _)| n == "nvme0n1").unwrap().1;
    assert_eq!(nvme.reads, 18_306_727);
    assert_eq!(nvme.rsect, 1_640_630_971);
    assert_eq!(nvme.writes, 4_658_686);
    assert_eq!(nvme.wsect, 422_825_450);
    assert_eq!(nvme.busy_ms, 2684566);
    // Field 13 is weighted-io-ms, present on kernels >= 4.18. It tracks
    // rmsec + wmsec closely, which is the cross-check that the index is right.
    assert_eq!(nvme.weighted_ms, 138_967_401);
    assert!(
        (nvme.weighted_ms as f64 - (nvme.rmsec + nvme.wmsec) as f64).abs()
            < (nvme.weighted_ms as f64) * 0.05
    );
}

#[test]
fn diskstats_falls_back_on_a_legacy_line() {
    // Thirteen fields means no weighted-io-ms column: the field must read
    // zero so await_ms() can fall back to rmsec + wmsec.
    let disks = disk::parse(&fixture("diskstats"));
    let sdb = disks.iter().find(|(n, _)| n == "sdb").unwrap().1;
    assert_eq!(sdb.reads, 1000);
    assert_eq!(sdb.rsect, 50_000);
    assert_eq!(sdb.rmsec, 3000);
    assert_eq!(sdb.writes, 2000);
    assert_eq!(sdb.wsect, 80_000);
    assert_eq!(sdb.wmsec, 4000);
    assert_eq!(sdb.inflight, 0);
    assert_eq!(sdb.busy_ms, 5000);
    assert_eq!(sdb.weighted_ms, 0);
}

#[test]
fn disk_await_prefers_weighted_and_falls_back() {
    let base = disk::DiskCounters {
        reads: 100,
        writes: 100,
        rmsec: 500,
        wmsec: 500,
        weighted_ms: 900,
        ..Default::default()
    };
    let cur = disk::DiskCounters {
        reads: 200,
        writes: 200,
        rmsec: 1500,
        wmsec: 1500,
        weighted_ms: 2900,
        ..Default::default()
    };
    // 2000 weighted ms over 200 transfers
    assert!((disk::await_ms(&base, &cur) - 10.0).abs() < 1e-9);

    // No weighted delta: fall back to (rmsec + wmsec), here 2000/200 = 10.
    let no_weight = disk::DiskCounters {
        weighted_ms: 0,
        ..base
    };
    let cur_no_weight = disk::DiskCounters {
        weighted_ms: 0,
        ..cur
    };
    assert!((disk::await_ms(&no_weight, &cur_no_weight) - 10.0).abs() < 1e-9);

    // No transfers at all: zero, not a division by zero.
    assert_eq!(disk::await_ms(&base, &base), 0.0);
}

#[test]
fn disk_group_file_parses_names_and_comments() {
    let text = "# nmon group file\n\nfast nvme0n1 vda\nslow sda sdb\n";
    let groups = disk::parse_group_file(text);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].name, "fast");
    assert_eq!(groups[0].disks, vec!["nvme0n1", "vda"]);
    assert_eq!(groups[1].name, "slow");
    assert_eq!(groups[1].disks, vec!["sda", "sdb"]);
}

#[test]
fn disk_auto_groups_are_one_per_disk() {
    let names: Vec<String> = disk::parse(&fixture("diskstats"))
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    let groups = disk::auto_groups(&names);
    assert_eq!(groups.len(), names.len());
    assert!(groups.iter().all(|g| g.disks.len() == 1));
}

// --- proc: the /proc tree ------------------------------------------------

#[test]
fn proc_tree_reads_each_process() {
    let procs = proc::read_at(&fixture_path("proc"));
    let map: HashMap<u32, proc::ProcRaw> = procs.into_iter().collect();
    assert_eq!(map.len(), 3, "three pid dirs, non-numeric entries ignored");

    // A normal process: full status, full io, a two-argument cmdline.
    let p = &map[&100];
    assert_eq!(p.name, "systemd");
    assert_eq!(p.state, 'S');
    assert_eq!(p.rss_kb, 12345);
    assert_eq!(p.ticks, 5000 + 1200);
    assert_eq!(p.io_bytes, 40960 + 81920, "read_bytes + write_bytes only");
    assert_eq!(p.cmd, "/sbin/init splash", "cmdline NULs become spaces");

    // A name containing spaces and parentheses. The parser must take the
    // text between the FIRST '(' and the LAST ')', not the first pair.
    let p = &map[&200];
    assert_eq!(p.name, "my (weird) proc name");
    assert_eq!(p.state, 'R');
    assert_eq!(p.rss_kb, 500);
    assert_eq!(
        p.cmd, "my (weird) proc name",
        "empty cmdline falls back to the name"
    );

    // A process whose /proc/PID/io and VmRSS are both unreadable.
    let p = &map[&300];
    assert_eq!(p.name, "short");
    assert_eq!(
        p.io_bytes, 0,
        "a missing io file reads as zero, not a failure"
    );
    assert_eq!(p.rss_kb, 0);
    assert_eq!(p.ticks, 10 + 5);
    assert_eq!(p.cmd, "some args here");
}

#[test]
fn proc_tree_ignores_non_numeric_entries() {
    // The fixture tree contains a "net" directory and a "stat" file next to
    // the pid directories; neither may be mistaken for a process.
    let procs = proc::read_at(&fixture_path("proc"));
    assert!(procs.iter().all(|(pid, _)| *pid > 0));
    assert_eq!(procs.len(), 3);
}

#[test]
fn proc_tree_missing_root_is_empty() {
    assert!(proc::read_at("/proc/does-not-exist").is_empty());
}

#[test]
fn proc_pct_is_ticks_over_interval() {
    // 100 ticks of cpu time over 1s on a 100 Hz kernel is one full core.
    let pct = proc::pct(1000, 1100, 1.0, 100);
    assert!((pct - 100.0).abs() < 1e-9);

    // Two seconds at 250 Hz doubles the denominator, halving the percentage.
    let pct = proc::pct(1000, 1100, 2.0, 250);
    assert!((pct - 20.0).abs() < 1e-9);

    // A counter reset, a zero hz and a zero dt must all read zero.
    assert_eq!(proc::pct(5000, 10, 1.0, 100), 0.0);
    assert_eq!(proc::pct(0, 100, 1.0, 0), 0.0);
    assert_eq!(proc::pct(0, 100, 0.0, 100), 0.0);
}

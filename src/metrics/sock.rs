//! TCP/UDP protocol counters from /proc/net/snmp and socket usage from
//! /proc/net/sockstat. nmon has no equivalent view; this is an mtmon
//! extension requested by issue #5.

/// Cumulative protocol counters (all rates derived elsewhere).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TcpUdpRaw {
    pub tcp_active_opens: u64,
    pub tcp_passive_opens: u64,
    pub tcp_attempt_fails: u64,
    pub tcp_estab_resets: u64,
    pub tcp_curr_estab: u64,
    pub tcp_in_segs: u64,
    pub tcp_out_segs: u64,
    pub tcp_retrans_segs: u64,
    pub udp_in_datagrams: u64,
    pub udp_no_ports: u64,
    pub udp_in_errors: u64,
    pub udp_out_datagrams: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SockStat {
    pub sockets_used: u64,
    pub tcp_inuse: u64,
    pub tcp_mem: u64,
    pub udp_inuse: u64,
    pub udp_mem: u64,
    pub raw_inuse: u64,
    pub frag_inuse: u64,
}

/// Cumulative counters plus derived per-second rates.
#[derive(Clone, Copy, Debug, Default)]
pub struct TcpUdpSample {
    pub raw: TcpUdpRaw,
    pub tcp_in_segs_per_sec: f64,
    pub tcp_out_segs_per_sec: f64,
    pub tcp_retrans_per_sec: f64,
    pub udp_in_per_sec: f64,
    pub udp_out_per_sec: f64,
}

pub fn read() -> (TcpUdpRaw, SockStat) {
    let snmp = std::fs::read_to_string("/proc/net/snmp").unwrap_or_default();
    let sock = std::fs::read_to_string("/proc/net/sockstat").unwrap_or_default();
    (parse_snmp(&snmp), parse_sockstat(&sock))
}

/// Parses /proc/net/snmp. Each protocol has a header line of names
/// followed by data lines of values (Udp repeats its header); columns are
/// located by header name so kernel field order changes cannot misalign.
pub fn parse_snmp(text: &str) -> TcpUdpRaw {
    let mut out = TcpUdpRaw::default();
    let mut tcp: Option<(Vec<String>, Vec<u64>)> = None;
    let mut udp: Option<(Vec<String>, Vec<u64>)> = None;
    for line in text.lines() {
        let Some((tag, rest)) = line.split_once(':') else {
            continue;
        };
        let vals: Vec<&str> = rest.split_whitespace().collect();
        let Some(&first) = vals.first() else { continue };
        let is_data = first.parse::<u64>().is_ok();
        match tag {
            "Tcp" if is_data => {
                if let Some((h, _)) = &tcp {
                    // Parse positionally (unparseable like MaxConn=-1 becomes
                    // 0) so header-name -> column alignment is preserved.
                    let vals: Vec<u64> = vals.iter().map(|v| v.parse().unwrap_or(0)).collect();
                    fill(&mut out, h, &vals);
                }
            }
            "Udp" if is_data => {
                if let Some((h, _)) = &udp {
                    let vals: Vec<u64> = vals.iter().map(|v| v.parse().unwrap_or(0)).collect();
                    out.udp_in_datagrams = get(h, &vals, "InDatagrams");
                    out.udp_no_ports = get(h, &vals, "NoPorts");
                    out.udp_in_errors = get(h, &vals, "InErrors");
                    out.udp_out_datagrams = get(h, &vals, "OutDatagrams");
                }
            }
            "Tcp" => {
                let h: Vec<String> = vals.iter().map(|v| v.to_string()).collect();
                tcp = Some((h, vec![]));
            }
            "Udp" => {
                let h: Vec<String> = vals.iter().map(|v| v.to_string()).collect();
                udp = Some((h, vec![]));
            }
            _ => {}
        }
    }
    out
}

fn fill(out: &mut TcpUdpRaw, h: &[String], vals: &[u64]) {
    out.tcp_active_opens = get(h, vals, "ActiveOpens");
    out.tcp_passive_opens = get(h, vals, "PassiveOpens");
    out.tcp_attempt_fails = get(h, vals, "AttemptFails");
    out.tcp_estab_resets = get(h, vals, "EstabResets");
    out.tcp_curr_estab = get(h, vals, "CurrEstab");
    out.tcp_in_segs = get(h, vals, "InSegs");
    out.tcp_out_segs = get(h, vals, "OutSegs");
    out.tcp_retrans_segs = get(h, vals, "RetransSegs");
}

fn get(h: &[String], vals: &[u64], name: &str) -> u64 {
    h.iter()
        .position(|n| n == name)
        .and_then(|i| vals.get(i).copied())
        .unwrap_or(0)
}

/// Parses /proc/net/sockstat: "sockets: used N", "TCP: inuse N ... mem N",
/// "UDP: ...", "RAW: inuse N", "FRAG: inuse N memory N".
pub fn parse_sockstat(text: &str) -> SockStat {
    let mut st = SockStat::default();
    for line in text.lines() {
        let toks: Vec<&str> = line.split_whitespace().collect();
        let Some((tag, vals)) = toks.split_first() else {
            continue;
        };
        match tag.trim_end_matches(':') {
            "sockets" => st.sockets_used = kv(vals, "used"),
            "TCP" => {
                st.tcp_inuse = kv(vals, "inuse");
                st.tcp_mem = kv(vals, "mem");
            }
            "UDP" => {
                st.udp_inuse = kv(vals, "inuse");
                st.udp_mem = kv(vals, "mem");
            }
            "RAW" => st.raw_inuse = kv(vals, "inuse"),
            "FRAG" => st.frag_inuse = kv(vals, "inuse"),
            _ => {}
        }
    }
    st
}

fn kv(vals: &[&str], key: &str) -> u64 {
    vals.iter()
        .position(|v| *v == key)
        .and_then(|i| vals.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

pub fn rate(prev: &TcpUdpRaw, cur: &TcpUdpRaw, dt: f64) -> TcpUdpSample {
    let d = |a: u64, b: u64| b.saturating_sub(a) as f64 / dt;
    TcpUdpSample {
        raw: *cur,
        tcp_in_segs_per_sec: d(prev.tcp_in_segs, cur.tcp_in_segs),
        tcp_out_segs_per_sec: d(prev.tcp_out_segs, cur.tcp_out_segs),
        tcp_retrans_per_sec: d(prev.tcp_retrans_segs, cur.tcp_retrans_segs),
        udp_in_per_sec: d(prev.udp_in_datagrams, cur.udp_in_datagrams),
        udp_out_per_sec: d(prev.udp_out_datagrams, cur.udp_out_datagrams),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNMP: &str = concat!(
        "Tcp: RtoAlgorithm RtoMin RtoMax MaxConn ActiveOpens PassiveOpens AttemptFails EstabResets CurrEstab InSegs OutSegs RetransSegs InErrs OutRsts InCsumErrors\n",
        "Tcp: 1 200 120000 -1 18154 5430 2818 2392 22 11841448 10444420 531 3 9395 0\n",
        "Udp: InDatagrams NoPorts InErrors OutDatagrams RcvbufErrors SndbufErrors InCsumErrors IgnoredMulti MemErrors\n",
        "Udp: InDatagrams NoPorts InErrors OutDatagrams RcvbufErrors SndbufErrors InCsumErrors IgnoredMulti MemErrors\n",
        "Udp: 1507701 367 0 165843 0 0 0 0 0\n",
        "Ip: Forwarding DefaultTTL InReceives InHdrErrors InAddrErrors ForwDatagrams InUnknownProtos InDiscards InDelivers OutRequests OutDiscards OutNoRoutes ReasmTimeout ReasmReqds ReasmOKs ReasmFrag OKs FragCreates FragFails\n",
        "Ip: 1 64 100 0 0 0 0 0 90 50 0 0 0 0 0 0 0 0\n",
    );

    const SOCKSTAT: &str = concat!(
        "sockets: used 1374\n",
        "TCP: inuse 34 orphan 0 tw 14 alloc 54 mem 756\n",
        "UDP: inuse 12 mem 896\n",
        "RAW: inuse 2\n",
        "FRAG: inuse 0 memory 0\n",
    );

    #[test]
    fn parses_snmp_by_header_name() {
        let raw = parse_snmp(SNMP);
        assert_eq!(raw.tcp_active_opens, 18154);
        assert_eq!(raw.tcp_passive_opens, 5430);
        assert_eq!(raw.tcp_attempt_fails, 2818);
        assert_eq!(raw.tcp_curr_estab, 22);
        assert_eq!(raw.tcp_in_segs, 11841448);
        assert_eq!(raw.tcp_out_segs, 10444420);
        assert_eq!(raw.tcp_retrans_segs, 531);
        assert_eq!(raw.udp_in_datagrams, 1507701);
        assert_eq!(raw.udp_no_ports, 367);
        assert_eq!(raw.udp_in_errors, 0);
        assert_eq!(raw.udp_out_datagrams, 165843);
    }

    #[test]
    fn parses_sockstat() {
        let st = parse_sockstat(SOCKSTAT);
        assert_eq!(st.sockets_used, 1374);
        assert_eq!(st.tcp_inuse, 34);
        assert_eq!(st.tcp_mem, 756);
        assert_eq!(st.udp_inuse, 12);
        assert_eq!(st.udp_mem, 896);
        assert_eq!(st.raw_inuse, 2);
        assert_eq!(st.frag_inuse, 0);
    }

    #[test]
    fn rates_use_saturating_deltas() {
        let prev = TcpUdpRaw {
            tcp_in_segs: 100,
            tcp_out_segs: 200,
            tcp_retrans_segs: 5,
            udp_in_datagrams: 50,
            udp_out_datagrams: 60,
            ..Default::default()
        };
        let cur = TcpUdpRaw {
            tcp_in_segs: 300,
            tcp_out_segs: 50, // counter reset: saturates to 0
            tcp_retrans_segs: 15,
            udp_in_datagrams: 150,
            udp_out_datagrams: 260,
            ..Default::default()
        };
        let s = rate(&prev, &cur, 2.0);
        assert_eq!(s.tcp_in_segs_per_sec, 100.0);
        assert_eq!(s.tcp_out_segs_per_sec, 0.0);
        assert_eq!(s.tcp_retrans_per_sec, 5.0);
        assert_eq!(s.udp_in_per_sec, 50.0);
        assert_eq!(s.udp_out_per_sec, 100.0);
        assert_eq!(s.raw.tcp_curr_estab, 0);
    }

    #[test]
    fn missing_files_yield_zeros() {
        assert_eq!(parse_snmp(""), TcpUdpRaw::default());
        let st = parse_sockstat("");
        assert_eq!(st.sockets_used, 0);
    }
}

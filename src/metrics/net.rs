#[derive(Clone, Copy, Debug, Default)]
pub struct NetCounters {
    pub rx: u64,
    pub tx: u64,
    pub ierrs: u64,
    pub idrop: u64,
    pub ififo: u64,
    pub iframe: u64,
    pub oerrs: u64,
    pub odrop: u64,
    pub ofifo: u64,
    pub ocolls: u64,
    pub ocarrier: u64,
}

/// Per-interface error counters, the nmon "Network Error Counters" table.
/// Absolute (cumulative) values as reported by /proc/net/dev.
#[derive(Clone, Copy, Debug, Default)]
pub struct NetErrors {
    pub ierrs: u64,
    pub idrop: u64,
    pub ififo: u64,
    pub iframe: u64,
    pub oerrs: u64,
    pub odrop: u64,
    pub ofifo: u64,
    pub ocolls: u64,
    pub ocarrier: u64,
}

impl NetErrors {
    pub fn any(&self) -> bool {
        self.ierrs > 0
            || self.idrop > 0
            || self.ififo > 0
            || self.iframe > 0
            || self.oerrs > 0
            || self.odrop > 0
            || self.ofifo > 0
            || self.ocolls > 0
            || self.ocarrier > 0
    }
}

impl From<&NetCounters> for NetErrors {
    fn from(c: &NetCounters) -> Self {
        Self {
            ierrs: c.ierrs,
            idrop: c.idrop,
            ififo: c.ififo,
            iframe: c.iframe,
            oerrs: c.oerrs,
            odrop: c.odrop,
            ofifo: c.ofifo,
            ocolls: c.ocolls,
            ocarrier: c.ocarrier,
        }
    }
}

#[derive(Clone, Debug)]
pub struct NetDev {
    pub name: String,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub errs: NetErrors,
}

/// Field order in /proc/net/dev after the "name:" prefix:
/// rx: bytes packets errs drop fifo frame compressed multicast
/// tx: bytes packets errs drop fifo colls carrier compressed
pub fn read() -> Vec<(String, NetCounters)> {
    let Ok(text) = std::fs::read_to_string("/proc/net/dev") else {
        return vec![];
    };
    parse(&text)
}

/// Parse /proc/net/dev (skipping its two header lines). Column positions
/// after the interface name (whitespace-split, netdev(7)): receive
/// [0]=bytes [2]=errs [3]=drop [4]=fifo [5]=frame; transmit [8]=bytes
/// [10]=errs [11]=drop [12]=fifo [13]=colls [14]=carrier.
pub fn parse(text: &str) -> Vec<(String, NetCounters)> {
    text.lines()
        .skip(2)
        .filter_map(|l| {
            let (name, rest) = l.split_once(':')?;
            let f: Vec<&str> = rest.split_whitespace().collect();
            if f.len() < 16 {
                return None;
            }
            Some((
                name.trim().to_string(),
                NetCounters {
                    rx: f[0].parse().ok()?,
                    tx: f[8].parse().ok()?,
                    ierrs: f[2].parse().ok()?,
                    idrop: f[3].parse().ok()?,
                    ififo: f[4].parse().ok()?,
                    iframe: f[5].parse().ok()?,
                    oerrs: f[10].parse().ok()?,
                    odrop: f[11].parse().ok()?,
                    ofifo: f[12].parse().ok()?,
                    ocolls: f[13].parse().ok()?,
                    ocarrier: f[14].parse().ok()?,
                },
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = concat!(
        "Inter-|   Receive                                                |  Transmit\n",
        " face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n",
        "    lo: 2385744307 6727662    0    0    0     0          0         0 2385744307 6727662    0    0    0    0       0          0\n",
        "  eth0: 123456789  100000    5   12    3     1          0         0 987654321   90000    2    4    1    7       2          0\n",
    );

    #[test]
    fn parses_all_counters() {
        let devs = parse(SAMPLE);
        assert_eq!(devs.len(), 2);
        let lo = &devs[0].1;
        assert_eq!(lo.rx, 2385744307);
        assert_eq!(lo.tx, 2385744307);
        assert!(!NetErrors::from(lo).any());
        let eth = &devs[1].1;
        let e = NetErrors::from(eth);
        assert_eq!((e.ierrs, e.idrop, e.ififo, e.iframe), (5, 12, 3, 1));
        assert_eq!(
            (e.oerrs, e.odrop, e.ofifo, e.ocolls, e.ocarrier),
            (2, 4, 1, 7, 2)
        );
        assert!(e.any());
    }

    #[test]
    fn skips_malformed_lines() {
        assert!(parse("Inter-| header\n face |header2\nbroken line\n").is_empty());
        // short field list
        assert!(parse("h1\nh2\n  lo: 1 2 3\n").is_empty());
    }
}

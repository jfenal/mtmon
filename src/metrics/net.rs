#[derive(Clone, Copy, Debug, Default)]
pub struct NetCounters {
    pub rx: u64,
    pub tx: u64,
}

#[derive(Clone, Debug)]
pub struct NetDev {
    pub name: String,
    pub rx_bps: f64,
    pub tx_bps: f64,
}

pub fn read() -> Vec<(String, NetCounters)> {
    let Ok(text) = std::fs::read_to_string("/proc/net/dev") else {
        return vec![];
    };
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
                },
            ))
        })
        .collect()
}
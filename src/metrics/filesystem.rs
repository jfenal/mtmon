use std::ffi::CString;

/// One mounted filesystem with df-style usage stats from statfs.
#[derive(Clone, Debug)]
pub struct FsInfo {
    pub device: String,
    pub mount: String,
    pub fstype: String,
    /// Total capacity in bytes; 0 when statfs failed or the filesystem
    /// reports zero blocks (the UI shows "-" instead of bogus numbers).
    pub size_b: u64,
    pub used_b: u64,
    pub avail_b: u64,
    pub inodes_total: u64,
    pub inodes_free: u64,
}

impl FsInfo {
    /// df-style usage percentage: used / (used + available).
    pub fn use_pct(&self) -> f64 {
        let denom = self.used_b.saturating_add(self.avail_b);
        if denom == 0 {
            0.0
        } else {
            (self.used_b as f64 * 100.0 / denom as f64).min(100.0)
        }
    }

    /// Inode usage percentage; None when the filesystem tracks no inodes.
    pub fn inode_pct(&self) -> Option<f64> {
        if self.inodes_total == 0 {
            None
        } else {
            Some((self.inodes_total - self.inodes_free) as f64 * 100.0 / self.inodes_total as f64)
        }
    }
}

/// Kernel pseudo-filesystems: no meaningful capacity, sometimes bogus
/// values (nmon skips these too — its `J` "reduced" view).
const VIRTUAL: &[&str] = &[
    "autofs",
    "binfmt_misc",
    "bpf",
    "cgroup",
    "cgroup2",
    "configfs",
    "debugfs",
    "devpts",
    "devtmpfs",
    "efivarfs",
    "fusectl",
    "hugetlbfs",
    "mqueue",
    "nsfs",
    "proc",
    "pstore",
    "ramfs",
    "rpc_pipefs",
    "securityfs",
    "selinuxfs",
    "sunrpc",
    "sysfs",
    "tracefs",
];

/// Mounted filesystems from /proc/self/mounts with statfs stats, virtual
/// filesystems excluded, in mount-table order. Device names and mount
/// points are unescaped (space/tab/newline/backslash are octal-encoded
/// there). Mounts that fail statfs (stale automounts, dead NFS) keep zero
/// stats rather than being dropped or crashing the sampler.
pub fn read() -> Vec<FsInfo> {
    let Ok(content) = std::fs::read_to_string("/proc/self/mounts") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in content.lines() {
        let mut f = line.split(' ');
        let (Some(device), Some(mount), Some(fstype)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        if VIRTUAL.contains(&fstype) {
            continue;
        }
        let mount = unescape(mount);
        let (size_b, used_b, avail_b, inodes_total, inodes_free) = statfs_stats(&mount);
        out.push(FsInfo {
            device: unescape(device),
            mount,
            fstype: fstype.to_string(),
            size_b,
            used_b,
            avail_b,
            inodes_total,
            inodes_free,
        });
    }
    out
}

fn statfs_stats(mount: &str) -> (u64, u64, u64, u64, u64) {
    let Ok(c_mount) = CString::new(mount) else {
        return (0, 0, 0, 0, 0);
    };
    // SAFETY: zero-initializing the plain-old-data `libc::statfs` (all
    // integer fields) yields a valid instance for the kernel to fill in.
    let mut buf: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_mount` is a NUL-terminated `CString` that outlives this
    // call and `buf` is initialized and writable; statfs only reads the
    // path and fills the buffer before we touch any field.
    if unsafe { libc::statfs(c_mount.as_ptr(), &mut buf) } != 0 {
        return (0, 0, 0, 0, 0);
    }
    // Block counts are in f_frsize units; fall back to f_bsize, then the
    // 4 KiB default (nmon and df make the same assumption).
    const FALLBACK_BLOCK_SIZE: u64 = 4096;
    let bs = if buf.f_frsize > 0 {
        buf.f_frsize as u64
    } else if buf.f_bsize > 0 {
        buf.f_bsize as u64
    } else {
        FALLBACK_BLOCK_SIZE
    };
    let size = (buf.f_blocks as u64).saturating_mul(bs);
    let free = (buf.f_bfree as u64).saturating_mul(bs);
    let used = size.saturating_sub(free);
    let avail = (buf.f_bavail as u64).saturating_mul(bs);
    (size, used, avail, buf.f_files as u64, buf.f_ffree as u64)
}

/// Decode the octal escapes /proc/mounts uses for spaces (\040), tabs
/// (\011), newlines (\012) and backslashes (\134). Every other byte,
/// including multi-byte UTF-8, passes through untouched.
fn unescape(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut raw = 0;
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && b[i + 1].is_ascii_digit()
            && b[i + 2].is_ascii_digit()
            && b[i + 3].is_ascii_digit()
        {
            out.push_str(&s[raw..i]);
            let v = u32::from(b[i + 1] - b'0') * 64
                + u32::from(b[i + 2] - b'0') * 8
                + u32::from(b[i + 3] - b'0');
            // Only \040 \011 \012 \134 occur in practice; a larger value is
            // a malformed escape, keep the backslash literal.
            if v <= 0xFF {
                out.push(char::from(v as u8));
            } else {
                out.push('\\');
            }
            i += 4;
            raw = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&s[raw..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescape_decodes_octal_escapes() {
        assert_eq!(unescape("/mnt/my\\040disk"), "/mnt/my disk");
        assert_eq!(unescape("a\\011b\\012c\\134d"), "a\tb\nc\\d");
    }

    #[test]
    fn unescape_passes_plain_through() {
        assert_eq!(unescape("/home/jfenal"), "/home/jfenal");
        assert_eq!(unescape("tmpfs"), "tmpfs");
        assert_eq!(unescape("/mnt/éü"), "/mnt/éü");
    }

    #[test]
    fn unescape_keeps_invalid_escapes_literal() {
        assert_eq!(unescape("/a\\04b"), "/a\\04b");
        assert_eq!(unescape("/x\\04"), "/x\\04");
    }

    fn fs(size: u64, used: u64, avail: u64, inodes: (u64, u64)) -> FsInfo {
        FsInfo {
            device: String::new(),
            mount: String::new(),
            fstype: String::new(),
            size_b: size,
            used_b: used,
            avail_b: avail,
            inodes_total: inodes.0,
            inodes_free: inodes.1,
        }
    }

    #[test]
    fn use_pct_is_df_style() {
        assert_eq!(fs(1000, 300, 700, (0, 0)).use_pct(), 30.0);
        // reserved blocks shrink the denominator, like df
        let pct = fs(1000, 300, 600, (0, 0)).use_pct();
        assert!((pct - 100.0 / 3.0).abs() < 0.01);
        assert_eq!(fs(0, 0, 0, (0, 0)).use_pct(), 0.0);
    }

    #[test]
    fn inode_pct_none_without_inodes() {
        assert_eq!(fs(0, 0, 0, (0, 0)).inode_pct(), None);
        assert_eq!(fs(0, 0, 0, (1000, 250)).inode_pct(), Some(75.0));
    }

    #[test]
    fn read_skips_virtual_filesystems() {
        for f in super::read() {
            assert!(!VIRTUAL.contains(&f.fstype.as_str()), "{}", f.fstype);
        }
    }
}

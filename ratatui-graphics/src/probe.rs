use std::io::{self, Write};
use std::time::{Duration, Instant};

/// Queries a 1x1 black pixel: `a=q` validates and reports support without
/// storing or replacing any image.
const INLINE_QUERY: &[u8] = b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\";
/// Primary Device Attributes query. Every terminal answers it, and replies
/// arrive in order, so its arrival is a barrier: everything that will be
/// reported has been by then. Non-supporting terminals (tmux, xterm, VTE)
/// answer DA1 alone, which fails the probe in one round trip.
const DA1_QUERY: &[u8] = b"\x1b[c";
const DEADLINE: Duration = Duration::from_millis(1500);

/// Terminal graphics capabilities reported by [`detect`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Support {
    /// Inline transmission (`t=d`) is supported.
    pub inline: bool,
    /// POSIX shared-memory transmission (`t=s`) is supported.
    ///
    /// Always false for now; shared-memory transmission is not yet
    /// implemented.
    pub shm: bool,
}

/// Probes the terminal and reports its graphics support.
///
/// Call after enabling raw mode and before starting an event loop. Reads
/// stdin directly (raw fd), bypassing any buffered reader, so nothing else
/// may consume stdin until this returns.
pub fn detect() -> Support {
    let mut stdout = io::stdout();
    let sent = stdout
        .write_all(INLINE_QUERY)
        .and_then(|_| stdout.write_all(DA1_QUERY))
        .and_then(|_| stdout.flush());
    if sent.is_err() {
        return Support::default();
    }
    Support {
        inline: read_support(),
        shm: false,
    }
}

fn read_support() -> bool {
    let deadline = Instant::now() + DEADLINE;
    let mut buf = [0u8; 512];
    let mut acc: Vec<u8> = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let mut pfd = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        let timeout = left.as_millis().min(i32::MAX as u128) as i32;
        let ready = unsafe { libc::poll(&mut pfd, 1, timeout) };
        if ready <= 0 {
            break;
        }
        let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            break;
        }
        acc.extend_from_slice(&buf[..n as usize]);
        if da1_reply_end(&acc).is_some() {
            break;
        }
    }
    parse_inline(&acc)
}

/// End offset of the first DA1 reply (`ESC [ ? ... c`), if present.
fn da1_reply_end(buf: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i + 3 <= buf.len() {
        if buf[i] == 0x1b && buf[i + 1] == b'[' && buf[i + 2] == b'?' {
            let mut j = i + 3;
            while j < buf.len() && (buf[j].is_ascii_digit() || buf[j] == b';') {
                j += 1;
            }
            if j < buf.len() && buf[j] == b'c' {
                return Some(j + 1);
            }
        }
        i += 1;
    }
    None
}

fn parse_inline(buf: &[u8]) -> bool {
    buf.windows(7).any(|w| w == b"i=31;OK")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kitty_family_supported() {
        let buf = b"\x1b_Gi=31;OK\x1b\\\x1b[?1;2c".to_vec();
        assert!(parse_inline(&buf));
        assert!(da1_reply_end(&buf).is_some());
    }

    #[test]
    fn explicit_error_unsupported() {
        let buf = b"\x1b_Gi=31;EINVAL\x1b\\\x1b[?62;22;52c".to_vec();
        assert!(!parse_inline(&buf));
    }

    #[test]
    fn tmux_answers_da1_only() {
        let buf = b"\x1b[?62;22c".to_vec();
        assert!(da1_reply_end(&buf).is_some());
        assert!(!parse_inline(&buf));
    }

    #[test]
    fn da1_scan_skips_non_reply_sequences() {
        let buf = b"\x1b[0K\x1b_Gi=31;OK\x1b\\\x1b[?1;6c".to_vec();
        assert_eq!(da1_reply_end(&buf), Some(buf.len()));
        assert!(parse_inline(&buf));
    }

    #[test]
    fn timeout_path_still_parses_replies() {
        let buf = b"\x1b_Gi=31;OK\x1b\\".to_vec();
        assert!(da1_reply_end(&buf).is_none());
        assert!(parse_inline(&buf));
    }
}
//! Kitty graphics protocol support for ratatui applications.
//!
//! Detects terminal support for the [kitty graphics protocol] and places
//! RGBA pixel images underneath ratatui's text output. Terminals without
//! support report [`Support::inline`] == false, so applications fall back
//! to text rendering.
//!
//! [kitty graphics protocol]: https://sw.kovidgoyal.net/kitty/graphics-protocol/
//!
//! # Examples
//!
//! Draw an RGBA image underneath ratatui's text, once per frame. When
//! [`detect`](Graphics::detect) reports no support, [`new`](Graphics::new)
//! returns `None` and the application renders text instead.
//!
//! ```
//! use ratatui::layout::Rect;
//! use ratatui_graphics::{Graphics, Support};
//!
//! // Applications probe the terminal once at startup (after enabling raw
//! // mode). A doctest has no terminal, so capability flags are set directly.
//! let support = Support { inline: true, shm: false };
//! let mut gfx = Graphics::new(support).expect("inline graphics assumed");
//!
//! // 20x8 opaque grey pixels; the terminal scales them to the cell region.
//! let rgba = vec![0x80u8; 4 * 20 * 8];
//! gfx.draw(&rgba, 20, 8, Rect::new(0, 0, 80, 24))?;
//! # Ok::<(), std::io::Error>(())
//! ```

mod encode;
mod probe;

pub use probe::Support;

use ratatui::layout::Rect;
use std::io::{self, Write};

/// z-index that draws images under cells with non-default background
/// colors while blank cells stay transparent. The protocol reserves
/// values below INT32_MIN/2 for this.
const Z_UNDER: i32 = -1_073_741_825;

/// First image id of the double buffer; ids alternate per frame.
const ID_A: u32 = 100;
const ID_B: u32 = 101;

/// Transmits pixel images over the kitty graphics protocol.
///
/// Create with [`Graphics::new`] after probing via [`Graphics::detect`].
/// Each [`draw`](Graphics::draw) places an RGBA image over a cell region,
/// below any text, and deletes the previously transmitted frame. All
/// placed images are deleted when the instance is dropped.
pub struct Graphics {
    next_id: u32,
    prev_id: Option<u32>,
}

impl Graphics {
    /// Probes the terminal for graphics support.
    ///
    /// Call after enabling raw mode (terminal replies contain no newline,
    /// which canonical mode would hold back) and before starting an event
    /// loop. Reads stdin directly, so nothing else must consume it first.
    /// Worst case 1.5s; terminals without protocol support answer the DA1
    /// barrier query in a single round trip.
    pub fn detect() -> Support {
        probe::detect()
    }

    /// Returns `Some` when the terminal supports inline graphics, `None`
    /// otherwise.
    pub fn new(support: Support) -> Option<Self> {
        support
            .inline
            .then_some(Self { next_id: ID_A, prev_id: None })
    }

    /// Draws an sRGB RGBA image (4 bytes per pixel, row-major, top to
    /// bottom) scaled by the terminal to fit the cell region `at`.
    ///
    /// The previously transmitted frame is deleted on success.
    pub fn draw(&mut self, rgba: &[u8], width: u16, height: u16, at: Rect) -> io::Result<()> {
        let mut out = io::stdout().lock();
        self.write_frame(&mut out, rgba, width, height, at)?;
        out.flush()
    }

    /// Deletes every image placed on the terminal. Runs automatically on
    /// drop; errors are ignored there.
    pub fn clear(&mut self) -> io::Result<()> {
        let mut out = io::stdout().lock();
        write!(out, "\x1b_Ga=d,d=A,q=2\x1b\\")?;
        out.flush()
    }

    fn write_frame<W: Write>(
        &mut self,
        out: &mut W,
        rgba: &[u8],
        width: u16,
        height: u16,
        at: Rect,
    ) -> io::Result<()> {
        if width == 0 || height == 0 || at.width == 0 || at.height == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "zero-sized image or region",
            ));
        }
        if rgba.len() != 4 * width as usize * height as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "pixel buffer length must be width * height * 4",
            ));
        }
        let id = self.next_id;
        self.next_id = if id == ID_A { ID_B } else { ID_A };

        let compressed = encode::zlib(rgba)?;
        let payload = encode::b64(&compressed);
        let head = format!(
            "a=T,f=32,s={width},v={height},i={id},c={},r={},z={Z_UNDER},C=1,N=1,t=d,o=z,q=2",
            at.width, at.height
        );

        write!(out, "\x1b[?2026h\x1b[{};{}H", at.y + 1, at.x + 1)?;
        let chunks: Vec<&[u8]> = payload.chunks(encode::CHUNK).collect();
        for (n, chunk) in chunks.iter().enumerate() {
            let more = u8::from(n + 1 < chunks.len());
            if n == 0 {
                write!(out, "\x1b_G{head},m={more};")?;
            } else {
                write!(out, "\x1b_Gm={more},q=2;")?;
            }
            out.write_all(chunk)?;
            out.write_all(b"\x1b\\")?;
        }
        write!(out, "\x1b[?2026l")?;

        if let Some(prev) = self.prev_id.replace(id) {
            write!(out, "\x1b_Ga=d,d=I,i={prev},q=2\x1b\\")?;
        }
        Ok(())
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        let _ = self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noisy(n: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(n);
        let mut s = 0x1234_5678u32;
        for _ in 0..n {
            s = s.wrapping_mul(1103515245).wrapping_add(12345);
            v.push((s >> 16) as u8);
        }
        v
    }

    #[test]
    fn single_chunk_frame_places_at_region() {
        let mut g = Graphics::new(Support { inline: true, shm: false }).unwrap();
        let mut out = Vec::new();
        g.write_frame(&mut out, &[0x80; 4 * 2 * 2], 2, 2, Rect::new(3, 4, 10, 5))
            .unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(
            s.starts_with("\x1b[?2026h\x1b[5;4H"),
            "cursor moved to region top-left"
        );
        assert!(s.contains("a=T,f=32,s=2,v=2,i=100,c=10,r=5"));
        assert!(s.contains("z=-1073741825"));
        assert!(s.contains("m=0"));
        assert!(s.ends_with("\x1b[?2026l"));
        assert!(!s.contains("d=I"), "first frame deletes nothing");
    }

    #[test]
    fn double_buffer_deletes_previous_frame() {
        let mut g = Graphics::new(Support { inline: true, shm: false }).unwrap();
        let mut out = Vec::new();
        let px = vec![0x80; 16];
        g.write_frame(&mut out, &px, 2, 2, Rect::new(0, 0, 10, 5)).unwrap();
        g.write_frame(&mut out, &px, 2, 2, Rect::new(0, 0, 10, 5)).unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains("i=100"));
        assert!(s.contains("i=101"));
        assert!(s.contains("\x1b_Ga=d,d=I,i=100,q=2\x1b\\"));
    }

    #[test]
    fn large_frame_is_chunked() {
        let mut g = Graphics::new(Support { inline: true, shm: false }).unwrap();
        let (w, h) = (64u16, 64u16);
        let mut out = Vec::new();
        g.write_frame(&mut out, &noisy(4 * w as usize * h as usize), w, h, Rect::new(0, 0, 64, 32))
            .unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains("m=1"), "non-final chunks flagged");
        assert!(s.matches("\x1b_G").count() >= 2, "multiple APC chunks");
        assert!(s.contains("m=0"), "final chunk flagged");
    }

    #[test]
    fn rejects_bad_inputs() {
        let mut g = Graphics::new(Support { inline: true, shm: false }).unwrap();
        let mut out = Vec::new();
        assert!(g.write_frame(&mut out, &[0; 3], 2, 2, Rect::new(0, 0, 4, 4)).is_err());
        assert!(g.write_frame(&mut out, &[0; 16], 0, 4, Rect::new(0, 0, 4, 4)).is_err());
        assert!(g.write_frame(&mut out, &[0; 16], 2, 2, Rect::new(0, 0, 0, 4)).is_err());
    }

    #[test]
    fn unsupported_terminal_gets_no_instance() {
        assert!(Graphics::new(Support::default()).is_none());
    }
}
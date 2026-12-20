# ratatui-graphics

Kitty graphics protocol support for [ratatui](https://ratatui.rs) applications:
detect terminal support, then place RGBA pixel images underneath ratatui's text
output.

Lives in [mtmon](https://github.com/jfenal/mtmon) for now; it will be split
into its own repository and consumed from there as a git submodule. See
`AGENTS.md` in the mtmon repository for the split plan and the rules for what
changes where.

## What it does

- `Graphics::detect()` probes the terminal — a protocol validation query
  followed by a DA1 barrier, both answered from raw stdin — and reports
  support. Worst case 1.5 s; non-supporting terminals answer the barrier in a
  single round trip.
- `Graphics::draw()` transmits an RGBA image over APC escape sequences
  (zlib-compressed, base64, chunked), positioned at a `Rect` cell region, with
  a z-index that draws it *under* cells with non-default backgrounds while
  blank cells stay transparent — so ratatui text renders on top.
- Double buffering: each frame alternates between two image ids and deletes
  the previous one; frames are wrapped in synchronized output to avoid
  tearing.
- Dropping the `Graphics` instance deletes every placed image.

Terminals without support report `Support { inline: false, .. }`, so
applications fall back to text rendering.

## Usage

```rust
use ratatui::layout::Rect;
use ratatui_graphics::{Graphics, Support};

// Once at startup, after enabling raw mode and before the event loop:
let support = Graphics::detect();
let mut gfx = Graphics::new(support); // None => terminal lacks support

if let Some(gfx) = gfx.as_mut() {
    // Once per frame:
    let rgba = vec![0x80u8; 4 * 20 * 8]; // 20x8 opaque grey, row-major
    gfx.draw(&rgba, 20, 8, Rect::new(0, 0, 80, 24))?;
}
```

`detect()` reads stdin directly through the raw fd, so call it before anything
else consumes stdin, and after enabling raw mode (terminal replies contain no
newline, which canonical mode would hold back).

## Terminal support

Any terminal implementing the
[kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/)
inline transmission (`t=d`): kitty, WezTerm, Contour, Ghostty, and others.
Shared-memory transmission (`t=s`) is not implemented yet.

## Development

```sh
cargo test    # unit tests + doctest
cargo clippy  # lints (use the rustup stable toolchain)
```

The crate has no dependency on mtmon and must not gain one; it is designed to
build and test standalone.

## License

MIT
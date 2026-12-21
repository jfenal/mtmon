# AGENTS.md

Guidance for AI agents (and humans) working in this repository. Read this
before making changes.

## Project

**mtmon** ("Modern Terminal Monitor") is a TUI system monitor in Rust —
practically scoped as "nmon with better graphics". Text rendering is the
baseline; pixel graphics via the kitty graphics protocol are used only where
they add value and must degrade to text over SSH or on unsupported terminals.
Features are tracked as GitHub issues and built one issue at a time.

## Layout

| Path | What |
|---|---|
| `src/` | mtmon binary: CLI + run loop (`main.rs`), views (`ui.rs`), capture (`capture.rs`), samplers (`metrics/`) |
| `ratatui-graphics/` | graphics library crate (kitty protocol probe/encode/transmit) |
| `Makefile` | `make install` (defaults to `~/.cargo`, honors `DESTDIR`), `uninstall`, `clean`, `rpm`, `pty-test` |
| `tests/pty/` | PTY UI harnesses (python3 stdlib only): keys, layout, resize, mouse, reorder. Run with `make pty-test`; development-only, not in CI |
| `scripts/` | dev tools: `shot.py` renders an mtmon pty session to PNG (needs Pillow) |
| `README.md` | user-facing docs: keys, capture, terminal graphics support matrix |

`ratatui-graphics` is a **git submodule**: it lives in its own repository
(`https://github.com/jfenal/ratatui-graphics`), pinned at the same path and
consumed by mtmon through the path dependency. The split was executed on
2026-12-20 (mtmon commit `3e0f835`); the crate's history was extracted from this
repo. Clone with `git clone --recurse-submodules`, or run
`git submodule update --init` afterwards.

The submodule stays a **workspace member** of mtmon. Do **not** add a
`[workspace]` table to the crate's `Cargo.toml` — cargo rejects workspace
members that declare their own workspace root. A lone crate without a
`[workspace]` key is its own workspace root, so the crate still builds and
tests standalone inside its own repository.

## ratatui-graphics submodule workflow

The split is done; the arrangement to maintain is:

- Crate changes are made **in the crate's own repository**: edit the files
  under `ratatui-graphics/`, commit there, and push to
  `jfenal/ratatui-graphics`. Then advance mtmon's pointer:
  `git add ratatui-graphics && git commit -m "..."`.
- Push the crate commit **before** committing the pointer in mtmon —
  otherwise the pointer references an unpushed commit and breaks other
  clones.
- Verify the crate standalone before pushing it (`cd ratatui-graphics &&
  cargo test && cargo clippy -- -D warnings`); it must remain buildable
  without mtmon present.
- Public API changes (`Graphics::{detect,new,draw,clear}`, `Support`) need a
  version bump and an mtmon compatibility check.
- Both repos are **public**. The default `GITHUB_TOKEN` cannot read a private
  sibling submodule, so making either repo private breaks CI. Never change
  visibility, and never create/push/modify repos or issues, without explicit
  user instruction.
- The README (issue #13) documents `git clone --recurse-submodules`; CI
  (`.github/workflows/ci.yml`) runs `submodule update --init`. Keep both in
  sync if the submodule layout changes.

## Crossover rules

What belongs where — do not blur these:

| Concern | Where |
|---|---|
| Terminal probing, protocol encoding, frame emission, double buffering | `ratatui-graphics` |
| Public API: `Graphics::{detect,new,draw,clear}`, `Support` | `ratatui-graphics`; changes need a version bump and an mtmon compatibility check |
| Sampling system metrics, view layout, text rendering, CLI, capture | mtmon |
| Pixel-buffer *generation* (e.g. CPU heat ramp) | mtmon — the app builds RGBA buffers and passes them to `draw` |

Hard rules:

- The crate must **never** depend on mtmon or contain mtmon-specific code,
  types, or assumptions. If a change needs mtmon context, it belongs in mtmon.
- mtmon consumes the crate **only** through its public API. No reaching into
  internals, no patching the submodule from the parent repo.
- Crate changes go through the crate's own repository (see the submodule
  workflow above); mtmon only advances the submodule pointer.
- Before pushing crate changes, run the standalone check (below).

## Build and test

Use the **rustup stable** toolchain — the system Fedora rustc (1.100.1) has a
mismatched metadata format that breaks `cargo clippy` with E0514:

```sh
export PATH="$HOME/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin:$PATH"
cargo build --workspace && cargo test --workspace && cargo clippy --workspace -- -D warnings
```

Gotchas:

- The TUI cannot run from a sandboxed shell: no controlling tty means
  `enable_raw_mode()` fails with ENXIO. Test the live UI through a pty
  (`pty.fork` + `TIOCSWINSZ`). The harnesses live in `tests/pty/` — run them
  all with `make pty-test` (they default to `target/debug/mtmon`, resolved
  from the repo root, and exit non-zero on failure).
- Standalone crate check (run before pushing crate changes — the submodule
  builds on its own):

  ```sh
  cd ratatui-graphics && cargo test && cargo clippy -- -D warnings && cargo publish --dry-run
  ```

- `gh issue close` has no `-q` flag; use `--reason completed --comment "..."`.

## Workflow conventions

- One GitHub issue at a time; reference the issue number in commits.
- Parallel work uses git worktrees + feature branches; subagents commit only
  on their own branch and never push or touch GitHub. The main agent reviews
  diffs, merges, pushes, and manages issues.
- Never create GitHub repos, never push new branches, and never close/modify
  issues without explicit user instruction.
- `make install` defaults to `PREFIX ?= $(HOME)/.cargo` (user's choice; no
  sudo).
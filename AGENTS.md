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
| `Makefile` | `make install` (defaults to `~/.cargo`, honors `DESTDIR`), `uninstall`, `clean` |

`ratatui-graphics` is currently a **workspace member** of mtmon, but it is a
separate project in waiting: the agreed structure is for it to live in its own
repository and be pinned into mtmon as a **git submodule** at the same path.
The crate has been audited and prepared for that split (see below); the split
itself has **not** been executed yet and requires explicit user approval
because it touches GitHub.

## ratatui-graphics split plan

- **Target repo:** `https://github.com/jfenal/ratatui-graphics` (does not
  exist yet).
- **Arrangement:** git submodule at `ratatui-graphics/`, consumed by mtmon via
  the existing path dependency.
- **Readiness (done):** no path dependencies, no reference to mtmon anywhere
  in the crate except the `repository` field; full public API docs; crate
  README, LICENSE, publish metadata (`keywords`, `categories`, `readme`);
  runnable doctest; verified to build and test standalone outside the
  workspace.

### Split procedure (only with explicit user go-ahead)

1. Create the empty GitHub repo `jfenal/ratatui-graphics` (MIT).
2. Extract the crate's history from mtmon and push it as `main`:

   ```sh
   git subtree split --prefix=ratatui-graphics --branch split/ratatui-graphics
   git push https://github.com/jfenal/ratatui-graphics split/ratatui-graphics:main
   ```

   (A fresh history without extraction is an acceptable fallback for a young
   crate, but ask first.)
3. Replace the directory with the submodule:

   ```sh
   git rm -r ratatui-graphics
   git submodule add https://github.com/jfenal/ratatui-graphics ratatui-graphics
   ```

4. Root `Cargo.toml`: keep `ratatui-graphics = { path = "ratatui-graphics" }`
   and the workspace `members` entry — a submodule path works as a member.
   **Do not** add a `[workspace]` table to the crate's `Cargo.toml` while it
   is a member of mtmon's workspace (cargo rejects that). A lone crate with no
   `[workspace]` key is its own workspace root, so the submodule repo still
   builds standalone.
5. Update the crate's `Cargo.toml` field to
   `repository = "https://github.com/jfenal/ratatui-graphics"`.
6. Push the crate repo **first**, then commit the submodule pointer in mtmon
   (otherwise the pointer references an unpushed commit).
7. Document `git clone --recurse-submodules` in the READMEs once mtmon has
   one (issue #13), and add `submodule update --init` to any future CI (issue
   #12).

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
- While the crate lives inside mtmon (current state), crate changes go through
  normal mtmon branches/commits. After the split, crate changes go through the
  crate's own repository; mtmon only advances the submodule pointer.
- Before committing crate changes, run the standalone check (below) to keep the
  split viable.

## Build and test

Use the **rustup stable** toolchain — the system Fedora rustc (1.100.1) has a
mismatched metadata format that breaks `cargo clippy` with E0514:

```sh
export PATH="$HOME/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin:$PATH"
cargo build && cargo test && cargo clippy --workspace -- -D warnings
```

Gotchas:

- The TUI cannot run from a sandboxed shell: no controlling tty means
  `enable_raw_mode()` fails with ENXIO. Test the live UI through a pty
  (`pty.fork` + `TIOCSWINSZ`); see issue #12 for the harness plan.
- Split simulation (run before committing crate changes):

  ```sh
  rm -rf /tmp/rg-split && cp -r ratatui-graphics /tmp/rg-split
  cd /tmp/rg-split && cargo test && cargo clippy -- -D warnings && cargo publish --dry-run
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
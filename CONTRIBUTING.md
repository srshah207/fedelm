# Contributing to Fedelm

Thank you for helping improve Fedelm!

## Engineering Principles

- **Hexagonal Boundaries:** Keep `crates/domain` strictly free of IO, async runtimes, and HTTP/DB crates. Wire external adapters inside `crates/infra`, orchestration inside `crates/app`, UI state transitions inside `crates/tui`, and CLI parsing inside `crates/cli`.
- **Strict TDD (`Red -> Green -> Refactor`):** Write a failing test first, watch it fail for the expected reason, implement the minimal fix, then refactor with all tests green.
- **Zero Secrets:** Never commit real portal URLs, MAC addresses, passwords, API keys, or tokens. Use RFC/synthetic values such as `00:1A:79:00:00:01`, `https://portal.example.test/server/load.php`, and `https://demo.fedelm.invalid/server/load.php`.
- **Safety Lints:** `#![forbid(unsafe_code)]` and `unwrap_used = "deny"` apply across the entire workspace.
- **Reversible Migrations:** Every SQLite schema change in `crates/infra/src/sqlite_store.rs` must provide reversible `up` and `down` SQL with roundtrip tests.

## Local Setup

1. Install **Rust `1.89+`** (`rustup update stable`).
2. Install **FFmpeg & FFprobe** (needed for media integration tests):
   - macOS: `brew install ffmpeg`
   - Windows: `winget install Gyan.FFmpeg`
   - Linux: `sudo apt install ffmpeg`
3. Optional tools: `cargo-deny`, `gitleaks`, and Charmbracelet `vhs` (only if re-recording `assets/demo.gif`).

## Required Verification Gates

Run these checks before opening a pull request:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo check --workspace --all-targets
cargo run -p app-tui --example render_screenshots
cargo deny check
gitleaks dir --config .gitleaks.toml --no-banner --redact .
```

If your change alters TUI layout or modals, review updated `insta` snapshots and regenerate `assets/screenshots/*.svg` via `cargo run -p app-tui --example render_screenshots`.

## Pull Request Checklist

- Tests cover new behavior and edge cases.
- No new `unsafe` code, no `unwrap()` in production code, and no secrets in argv flags/fixtures/logs.
- All verification gates pass with zero warnings.
- `CHANGELOG.md` updated for user-facing changes.

# Changelog

All notable changes to Fedelm are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/).

## [Unreleased] — Showcase & Launch (Slice 8)

### Added
- Live 60-sample rolling bandwidth `Sparkline` with current/peak throughput readout in `DownloadsView` (amber highlight during AIMD throttling).
- Apple-style shimmer skeleton loaders for initial `Library` catalog and `Inspector` loading states.
- Centered first-run Welcome Card (`Welcome to Fedelm`) with clickable `[ + Add Stalker Portal (n) ]`, `[ Spotlight (Ctrl+K) ]`, and `[ Shortcuts (?) ]` pills.
- `fedelm --demo` offline interactive sandbox (`DemoBackend`) with 2 demo portals, 12 curated sample titles, simulated IDM parallel downloads + AIMD `429` step-down, 5-stage diagnostics, and OpenSubtitles quota preview.
- Vector brand assets (`assets/icon.svg`, `assets/logo-dark.svg`, `assets/logo-light.svg`, `assets/social-preview.svg`), pure-Rust macOS-framed SVG screenshot exporter (`cargo run -p app-tui --example render_screenshots`), 6 real SVG screenshots under `assets/screenshots/`, and Charmbracelet VHS v2 script `docs/demo.tape`.
- Open-source community & packaging files (`LICENSE-MIT`, `LICENSE-APACHE`, `CONTRIBUTING.md`, `SECURITY.md`, `.github/` templates, `dist-workspace.toml`, `.github/workflows/release.yml`, `docs/GITHUB-LAUNCH-KIT.md`).

## [0.2.0] — 2026-12-29

### Added
- VLC-toggleable embedded soft subtitles (`MP4` `mov_text` with `+faststart`, lossless `MKV` `-c:s copy` preserving bitmap tracks).
- OpenSubtitles REST v1 integration with zero-credit key check, RAM-only JWT caching, hostname-only SSRF validation, 24h SQLite cache, and non-fatal fallback policy.
- BOM-first UTF-16/UTF-8 decoding with `encoding_rs` + `chardetng` normalization and cue validation.
- Reversible SQLite `V5` migration (`app_settings`, `subtitle_cache`, download subtitle metadata).
- Clickable `[ Subs (S) ]` pill in `ProvidersView` and `SubtitleSettingsModal` with masked API key and quota readout.
- CLI `config opensubtitles` (`--prompt-api-key`, `--prompt-password`, `--api-key-stdin`, `--password-stdin`, `test --json`) and `subtitles attach` with container auto-detection and mismatch rejection.
- Workspace version sync (`0.2.0`), `--version` flag on `fedelm`, and concise `README.md`.

### Fixed
- Vault rollback on `update_provider` SQLite failure so keychain and DB never diverge.
- Eliminated UI-thread poster double-decode via pre-decoded `Arc<DynamicImage>`.
- Cleaned stale `seg_*.ts` files on invalidated HLS restart.
- Parameterized FFmpeg install hints by OS for deterministic cross-OS snapshots.
- Stripped literal Markdown backticks from `clap` `--help` output and enabled thin LTO + symbol stripping (`~12.22 MiB` release binary).

## [0.1.0] — 2026-12-29

### Added
- Hexagonal Cargo workspace (`app-domain`, `app-infra`, `app-core`, `app-tui`, `app-cli`) with `#![forbid(unsafe_code)]` and `unwrap_used = "deny"`.
- Full Stalker/Ministra device-identity profiles (`MAG250`–`MAG524` + custom), 6-key OS Keyring vault, dynamic `StalkerHttpAdapter`, and 3-tab macOS Preferences modal.
- IDM-style parallel Range/HLS downloader with single-request `GET` + `Range: bytes=0-4095` probe, zero-copy bounded-channel writer actor, and AIMD `429`/`456`/`458`/`503`/`509` step-down.
- Cross-process Pause & Resume with SQLite `V4` `ResumeSpec`, `first_4096_sha1` Direct Range validation, atomic `hls_checkpoint.json`, and startup crash recovery.
- Apple macOS Sequoia-inspired Ratatui `0.30` 3-pane Finder TUI with full mouse `LayoutMap`, Spotlight `Ctrl+K`, Dark/Light/`NO_COLOR` themes, and headless `clap` CLI.

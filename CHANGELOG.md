# Changelog

All notable changes to Fedelm are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/).

## [0.2.4] — 2027-01-01

### Added

- Unified cross-tab pane resizing (`pane_resize`): hover `┃` borders, drag dividers, double-click to reset, and nudge with `[` / `]`, with a consistent `22`-column sidebar across Library, Downloads, and Providers.
- Simplified series download scopes (`Whole Season`, `All Seasons`, `Episodes`) with lazy episode expansion in the modal and `--all-seasons` CLI support.
- Per-provider concurrency gate (`ProviderGate`) with editable `Max Concurrent Jobs (1..=4)` in Provider Preferences (Tab 3 `Auth & Defaults`) and automatic step-down to `1` on `HTTP 403`, plus `backon` single-stream `HTTP 403` retry with fresh `create_link`.
- Pipeline separation between active network downloads and local post-processing (`Semaphore(2)` for subtitles/mux/verify/publish) so the next episode downloads while the previous episode muxes.
- Multi-select checkboxes (`Space` / `a` / click), viewport scrolling (`↓`/`↑`/`PageUp`/`PageDown`/`Home`/`End`/mouse wheel), batch pause/resume/cancel/delete confirmation, `Clr Fail (F)`, and immediate `"Queueing…"` toast feedback in Downloads.

### Fixed

- Fixed movie downloads sending `series=1` instead of `series=0` to `create_link`, preventing Stalker portals from returning episode 1 of an unrelated asset.
- Selected the best available fallback HLS variant when a portal lacks the requested resolution and verified output against `resolved_height`.
- Fixed scrolled click-row hit-testing in Library catalog table and Providers view, sidebar/search focus transitions so arrow keys follow focus, and Inspector word-wrap scrolling.
- Verified `output_path.is_file()` before marking Library items as downloaded on disk.
- Moved toast notifications to bottom-center so Kitty/iTerm2/Sixel poster overlays never clip them.
- Added SQLite `V6` migration moving legacy `(8, 2)` provider defaults to safer `(4, 1)` (4 connections, 1 active stream) while preserving custom settings.

### Changed

- Redesigned the Downloads tab into aligned columns with monochrome status glyphs, right-aligned metrics, calm amber paused states, short HTTP error tags (`403`/`404`/`429`/`458`/`Timeout`), and refreshed snapshots and showcase SVGs.

## [0.2.3] — 2026-12-31

### Added

- External local player launch (`p` key and clickable `▶ Play (p)` button) for local verified downloads and live streams (`vlc` -> `mpv` -> `iina` -> OS default; `explorer.exe` on Windows to avoid `cmd /c start` splitting query strings).
- Provider HLS `.m3u8` subtitle (`#EXT-X-MEDIA:TYPE=SUBTITLES`) parsing, WebVTT segment merging, and non-fatal muxing into downloaded MP4/MKV files (counted as covered in `Fallback` mode so redundant OpenSubtitles downloads are skipped).
- Live-stream subtitle attachment (`vlc --sub-file` / `--input-slave`, `mpv --sub-file`, `iina --args --mpv-sub-files`) from provider sidecars and OpenSubtitles REST v1 with a 6-second non-fatal timeout and `.m3u8` language peeking.

### Fixed

- Resolved relative and alternate Stalker poster fields (`screenshot_uri`, `screenshot`, `pic`, `poster`, `poster_uri`, `cover`, `logo`) against the portal base URL and cached failed poster URLs so broken artwork stops retrying and renders `[ No Poster ]`.
- Resolved movie file rows via `get_ordered_list(movie_id, 0, 0)` first (with single-file playback fallback for 4K streams and verbatim `vod.cmd` fallback via `protocol = "hls"`), fixing `invalid create_link URL: empty command` on modern Stalker/Ministra portals.
- Used the currently selected season in the Series Outline (and gathered checked episodes across all loaded seasons) when opening the download modal instead of hardcoding the first season.

### Changed

- Maximized artwork in the three-pane Library layout (`22 / Min(46) / 52` columns, borderless `54%` height `Resize::Fit` poster in the Inspector) and trimmed catalog `Added` dates to `YYYY-MM-DD`.
- Refreshed visual regression snapshots and regenerated showcase SVGs.

## [0.2.2] — 2026-12-30

### Fixed

- Raised VOD hierarchy pagination safety cap (`50 -> 300` pages), requested `max_page_items=100`, and fetched remaining pages concurrently (`buffer_unordered(4)`) so long series with 2,000+ episodes load cleanly on 14-item-per-page Stalker portals.
- Computed catalog `has_more` using server-reported `max_page_items` instead of assuming requested `page_size` so Library pagination no longer stops early on clamped portals.
- Handled `CategoriesLoaded`, `CatalogPageLoaded`, `SeasonsLoaded`, `EpisodesLoaded`, and `FilesLoaded` errors in the TUI reducer so `is_loading` clears and error toasts display instead of spinning forever.
- Replaced hardcoded `"Loading seasons..."` empty text in `series_tree` with distinct loading, error, and empty states.

## [0.2.1] — 2026-12-29

### Added

- Embedded multi-resolution Win32 icon (`assets/fedelm.ico`, 16/32/48/256 px) and `VERSIONINFO` metadata (`ProductName`, `FileDescription`, `ProductVersion`, `FileVersion`) via `winresource`.
- Enterprise Windows PowerShell installer (`irm ... | iex`): preserves `REG_EXPAND_SZ` user `PATH`, updates live session `$env:Path`, broadcasts `WM_SETTINGCHANGE`, registers `App Paths\fedelm.exe` (`Win+R -> fedelm`), and registers Windows Settings -> Installed Apps.
- Hardened POSIX installer (`fedelm-installer.sh`) with idempotent shell profile management (`zsh`/`bash`/`profile`/`fish`) and `/usr/local/bin` symlink support.
- Install-source-aware `fedelm uninstall [--purge] [--yes]` cleaning PATH, Windows registry keys, optional user data/keyring credentials (`--purge`), and the running executable via `self-replace`.
- Native per-user WiX Windows `.msi` installer (`packaging/msi/fedelm.wxs`) published alongside archives, checksums, and script installers on every `v*` tag.

### Changed

- Bumped workspace version to `0.2.1` and standardized single-line `irm ... | iex` installation docs without `--demo` clutter (`--demo` remains available internally as a hidden flag).

## [Unreleased] — Brand Polish, Auto-Updater & Release Automation (Slice 9)

### Added

- Install-source-aware auto-updater (`fedelm update [--check] [--version <TAG>] [--yes] [--force] [--json]`) with SemVer comparison, HTTPS GitHub host validation, SHA-256 verification before extraction, traversal-safe unpacking, and atomic `self-replace` swap.
- Non-blocking 24h-cached TUI update check (`--no-update-check` / `FEDELM_NO_UPDATE_CHECK=1`, disabled in `--demo` and `TestBackend`) rendering a subtle clickable `↑ vX.Y.Z` titlebar pill.
- Automated cross-OS release packaging (`dist-workspace.toml` pinned to `cargo-dist 0.34.0`, `.github/release.yml`, 5-target release workflow, `[package.metadata.binstall]`, Scoop manifest & workflow, and WinGet release workflow).
- Automated brand-purge guard test covering `README.md`, `docs/GITHUB-LAUNCH-KIT.md`, and `assets/**/*.svg`.

### Changed

- Renamed theme/palette labels to original terminology (`Studio Dark` / `Studio Light`, `Command Palette (Ctrl+K)`, `Multi-stream parallel engine`, `Three-pane spatial workspace`) and regenerated all SVG brand & screenshot assets.

## [0.2.0] — 2026-12-29

### Added

- Live 60-sample rolling bandwidth `Sparkline` with current/peak throughput readout in `DownloadsView`.
- Shimmer skeleton loaders for initial `Library` catalog and `Inspector` loading states plus first-run Welcome Card (`Welcome to Fedelm`).
- `fedelm --demo` offline interactive sandbox (`DemoBackend`) with 2 demo portals, 12 curated sample titles, simulated parallel downloads + adaptive `429` step-down, 5-stage diagnostics, and OpenSubtitles quota preview.
- VLC-toggleable embedded soft subtitles (`MP4` `mov_text` with `+faststart`, lossless `MKV` `-c:s copy` preserving bitmap tracks).
- OpenSubtitles REST v1 integration with zero-credit key check, RAM-only JWT caching, hostname-only SSRF validation, 24h SQLite cache, and non-fatal fallback policy.
- BOM-first UTF-16/UTF-8 decoding with `encoding_rs` + `chardetng` normalization and cue validation.
- Reversible SQLite `V5` migration (`app_settings`, `subtitle_cache`, download subtitle metadata).
- Clickable `[ Subs (S) ]` pill in `ProvidersView` and `SubtitleSettingsModal` with masked API key and quota readout.
- CLI `config opensubtitles` (`--prompt-api-key`, `--prompt-password`, `--api-key-stdin`, `--password-stdin`, `test --json`) and `subtitles attach` with container auto-detection and mismatch rejection.
- Pure-Rust macOS-framed SVG screenshot exporter (`cargo run -p app-tui --example render_screenshots`) and Charmbracelet VHS v2 script `docs/demo.tape`.

### Fixed

- Vault rollback on `update_provider` SQLite failure so keychain and DB never diverge.
- Eliminated UI-thread poster double-decode via pre-decoded `Arc<DynamicImage>`.
- Cleaned stale `seg_*.ts` files on invalidated HLS restart.
- Parameterized FFmpeg install hints by OS for deterministic cross-OS snapshots.
- Enabled `--version`, stripped literal Markdown backticks from `clap` `--help` output, and enabled thin LTO + symbol stripping.

## [0.1.0] — 2026-12-29

### Added

- Hexagonal Cargo workspace (`app-domain`, `app-infra`, `app-core`, `app-tui`, `app-cli`) with `#![forbid(unsafe_code)]` and `unwrap_used = "deny"`.
- Full Stalker/Ministra device-identity profiles (`MAG250`–`MAG524` + custom), 6-key OS Keyring vault, dynamic `StalkerHttpAdapter`, and 3-tab Preferences modal.
- Multi-stream parallel Range/HLS downloader with single-request `GET` + `Range: bytes=0-4095` probe, zero-copy bounded-channel writer actor, and AIMD `429`/`456`/`458`/`503`/`509` step-down.
- Cross-process Pause & Resume with SQLite `V4` `ResumeSpec`, `first_4096_sha1` Direct Range validation, atomic `hls_checkpoint.json`, and startup crash recovery.
- Ratatui `0.30` three-pane spatial workspace with full mouse `LayoutMap`, Command Palette (`Ctrl+K`), Studio Dark/Light/`NO_COLOR` themes, and headless `clap` CLI.

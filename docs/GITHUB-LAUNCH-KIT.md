# GitHub Launch Kit — Fedelm

Copy-paste ready metadata, release runbook, and announcement copy for **srshah207/fedelm**.

## 1. Repository Description (143 / 160 chars)

```text
Fast, quiet Stalker & Ministra VOD studio in Rust — 16-stream parallel engine, crash-proof resume, OS secret vault, soft subtitles & auto-update.
```

## 2. Exact 20 GitHub Topics

`rust`, `tui`, `ratatui`, `cli`, `terminal`, `iptv`, `stalker-portal`, `ministra`, `downloader`, `parallel-downloader`, `hls`, `ffmpeg`, `subtitles`, `opensubtitles`, `vlc`, `mp4`, `mkv`, `macos`, `cross-platform`, `sqlite`

## 3. One-Line `gh` CLI Setup Command

```bash
gh repo edit srshah207/fedelm \
  --description "Fast, quiet Stalker & Ministra VOD studio in Rust — 16-stream parallel engine, crash-proof resume, OS secret vault, soft subtitles & auto-update." \
  --add-topic rust,tui,ratatui,cli,terminal,iptv,stalker-portal,ministra,downloader,parallel-downloader,hls,ffmpeg,subtitles,opensubtitles,vlc,mp4,mkv,macos,cross-platform,sqlite
```

## 4. Release & Package-Manager Runbook (`v0.2.1`)

1. Optional repository secrets (**Settings -> Secrets and variables -> Actions**):
   - `HOMEBREW_TAP_TOKEN` — PAT with `repo` access to `srshah207/homebrew-tap` (also set `tap = "srshah207/homebrew-tap"` in `dist-workspace.toml` once the tap repo exists).
   - `SCOOP_TOKEN` — PAT with `repo` access to `srshah207/scoop-bucket` for `.github/workflows/publish-scoop.yml`.
   - `WINGET_TOKEN` — PAT with `public_repo` scope for `.github/workflows/publish-winget.yml` (skipped automatically when unset).
2. Cut and push the release tag:

```bash
git tag v0.2.1
git push origin v0.2.1
```

GitHub Actions builds all 5 targets (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`), emits `.tar.gz`/`.zip` + `.sha256` checksums, and publishes the categorized Release page using `.github/release.yml`.

## 5. Social Preview PNG Export (`1280x640`)

Upload under **Settings -> General -> Social preview**:

```bash
resvg --width 1280 --height 640 assets/social-preview.svg assets/social-preview.png
```

## 6. Record Animated Demo GIF (Optional)

```bash
vhs docs/demo.tape
```

## 7. `ratatui/awesome-ratatui` PR Entry

Add under **Media & Entertainment** (alphabetical order):

```markdown
- [Fedelm](https://github.com/srshah207/fedelm) - Quiet three-pane Stalker/Ministra IPTV VOD studio with 16-stream parallel downloader, live bandwidth Sparkline, crash-proof resume, OS secret vault, soft subtitles, and SHA-256-verified auto-updater.
```

## 8. `r/rust` / `r/commandline` Showcase Post

**Title:** `Fedelm v0.2.0 — Quiet Stalker/Ministra VOD studio & 16-stream parallel engine in Rust (Ratatui 0.30, #![forbid(unsafe_code)], --demo)`

**Body:**

> Built **Fedelm**, a cross-OS (macOS, Windows, Linux) terminal workspace and headless CLI for Stalker/Ministra IPTV VOD catalogs.
>
> **Try it in 5 seconds (zero network, DB, or credentials):**
>
> ```bash
> cargo install --path crates/cli
> fedelm --demo
> ```
>
> **Engineering highlights:**
>
> - **Hexagonal workspace** (`app-domain`, `app-infra`, `app-core`, `app-tui`, `app-cli`) with `#![forbid(unsafe_code)]`, `unwrap_used = "deny"`, and comprehensive TDD coverage (`rstest`, `proptest`, `wiremock`, `insta`, real `ffmpeg`/`ffprobe`).
> - **Ratatui 0.30 Studio UI:** Three-pane spatial workspace, full mouse `LayoutMap`, `Ctrl+K` Command Palette, Studio Dark/Light/`NO_COLOR` themes, shimmer skeletons, and a live 60-sample bandwidth `Sparkline`.
> - **Multi-stream parallel engine:** Single `GET` + `Range: bytes=0-4095` probe (avoids burning one-time `HEAD` tokens), dynamic work-stealing byte chunks, bounded-channel single-writer offset actor (zero double-disk merge), and AIMD `429`/`456`/`458` step-down.
> - **Crash-proof Pause & Resume:** Persists secret-free `ResumeSpec` in SQLite (`V5` reversible `up/down` migrations), validates Direct Range via `total_bytes + first_4096_sha1`, and resumes HLS via atomic `hls_checkpoint.json`.
> - **VLC-toggleable soft subtitles:** MP4 `mov_text` & lossless MKV `-c:s copy`, BOM-first UTF-16 + `chardetng`, OpenSubtitles REST v1 with zero-credit key check and RAM-only JWT caching.
> - **Install-source-aware auto-updater:** `fedelm update` detects Homebrew/WinGet/Scoop/Cargo installs cleanly and verifies SHA-256 before extraction + `self-replace` swap.
> - **Security-first:** 8-key OS vault (`keyring`), dual credential-isolated `reqwest` clients, zero secret CLI argv flags, `gitleaks` + `cargo-deny` clean.
>
> Every screenshot in the README is rendered directly from `app_tui::render(...)` on `TestBackend` via a zero-dep pure-Rust SVG exporter (`cargo run -p app-tui --example render_screenshots`).
>
> Repo: `https://github.com/srshah207/fedelm`

## 9. `Show HN` Template

**Title:** `Show HN: Fedelm – Three-pane Rust TUI for Stalker VOD with parallel resume`

**First comment:**

> I got tired of brittle single-threaded Stalker scripts that hardcoded `MAG250`, leaked MAC addresses into shell history, and restarted 4 GB downloads from zero on any hiccup.
>
> Fedelm (`v0.2.0`, MIT/Apache-2.0) is a single ~12.5 MiB stripped Rust binary combining a three-pane terminal studio (`ratatui 0.30`) and a headless `clap` CLI. Try it immediately with `fedelm --demo` — zero portal URL, database, or keyring touched.
>
> Favorite engineering details:
>
> 1. **Single-request Range probe + zero-copy offset writer actor** (no double-disk chunk merge and no wasted `HEAD` token).
> 2. **AIMD concurrency step-down** on HTTP `429`/`456`/`458` paired with a live 60-sample `Sparkline` and 32-slot chunk bar.
> 3. **Crash-proof Pause/Resume** using `total_bytes + first_4096_sha1` when IPTV mirrors omit or rotate `ETag`s.
> 4. **Install-source-aware updater** (`fedelm update`) verifying SHA-256 strictly before extracting archives and swapping atomically via `self-replace`.
> 5. **Security split:** 8 secrets live in the OS vault (`keyring`), session tokens stay RAM-only, HTTP clients carry zero cross-domain credentials, and `#![forbid(unsafe_code)]` is enabled workspace-wide.
>
> Built purely as a general-purpose Stalker/Ministra client and media utility (ships with no media, playlists, or DRM bypass). Happy to answer questions about the Ratatui architecture, SVG screenshot renderer, or updater design!

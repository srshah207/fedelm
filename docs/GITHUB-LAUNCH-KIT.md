# GitHub Launch Kit — Fedelm

Copy-paste ready metadata, setup commands, and announcement posts for launching **Fedelm** publicly.

## 1. Repository Description (145 / 160 chars)

```text
Apple-native Rust TUI & CLI for Stalker/Ministra IPTV VOD — IDM parallel downloader, cross-process resume, OS Keychain vault & VLC soft subtitles.
```

## 2. Exact 20 GitHub Topics

`rust`, `tui`, `ratatui`, `cli`, `terminal`, `iptv`, `stalker-portal`, `ministra`, `downloader`, `parallel-downloader`, `hls`, `ffmpeg`, `subtitles`, `opensubtitles`, `vlc`, `mp4`, `mkv`, `macos`, `cross-platform`, `sqlite`

## 3. One-Line `gh` CLI Setup Command

Replace `srshah207/fedelm` with your GitHub slug:

```bash
gh repo edit srshah207/fedelm \
  --description "Apple-native Rust TUI & CLI for Stalker/Ministra IPTV VOD — IDM parallel downloader, cross-process resume, OS Keychain vault & VLC soft subtitles." \
  --add-topic rust,tui,ratatui,cli,terminal,iptv,stalker-portal,ministra,downloader,parallel-downloader,hls,ffmpeg,subtitles,opensubtitles,vlc,mp4,mkv,macos,cross-platform,sqlite
```

## 4. Social Preview PNG Export (`1280x640`)

Upload the generated PNG in **GitHub -> Settings -> General -> Social preview**:

```bash
# Option A: resvg (pure Rust)
resvg --width 1280 --height 640 assets/social-preview.svg assets/social-preview.png

# Option B: librsvg / rsvg-convert
rsvg-convert -w 1280 -h 640 assets/social-preview.svg -o assets/social-preview.png

# Option C: Inkscape
inkscape assets/social-preview.svg --export-type=png --export-width=1280 --export-height=640 --export-filename=assets/social-preview.png
```

## 5. Record Animated Demo GIF (Optional)

```bash
vhs docs/demo.tape
```

Once generated, embed `<img src="assets/demo.gif" alt="Fedelm interactive demo" width="100%">` directly under the hero screenshot in `README.md`.

## 6. `ratatui/awesome-ratatui` PR Entry

Add under **Media & Entertainment** (alphabetical order):

```markdown
- [Fedelm](https://github.com/srshah207/fedelm) - Apple-native-feel Stalker/Ministra IPTV VOD studio with IDM-style parallel downloader, live bandwidth Sparkline, cross-process Pause/Resume, OS Keychain vault, and VLC soft subtitles.
```

## 7. `r/rust` / `r/commandline` Showcase Post

**Title:** `Fedelm v0.2.0 — Apple-native Stalker IPTV VOD TUI & IDM parallel downloader in Rust (Ratatui 0.30, #![forbid(unsafe_code)], interactive --demo)`

**Body:**

> Built **Fedelm**, a cross-OS (macOS, Windows, Linux) TUI and headless CLI for Stalker/Ministra IPTV VOD catalogs designed to feel like a calm native macOS app in the terminal.
>
> **Try it in 5 seconds (zero network, DB, or credentials):**
>
> ```bash
> cargo install --path crates/cli
> fedelm --demo
> ```
>
> **Engineering highlights:**
> - **Hexagonal workspace** (`app-domain`, `app-infra`, `app-core`, `app-tui`, `app-cli`) with `#![forbid(unsafe_code)]`, `unwrap_used = "deny"`, and 270+ tests (`rstest`, `proptest`, `wiremock`, `insta`, real `ffmpeg`/`ffprobe`).
> - **Ratatui 0.30 Apple Sequoia UI:** 3-pane Finder layout, full mouse `LayoutMap`, `Ctrl+K` Spotlight fuzzy palette, Dark/Light/`NO_COLOR` themes, shimmer skeletons, and a live 60-sample bandwidth `Sparkline`.
> - **IDM-style parallel engine:** Single `GET` + `Range: bytes=0-4095` probe (never burns one-time `HEAD` tokens), dynamic work-stealing byte chunks, bounded-channel single-writer offset actor (zero double-disk merge), and AIMD `429`/`456`/`458` step-down.
> - **Cross-process Pause & Resume:** Persists secret-free `ResumeSpec` in SQLite (`V5` reversible `up/down` migrations), validates Direct Range via `total_bytes + first_4096_sha1` (handles missing/rotating `ETag`s), and resumes HLS via atomic `hls_checkpoint.json`.
> - **VLC-toggleable soft subtitles:** MP4 `mov_text` & lossless MKV `-c:s copy`, BOM-first UTF-16 + `chardetng`, OpenSubtitles REST v1 with zero-credit key check and RAM-only JWT caching.
> - **Security-first:** 8-key OS Keyring vault, dual credential-isolated `reqwest` clients, zero secret CLI argv flags, `gitleaks` + `cargo-deny` clean.
>
> Note: Every screenshot in the README is rendered straight from `app_tui::render(...)` on `TestBackend` via a zero-dep pure-Rust SVG exporter (`cargo run -p app-tui --example render_screenshots`).
>
> Repo: `https://github.com/srshah207/fedelm` — feedback and PRs welcome!

## 8. `Show HN` Template

**Title:** `Show HN: Fedelm – macOS-style Rust TUI for Stalker VOD with IDM parallel downloads`

**First comment:**

> I got tired of brittle single-threaded Stalker scripts that hardcoded `MAG250`, leaked MAC addresses into shell history, and restarted 4 GB downloads from zero on any hiccup.
>
> Fedelm (`v0.2.0`, MIT/Apache-2.0) is a single 12.2 MiB stripped Rust binary with both a 3-pane Finder-style TUI (`ratatui 0.30`) and a headless `clap` CLI. You can poke around immediately with `fedelm --demo` — no portal URL, database, or keyring touched.
>
> Favorite technical details:
> 1. **Single-request Range probe + zero-copy offset writer actor** (avoids double-disk chunk merges and one-time token loss on `HEAD`).
> 2. **AIMD concurrency step-down** on HTTP `429`/`456`/`458` with a live 60-sample `Sparkline` and 32-slot chunk bar.
> 3. **Cross-process Pause/Resume** using `total_bytes + first_4096_sha1` when IPTV CDNs omit or rotate `ETag`s.
> 4. **Security split:** 8 secrets live in the OS Keyring (`keyring`), bearer/JWT tokens stay RAM-only, media/subtitle HTTP clients carry zero portal credentials, and `#![forbid(unsafe_code)]` is enabled workspace-wide.
>
> Built purely as a general-purpose Stalker/Ministra client and media utility (ships with no media, playlists, or DRM bypass). Happy to answer questions about the Ratatui architecture, pure-Rust SVG screenshot exporter, or parallel downloader!

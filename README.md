<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg#gh-dark-mode-only">
    <source media="(prefers-color-scheme: light)" srcset="assets/logo-light.svg#gh-light-mode-only">
    <img alt="Fedelm" src="assets/logo-dark.svg" width="460">
  </picture>

  <p><strong>A fast, quiet Stalker &amp; Ministra VOD studio for your terminal — built in Rust with a 16-stream parallel engine, crash-proof resume, OS secret vault, and soft subtitles.</strong></p>

  <p>
    <img alt="Rust 1.89+" src="https://img.shields.io/badge/Rust-1.89%2B-orange?style=flat-square&amp;logo=rust">
    <img alt="Version v0.2.0" src="https://img.shields.io/badge/version-v0.2.0-0A84FF?style=flat-square">
    <img alt="License MIT OR Apache-2.0" src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-30D158?style=flat-square">
    <img alt="Zero Unsafe Code" src="https://img.shields.io/badge/unsafe-0%20(%23!%5Bforbid%5D)-30D158?style=flat-square">
    <img alt="Cross-OS" src="https://img.shields.io/badge/OS-macOS%20%7C%20Windows%20%7C%20Linux-5AC8FA?style=flat-square">
  </p>

  <p>
    <a href="#try-it-in-5-seconds">Try Demo</a> ·
    <a href="#why-fedelm">Features</a> ·
    <a href="#screenshots">Screenshots</a> ·
    <a href="#installation">Install</a> ·
    <a href="#updates">Update</a> ·
    <a href="#headless-cli">CLI</a> ·
    <a href="#security">Security</a>
  </p>
</div>

---

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/hero-library-dark.svg#gh-dark-mode-only">
    <source media="(prefers-color-scheme: light)" srcset="assets/screenshots/hero-library-light.svg#gh-light-mode-only">
    <img alt="Fedelm three-pane spatial workspace" src="assets/screenshots/hero-library-dark.svg" width="100%">
  </picture>
  <p><sub>Generated straight from Fedelm&apos;s live Ratatui 0.30 interface via <code>cargo run -p app-tui --example render_screenshots</code>.</sub></p>
</div>

## Try It in 5 Seconds

No portal URL, MAC address, database, or keyring needed. Launch the built-in offline sandbox:

```bash
cargo install --path crates/cli
fedelm --demo
```

Explore 2 sample portals, 12 curated titles, the Command Palette (`Ctrl+K`), series trees, live 5-stage connection diagnostics, simulated OpenSubtitles quota (`18/20 left today`), and an animated multi-stream download cycling a live throughput `Sparkline` and adaptive `429` step-down with working Pause (`p`) / Resume (`r`).

> **Record an animated GIF demo:** Run `vhs docs/demo.tape` (Charmbracelet VHS v2) to produce `assets/demo.gif`.

## Why Fedelm?

| Capability | Fedelm (`v0.2.0`) | Typical Python / CLI Stalker Scripts |
|---|---|---|
| **Workspace UX** | Three-pane spatial workspace, full mouse support, Command Palette (`Ctrl+K`), Studio Dark/Light themes, shimmer skeletons | Flags only; stalls on large catalogs |
| **Parallel Engine** | Up to 16 work-stealing byte streams, zero-copy offset writer actor, adaptive `429`/`456`/`458` step-down, live `Sparkline` | Sequential streams or fixed batches |
| **Crash-Proof Resume** | Cross-process SQLite `ResumeSpec`, `first_4096_sha1` Direct Range validation, atomic `hls_checkpoint.json` | Restarts from `0%` after crash/close |
| **Device Identity** | 3-tab Preferences sheet (`MAG250`–`MAG524` + custom), 6-key OS vault, live 5-stage diagnostic pipeline | Hardcoded `MAG250` headers |
| **Soft Subtitles** | VLC-toggleable tracks (`mov_text` MP4 / lossless MKV), BOM-first UTF-16 + `chardetng`, OpenSubtitles REST v1 | None or burned-in transcode |
| **Security & Updates** | OS secret vault (`keyring`), RAM-only tokens, credential-isolated HTTP clients, `#![forbid(unsafe_code)]`, `fedelm update` | Plaintext config, `.env`, or argv flags |

## Screenshots

### Multi-Stream Parallel Engine, Live Sparkline & Resume

Rolling 60-sample bandwidth `Sparkline`, 32-slot parallel chunk bar, adaptive `429` throttle notices, paused resumable jobs, and verified completed tracks:

![Fedelm Downloads tab with live bandwidth sparkline and parallel chunk bar](assets/screenshots/downloads-parallel-sparkline-dark.svg)

### Device Identity & Live 5-Stage Diagnostics

Three-tab Preferences modal keeping hardware identifiers masked in the OS vault, paired with a live 5-stage diagnostic modal (`URL -> Reachability -> Handshake -> Profile -> Catalog`):

![Fedelm Device Identity Preferences modal](assets/screenshots/device-identity-modal-dark.svg)

![Fedelm 5-stage live Test Connection modal](assets/screenshots/test-connection-live-dark.svg)

<details>
<summary><strong>Soft Subtitles &amp; OpenSubtitles Studio</strong></summary>

<br>

Configure `MP4 (mov_text)` vs lossless `MKV`, fallback policy (`off` / `provider` / `fallback` / `both`), preferred languages (e.g., `eng,hin`), masked OpenSubtitles API key, and zero-credit connectivity check:

![Fedelm OpenSubtitles and soft subtitle settings modal](assets/screenshots/palette-and-subtitles-dark.svg)

</details>

## Installation

### Prerequisites

`ffmpeg` and `ffprobe` are required only for downloading, remuxing, and subtitle attachment (browse, search, and diagnostics work without them):

- **macOS:** `brew install ffmpeg`
- **Windows:** `winget install Gyan.FFmpeg`
- **Linux (Debian/Ubuntu):** `sudo apt install ffmpeg`

### Install Fedelm

Prebuilt release binaries for **macOS (Apple Silicon & Intel)**, **Windows x64**, and **Linux (x64 & ARM64)** are published on GitHub Releases with SHA-256 checksums and SLSA build provenance:

```bash
# Shell installer (macOS / Linux)
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/srshah207/fedelm/releases/latest/download/fedelm-installer.sh | sh

# Cargo Binstall (prebuilt binary from GitHub Releases)
cargo binstall --git https://github.com/srshah207/fedelm fedelm

# Build from source (Rust 1.89+)
cargo install --path crates/cli
```

```powershell
# PowerShell installer (Windows)
powershell -ExecutionPolicy Bypass -c "[Net.ServicePointManager]::SecurityProtocol = 'Tls12'; irm https://github.com/srshah207/fedelm/releases/latest/download/fedelm-installer.ps1 | iex"
```

Package manager manifests are included for Homebrew, WinGet, and Scoop (`dist-workspace.toml`, `packaging/scoop/fedelm.json`, `.github/workflows/publish-*.yml`).

## Updates

Fedelm includes an install-source-aware, SHA-256-verified auto-updater:

```bash
# Check without changing anything
fedelm update --check

# Download, verify SHA-256 before extracting, and swap safely
fedelm update
```

If installed via Homebrew, WinGet, Scoop, or Cargo, `fedelm update` prints the exact package-manager upgrade command instead of overwriting managed files. The TUI checks once every 24 hours in the background and shows a subtle `↑ vX.Y.Z` pill in the top bar (opt out with `--no-update-check` or `FEDELM_NO_UPDATE_CHECK=1`; always disabled in `--demo`).

## TUI Shortcuts

| Scope | Keys | Action |
|---|---|---|
| **Global** | `1` / `2` / `3` | Library, Downloads, Providers tabs |
| **Global** | `Tab` / `Shift+Tab` | Cycle pane focus (Sidebar / Main / Inspector) |
| **Global** | `Ctrl+K` / `Alt+T` / `?` / `q` | Command Palette, Studio Dark/Light theme, Help, Quit |
| **Library** | `/` / `s` / `S` / `i` | Search, cycle sort, reverse sort, toggle Inspector |
| **Library** | `Enter` / `Space` / `d` | Drill into series, multi-select episodes, Download modal |
| **Providers** | `n` / `e` / `t` / `u` / `S` / `x` | Add, Edit, Test (5-stage), Set Active, Subs settings, Delete |
| **Downloads** | `p` / `r` / `c` / `X` / `C` | Pause, Resume, Cancel (keep partial), Discard, Clear Completed |

Use `--memory-secrets` for RAM-only secrets (ideal over SSH/headless hosts) and `--db-path <PATH>` to override the SQLite file location.

## Headless CLI

All examples use synthetic placeholder values only — secrets are never accepted via CLI argv flags:

```bash
# Add a provider with secrets piped via stdin JSON
echo '{"mac":"00:1A:79:00:00:01"}' | fedelm providers add \
  --name "Living Room" --url "https://portal.example.test/server/load.php" \
  --preset mag524 --secrets-json-stdin

# Inspect, switch, and diagnose providers
fedelm providers list --json
fedelm providers test "Living Room" --json
fedelm providers use "Living Room"

# Search, inspect, and download with soft subtitles
fedelm search "Orbital Signal" --sort rating --desc --json
fedelm get "Orbital Signal" --json
fedelm list "Orbital Signal" --season 1 --json
fedelm download "Orbital Signal" --quality 1080 --connections 8 --container mp4 --subs fallback --sub-lang eng,hin

# Manage persisted jobs across restarts
fedelm downloads list --json
fedelm downloads resume --all
fedelm downloads discard <JOB_UUID> --yes

# Configure OpenSubtitles interactively (hidden TTY prompt) & run zero-credit check
fedelm config opensubtitles --enabled true --policy fallback --languages eng,hin --prompt-api-key
fedelm config opensubtitles test --json

# Soft-mux VLC-toggleable subtitles into an existing local MP4/MKV (auto-detects container)
fedelm subtitles attach ./demo.mp4 --title "Demo Film" --lang eng
```

Toggle embedded tracks in VLC via **Subtitle -> Sub Track** or press `V`.

## Architecture

```mermaid
flowchart LR
  CLI["app-cli (fedelm binary, DemoBackend, clap, update)"] --> TUI["app-tui (TEA/MVU, Ratatui 0.30, Sparkline, SVG Export)"]
  CLI --> CORE["app-core (Provider, Catalog, Tester, Download, Subtitle)"]
  TUI --> CORE
  CORE --> DOMAIN["app-domain (Zero IO: Value Objects, Ports, HLS, Subtitles, Update)"]
  INFRA["app-infra (SQLite V5, OS Keyring, Dual reqwest, Parallel Engine, FFmpeg, Updater)"] --> DOMAIN
  CLI --> INFRA
```

## Security

- **`#![forbid(unsafe_code)]`** and `unwrap_used = "deny"` enforced workspace-wide.
- **8-Key OS Vault (`keyring`):** Stores 6 per-provider secrets (`mac`, `password`, `serial_number`, `device_id`, `device_id2`, `signature`) plus 2 OpenSubtitles secrets (`api_key`, `password`) in macOS Keychain, Windows Credential Manager, or Linux Secret Service. SQLite stores non-secret metadata and boolean flags only.
- **RAM-Only Tokens:** Stalker bearer tokens and OpenSubtitles JWTs live strictly in memory (`secrecy::SecretString`).
- **Dual Credential Isolation:** Media CDN, OpenSubtitles subtitle downloads, and release updater requests run on separate credential-free HTTP clients.
- **Verified Self-Updates:** Archive SHA-256 digests are checked strictly before extraction; archive entries reject path traversal (`..`) and symlinks.
- **No Secret Argv Flags:** `--mac`, `--password`, `--sn`, `--device-id`, `--device-id2`, `--signature`, and `--api-key` are rejected by `clap`.

Run the optional live OS Keyring smoke test manually (writes and deletes temporary entries under your user account):

```bash
cargo test --offline -p app-infra --test secret_store_tests os_keyring_live_roundtrip_smoke -- --ignored
```

## License & Disclaimer

Dual-licensed under **MIT** ([LICENSE-MIT](LICENSE-MIT)) or **Apache-2.0** ([LICENSE-APACHE](LICENSE-APACHE)) at your option.

> **Disclaimer:** Fedelm is a general-purpose Stalker/Ministra VOD client and media utility. It ships with no media content, no playlists, and no provider credentials, and does not bypass DRM or encryption. Users are responsible for complying with their provider&apos;s terms of service and applicable local laws.

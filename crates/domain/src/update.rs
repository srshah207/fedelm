//! WHAT: Pure `SemVer` comparison, install-source detection, SHA-256 parsing, and URL guards.
//! WHY:  Keeps auto-update policy deterministic and testable without network or filesystem IO.
//! FLOW: Release metadata -> `is_newer_version` + `validate_release_asset_url` -> `parse_sha256_manifest`.

use std::path::Path;

use jiff::Timestamp;
use semver::Version;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::DomainError;
use crate::value_objects::MediaUrl;

pub const DEFAULT_UPDATE_REPO: &str = "srshah207/fedelm";
pub const UPDATE_CHECK_CACHE_KEY: &str = "update_check";

/// Indicates how the running `fedelm` executable was installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallMethod {
    Standalone,
    CargoDist,
    Homebrew,
    WinGet,
    Scoop,
    Cargo,
}

impl InstallMethod {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standalone => "standalone",
            Self::CargoDist => "cargo_dist",
            Self::Homebrew => "homebrew",
            Self::WinGet => "winget",
            Self::Scoop => "scoop",
            Self::Cargo => "cargo",
        }
    }

    #[must_use]
    pub const fn is_package_managed(self) -> bool {
        matches!(
            self,
            Self::Homebrew | Self::WinGet | Self::Scoop | Self::Cargo
        )
    }

    #[must_use]
    pub const fn upgrade_command(self) -> &'static str {
        match self {
            Self::Homebrew => "brew upgrade fedelm",
            Self::WinGet => "winget upgrade srshah207.Fedelm",
            Self::Scoop => "scoop update fedelm",
            Self::Cargo => "cargo binstall fedelm",
            Self::Standalone | Self::CargoDist => "fedelm update",
        }
    }
}

/// Persisted 24h update-check cache stored in SQLite `app_settings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheckCache {
    pub last_checked_at: Timestamp,
    pub latest_version: Option<String>,
    pub release_url: Option<String>,
}

/// Expected archive and binary naming for a target triple and tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAssetPlan {
    pub target: String,
    pub version_tag: String,
    pub archive_name: String,
    pub checksum_name: String,
    pub binary_name: String,
}

impl ReleaseAssetPlan {
    #[must_use]
    pub fn for_target(target: &str, version_tag: &str) -> Self {
        let is_windows = target.contains("windows");
        let ext = if is_windows { "zip" } else { "tar.gz" };
        let archive_name = format!("fedelm-{version_tag}-{target}.{ext}");
        let checksum_name = format!("{archive_name}.sha256");
        let binary_name = if is_windows { "fedelm.exe" } else { "fedelm" };
        Self {
            target: target.to_owned(),
            version_tag: version_tag.to_owned(),
            archive_name,
            checksum_name,
            binary_name: binary_name.to_owned(),
        }
    }
}

/// Detects the installation manager from executable path markers or a `cargo-dist` receipt.
#[must_use]
pub fn detect_install_method(exe_path: &Path, has_dist_receipt: bool) -> InstallMethod {
    let norm = exe_path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    if norm.contains("/cellar/") || norm.contains("/homebrew/") || norm.contains("/linuxbrew/") {
        return InstallMethod::Homebrew;
    }
    if norm.contains("/microsoft/winget/") || norm.contains("/windowsapps/") {
        return InstallMethod::WinGet;
    }
    if norm.contains("/scoop/apps/") || norm.contains("/scoop/shims/") {
        return InstallMethod::Scoop;
    }
    if norm.contains("/.cargo/bin/") {
        return InstallMethod::Cargo;
    }
    if has_dist_receipt {
        return InstallMethod::CargoDist;
    }
    InstallMethod::Standalone
}

/// Returns `true` when `latest_tag` is strictly newer than `current` (ignoring prereleases unless current is one).
pub fn is_newer_version(current: &str, latest_tag: &str) -> Result<bool, DomainError> {
    let cur = Version::parse(current.trim().trim_start_matches('v'))
        .map_err(|e| DomainError::Update(format!("invalid current version '{current}': {e}")))?;
    let latest = Version::parse(latest_tag.trim().trim_start_matches('v'))
        .map_err(|e| DomainError::Update(format!("invalid release tag '{latest_tag}': {e}")))?;
    if !latest.pre.is_empty() && cur.pre.is_empty() {
        return Ok(false);
    }
    Ok(latest > cur)
}

/// Parses a `<64-hex>  <filename>` manifest or bare `<64-hex>` checksum string strictly.
pub fn parse_sha256_manifest(text: &str, expected_filename: &str) -> Result<[u8; 32], DomainError> {
    let trimmed = text.trim();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return decode_sha256_hex(trimmed);
    }
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(hex_part), Some(file_part)) = (parts.next(), parts.next()) else {
            continue;
        };
        let file_clean = file_part.trim_start_matches('*');
        if file_clean == expected_filename {
            return decode_sha256_hex(hex_part);
        }
    }
    Err(DomainError::ChecksumMismatch(format!(
        "SHA-256 entry not found for '{expected_filename}'"
    )))
}

fn decode_sha256_hex(raw: &str) -> Result<[u8; 32], DomainError> {
    if raw.len() != 64 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(DomainError::ChecksumMismatch(
            "expected 64 hexadecimal SHA-256 characters".to_owned(),
        ));
    }
    let mut out = [0_u8; 32];
    for (idx, chunk) in raw.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let pair = std::str::from_utf8(chunk)
            .map_err(|_| DomainError::ChecksumMismatch("invalid hex encoding".to_owned()))?;
        out[idx] = u8::from_str_radix(pair, 16)
            .map_err(|_| DomainError::ChecksumMismatch("invalid hex byte".to_owned()))?;
    }
    Ok(out)
}

/// Validates release download URLs strictly against official GitHub HTTPS hosts.
pub fn validate_release_asset_url(
    raw_url: &str,
    allow_loopback_http: bool,
) -> Result<MediaUrl, DomainError> {
    let parsed = Url::parse(raw_url)
        .map_err(|e| DomainError::Update(format!("invalid release URL: {e}")))?;
    let host = parsed
        .host_str()
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| DomainError::Update("release URL missing host".to_owned()))?;

    let is_loopback = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]");
    if is_loopback && allow_loopback_http && matches!(parsed.scheme(), "http" | "https") {
        return MediaUrl::parse(raw_url);
    }

    if parsed.scheme() != "https" {
        return Err(DomainError::Update(
            "release asset URL must use HTTPS".to_owned(),
        ));
    }
    let allowed = matches!(
        host.as_str(),
        "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com"
    );
    if !allowed {
        return Err(DomainError::Update(format!(
            "rejected untrusted release host '{host}'"
        )));
    }
    MediaUrl::parse(raw_url)
}

/// Returns the Rust target triple string for the compiled binary.
#[must_use]
pub const fn current_target_triple() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "x86_64-apple-darwin"
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "x86_64-pc-windows-msvc"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "x86_64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "aarch64-unknown-linux-gnu"
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
    )))]
    {
        "unknown"
    }
}

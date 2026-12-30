//! WHAT: Credential-free GitHub Release updater with SHA-256 verification and `self-replace`.
//! WHY:  Verifies digests strictly before extraction and blocks path traversal / symlinks.
//! FLOW: `/releases/latest` -> Download `.tar.gz`/`.zip` + `.sha256` -> Verify -> Extract -> Swap.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use app_domain::error::DomainError;
use app_domain::update::{
    is_newer_version, parse_sha256_manifest, validate_release_asset_url, ReleaseAssetPlan,
};
use futures::StreamExt;
use reqwest::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const GITHUB_API_BASE: &str = "https://api.github.com";
const METADATA_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_ARCHIVE_BYTES: u64 = 100 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub current_version: String,
    pub latest_version: String,
    pub version_tag: String,
    pub release_url: String,
    pub update_available: bool,
    pub archive_url: Option<String>,
    pub checksum_url: Option<String>,
    pub plan: ReleaseAssetPlan,
}

#[derive(Debug, Deserialize)]
struct GithubReleaseDto {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubAssetDto>,
}

#[derive(Debug, Deserialize)]
struct GithubAssetDto {
    name: String,
    browser_download_url: String,
}

/// Downloads and validates release archives against official GitHub HTTPS hosts.
pub struct ReleaseUpdater {
    client: Client,
    api_base: String,
    allow_loopback_http: bool,
}

impl ReleaseUpdater {
    pub fn new() -> Result<Self, DomainError> {
        let client = build_client(false)?;
        Ok(Self {
            client,
            api_base: GITHUB_API_BASE.to_owned(),
            allow_loopback_http: false,
        })
    }

    pub fn for_test(api_base: &str) -> Result<Self, DomainError> {
        let client = build_client(true)?;
        Ok(Self {
            client,
            api_base: api_base.trim_end_matches('/').to_owned(),
            allow_loopback_http: true,
        })
    }

    pub async fn check_latest_release(
        &self,
        repo_slug: &str,
        current_version: &str,
        target: &str,
    ) -> Result<ReleaseInfo, DomainError> {
        let url = format!("{}/repos/{repo_slug}/releases/latest", self.api_base);
        self.fetch_release(&url, current_version, target).await
    }

    pub async fn check_release_tag(
        &self,
        repo_slug: &str,
        tag: &str,
        current_version: &str,
        target: &str,
    ) -> Result<ReleaseInfo, DomainError> {
        let normalized = if tag.starts_with('v') {
            tag.to_owned()
        } else {
            format!("v{tag}")
        };
        let url = format!(
            "{}/repos/{repo_slug}/releases/tags/{normalized}",
            self.api_base
        );
        self.fetch_release(&url, current_version, target).await
    }

    async fn fetch_release(
        &self,
        url: &str,
        current_version: &str,
        target: &str,
    ) -> Result<ReleaseInfo, DomainError> {
        let resp = self
            .client
            .get(url)
            .timeout(METADATA_TIMEOUT)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|e| DomainError::Update(format!("release check failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(DomainError::Update(format!(
                "GitHub releases returned HTTP {}",
                resp.status().as_u16()
            )));
        }
        let dto: GithubReleaseDto = resp
            .json()
            .await
            .map_err(|e| DomainError::Update(format!("invalid release JSON: {e}")))?;
        let latest_version = dto.tag_name.trim_start_matches('v').to_owned();
        let update_available = !dto.prerelease && is_newer_version(current_version, &dto.tag_name)?;
        let plan = ReleaseAssetPlan::for_target(target, &dto.tag_name);
        let archive_url = dto
            .assets
            .iter()
            .find(|a| a.name == plan.archive_name)
            .map(|a| a.browser_download_url.clone());
        let checksum_url = dto
            .assets
            .iter()
            .find(|a| a.name == plan.checksum_name || a.name == "SHA256SUMS.txt")
            .map(|a| a.browser_download_url.clone());
        Ok(ReleaseInfo {
            current_version: current_version.to_owned(),
            latest_version,
            version_tag: dto.tag_name,
            release_url: dto.html_url,
            update_available,
            archive_url,
            checksum_url,
            plan,
        })
    }

    pub async fn download_and_extract_to_temp(
        &self,
        archive_url: &str,
        checksum_url: &str,
        plan: &ReleaseAssetPlan,
        temp_dir: &Path,
    ) -> Result<PathBuf, DomainError> {
        let archive_url = validate_release_asset_url(archive_url, self.allow_loopback_http)?;
        let checksum_url = validate_release_asset_url(checksum_url, self.allow_loopback_http)?;

        let sha_resp = self
            .client
            .get(checksum_url.as_str())
            .timeout(METADATA_TIMEOUT)
            .send()
            .await
            .map_err(|e| DomainError::Update(format!("checksum fetch failed: {e}")))?;
        if !sha_resp.status().is_success() {
            return Err(DomainError::Update(format!(
                "checksum download returned HTTP {}",
                sha_resp.status().as_u16()
            )));
        }
        let sha_bytes = sha_resp
            .bytes()
            .await
            .map_err(|e| DomainError::Update(format!("checksum read failed: {e}")))?;
        if sha_bytes.len() > MAX_CHECKSUM_BYTES {
            return Err(DomainError::ChecksumMismatch(
                "checksum manifest exceeded size cap".to_owned(),
            ));
        }
        let sha_text = std::str::from_utf8(&sha_bytes)
            .map_err(|_| DomainError::ChecksumMismatch("checksum manifest not UTF-8".to_owned()))?;
        let expected = parse_sha256_manifest(sha_text, &plan.archive_name)?;

        fs::create_dir_all(temp_dir)
            .map_err(|e| DomainError::Update(format!("create temp dir failed: {e}")))?;
        let archive_path = temp_dir.join(&plan.archive_name);
        let actual = self
            .stream_and_hash_archive(archive_url.as_str(), &archive_path)
            .await?;

        if !ct_eq_32(&actual, &expected) {
            let _ = fs::remove_file(&archive_path);
            return Err(DomainError::ChecksumMismatch(format!(
                "SHA-256 mismatch for {}",
                plan.archive_name
            )));
        }

        let out_bin = temp_dir.join(&plan.binary_name);
        let arch = archive_path.clone();
        let target_name = plan.binary_name.clone();
        let dest = out_bin.clone();
        let extract_res =
            tokio::task::spawn_blocking(move || extract_single_binary(&arch, &target_name, &dest))
                .await
                .map_err(|e| DomainError::Update(format!("extract task failed: {e}")))?;
        let _ = fs::remove_file(&archive_path);
        extract_res?;
        Ok(out_bin)
    }

    async fn stream_and_hash_archive(
        &self,
        url: &str,
        dest: &Path,
    ) -> Result<[u8; 32], DomainError> {
        let resp = self
            .client
            .get(url)
            .timeout(DOWNLOAD_TIMEOUT)
            .send()
            .await
            .map_err(|e| DomainError::Update(format!("archive download failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(DomainError::Update(format!(
                "archive download returned HTTP {}",
                resp.status().as_u16()
            )));
        }
        let mut file = File::create(dest)
            .map_err(|e| DomainError::Update(format!("create archive temp file failed: {e}")))?;
        let mut hasher = Sha256::new();
        let mut written = 0_u64;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let bytes =
                chunk.map_err(|e| DomainError::Update(format!("archive stream failed: {e}")))?;
            written = written.saturating_add(bytes.len() as u64);
            if written > MAX_ARCHIVE_BYTES {
                let _ = fs::remove_file(dest);
                return Err(DomainError::ResponseTooLarge {
                    limit_bytes: MAX_ARCHIVE_BYTES,
                });
            }
            hasher.update(&bytes);
            file.write_all(&bytes)
                .map_err(|e| DomainError::Update(format!("archive write failed: {e}")))?;
        }
        file.flush()
            .map_err(|e| DomainError::Update(format!("archive flush failed: {e}")))?;
        let digest = hasher.finalize();
        let mut out = [0_u8; 32];
        out.copy_from_slice(&digest);
        Ok(out)
    }
}

/// Atomically swaps the running binary with a verified extracted executable.
pub fn replace_current_exe(extracted_bin: &Path) -> Result<(), DomainError> {
    self_replace::self_replace(extracted_bin)
        .map_err(|e| DomainError::Update(format!("binary replacement failed: {e}")))
}

/// Schedules safe deletion of the currently running executable (handles locked Windows binaries).
pub fn delete_current_exe() -> Result<(), DomainError> {
    self_replace::self_delete()
        .map_err(|e| DomainError::Update(format!("binary removal failed: {e}")))
}

fn build_client(loopback_no_proxy: bool) -> Result<Client, DomainError> {
    let mut builder = Client::builder()
        .user_agent(format!("Fedelm v{}", env!("CARGO_PKG_VERSION")))
        .pool_max_idle_per_host(2);
    if loopback_no_proxy {
        builder = builder.no_proxy();
    }
    builder
        .build()
        .map_err(|e| DomainError::Update(format!("updater HTTP client failed: {e}")))
}

fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0_u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn is_safe_entry_name(path: &Path) -> bool {
    !path.is_absolute()
        && path.components().all(|c| {
            !matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
}

#[cfg(windows)]
fn extract_single_binary(
    archive_path: &Path,
    binary_name: &str,
    dest: &Path,
) -> Result<(), DomainError> {
    let file = File::open(archive_path)
        .map_err(|e| DomainError::Update(format!("open zip failed: {e}")))?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| DomainError::Update(format!("invalid zip archive: {e}")))?;
    for idx in 0..zip.len() {
        let mut entry = zip
            .by_index(idx)
            .map_err(|e| DomainError::Update(format!("zip entry error: {e}")))?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        if !entry.is_file() || !is_safe_entry_name(&rel) {
            continue;
        }
        let matches = rel
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(binary_name));
        if matches {
            let mut out = File::create(dest)
                .map_err(|e| DomainError::Update(format!("create extracted binary failed: {e}")))?;
            std::io::copy(&mut entry, &mut out)
                .map_err(|e| DomainError::Update(format!("extract binary failed: {e}")))?;
            return Ok(());
        }
    }
    Err(DomainError::Update(format!(
        "archive missing expected binary '{binary_name}'"
    )))
}

#[cfg(unix)]
fn extract_single_binary(
    archive_path: &Path,
    binary_name: &str,
    dest: &Path,
) -> Result<(), DomainError> {
    use std::os::unix::fs::PermissionsExt;

    let file = File::open(archive_path)
        .map_err(|e| DomainError::Update(format!("open tar.gz failed: {e}")))?;
    let dec = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(dec);
    let entries = archive
        .entries()
        .map_err(|e| DomainError::Update(format!("invalid tar archive: {e}")))?;
    for entry_res in entries {
        let mut entry =
            entry_res.map_err(|e| DomainError::Update(format!("tar entry error: {e}")))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let rel = entry
            .path()
            .map_err(|e| DomainError::Update(format!("tar path error: {e}")))?
            .into_owned();
        if !is_safe_entry_name(&rel) {
            continue;
        }
        let matches = rel.file_name().is_some_and(|n| n == binary_name);
        if matches {
            let mut out = File::create(dest)
                .map_err(|e| DomainError::Update(format!("create extracted binary failed: {e}")))?;
            std::io::copy(&mut entry, &mut out)
                .map_err(|e| DomainError::Update(format!("extract binary failed: {e}")))?;
            fs::set_permissions(dest, fs::Permissions::from_mode(0o755))
                .map_err(|e| DomainError::Update(format!("chmod extracted binary failed: {e}")))?;
            return Ok(());
        }
    }
    Err(DomainError::Update(format!(
        "archive missing expected binary '{binary_name}'"
    )))
}

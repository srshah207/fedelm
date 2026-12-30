//! WHAT: Bounded-channel single-writer offset actor and atomic Range/HLS resume checkpoints.
//! WHY:  Enables zero-copy parallel disk assembly and crash-safe cross-process resume.
//! FLOW: `WriteOp` channel -> `spawn_blocking` seek+write -> `sync_data` + atomic JSON state.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use app_domain::error::DomainError;
use reqwest::header::HeaderMap;
use reqwest::Response;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha1::{Digest, Sha1};
use tokio::sync::mpsc;

pub const CHECKPOINT_FILE: &str = "checkpoint.json";
pub const HLS_CHECKPOINT_FILE: &str = "hls_checkpoint.json";

pub struct WriteOp {
    pub offset: u64,
    pub data: Vec<u8>,
}

pub type WriterHandle = tokio::task::JoinHandle<Result<(), DomainError>>;

#[must_use]
pub fn sha1_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha1::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Checks whether the first `len` bytes on disk match the freshly probed server prefix.
#[must_use]
pub fn file_prefix_sha1_matches(path: &Path, len: usize, expected_sha1: &str) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut buf = vec![0_u8; len];
    if file.read_exact(&mut buf).is_err() {
        return false;
    }
    sha1_hex(&buf) == expected_sha1
}

/// Spawns a dedicated writer thread serializing offset writes with zero `unsafe`.
#[must_use]
pub fn spawn_offset_writer(
    path: PathBuf,
    total_size: u64,
    truncate: bool,
) -> (mpsc::Sender<WriteOp>, WriterHandle) {
    let (tx, mut rx) = mpsc::channel::<WriteOp>(32);
    let handle = tokio::task::spawn_blocking(move || {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| DomainError::Storage(format!("create partial dir failed: {e}")))?;
        }
        let mut opts = OpenOptions::new();
        opts.create(true).write(true).read(true);
        if truncate {
            opts.truncate(true);
        }
        let mut file = opts
            .open(&path)
            .map_err(|e| DomainError::Storage(format!("open partial file failed: {e}")))?;
        if truncate || file.metadata().map_or(0, |m| m.len()) != total_size {
            file.set_len(total_size)
                .map_err(|e| DomainError::Storage(format!("preallocate failed: {e}")))?;
        }

        while let Some(op) = rx.blocking_recv() {
            file.seek(SeekFrom::Start(op.offset))
                .map_err(|e| DomainError::Storage(format!("seek failed: {e}")))?;
            file.write_all(&op.data)
                .map_err(|e| DomainError::Storage(format!("offset write failed: {e}")))?;
        }

        file.sync_data()
            .map_err(|e| DomainError::Storage(format!("sync partial file failed: {e}")))
    });
    (tx, handle)
}

/// Direct-file parallel Range checkpoint keyed by size, prefix SHA-1, and optional validators.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RangeCheckpoint {
    pub version: u8,
    pub total_bytes: u64,
    #[serde(default)]
    pub first_4096_sha1: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub chunk_size: u64,
    pub completed_chunks: BTreeSet<u32>,
}

impl RangeCheckpoint {
    #[must_use]
    pub fn matches(
        &self,
        total_bytes: u64,
        first_4096_sha1: &str,
        etag: Option<&str>,
        last_modified: Option<&str>,
        chunk_size: u64,
    ) -> bool {
        // WHY: Require both strong ETags / Last-Modified to match only when both sides send them,
        // so IPTV mirrors that omit or rotate headers still resume safely via prefix SHA-1.
        let etag_ok = match (self.etag.as_deref(), etag) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        };
        let lm_ok = match (self.last_modified.as_deref(), last_modified) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        };
        self.version == 1
            && self.total_bytes == total_bytes
            && self.chunk_size == chunk_size
            && !self.first_4096_sha1.is_empty()
            && self.first_4096_sha1 == first_4096_sha1
            && etag_ok
            && lm_ok
    }
}

/// HLS mid-playlist checkpoint recording the exact clean committed byte prefix.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HlsCheckpoint {
    pub version: u8,
    pub quality_height: u32,
    pub segment_count: usize,
    pub expected_duration_secs: f64,
    pub next_segment_index: usize,
    pub committed_bytes: u64,
}

impl HlsCheckpoint {
    #[must_use]
    pub fn matches(
        &self,
        quality_height: u32,
        segment_count: usize,
        expected_duration_secs: f64,
        existing_file_len: u64,
    ) -> bool {
        self.version == 1
            && self.quality_height == quality_height
            && self.segment_count == segment_count
            && (self.expected_duration_secs - expected_duration_secs).abs() <= 1.5
            && self.next_segment_index <= segment_count
            && existing_file_len >= self.committed_bytes
    }
}

#[must_use]
pub fn checkpoint_path(raw_dest: &Path) -> PathBuf {
    sibling_file(raw_dest, CHECKPOINT_FILE)
}

#[must_use]
pub fn hls_checkpoint_path(raw_dest: &Path) -> PathBuf {
    sibling_file(raw_dest, HLS_CHECKPOINT_FILE)
}

fn sibling_file(raw_dest: &Path, name: &str) -> PathBuf {
    raw_dest
        .parent()
        .map_or_else(|| PathBuf::from(name), |p| p.join(name))
}

#[must_use]
pub fn load_checkpoint(path: &Path) -> Option<RangeCheckpoint> {
    load_json(path)
}

#[must_use]
pub fn load_hls_checkpoint(path: &Path) -> Option<HlsCheckpoint> {
    load_json(path)
}

fn load_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save_checkpoint_atomic(path: &Path, cp: &RangeCheckpoint) -> Result<(), DomainError> {
    save_json_atomic(path, cp)
}

pub fn save_hls_checkpoint_atomic(path: &Path, cp: &HlsCheckpoint) -> Result<(), DomainError> {
    save_json_atomic(path, cp)
}

/// Writes checkpoint JSON atomically via sibling `.tmp` + rename to avoid torn writes.
fn save_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), DomainError> {
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_vec(value)
        .map_err(|e| DomainError::Storage(format!("serialize checkpoint failed: {e}")))?;
    let mut f = File::create(&tmp)
        .map_err(|e| DomainError::Storage(format!("create checkpoint tmp failed: {e}")))?;
    f.write_all(&json)
        .map_err(|e| DomainError::Storage(format!("write checkpoint tmp failed: {e}")))?;
    f.sync_all()
        .map_err(|e| DomainError::Storage(format!("sync checkpoint tmp failed: {e}")))?;
    drop(f);
    fs::rename(&tmp, path)
        .map_err(|e| DomainError::Storage(format!("commit checkpoint failed: {e}")))
}

pub fn remove_checkpoint(path: &Path) {
    let _ = fs::remove_file(path);
}

#[must_use]
pub fn extract_strong_etag(headers: &HeaderMap) -> Option<String> {
    let val = headers.get("etag")?.to_str().ok()?.trim();
    if val.is_empty() || val.starts_with("W/") {
        return None;
    }
    Some(val.to_owned())
}

#[must_use]
pub fn extract_last_modified(headers: &HeaderMap) -> Option<String> {
    let val = headers.get("last-modified")?.to_str().ok()?.trim();
    (!val.is_empty()).then(|| val.to_owned())
}

#[must_use]
pub fn parse_retry_after(resp: &Response) -> Option<std::time::Duration> {
    let raw = resp.headers().get("retry-after")?.to_str().ok()?.trim();
    let secs = raw.parse::<u64>().ok()?;
    Some(std::time::Duration::from_secs(secs.min(60)))
}

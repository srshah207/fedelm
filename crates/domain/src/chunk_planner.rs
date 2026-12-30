//! WHAT: Pure IDM byte-chunk planning, RFC 9110 `Content-Range` parsing, and bar downsampling.
//! WHY:  Keeps parallel Range math provably gap-free and reuses `http-content-range`.
//! FLOW: File size / header / states -> Pure planners -> Contiguous chunks or TUI bar slots.

use http_content_range::ContentRange;
use serde::{Deserialize, Serialize};

use crate::error::DomainError;

const ALIGN_BYTES: u64 = 64 * 1024;
const MIB: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParallelDownloadConfig {
    pub max_connections: u8,
    pub min_parallel_bytes: u64,
    pub min_chunk_bytes: u64,
    pub max_chunk_bytes: u64,
    pub max_chunk_retries: u8,
}

impl Default for ParallelDownloadConfig {
    fn default() -> Self {
        Self {
            max_connections: 8,
            min_parallel_bytes: 4 * MIB,
            min_chunk_bytes: 2 * MIB,
            max_chunk_bytes: 8 * MIB,
            max_chunk_retries: 4,
        }
    }
}

impl ParallelDownloadConfig {
    #[must_use]
    pub fn from_provider(max_connections: u8, chunk_size_mb: u8) -> Self {
        let target_chunk = u64::from(chunk_size_mb.clamp(1, 16)) * MIB;
        Self {
            max_connections: max_connections.clamp(1, 16),
            min_parallel_bytes: 4 * MIB,
            min_chunk_bytes: (target_chunk / 2).max(ALIGN_BYTES),
            max_chunk_bytes: (target_chunk * 2).max(target_chunk),
            max_chunk_retries: 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByteChunk {
    pub index: u32,
    pub start: u64,
    /// Inclusive end byte matching HTTP `Range: bytes=start-end`.
    pub end: u64,
}

impl ByteChunk {
    #[must_use]
    pub const fn len(&self) -> u64 {
        self.end - self.start + 1
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChunkVisualState {
    Pending,
    Active,
    Done,
    Retrying,
}

impl ChunkVisualState {
    const fn priority(self) -> u8 {
        match self {
            Self::Retrying => 3,
            Self::Active => 2,
            Self::Pending => 1,
            Self::Done => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParsedContentRange {
    Bytes {
        first_byte: u64,
        last_byte: u64,
        complete_length: u64,
    },
    BytesUnknownLength {
        first_byte: u64,
        last_byte: u64,
    },
    Unsatisfied {
        complete_length: u64,
    },
}

/// Parses an RFC 9110 `Content-Range` header via `http-content-range`.
pub fn parse_content_range(header: &str) -> Result<ParsedContentRange, DomainError> {
    let trimmed = header.trim();
    let parsed = ContentRange::parse(trimmed)
        .ok_or_else(|| DomainError::InvalidContentRange(trimmed.to_owned()))?;

    match parsed {
        ContentRange::Bytes(r) => {
            if r.last_byte < r.first_byte {
                return Err(DomainError::InvalidContentRange(trimmed.to_owned()));
            }
            Ok(ParsedContentRange::Bytes {
                first_byte: r.first_byte,
                last_byte: r.last_byte,
                complete_length: r.complete_length,
            })
        }
        ContentRange::UnboundBytes(r) => {
            if r.last_byte < r.first_byte {
                return Err(DomainError::InvalidContentRange(trimmed.to_owned()));
            }
            Ok(ParsedContentRange::BytesUnknownLength {
                first_byte: r.first_byte,
                last_byte: r.last_byte,
            })
        }
        ContentRange::Unsatisfied(r) => Ok(ParsedContentRange::Unsatisfied {
            complete_length: r.complete_length,
        }),
    }
}

/// Splits `[start_offset, total_bytes)` into contiguous, 64 KiB-aligned inclusive byte chunks.
#[must_use]
pub fn plan_byte_chunks(
    start_offset: u64,
    total_bytes: u64,
    cfg: &ParallelDownloadConfig,
) -> Vec<ByteChunk> {
    if start_offset >= total_bytes {
        return Vec::new();
    }

    let remaining = total_bytes - start_offset;
    let conns = u64::from(cfg.max_connections.max(1));
    let min_chunk = cfg.min_chunk_bytes.max(1);
    let max_chunk = cfg.max_chunk_bytes.max(min_chunk);
    let ideal = remaining / (conns * 4);
    let clamped = ideal.clamp(min_chunk, max_chunk);
    let aligned = if clamped >= ALIGN_BYTES {
        (clamped / ALIGN_BYTES) * ALIGN_BYTES
    } else {
        clamped
    }
    .max(1);

    let mut chunks = Vec::new();
    let mut cursor = start_offset;
    let mut index = 0_u32;

    while cursor < total_bytes {
        let end = cursor.saturating_add(aligned - 1).min(total_bytes - 1);
        chunks.push(ByteChunk {
            index,
            start: cursor,
            end,
        });
        cursor = end + 1;
        index = index.saturating_add(1);
    }

    chunks
}

/// Downsamples per-chunk states into a fixed-width bar prioritizing retries and active work.
#[must_use]
pub fn downsample_chunk_states(states: &[ChunkVisualState], slots: usize) -> Vec<ChunkVisualState> {
    if slots == 0 || states.is_empty() {
        return Vec::new();
    }
    let len = states.len();
    (0..slots)
        .map(|slot| {
            let start = (slot * len) / slots;
            let end = (((slot + 1) * len) / slots).max(start + 1).min(len);
            states[start..end]
                .iter()
                .copied()
                .max_by_key(|s| s.priority())
                .unwrap_or(ChunkVisualState::Pending)
        })
        .collect()
}

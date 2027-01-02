//! WHAT: Download requests, job records, IDM telemetry progress, events, and mux metadata.
//! WHY:  Decouples parallel downloader/muxer adapters from the TUI queue and CLI reporters.
//! FLOW: `DownloadRequest` -> `DownloadEvent` stream -> Verified `DownloadJobRecord`.

use std::path::PathBuf;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::chunk_planner::ChunkVisualState;
use crate::subtitle::{
    ExternalSubtitleInput, OutputContainer, StreamSubtitleInfo, SubtitleLanguage, SubtitlePolicy,
};
use crate::value_objects::QualityHeight;
use crate::vod::MediaFile;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadStatus {
    Queued,
    Downloading,
    FetchingSubtitles,
    Muxing,
    Verifying,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl DownloadStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Downloading => "downloading",
            Self::FetchingSubtitles => "fetching_subtitles",
            Self::Muxing => "muxing",
            Self::Verifying => "verifying",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Distinguishes pause/soft-cancel (retain partial files) from discard (wipe partial dir).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelMode {
    Pause,
    SoftCancel,
    Discard,
}

/// Secret-free persisted blueprint used to re-mint `create_link` and resume across restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeSpec {
    pub vod_id: String,
    pub show_title: String,
    pub season_number: Option<u32>,
    pub episode_number: Option<u32>,
    pub language: Option<String>,
    pub quality: QualityHeight,
    pub source_file: MediaFile,
    pub output_root: PathBuf,
    pub max_connections: u8,
    pub chunk_size_mb: u8,
    #[serde(default)]
    pub container: OutputContainer,
    #[serde(default)]
    pub subtitle_policy: SubtitlePolicy,
    #[serde(default)]
    pub subtitle_languages: Vec<SubtitleLanguage>,
    #[serde(default)]
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub tmdb_id: Option<u64>,
    #[serde(default)]
    pub year: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadRequest {
    pub provider_id: Uuid,
    pub vod_id: String,
    pub show_title: String,
    pub season_number: Option<u32>,
    pub episode_number: Option<u32>,
    pub language: Option<String>,
    pub quality: QualityHeight,
    pub source_file: MediaFile,
    pub output_root: PathBuf,
    #[serde(default)]
    pub max_connections: Option<u8>,
    #[serde(default)]
    pub chunk_size_mb: Option<u8>,
    #[serde(default)]
    pub container: OutputContainer,
    #[serde(default)]
    pub subtitle_policy: SubtitlePolicy,
    #[serde(default)]
    pub subtitle_languages: Vec<SubtitleLanguage>,
    #[serde(default)]
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub tmdb_id: Option<u64>,
    #[serde(default)]
    pub year: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadJobRecord {
    pub id: Uuid,
    pub provider_id: Uuid,
    pub vod_id: String,
    pub title: String,
    pub season_number: Option<u32>,
    pub episode_number: Option<u32>,
    pub language: Option<String>,
    pub quality: QualityHeight,
    #[serde(default)]
    pub container: OutputContainer,
    pub output_path: PathBuf,
    pub duration_secs: Option<f64>,
    pub status: DownloadStatus,
    pub error_message: Option<String>,
    #[serde(default)]
    pub subtitle_summary: Option<String>,
    #[serde(default)]
    pub subtitle_warning: Option<String>,
    pub resume_spec: Option<ResumeSpec>,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub resumable: bool,
    pub part_dir_name: Option<String>,
    pub paused_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadProgress {
    pub job_id: Uuid,
    pub bytes_downloaded: u64,
    pub total_bytes: Option<u64>,
    pub segments_completed: Option<u32>,
    pub segments_total: Option<u32>,
    pub active_connections: u8,
    pub target_connections: u8,
    pub chunks_completed: u32,
    pub chunks_total: Option<u32>,
    pub chunk_states: Vec<ChunkVisualState>,
    pub speed_bytes_per_sec: u64,
    pub eta_secs: Option<u64>,
    pub throttle_notice: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DownloadEvent {
    Queued(Box<DownloadJobRecord>),
    StageChanged {
        job_id: Uuid,
        status: DownloadStatus,
    },
    Progress(DownloadProgress),
    Completed {
        job_id: Uuid,
        output_path: PathBuf,
        duration_secs: f64,
        verified_existing: bool,
    },
    Failed {
        job_id: Uuid,
        error: String,
    },
    Paused {
        job_id: Uuid,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        resumable: bool,
    },
    Cancelled {
        job_id: Uuid,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FfmpegCapabilities {
    pub ffmpeg_path: Option<PathBuf>,
    pub ffprobe_path: Option<PathBuf>,
}

impl FfmpegCapabilities {
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        self.ffmpeg_path.is_some() && self.ffprobe_path.is_some()
    }

    #[must_use]
    pub fn install_hint_for_os(os: &str) -> &'static str {
        match os {
            "macos" => "brew install ffmpeg",
            "windows" => "winget install Gyan.FFmpeg",
            _ => "sudo apt install ffmpeg",
        }
    }

    #[must_use]
    pub fn install_hint() -> &'static str {
        Self::install_hint_for_os(std::env::consts::OS)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaInspection {
    pub video_height: u32,
    pub has_audio: bool,
    pub duration_secs: f64,
    #[serde(default)]
    pub subtitles: Vec<StreamSubtitleInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadedMedia {
    pub raw_path: PathBuf,
    pub expected_duration_secs: Option<f64>,
    pub bytes_written: u64,
    #[serde(default)]
    pub subtitle_tracks: Vec<ExternalSubtitleInput>,
    #[serde(default)]
    pub resolved_height: Option<u32>,
}

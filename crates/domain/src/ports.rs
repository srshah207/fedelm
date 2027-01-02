//! WHAT: Object-safe async port traits defining the hexagonal architecture boundaries.
//! WHY:  Keeps app services and tests free of network, SQLite, keyring, and process IO.
//! FLOW: App use cases -> Domain port traits -> Concrete infra adapters or mockall doubles.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use jiff::Timestamp;
use secrecy::SecretString;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::chunk_planner::ParallelDownloadConfig;
use crate::device_profile::{
    DeviceIdentitySummary, DeviceProfile, ProviderSecretKind, SecretPatch,
};
use crate::download::{
    DownloadJobRecord, DownloadProgress, DownloadedMedia, FfmpegCapabilities, MediaInspection,
};
use crate::error::DomainError;
use crate::provider::{ProviderProfile, TestStatus};
use crate::subtitle::{
    DownloadedSubtitle, ExternalSubtitleInput, OpenSubtitlesStatus, OutputContainer,
    ResolvedMediaLink, StreamSubtitleInfo, SubtitleCandidate, SubtitleSearchQuery,
    SubtitleSettings,
};
use crate::value_objects::{MacAddress, MediaUrl, QualityHeight};
use crate::vod::{CatalogPage, CatalogQuery, Category, Episode, MediaFile, Season};

/// Non-secret metadata updates plus tri-state secret patches preserving blank credentials.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProviderPatch {
    pub name: Option<String>,
    pub portal_url: Option<crate::value_objects::PortalUrl>,
    pub allow_insecure_http: Option<bool>,
    pub portal_username: Option<Option<String>>,
    pub has_portal_auth: Option<bool>,
    pub default_language: Option<Option<String>>,
    pub default_quality: Option<QualityHeight>,
    pub default_output_dir: Option<Option<PathBuf>>,
    pub max_connections: Option<u8>,
    pub max_concurrent_jobs: Option<u8>,
    pub chunk_size_mb: Option<u8>,
    pub device_profile: Option<DeviceProfile>,
    pub identity_summary: Option<DeviceIdentitySummary>,
    pub mac: SecretPatch,
    pub portal_password: SecretPatch,
    pub serial_number: SecretPatch,
    pub device_id: SecretPatch,
    pub device_id2: SecretPatch,
    pub signature: SecretPatch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandshakeInfo {
    pub cookie_only: bool,
    pub token_present: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileOutcome {
    pub requires_second_step: bool,
}

#[cfg_attr(any(test, feature = "test-support"), mockall::automock)]
#[async_trait]
pub trait StalkerPortalPort: Send + Sync {
    async fn probe_reachability(&self) -> Result<(), DomainError>;
    async fn handshake(&self) -> Result<HandshakeInfo, DomainError>;
    async fn verify_profile(
        &self,
        username: Option<String>,
        password: Option<SecretString>,
    ) -> Result<ProfileOutcome, DomainError>;
    async fn list_categories(&self) -> Result<Vec<Category>, DomainError>;
    async fn get_catalog_page(&self, query: CatalogQuery) -> Result<CatalogPage, DomainError>;
    async fn list_seasons(&self, vod_id: String) -> Result<Vec<Season>, DomainError>;
    async fn list_episodes(
        &self,
        video_id: String,
        season_id: String,
    ) -> Result<Vec<Episode>, DomainError>;
    async fn list_files(
        &self,
        video_id: String,
        season_id: String,
        episode_id: String,
    ) -> Result<Vec<MediaFile>, DomainError>;
    async fn create_link(
        &self,
        source: MediaFile,
        episode_number: u32,
    ) -> Result<MediaUrl, DomainError>;
    async fn create_link_with_subtitles(
        &self,
        source: MediaFile,
        episode_number: u32,
    ) -> Result<ResolvedMediaLink, DomainError> {
        let url = self.create_link(source, episode_number).await?;
        Ok(ResolvedMediaLink {
            url,
            subtitles: Vec::new(),
        })
    }
}

#[cfg_attr(any(test, feature = "test-support"), mockall::automock)]
#[async_trait]
pub trait ProviderStorePort: Send + Sync {
    async fn create_provider(&self, profile: &ProviderProfile) -> Result<(), DomainError>;
    async fn list_providers(&self) -> Result<Vec<ProviderProfile>, DomainError>;
    async fn get_provider(&self, id: Uuid) -> Result<ProviderProfile, DomainError>;
    async fn update_provider(
        &self,
        id: Uuid,
        patch: &ProviderPatch,
    ) -> Result<ProviderProfile, DomainError>;
    async fn set_active_provider(&self, id: Uuid) -> Result<(), DomainError>;
    async fn record_test_result(
        &self,
        id: Uuid,
        status: TestStatus,
        latency_ms: u64,
        message: &str,
        tested_at: Timestamp,
    ) -> Result<(), DomainError>;
    async fn delete_provider(&self, id: Uuid) -> Result<(), DomainError>;
}

/// Resolves provider-scoped portal adapters so paused jobs resume on their owning provider.
#[async_trait]
pub trait PortalResolverPort: Send + Sync {
    async fn resolve_portal(
        &self,
        provider_id: Uuid,
    ) -> Result<Arc<dyn StalkerPortalPort>, DomainError>;

    /// Optional per-provider job concurrency cap (`1..=4`); falls back to manager default.
    async fn max_concurrent_jobs(&self, _provider_id: Uuid) -> Option<usize> {
        None
    }
}

/// Separate download-history persistence port honoring Interface Segregation.
#[cfg_attr(any(test, feature = "test-support"), mockall::automock)]
#[async_trait]
pub trait DownloadHistoryStorePort: Send + Sync {
    async fn insert_job(&self, job: &DownloadJobRecord) -> Result<(), DomainError>;
    async fn update_job(&self, job: &DownloadJobRecord) -> Result<(), DomainError>;
    async fn get_job(&self, id: Uuid) -> Result<Option<DownloadJobRecord>, DomainError>;
    async fn list_jobs(
        &self,
        provider_id: Option<Uuid>,
        limit: u32,
    ) -> Result<Vec<DownloadJobRecord>, DomainError>;
    async fn delete_completed_jobs(&self, provider_id: Option<Uuid>) -> Result<u64, DomainError>;
    async fn delete_failed_jobs(&self, provider_id: Option<Uuid>) -> Result<u64, DomainError> {
        let _ = provider_id;
        Ok(0)
    }
    async fn delete_jobs(&self, ids: &[Uuid]) -> Result<u64, DomainError> {
        let _ = ids;
        Ok(0)
    }
    async fn mark_interrupted_jobs_paused(&self, now: Timestamp) -> Result<u64, DomainError>;
    async fn update_progress_checkpoint(
        &self,
        id: Uuid,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        resumable: bool,
        updated_at: Timestamp,
    ) -> Result<(), DomainError>;
}

#[cfg_attr(any(test, feature = "test-support"), mockall::automock)]
#[async_trait]
pub trait SecretStorePort: Send + Sync {
    async fn set_mac(&self, provider_id: Uuid, mac: &MacAddress) -> Result<(), DomainError>;
    async fn get_mac(&self, provider_id: Uuid) -> Result<Option<MacAddress>, DomainError>;
    async fn set_password(
        &self,
        provider_id: Uuid,
        password: &SecretString,
    ) -> Result<(), DomainError>;
    async fn get_password(&self, provider_id: Uuid) -> Result<Option<SecretString>, DomainError>;
    async fn set_secret(
        &self,
        provider_id: Uuid,
        kind: ProviderSecretKind,
        value: &SecretString,
    ) -> Result<(), DomainError>;
    async fn get_secret(
        &self,
        provider_id: Uuid,
        kind: ProviderSecretKind,
    ) -> Result<Option<SecretString>, DomainError>;
    async fn delete_secret(
        &self,
        provider_id: Uuid,
        kind: ProviderSecretKind,
    ) -> Result<(), DomainError>;
    async fn delete_all_for_provider(&self, provider_id: Uuid) -> Result<(), DomainError>;
    async fn set_integration_secret(
        &self,
        integration: &str,
        field: &str,
        secret: &SecretString,
    ) -> Result<(), DomainError>;
    async fn get_integration_secret(
        &self,
        integration: &str,
        field: &str,
    ) -> Result<Option<SecretString>, DomainError>;
    async fn delete_integration_secret(
        &self,
        integration: &str,
        field: &str,
    ) -> Result<(), DomainError>;
}

/// Separate subtitle lookup provider port (`OpenSubtitles` REST v1).
#[cfg_attr(any(test, feature = "test-support"), mockall::automock)]
#[async_trait]
pub trait SubtitleProviderPort: Send + Sync {
    async fn test_connection(
        &self,
        api_key: &SecretString,
        username: Option<String>,
        password: Option<SecretString>,
    ) -> Result<OpenSubtitlesStatus, DomainError>;
    async fn search(
        &self,
        api_key: &SecretString,
        username: Option<String>,
        password: Option<SecretString>,
        query: SubtitleSearchQuery,
    ) -> Result<Vec<SubtitleCandidate>, DomainError>;
    async fn download_subtitle(
        &self,
        api_key: &SecretString,
        username: Option<String>,
        password: Option<SecretString>,
        file_id: u64,
    ) -> Result<DownloadedSubtitle, DomainError>;
}

/// Non-secret app settings and 24-hour subtitle search cache persistence port.
#[cfg_attr(any(test, feature = "test-support"), mockall::automock)]
#[async_trait]
pub trait SettingsStorePort: Send + Sync {
    async fn load_subtitle_settings(&self) -> Result<SubtitleSettings, DomainError>;
    async fn save_subtitle_settings(&self, settings: &SubtitleSettings) -> Result<(), DomainError>;
    async fn get_cached_subtitles(
        &self,
        cache_key: &str,
        now: Timestamp,
    ) -> Result<Option<String>, DomainError>;
    async fn put_cached_subtitles(
        &self,
        cache_key: &str,
        response_json: &str,
        fetched_at: Timestamp,
        expires_at: Timestamp,
    ) -> Result<(), DomainError>;
}

/// Credential-free byte fetcher for provider sidecar subtitle URLs.
#[cfg_attr(any(test, feature = "test-support"), mockall::automock)]
#[async_trait]
pub trait SubtitleFetcherPort: Send + Sync {
    async fn fetch_bytes(
        &self,
        url: &MediaUrl,
        max_bytes: usize,
        cancel: CancellationToken,
    ) -> Result<Vec<u8>, DomainError>;
}

#[cfg_attr(any(test, feature = "test-support"), mockall::automock)]
#[async_trait]
pub trait MediaDownloaderPort: Send + Sync {
    async fn probe_hls_duration(
        &self,
        url: &MediaUrl,
        quality: QualityHeight,
        cancel: CancellationToken,
    ) -> Result<Option<f64>, DomainError>;

    #[allow(clippy::too_many_arguments)]
    async fn download_to_raw(
        &self,
        url: &MediaUrl,
        raw_dest: &Path,
        quality: QualityHeight,
        config: ParallelDownloadConfig,
        job_id: Uuid,
        progress_tx: mpsc::Sender<DownloadProgress>,
        cancel: CancellationToken,
    ) -> Result<DownloadedMedia, DomainError>;
}

#[cfg_attr(any(test, feature = "test-support"), mockall::automock)]
#[async_trait]
pub trait MuxerPort: Send + Sync {
    async fn probe_binaries(&self) -> FfmpegCapabilities;
    async fn probe_source_streams(
        &self,
        path: &Path,
    ) -> Result<Vec<StreamSubtitleInfo>, DomainError>;
    async fn probe_video_info(
        &self,
        path: &Path,
        container: OutputContainer,
    ) -> Result<MediaInspection, DomainError>;
    async fn remux_to_mp4(
        &self,
        raw_path: &Path,
        mp4_path: &Path,
        cancel: CancellationToken,
    ) -> Result<(), DomainError>;
    #[allow(clippy::too_many_arguments)]
    async fn mux_with_subtitles(
        &self,
        raw_path: &Path,
        embedded_subs: &[StreamSubtitleInfo],
        external_subs: &[ExternalSubtitleInput],
        output_path: &Path,
        container: OutputContainer,
        default_track_on: bool,
        cancel: CancellationToken,
    ) -> Result<Vec<String>, DomainError>;
    async fn verify_output(
        &self,
        output_path: &Path,
        expected_height: QualityHeight,
        expected_duration: Option<f64>,
        container: OutputContainer,
    ) -> Result<MediaInspection, DomainError>;
    #[allow(clippy::too_many_arguments)]
    async fn remux_add_subtitles(
        &self,
        existing_video: &Path,
        external_subs: &[ExternalSubtitleInput],
        output_temp: &Path,
        container: OutputContainer,
        default_track_on: bool,
        cancel: CancellationToken,
    ) -> Result<Vec<String>, DomainError>;
    async fn atomic_publish_noclobber(
        &self,
        src_mp4: &Path,
        final_target: &Path,
    ) -> Result<(), DomainError>;
}

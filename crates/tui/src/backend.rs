//! WHAT: Async backend facade decoupling the Ratatui frontend from `app-infra` adapters.
//! WHY:  Lets `runtime.rs` run Effects cleanly and enables deterministic headless testing.
//! FLOW: `Effect` -> `AppBackend` method -> `Action` pushed back to the event loop.

use app_domain::device_profile::SecretPatch;
use app_domain::download::{DownloadEvent, DownloadJobRecord, DownloadRequest, FfmpegCapabilities};
use app_domain::error::DomainError;
use app_domain::ports::ProviderPatch;
use app_domain::provider::{
    ConnectionReport, DiagnosticStepUpdate, ProviderDraft, ProviderProfile,
};
use app_domain::subtitle::{
    OpenSubtitlesStatus, OutputContainer, SubtitleLanguage, SubtitleSettings,
};
use app_domain::value_objects::MediaUrl;
use app_domain::vod::{CatalogPage, CatalogQuery, Category, Episode, MediaFile, Season, VodItem};
use async_trait::async_trait;
use secrecy::SecretString;
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[async_trait]
pub trait AppBackend: Send + Sync {
    async fn load_providers(&self) -> Result<Vec<ProviderProfile>, DomainError>;
    async fn create_provider(&self, draft: ProviderDraft) -> Result<ProviderProfile, DomainError>;
    async fn update_provider(
        &self,
        id: Uuid,
        patch: ProviderPatch,
    ) -> Result<ProviderProfile, DomainError>;
    async fn delete_provider(&self, id: Uuid) -> Result<(), DomainError>;
    async fn activate_provider(&self, id: Uuid) -> Result<(), DomainError>;
    async fn test_connection(
        &self,
        provider_id: Option<Uuid>,
        draft: ProviderDraft,
        progress_tx: mpsc::Sender<DiagnosticStepUpdate>,
        cancel: CancellationToken,
    ) -> Result<ConnectionReport, DomainError>;
    async fn test_saved_provider(
        &self,
        provider_id: Uuid,
        patch_override: Option<ProviderPatch>,
        progress_tx: mpsc::Sender<DiagnosticStepUpdate>,
        cancel: CancellationToken,
    ) -> Result<ConnectionReport, DomainError>;
    async fn load_categories(&self) -> Result<Vec<Category>, DomainError>;
    async fn load_catalog_page(&self, query: CatalogQuery) -> Result<CatalogPage, DomainError>;
    async fn load_seasons(&self, vod: VodItem) -> Result<Vec<Season>, DomainError>;
    async fn load_episodes(
        &self,
        vod: VodItem,
        season: Season,
    ) -> Result<Vec<Episode>, DomainError>;
    async fn load_files(
        &self,
        season: Season,
        episode: Episode,
    ) -> Result<Vec<MediaFile>, DomainError>;
    async fn fetch_poster_bytes(&self, url: MediaUrl) -> Result<Vec<u8>, DomainError>;
    async fn check_ffmpeg(&self) -> FfmpegCapabilities;
    fn subscribe_downloads(&self) -> broadcast::Receiver<DownloadEvent>;
    async fn list_downloads(&self) -> Result<Vec<DownloadJobRecord>, DomainError>;
    async fn enqueue_downloads(
        &self,
        requests: Vec<DownloadRequest>,
    ) -> Result<Vec<DownloadJobRecord>, DomainError>;
    async fn cancel_download(&self, job_id: Uuid, discard: bool) -> Result<(), DomainError>;
    async fn pause_download(&self, job_id: Uuid) -> Result<(), DomainError>;
    async fn pause_all_downloads(&self) -> usize;
    async fn resume_download(&self, job_id: Uuid) -> Result<DownloadJobRecord, DomainError>;
    async fn clear_completed_downloads(&self) -> Result<u64, DomainError>;
    async fn clear_failed_downloads(&self) -> Result<u64, DomainError> {
        Ok(0)
    }
    async fn delete_downloads(&self, ids: Vec<Uuid>) -> Result<u64, DomainError> {
        let _ = ids;
        Ok(0)
    }
    async fn load_subtitle_settings(&self) -> Result<SubtitleSettings, DomainError> {
        Ok(SubtitleSettings::default())
    }
    async fn save_subtitle_settings(
        &self,
        settings: SubtitleSettings,
        _api_key_patch: SecretPatch,
        _password_patch: SecretPatch,
    ) -> Result<SubtitleSettings, DomainError> {
        Ok(settings)
    }
    async fn test_opensubtitles(
        &self,
        _api_key_override: Option<SecretString>,
        _username_override: Option<String>,
        _password_override: Option<SecretString>,
    ) -> Result<OpenSubtitlesStatus, DomainError> {
        Err(DomainError::SubtitleProvider(
            "OpenSubtitles backend not configured".to_owned(),
        ))
    }
    async fn check_for_updates(&self) -> Option<(String, String)> {
        None
    }
    async fn play_vod(
        &self,
        _vod: VodItem,
        _season: Option<Season>,
        _episode: Option<Episode>,
        _local_path: Option<std::path::PathBuf>,
    ) -> Result<String, DomainError> {
        Err(DomainError::ExternalToolMissing(
            "external player backend not configured".to_owned(),
        ))
    }
    #[allow(clippy::too_many_arguments)]
    async fn attach_subtitles(
        &self,
        _video_path: std::path::PathBuf,
        _title: String,
        _year: Option<u16>,
        _season_number: Option<u32>,
        _episode_number: Option<u32>,
        _imdb_id: Option<String>,
        _tmdb_id: Option<u64>,
        _languages: Vec<SubtitleLanguage>,
        _container: OutputContainer,
    ) -> Result<String, DomainError> {
        Err(DomainError::SubtitleProvider(
            "subtitle attachment backend not configured".to_owned(),
        ))
    }
}

//! WHAT: Typed TEA `Action` inputs, secret-free `Effect` commands, and pending draft queues.
//! WHY:  Keeps side effects explicit and `Effect: PartialEq` while isolating draft secrets.
//! FLOW: Terminal/backend event -> `Action` -> `reduce()` -> `Vec<Effect>` + pending queues.

use app_domain::device_profile::SecretPatch;
use app_domain::download::{DownloadEvent, DownloadJobRecord, FfmpegCapabilities};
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
use crossterm::event::{KeyEvent, MouseEvent};
use secrecy::SecretString;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum Action {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Resize(u16, u16),
    Tick,
    ProvidersLoaded(Result<Vec<ProviderProfile>, DomainError>),
    ProviderSaved(Result<Box<ProviderProfile>, DomainError>),
    ProviderDeleted(Result<Uuid, DomainError>),
    CategoriesLoaded {
        seq: u64,
        result: Result<Vec<Category>, DomainError>,
    },
    CatalogPageLoaded {
        seq: u64,
        append: bool,
        result: Result<CatalogPage, DomainError>,
    },
    SeasonsLoaded {
        seq: u64,
        vod_id: String,
        result: Result<Vec<Season>, DomainError>,
    },
    EpisodesLoaded {
        seq: u64,
        season_id: String,
        result: Result<Vec<Episode>, DomainError>,
    },
    FilesLoaded {
        seq: u64,
        episode_id: String,
        result: Result<Vec<MediaFile>, DomainError>,
    },
    PosterLoaded {
        url: MediaUrl,
        result: Result<crate::poster_cache::DecodedPoster, DomainError>,
    },
    TestConnStep(DiagnosticStepUpdate),
    TestConnFinished(Result<ConnectionReport, DomainError>),
    DownloadsLoaded(Result<Vec<DownloadJobRecord>, DomainError>),
    DownloadsEnqueued(Result<Vec<DownloadJobRecord>, DomainError>),
    DownloadEvent(DownloadEvent),
    DownloadActionFailed(String),
    DownloadStreamLagged(u64),
    FfmpegChecked(FfmpegCapabilities),
    SubtitleSettingsLoaded(Result<SubtitleSettings, DomainError>),
    SubtitleSettingsSaved(Result<SubtitleSettings, DomainError>),
    OpenSubtitlesTested(Result<OpenSubtitlesStatus, DomainError>),
    SubtitlesAttached(Result<String, DomainError>),
    PlayStarted(Result<String, DomainError>),
    UpdateChecked(Option<(String, String)>),
    Error(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    LoadProviders,
    SaveProvider {
        draft_name: String,
        edit_id: Option<Uuid>,
    },
    DeleteProvider(Uuid),
    ActivateProvider(Uuid),
    StartTestConnection {
        provider_id: Option<Uuid>,
    },
    CancelTestConnection,
    LoadCategories {
        seq: u64,
    },
    LoadCatalogPage {
        seq: u64,
        query: CatalogQuery,
        append: bool,
    },
    LoadSeasons {
        seq: u64,
        vod: Box<VodItem>,
    },
    LoadEpisodes {
        seq: u64,
        vod: Box<VodItem>,
        season: Season,
    },
    LoadFiles {
        seq: u64,
        season: Season,
        episode: Episode,
    },
    FetchPoster {
        url: MediaUrl,
    },
    LoadDownloads,
    EnqueueDownloads,
    PauseDownload(Uuid),
    PauseAllAndQuit,
    ResumeDownload(Uuid),
    CancelDownload {
        job_id: Uuid,
        discard: bool,
    },
    ClearCompletedDownloads,
    ClearFailedDownloads,
    DeleteDownloads(Vec<Uuid>),
    CheckFfmpeg,
    LoadSubtitleSettings,
    SaveSubtitleSettings,
    TestOpenSubtitles,
    AttachSubtitles,
    PlayVod {
        vod: Box<VodItem>,
        season: Option<Season>,
        episode: Option<Episode>,
        local_path: Option<PathBuf>,
    },
    CheckForUpdates,
    Quit,
}

/// Payload carrying sensitive drafts or patches out of `Effect` so `Effect` stays `PartialEq`.
#[derive(Debug, Clone)]
pub enum PendingDraftEffect {
    Create(ProviderDraft),
    Update(Uuid, ProviderPatch),
    TestNew {
        draft: ProviderDraft,
    },
    TestSaved {
        provider_id: Uuid,
        patch_override: Option<ProviderPatch>,
    },
}

/// Payload carrying `OpenSubtitles` secrets/settings out of `Effect` so `Effect` stays `PartialEq`.
#[derive(Debug, Clone)]
pub enum PendingSubtitleEffect {
    Save {
        settings: SubtitleSettings,
        api_key_patch: SecretPatch,
        password_patch: SecretPatch,
    },
    TestOpenSubtitles {
        api_key_override: Option<SecretString>,
        username_override: Option<String>,
        password_override: Option<SecretString>,
    },
    Attach {
        video_path: PathBuf,
        title: String,
        year: Option<u16>,
        season_number: Option<u32>,
        episode_number: Option<u32>,
        imdb_id: Option<String>,
        tmdb_id: Option<u64>,
        languages: Vec<SubtitleLanguage>,
        container: OutputContainer,
    },
}

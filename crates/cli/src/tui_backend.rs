//! WHAT: Live `AppBackend` implementation bridging `app-tui` to `app-core` and `app-infra`.
//! WHY:  Caches per-provider portal adapters keyed by `updated_at` and runs crash recovery once.
//! FLOW: `Effect` -> `CoreBackend` -> `ProviderService` / `PortalResolverPort` / `DownloadManager`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use app_core::catalog_service::CatalogService;
use app_core::connection_tester::{ConnectionTester, TestTarget};
use app_core::download_manager::DownloadManager;
use app_core::provider_service::ProviderService;
use app_core::subtitle_service::{SubtitleService, SubtitleVideoMeta};
use app_domain::chunk_planner::ParallelDownloadConfig;
use app_domain::device_profile::SecretPatch;
use app_domain::download::{
    DownloadEvent, DownloadJobRecord, DownloadProgress, DownloadRequest, DownloadedMedia,
    FfmpegCapabilities,
};
use app_domain::error::DomainError;
use app_domain::ports::{
    DownloadHistoryStorePort, HandshakeInfo, MediaDownloaderPort, MuxerPort, PortalResolverPort,
    ProfileOutcome, ProviderPatch, StalkerPortalPort,
};
use app_domain::provider::{
    ConnectionReport, DiagnosticStepUpdate, ProviderDraft, ProviderProfile,
};
use app_domain::subtitle::{
    format_subtitle_summary, OpenSubtitlesStatus, OutputContainer, SubtitleLanguage,
    SubtitleSettings,
};
use app_domain::value_objects::{MediaUrl, QualityHeight};
use app_domain::vod::{CatalogPage, CatalogQuery, Category, Episode, MediaFile, Season, VodItem};
use app_infra::media_downloader::{
    build_media_clients, build_media_clients_with_headers, is_loopback_host,
    ParallelMediaDownloader,
};
use app_infra::stalker_http::StalkerHttpAdapter;
use app_tui::backend::AppBackend;
use async_trait::async_trait;
use futures::StreamExt;
use reqwest::Client;
use secrecy::SecretString;
use tokio::sync::{broadcast, mpsc, RwLock};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info};
use uuid::Uuid;

const MAX_POSTER_BYTES: usize = 4 * 1024 * 1024;
const POSTER_TIMEOUT: Duration = Duration::from_secs(10);

struct ProviderSession {
    updated_at: String,
    portal: Arc<StalkerHttpAdapter>,
    media_client: Client,
    loopback_media_client: Client,
    downloader: Arc<ParallelMediaDownloader>,
}

type SessionCache = Arc<RwLock<HashMap<Uuid, Arc<ProviderSession>>>>;
type ActiveIdSlot = Arc<RwLock<Option<Uuid>>>;

/// Resolves per-provider portal adapters without breaking active jobs on provider switches.
pub struct ServicePortalResolver {
    providers: Arc<ProviderService>,
    cache: SessionCache,
}

impl ServicePortalResolver {
    #[must_use]
    pub fn fresh(providers: Arc<ProviderService>) -> Self {
        Self {
            providers,
            cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    fn with_cache(providers: Arc<ProviderService>, cache: SessionCache) -> Self {
        Self { providers, cache }
    }

    async fn resolve_session(
        &self,
        provider_id: Uuid,
    ) -> Result<Arc<ProviderSession>, DomainError> {
        let profile = self.providers.get_provider(provider_id).await?;
        let version_key = profile.updated_at.to_string();
        if let Some(existing) = self.cache.read().await.get(&provider_id).cloned() {
            if existing.updated_at == version_key {
                return Ok(existing);
            }
        }
        let (profile, mac, _password, device_secrets) =
            self.providers.load_runtime_credentials(provider_id).await?;
        let dp = &profile.device_profile;
        let portal = Arc::new(StalkerHttpAdapter::with_identity(
            profile.portal_url.clone(),
            mac,
            dp.clone(),
            device_secrets,
        )?);
        let (media_client, loopback_media_client) = build_media_clients_with_headers(
            dp.effective_media_user_agent(),
            dp.media_referer.as_ref(),
        )?;
        let downloader = Arc::new(ParallelMediaDownloader::new(
            media_client.clone(),
            loopback_media_client.clone(),
        ));
        let session = Arc::new(ProviderSession {
            updated_at: profile.updated_at.to_string(),
            portal,
            media_client,
            loopback_media_client,
            downloader,
        });
        self.cache
            .write()
            .await
            .insert(provider_id, Arc::clone(&session));
        info!(provider_id = %profile.id, preset = dp.preset.as_str(), "provider session cached");
        Ok(session)
    }
}

#[async_trait]
impl PortalResolverPort for ServicePortalResolver {
    async fn resolve_portal(
        &self,
        provider_id: Uuid,
    ) -> Result<Arc<dyn StalkerPortalPort>, DomainError> {
        Ok(self.resolve_session(provider_id).await?.portal.clone())
    }

    async fn max_concurrent_jobs(&self, provider_id: Uuid) -> Option<usize> {
        self.providers
            .get_provider(provider_id)
            .await
            .ok()
            .map(|p| usize::from(p.max_concurrent_jobs.clamp(1, 4)))
    }
}

struct ActivePortal(Arc<ServicePortalResolver>, ActiveIdSlot);

impl ActivePortal {
    async fn current(&self) -> Result<Arc<StalkerHttpAdapter>, DomainError> {
        let id = self.1.read().await.ok_or_else(|| {
            DomainError::ProviderNotFound("no active provider selected".to_owned())
        })?;
        Ok(self.0.resolve_session(id).await?.portal.clone())
    }
}

#[async_trait]
impl StalkerPortalPort for ActivePortal {
    async fn probe_reachability(&self) -> Result<(), DomainError> {
        self.current().await?.probe_reachability().await
    }
    async fn handshake(&self) -> Result<HandshakeInfo, DomainError> {
        self.current().await?.handshake().await
    }
    async fn verify_profile(
        &self,
        username: Option<String>,
        password: Option<SecretString>,
    ) -> Result<ProfileOutcome, DomainError> {
        self.current()
            .await?
            .verify_profile(username, password)
            .await
    }
    async fn list_categories(&self) -> Result<Vec<Category>, DomainError> {
        self.current().await?.list_categories().await
    }
    async fn get_catalog_page(&self, query: CatalogQuery) -> Result<CatalogPage, DomainError> {
        self.current().await?.get_catalog_page(query).await
    }
    async fn list_seasons(&self, vod_id: String) -> Result<Vec<Season>, DomainError> {
        self.current().await?.list_seasons(vod_id).await
    }
    async fn list_episodes(
        &self,
        video_id: String,
        season_id: String,
    ) -> Result<Vec<Episode>, DomainError> {
        self.current()
            .await?
            .list_episodes(video_id, season_id)
            .await
    }
    async fn list_files(
        &self,
        video_id: String,
        season_id: String,
        episode_id: String,
    ) -> Result<Vec<MediaFile>, DomainError> {
        self.current()
            .await?
            .list_files(video_id, season_id, episode_id)
            .await
    }
    async fn create_link(
        &self,
        source: MediaFile,
        episode_number: u32,
    ) -> Result<MediaUrl, DomainError> {
        self.current()
            .await?
            .create_link(source, episode_number)
            .await
    }
}

struct ActiveDownloader(Arc<ServicePortalResolver>, ActiveIdSlot);

impl ActiveDownloader {
    async fn current(&self) -> Result<Arc<ParallelMediaDownloader>, DomainError> {
        let id = self.1.read().await.ok_or_else(|| {
            DomainError::ProviderNotFound("no active provider selected".to_owned())
        })?;
        Ok(self.0.resolve_session(id).await?.downloader.clone())
    }
}

#[async_trait]
impl MediaDownloaderPort for ActiveDownloader {
    async fn probe_hls_duration(
        &self,
        url: &MediaUrl,
        quality: QualityHeight,
        cancel: CancellationToken,
    ) -> Result<Option<f64>, DomainError> {
        self.current()
            .await?
            .probe_hls_duration(url, quality, cancel)
            .await
    }

    async fn download_to_raw(
        &self,
        url: &MediaUrl,
        raw_dest: &Path,
        quality: QualityHeight,
        config: ParallelDownloadConfig,
        job_id: Uuid,
        progress_tx: mpsc::Sender<DownloadProgress>,
        cancel: CancellationToken,
    ) -> Result<DownloadedMedia, DomainError> {
        self.current()
            .await?
            .download_to_raw(url, raw_dest, quality, config, job_id, progress_tx, cancel)
            .await
    }
}

/// Builds a fresh `StalkerHttpAdapter` with complete per-provider device identity.
pub fn build_portal_adapter(
    draft: &ProviderDraft,
) -> Result<Arc<dyn StalkerPortalPort>, DomainError> {
    let adapter = StalkerHttpAdapter::with_identity(
        draft.portal_url.clone(),
        draft.mac.clone(),
        draft.device_profile.clone(),
        draft.device_secrets.clone(),
    )?;
    Ok(Arc::new(adapter))
}

pub struct CoreBackend {
    providers: Arc<ProviderService>,
    tester: Arc<ConnectionTester>,
    muxer: Arc<dyn MuxerPort>,
    cache: SessionCache,
    active_id: ActiveIdSlot,
    resolver: Arc<ServicePortalResolver>,
    catalog: Arc<CatalogService>,
    downloads: Arc<DownloadManager>,
    subtitles: Option<Arc<SubtitleService>>,
    update_store: Option<Arc<app_infra::sqlite_store::SqliteProviderStore>>,
}

impl CoreBackend {
    #[must_use]
    pub fn new(
        providers: Arc<ProviderService>,
        tester: Arc<ConnectionTester>,
        history: Arc<dyn DownloadHistoryStorePort>,
        muxer: Arc<dyn MuxerPort>,
        max_concurrent_jobs: usize,
    ) -> Self {
        Self::with_subtitle_service(providers, tester, history, muxer, max_concurrent_jobs, None)
    }

    #[must_use]
    pub fn with_subtitle_service(
        providers: Arc<ProviderService>,
        tester: Arc<ConnectionTester>,
        history: Arc<dyn DownloadHistoryStorePort>,
        muxer: Arc<dyn MuxerPort>,
        max_concurrent_jobs: usize,
        subtitles: Option<Arc<SubtitleService>>,
    ) -> Self {
        let cache: SessionCache = Arc::new(RwLock::new(HashMap::new()));
        let active_id: ActiveIdSlot = Arc::new(RwLock::new(None));
        let resolver = Arc::new(ServicePortalResolver::with_cache(
            Arc::clone(&providers),
            Arc::clone(&cache),
        ));
        let portal: Arc<dyn StalkerPortalPort> =
            Arc::new(ActivePortal(Arc::clone(&resolver), Arc::clone(&active_id)));
        let downloader: Arc<dyn MediaDownloaderPort> = Arc::new(ActiveDownloader(
            Arc::clone(&resolver),
            Arc::clone(&active_id),
        ));
        let catalog = Arc::new(CatalogService::new(Arc::clone(&portal)));
        let mut manager = DownloadManager::new(
            portal,
            downloader,
            Arc::clone(&muxer),
            history,
            max_concurrent_jobs,
        )
        .with_portal_resolver(resolver.clone());
        if let Some(sub) = &subtitles {
            manager = manager.with_subtitle_service(Arc::clone(sub));
        }
        let downloads = Arc::new(manager);
        Self {
            providers,
            tester,
            muxer,
            cache,
            active_id,
            resolver,
            catalog,
            downloads,
            subtitles,
            update_store: None,
        }
    }

    #[must_use]
    pub fn with_update_store(
        mut self,
        store: Arc<app_infra::sqlite_store::SqliteProviderStore>,
    ) -> Self {
        self.update_store = Some(store);
        self
    }

    pub async fn startup_init(&self) -> Result<(), DomainError> {
        let recovered = self.downloads.recover_interrupted_jobs().await?;
        if recovered > 0 {
            info!(recovered, "marked interrupted downloads paused for resume");
        }
        self.refresh_active_session().await
    }

    pub async fn refresh_active_session(&self) -> Result<(), DomainError> {
        let list = self.providers.list_providers().await?;
        let active = list.into_iter().find(|p| p.is_active).map(|p| p.id);
        *self.active_id.write().await = active;
        if let Some(id) = active {
            let _ = self.resolver.resolve_session(id).await?;
        }
        Ok(())
    }

    async fn poster_client_for(&self, url: &MediaUrl) -> Result<Client, DomainError> {
        if let Some(id) = *self.active_id.read().await {
            if let Ok(sess) = self.resolver.resolve_session(id).await {
                return Ok(if is_loopback_host(url) {
                    sess.loopback_media_client.clone()
                } else {
                    sess.media_client.clone()
                });
            }
        }
        let (std_client, loopback_client) = build_media_clients()?;
        Ok(if is_loopback_host(url) {
            loopback_client
        } else {
            std_client
        })
    }
}

#[async_trait]
impl AppBackend for CoreBackend {
    async fn load_providers(&self) -> Result<Vec<ProviderProfile>, DomainError> {
        let list = self.providers.list_providers().await?;
        if self.active_id.read().await.is_none() && list.iter().any(|p| p.is_active) {
            self.refresh_active_session().await?;
        }
        Ok(list)
    }

    async fn create_provider(&self, draft: ProviderDraft) -> Result<ProviderProfile, DomainError> {
        let created = self.providers.add_provider(draft).await?;
        if created.is_active {
            self.refresh_active_session().await?;
        }
        Ok(created)
    }

    async fn update_provider(
        &self,
        id: Uuid,
        patch: ProviderPatch,
    ) -> Result<ProviderProfile, DomainError> {
        let updated = self.providers.update_provider(id, patch).await?;
        self.cache.write().await.remove(&id);
        if updated.is_active {
            self.refresh_active_session().await?;
        }
        Ok(updated)
    }

    async fn delete_provider(&self, id: Uuid) -> Result<(), DomainError> {
        self.providers.delete_provider(id).await?;
        self.cache.write().await.remove(&id);
        if *self.active_id.read().await == Some(id) {
            self.refresh_active_session().await?;
        }
        Ok(())
    }

    async fn activate_provider(&self, id: Uuid) -> Result<(), DomainError> {
        self.providers.set_active_provider(id).await?;
        self.refresh_active_session().await
    }

    async fn test_connection(
        &self,
        provider_id: Option<Uuid>,
        draft: ProviderDraft,
        progress_tx: mpsc::Sender<DiagnosticStepUpdate>,
        cancel: CancellationToken,
    ) -> Result<ConnectionReport, DomainError> {
        self.tester
            .run(TestTarget { provider_id, draft }, progress_tx, cancel)
            .await
    }

    async fn test_saved_provider(
        &self,
        provider_id: Uuid,
        patch_override: Option<ProviderPatch>,
        progress_tx: mpsc::Sender<DiagnosticStepUpdate>,
        cancel: CancellationToken,
    ) -> Result<ConnectionReport, DomainError> {
        let draft = self
            .providers
            .build_test_draft(provider_id, patch_override)
            .await?;
        self.tester
            .run(
                TestTarget {
                    provider_id: Some(provider_id),
                    draft,
                },
                progress_tx,
                cancel,
            )
            .await
    }

    async fn load_categories(&self) -> Result<Vec<Category>, DomainError> {
        self.catalog.list_categories().await
    }

    async fn load_catalog_page(&self, query: CatalogQuery) -> Result<CatalogPage, DomainError> {
        self.catalog.browse(query).await
    }

    async fn load_seasons(&self, vod: VodItem) -> Result<Vec<Season>, DomainError> {
        self.catalog.list_seasons(&vod).await
    }

    async fn load_episodes(
        &self,
        vod: VodItem,
        season: Season,
    ) -> Result<Vec<Episode>, DomainError> {
        self.catalog.list_episodes(&vod, &season).await
    }

    async fn load_files(
        &self,
        season: Season,
        episode: Episode,
    ) -> Result<Vec<MediaFile>, DomainError> {
        self.catalog.list_files(&season, &episode).await
    }

    async fn fetch_poster_bytes(&self, url: MediaUrl) -> Result<Vec<u8>, DomainError> {
        debug!("fetching poster bytes");
        let client = self.poster_client_for(&url).await?;
        let resp = client
            .get(url.as_str())
            .timeout(POSTER_TIMEOUT)
            .send()
            .await
            .map_err(|e| DomainError::Network(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(DomainError::Network(format!(
                "poster HTTP {}",
                resp.status().as_u16()
            )));
        }
        if let Some(len) = resp.content_length() {
            if usize::try_from(len).is_ok_and(|n| n > MAX_POSTER_BYTES) {
                return Err(DomainError::ResponseTooLarge {
                    limit_bytes: MAX_POSTER_BYTES as u64,
                });
            }
        }
        let mut buf = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| DomainError::Network(e.to_string()))?;
            if buf.len().saturating_add(bytes.len()) > MAX_POSTER_BYTES {
                return Err(DomainError::ResponseTooLarge {
                    limit_bytes: MAX_POSTER_BYTES as u64,
                });
            }
            buf.extend_from_slice(&bytes);
        }
        Ok(buf)
    }

    async fn check_ffmpeg(&self) -> FfmpegCapabilities {
        self.muxer.probe_binaries().await
    }

    fn subscribe_downloads(&self) -> broadcast::Receiver<DownloadEvent> {
        self.downloads.subscribe()
    }

    async fn list_downloads(&self) -> Result<Vec<DownloadJobRecord>, DomainError> {
        self.downloads.list_history(None, 200).await
    }

    async fn enqueue_downloads(
        &self,
        requests: Vec<DownloadRequest>,
    ) -> Result<Vec<DownloadJobRecord>, DomainError> {
        let mut created = Vec::new();
        for req in requests {
            let expanded = self.expand_download_request(req).await?;
            for real_req in expanded {
                created.push(self.downloads.enqueue(real_req).await?);
            }
        }
        Ok(created)
    }

    async fn cancel_download(&self, job_id: Uuid, discard: bool) -> Result<(), DomainError> {
        self.downloads.cancel(job_id, discard).await
    }

    async fn pause_download(&self, job_id: Uuid) -> Result<(), DomainError> {
        self.downloads.pause(job_id).await
    }

    async fn pause_all_downloads(&self) -> usize {
        self.downloads.pause_all().await
    }

    async fn resume_download(&self, job_id: Uuid) -> Result<DownloadJobRecord, DomainError> {
        self.downloads.resume(job_id).await
    }

    async fn clear_completed_downloads(&self) -> Result<u64, DomainError> {
        self.downloads.clear_completed(None).await
    }

    async fn clear_failed_downloads(&self) -> Result<u64, DomainError> {
        self.downloads.clear_failed(None).await
    }

    async fn delete_downloads(&self, ids: Vec<Uuid>) -> Result<u64, DomainError> {
        self.downloads.delete_jobs(&ids).await
    }

    async fn load_subtitle_settings(&self) -> Result<SubtitleSettings, DomainError> {
        match &self.subtitles {
            Some(svc) => svc.load_settings().await,
            None => Ok(SubtitleSettings::default()),
        }
    }

    async fn save_subtitle_settings(
        &self,
        settings: SubtitleSettings,
        api_key_patch: SecretPatch,
        password_patch: SecretPatch,
    ) -> Result<SubtitleSettings, DomainError> {
        let svc = self.subtitles.as_ref().ok_or_else(|| {
            DomainError::SubtitleProvider("subtitle service unavailable".to_owned())
        })?;
        svc.save_settings(&settings, api_key_patch, password_patch)
            .await
    }

    async fn test_opensubtitles(
        &self,
        api_key_override: Option<SecretString>,
        username_override: Option<String>,
        password_override: Option<SecretString>,
    ) -> Result<OpenSubtitlesStatus, DomainError> {
        let svc = self.subtitles.as_ref().ok_or_else(|| {
            DomainError::SubtitleProvider("subtitle service unavailable".to_owned())
        })?;
        svc.test_opensubtitles(api_key_override, username_override, password_override)
            .await
    }

    async fn check_for_updates(&self) -> Option<(String, String)> {
        let store = self.update_store.as_ref()?;
        let now = jiff::Timestamp::now();
        let current = env!("CARGO_PKG_VERSION");
        let exe = std::env::current_exe().ok()?;
        let receipt = exe
            .parent()
            .is_some_and(|dir| dir.join("fedelm-receipt.json").exists());
        let cmd = app_domain::update::detect_install_method(&exe, receipt)
            .upgrade_command()
            .to_owned();

        if let Ok(Some(cached)) = store.load_update_check().await {
            let age = now.duration_since(cached.last_checked_at);
            if age.as_secs() < 86_400 {
                let latest = cached.latest_version?;
                return app_domain::update::is_newer_version(current, &latest)
                    .ok()
                    .filter(|&newer| newer)
                    .map(|_| (latest, cmd));
            }
        }

        let repo = std::env::var("FEDELM_UPDATE_REPO")
            .unwrap_or_else(|_| app_domain::update::DEFAULT_UPDATE_REPO.to_owned());
        let updater = app_infra::updater::ReleaseUpdater::new().ok()?;
        let info = updater
            .check_latest_release(&repo, current, app_domain::update::current_target_triple())
            .await
            .ok()?;
        let _ = store
            .save_update_check(&app_domain::update::UpdateCheckCache {
                last_checked_at: now,
                latest_version: Some(info.latest_version.clone()),
                release_url: Some(info.release_url),
            })
            .await;
        info.update_available.then_some((info.latest_version, cmd))
    }

    async fn attach_subtitles(
        &self,
        video_path: std::path::PathBuf,
        title: String,
        year: Option<u16>,
        season_number: Option<u32>,
        episode_number: Option<u32>,
        imdb_id: Option<String>,
        tmdb_id: Option<u64>,
        languages: Vec<SubtitleLanguage>,
        container: OutputContainer,
    ) -> Result<String, DomainError> {
        let meta = SubtitleVideoMeta {
            title,
            year,
            is_episode: season_number.is_some() && episode_number.is_some(),
            season_number,
            episode_number,
            imdb_id,
            tmdb_id,
        };
        let (verified, _warnings) = self
            .downloads
            .attach_subtitles_to_existing(
                &video_path,
                meta,
                languages,
                0,
                Some(container),
                CancellationToken::new(),
            )
            .await?;
        Ok(format_subtitle_summary(&verified.subtitles).unwrap_or_else(|| "embedded".to_owned()))
    }

    async fn play_vod(
        &self,
        vod: VodItem,
        season: Option<Season>,
        episode: Option<Episode>,
        local_path: Option<std::path::PathBuf>,
    ) -> Result<String, DomainError> {
        if let Some(path) = local_path.filter(|p| p.is_file()) {
            let target = path.to_string_lossy().into_owned();
            let kind = tokio::task::spawn_blocking(move || {
                app_infra::player_launcher::launch_media(&target, None, None)
            })
            .await
            .map_err(|e| DomainError::ExternalToolMissing(format!("player task failed: {e}")))??;
            return Ok(format!("Opened in {} (local)", kind.label()));
        }

        let active_id = (*self.active_id.read().await).ok_or_else(|| {
            DomainError::ProviderNotFound("no active provider selected".to_owned())
        })?;
        let profile = self.providers.get_provider(active_id).await?;
        let session = self.resolver.resolve_session(active_id).await?;
        let season_number = season.as_ref().map(|s| s.number);
        let episode_number = episode.as_ref().map(|e| e.number);
        let (source, ep_num) = if let (Some(season), Some(episode)) = (season, episode) {
            let files = self.catalog.list_files(&season, &episode).await?;
            let chosen = self.catalog.resolve_playable_file(
                &files,
                profile.default_language.as_deref(),
                profile.default_quality,
            )?;
            (chosen, episode.number)
        } else {
            let chosen = self
                .catalog
                .resolve_movie_file(
                    &vod,
                    profile.default_language.as_deref(),
                    profile.default_quality,
                )
                .await?;
            // WHY: Movies must send `series=0`; sending `1` makes Stalker portals return episode 1 of another asset.
            (chosen, 0)
        };
        let link = session
            .portal
            .create_link_with_subtitles(source, ep_num)
            .await?;
        let (sub_paths, has_hls_subs) = self
            .resolve_live_subtitles(
                &session,
                &vod,
                season_number,
                episode_number,
                &link,
                profile.default_quality,
            )
            .await;
        let sub_count = sub_paths.len();
        let ua = profile
            .device_profile
            .effective_media_user_agent()
            .to_owned();
        let referer = profile
            .device_profile
            .media_referer
            .as_ref()
            .map(|r| r.as_str().to_owned());
        let target = link.url.as_str().to_owned();
        let kind = tokio::task::spawn_blocking(move || {
            app_infra::player_launcher::launch_media_with_subs(
                &target,
                Some(&ua),
                referer.as_deref(),
                &sub_paths,
            )
        })
        .await
        .map_err(|e| DomainError::ExternalToolMissing(format!("player task failed: {e}")))??;
        let suffix = match (sub_count, has_hls_subs) {
            (0, false) => String::new(),
            (0, true) => " (+HLS subs)".to_owned(),
            (1, false) => " (+1 sub)".to_owned(),
            (1, true) => " (+1 sub, +HLS)".to_owned(),
            (n, false) => format!(" (+{n} subs)"),
            (n, true) => format!(" (+{n} subs, +HLS)"),
        };
        Ok(format!("Streaming live in {}{suffix}", kind.label()))
    }
}

impl CoreBackend {
    async fn expand_download_request(
        &self,
        mut req: DownloadRequest,
    ) -> Result<Vec<DownloadRequest>, DomainError> {
        let session = self.resolver.resolve_session(req.provider_id).await?;
        let portal_catalog = CatalogService::new(session.portal.clone());
        match req.source_file.protocol.as_str() {
            "lazy_all_seasons" | "lazy_season" => {
                let all_seasons = req.source_file.protocol == "lazy_all_seasons";
                let vod = VodItem {
                    id: req.vod_id.clone(),
                    name: req.show_title.clone(),
                    kind: app_domain::vod::VodKind::Series,
                    year: req.year,
                    rating: None,
                    genres: vec![],
                    director: None,
                    actors: vec![],
                    description: None,
                    poster_url: None,
                    added_at: None,
                    cmd: None,
                    legacy_series_episodes: vec![],
                    imdb_id: req.imdb_id.clone(),
                    tmdb_id: req.tmdb_id,
                };
                let seasons = portal_catalog.list_seasons(&vod).await?;
                let targets: Vec<_> = if all_seasons {
                    seasons
                } else {
                    let want = req.season_number.unwrap_or(1);
                    vec![seasons
                        .into_iter()
                        .find(|s| s.number == want)
                        .ok_or_else(|| {
                            DomainError::InvalidEpisodeSelection(format!("season {want} not found"))
                        })?]
                };
                let mut out = Vec::new();
                for season in targets {
                    let episodes = portal_catalog.list_episodes(&vod, &season).await?;
                    for ep in episodes {
                        let files = portal_catalog.list_files(&season, &ep).await?;
                        let chosen = portal_catalog.resolve_playable_file(
                            &files,
                            req.language.as_deref(),
                            req.quality,
                        )?;
                        let mut ep_req = req.clone();
                        ep_req.season_number = Some(season.number);
                        ep_req.episode_number = Some(ep.number);
                        ep_req.source_file = chosen;
                        out.push(ep_req);
                    }
                }
                Ok(out)
            }
            "lazy" => {
                let season_id = req.source_file.video_id.clone();
                let ep_id = req.source_file.series_id.clone();
                let files = session
                    .portal
                    .list_files(req.vod_id.clone(), season_id, ep_id)
                    .await?;
                req.source_file = portal_catalog.resolve_playable_file(
                    &files,
                    req.language.as_deref(),
                    req.quality,
                )?;
                Ok(vec![req])
            }
            _ if req.season_number.is_none() && req.episode_number.is_none() => {
                let vod = VodItem {
                    id: req.vod_id.clone(),
                    name: req.show_title.clone(),
                    kind: app_domain::vod::VodKind::Movie,
                    year: req.year,
                    rating: None,
                    genres: vec![],
                    director: None,
                    actors: vec![],
                    description: None,
                    poster_url: None,
                    added_at: None,
                    cmd: (!req.source_file.cmd.trim().is_empty())
                        .then(|| req.source_file.cmd.clone()),
                    legacy_series_episodes: vec![],
                    imdb_id: req.imdb_id.clone(),
                    tmdb_id: req.tmdb_id,
                };
                req.source_file = portal_catalog
                    .resolve_movie_file(&vod, req.language.as_deref(), req.quality)
                    .await?;
                Ok(vec![req])
            }
            _ => Ok(vec![req]),
        }
    }

    async fn resolve_live_subtitles(
        &self,
        session: &ProviderSession,
        vod: &VodItem,
        season_number: Option<u32>,
        episode_number: Option<u32>,
        link: &app_domain::subtitle::ResolvedMediaLink,
        quality: QualityHeight,
    ) -> (Vec<std::path::PathBuf>, bool) {
        if app_infra::player_launcher::detect_player().0
            == app_domain::player::PlayerKind::SystemDefault
        {
            return (Vec::new(), false);
        }
        let cancel = CancellationToken::new();
        let hls_langs = if link
            .url
            .as_url()
            .path()
            .to_ascii_lowercase()
            .ends_with(".m3u8")
        {
            session
                .downloader
                .peek_hls_subtitle_langs(&link.url, quality, &cancel)
                .await
        } else {
            Vec::new()
        };
        let has_hls_subs = !hls_langs.is_empty();
        let Some(sub_svc) = &self.subtitles else {
            return (Vec::new(), has_hls_subs);
        };
        let settings = sub_svc.default_settings_or_fallback().await;
        if settings.policy == app_domain::subtitle::SubtitlePolicy::Off {
            return (Vec::new(), has_hls_subs);
        }
        let hls_covered: Vec<String> = hls_langs.iter().map(|l| l.iso639_2().to_owned()).collect();
        let safe_id = app_domain::selection::clean_name(&vod.id);
        let sub_dir = app_infra::paths::AppPaths::resolve()
            .map_or_else(
                |_| std::env::temp_dir().join("fedelm-live-subs"),
                |p| p.cache_dir().join("live_subs"),
            )
            .join(safe_id);
        let meta = SubtitleVideoMeta {
            title: vod.name.clone(),
            year: vod.year,
            is_episode: season_number.is_some() && episode_number.is_some(),
            season_number,
            episode_number,
            imdb_id: vod.imdb_id.clone(),
            tmdb_id: vod.tmdb_id,
        };
        // Bound live subtitle lookup so slow external APIs never delay launching the player.
        let resolved = tokio::time::timeout(
            Duration::from_secs(6),
            sub_svc.resolve_subtitles_with_covered_langs(
                Path::new(""),
                &sub_dir,
                settings.policy,
                &settings.preferred_languages,
                &meta,
                &[],
                &link.subtitles,
                &hls_covered,
                0,
                &cancel,
            ),
        )
        .await;
        match resolved {
            Ok((tracks, _warnings)) => (tracks.into_iter().map(|t| t.path).collect(), has_hls_subs),
            Err(_) => (Vec::new(), has_hls_subs),
        }
    }
}

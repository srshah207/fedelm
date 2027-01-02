//! WHAT: Zero-network, zero-disk, zero-keyring in-memory `AppBackend` for `fedelm --demo`.
//! WHY:  Lets users explore every TUI feature safely with live simulated IDM progress and diagnostics.
//! FLOW: `fedelm --demo` -> `DemoBackend` -> Simulated providers, catalog, downloads, and subtitles.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use app_domain::chunk_planner::ChunkVisualState;
use app_domain::device_profile::{DeviceIdentitySummary, DevicePreset, DeviceProfile, SecretPatch};
use app_domain::download::{
    DownloadEvent, DownloadJobRecord, DownloadProgress, DownloadRequest, DownloadStatus,
    FfmpegCapabilities,
};
use app_domain::error::DomainError;
use app_domain::ports::ProviderPatch;
use app_domain::provider::{
    ConnectionReport, DiagnosticStage, DiagnosticStatus, DiagnosticStepUpdate, ProviderDraft,
    ProviderProfile, SecretBackend, TestStatus,
};
use app_domain::subtitle::{
    OpenSubtitlesStatus, OutputContainer, SubtitleLanguage, SubtitlePolicy, SubtitleSettings,
};
use app_domain::value_objects::{MediaUrl, PortalUrl, QualityHeight};
use app_domain::vod::{
    CatalogPage, CatalogQuery, Category, Episode, MediaFile, Season, VodItem, VodKind,
};
use app_tui::backend::AppBackend;
use async_trait::async_trait;
use jiff::Timestamp;
use secrecy::SecretString;
use tokio::sync::{broadcast, mpsc, Mutex};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct DemoState {
    providers: Vec<ProviderProfile>,
    jobs: Vec<DownloadJobRecord>,
    subtitle_settings: SubtitleSettings,
    tick: u64,
}

pub struct DemoBackend {
    state: Arc<Mutex<DemoState>>,
    catalog: Vec<VodItem>,
    categories: Vec<Category>,
    events_tx: broadcast::Sender<DownloadEvent>,
    ticker_cancel: CancellationToken,
}

impl Default for DemoBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DemoBackend {
    fn drop(&mut self) {
        self.ticker_cancel.cancel();
    }
}

impl DemoBackend {
    #[must_use]
    pub fn new() -> Self {
        let now: Timestamp = "2026-12-29T16:00:00Z"
            .parse()
            .unwrap_or_else(|_| Timestamp::now());
        let providers = seed_providers(now);
        let active_pid = providers[0].id;
        let jobs = seed_jobs(active_pid, now);
        let subtitle_settings = SubtitleSettings {
            default_container: OutputContainer::Mp4,
            policy: SubtitlePolicy::FallbackToOpenSubtitles,
            preferred_languages: vec![
                SubtitleLanguage::parse("eng").unwrap_or_else(|_| unreachable!()),
                SubtitleLanguage::parse("hin").unwrap_or_else(|_| unreachable!()),
            ],
            opensubtitles_enabled: true,
            opensubtitles_username: Some("demo_viewer".to_owned()),
            opensubtitles_has_api_key: true,
            opensubtitles_has_password: false,
            opensubtitles_remaining_quota: Some(18),
            opensubtitles_quota_reset_at: Some("2026-12-30T00:00:00Z".to_owned()),
            ..SubtitleSettings::default()
        };
        let (events_tx, _) = broadcast::channel(128);
        let state = Arc::new(Mutex::new(DemoState {
            providers,
            jobs,
            subtitle_settings,
            tick: 0,
        }));
        let ticker_cancel = CancellationToken::new();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let st = Arc::clone(&state);
            let tx = events_tx.clone();
            let cancel = ticker_cancel.clone();
            handle.spawn(run_demo_ticker(st, tx, cancel));
        }
        Self {
            state,
            catalog: seed_catalog(),
            categories: seed_categories(),
            events_tx,
            ticker_cancel,
        }
    }
}

async fn run_demo_ticker(
    state: Arc<Mutex<DemoState>>,
    tx: broadcast::Sender<DownloadEvent>,
    cancel: CancellationToken,
) {
    let mut interval = tokio::time::interval(Duration::from_millis(250));
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            _ = interval.tick() => {
                let updates = advance_demo_jobs(&state).await;
                for ev in updates {
                    let _ = tx.send(ev);
                }
            }
        }
    }
}

async fn advance_demo_jobs(state: &Arc<Mutex<DemoState>>) -> Vec<DownloadEvent> {
    let mut guard = state.lock().await;
    guard.tick = guard.tick.wrapping_add(1);
    let tick = guard.tick;
    let throttled = (tick / 12) % 4 == 2;
    let mut events = Vec::new();
    for job in &mut guard.jobs {
        if job.status != DownloadStatus::Downloading {
            continue;
        }
        let total = job.total_bytes.unwrap_or(1_000_000_000).max(1);
        #[allow(clippy::cast_precision_loss)]
        let speed_mb = if throttled {
            9.2 + ((tick % 5) as f64) * 0.7
        } else {
            15.0 + ((tick % 9) as f64) * 1.1
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let speed_bps = (speed_mb * 1_000_000.0) as u64;
        let step = speed_bps / 4;
        job.downloaded_bytes = (job.downloaded_bytes.saturating_add(step)).min(total);
        if job.downloaded_bytes >= total {
            job.downloaded_bytes = total / 4; // Loop demo progress continuously.
        }
        let chunks_total = 16_usize;
        let done_chunks =
            usize::try_from((job.downloaded_bytes * chunks_total as u64) / total).unwrap_or(0);
        let mut chunk_states = Vec::with_capacity(chunks_total);
        for i in 0..chunks_total {
            chunk_states.push(if i < done_chunks {
                ChunkVisualState::Done
            } else if i == done_chunks && throttled {
                ChunkVisualState::Retrying
            } else if i < done_chunks.saturating_add(2) {
                ChunkVisualState::Active
            } else {
                ChunkVisualState::Pending
            });
        }
        let remaining = total.saturating_sub(job.downloaded_bytes);
        let eta = (speed_bps > 0).then(|| remaining / speed_bps);
        events.push(DownloadEvent::Progress(DownloadProgress {
            job_id: job.id,
            bytes_downloaded: job.downloaded_bytes,
            total_bytes: Some(total),
            segments_completed: None,
            segments_total: None,
            active_connections: if throttled { 4 } else { 8 },
            target_connections: 8,
            chunks_completed: u32::try_from(done_chunks).unwrap_or(0),
            chunks_total: Some(u32::try_from(chunks_total).unwrap_or(16)),
            chunk_states,
            speed_bytes_per_sec: speed_bps,
            eta_secs: eta,
            throttle_notice: throttled
                .then(|| "HTTP 429: AIMD step-down 8 -> 4 conns (Retry-After 3s)".to_owned()),
        }));
    }
    events
}

#[async_trait]
impl AppBackend for DemoBackend {
    async fn load_providers(&self) -> Result<Vec<ProviderProfile>, DomainError> {
        Ok(self.state.lock().await.providers.clone())
    }

    async fn create_provider(&self, draft: ProviderDraft) -> Result<ProviderProfile, DomainError> {
        let now = Timestamp::now();
        let profile = ProviderProfile {
            id: Uuid::new_v4(),
            name: draft.name,
            portal_url: draft.portal_url,
            allow_insecure_http: draft.allow_insecure_http,
            secret_backend: SecretBackend::Memory,
            has_portal_auth: draft.portal_password.is_some(),
            portal_username: draft.portal_username,
            default_language: draft.default_language,
            default_quality: draft.default_quality,
            default_output_dir: draft.default_output_dir,
            max_connections: draft.max_connections,
            max_concurrent_jobs: draft.max_concurrent_jobs,
            chunk_size_mb: draft.chunk_size_mb,
            identity_summary: DeviceIdentitySummary {
                has_serial_number: draft.device_secrets.serial_number.is_some(),
                has_device_id: draft.device_secrets.device_id.is_some(),
                has_device_id2: draft.device_secrets.device_id2.is_some(),
                has_signature: draft.device_secrets.signature.is_some(),
            },
            device_profile: draft.device_profile,
            is_active: false,
            last_test_status: None,
            last_test_latency_ms: None,
            last_test_message: None,
            last_tested_at: None,
            created_at: now,
            updated_at: now,
        };
        self.state.lock().await.providers.push(profile.clone());
        Ok(profile)
    }

    async fn update_provider(
        &self,
        id: Uuid,
        patch: ProviderPatch,
    ) -> Result<ProviderProfile, DomainError> {
        let mut guard = self.state.lock().await;
        let p = guard
            .providers
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(|| DomainError::ProviderNotFound(id.to_string()))?;
        if let Some(name) = patch.name {
            p.name = name;
        }
        if let Some(url) = patch.portal_url {
            p.portal_url = url;
        }
        if let Some(dp) = patch.device_profile {
            p.device_profile = dp;
        }
        if let Some(conns) = patch.max_connections {
            p.max_connections = conns;
        }
        p.updated_at = Timestamp::now();
        Ok(p.clone())
    }

    async fn delete_provider(&self, id: Uuid) -> Result<(), DomainError> {
        self.state.lock().await.providers.retain(|p| p.id != id);
        Ok(())
    }

    async fn activate_provider(&self, id: Uuid) -> Result<(), DomainError> {
        let mut guard = self.state.lock().await;
        for p in &mut guard.providers {
            p.is_active = p.id == id;
        }
        Ok(())
    }

    async fn test_connection(
        &self,
        _provider_id: Option<Uuid>,
        _draft: ProviderDraft,
        progress_tx: mpsc::Sender<DiagnosticStepUpdate>,
        cancel: CancellationToken,
    ) -> Result<ConnectionReport, DomainError> {
        simulate_five_stage_test(progress_tx, cancel).await
    }

    async fn test_saved_provider(
        &self,
        provider_id: Uuid,
        _patch_override: Option<ProviderPatch>,
        progress_tx: mpsc::Sender<DiagnosticStepUpdate>,
        cancel: CancellationToken,
    ) -> Result<ConnectionReport, DomainError> {
        let report = simulate_five_stage_test(progress_tx, cancel).await?;
        let mut guard = self.state.lock().await;
        if let Some(p) = guard.providers.iter_mut().find(|p| p.id == provider_id) {
            p.last_test_status = Some(TestStatus::Ok);
            p.last_test_latency_ms = Some(38);
            p.last_test_message = Some(report.summary.clone());
            p.last_tested_at = Some(Timestamp::now());
        }
        Ok(report)
    }

    async fn load_categories(&self) -> Result<Vec<Category>, DomainError> {
        Ok(self.categories.clone())
    }

    async fn load_catalog_page(&self, query: CatalogQuery) -> Result<CatalogPage, DomainError> {
        let mut items: Vec<VodItem> = self
            .catalog
            .iter()
            .filter(|v| {
                let cat_ok = query.category_id == "*"
                    || v.genres
                        .iter()
                        .any(|g| g.eq_ignore_ascii_case(&query.category_id));
                let search_ok = query.search.as_deref().is_none_or(|q| {
                    q.trim().is_empty() || v.name.to_lowercase().contains(&q.to_lowercase())
                });
                cat_ok && search_ok
            })
            .cloned()
            .collect();
        app_domain::vod::sort_vod_items(&mut items, query.sort);
        let total = items.len() as u64;
        Ok(CatalogPage {
            items,
            total_items: total,
            page: 1,
            page_size: 50,
            has_more: false,
        })
    }

    async fn load_seasons(&self, vod: VodItem) -> Result<Vec<Season>, DomainError> {
        if vod.kind != VodKind::Series {
            return Ok(Vec::new());
        }
        Ok(vec![
            Season {
                id: format!("{}-s1", vod.id),
                video_id: vod.id.clone(),
                name: "Season 1".to_owned(),
                number: 1,
            },
            Season {
                id: format!("{}-s2", vod.id),
                video_id: vod.id,
                name: "Season 2".to_owned(),
                number: 2,
            },
        ])
    }

    async fn load_episodes(
        &self,
        vod: VodItem,
        season: Season,
    ) -> Result<Vec<Episode>, DomainError> {
        Ok((1..=4)
            .map(|n| Episode {
                id: format!("{}-s{}e{n}", vod.id, season.number),
                video_id: vod.id.clone(),
                season_id: season.id.clone(),
                name: format!("Episode {n}"),
                number: n,
                cmd: format!("demo_cmd_{}_{}_{n}", vod.id, season.number),
                protocol: "http".to_owned(),
            })
            .collect())
    }

    async fn load_files(
        &self,
        _season: Season,
        episode: Episode,
    ) -> Result<Vec<MediaFile>, DomainError> {
        Ok(vec![
            MediaFile {
                id: format!("{}-f1", episode.id),
                video_id: episode.id.clone(),
                series_id: episode.id.clone(),
                name: "English 2160p".to_owned(),
                cmd: format!("demo_2160_{}", episode.id),
                protocol: "http".to_owned(),
                quality: Some(QualityHeight::new(2160)?),
            },
            MediaFile {
                id: format!("{}-f2", episode.id),
                video_id: episode.id.clone(),
                series_id: episode.id.clone(),
                name: "Hindi 1080p".to_owned(),
                cmd: format!("demo_1080_{}", episode.id),
                protocol: "http".to_owned(),
                quality: Some(QualityHeight::new(1080)?),
            },
        ])
    }

    async fn fetch_poster_bytes(&self, _url: MediaUrl) -> Result<Vec<u8>, DomainError> {
        Err(DomainError::Network(
            "demo mode uses text poster".to_owned(),
        ))
    }

    async fn check_ffmpeg(&self) -> FfmpegCapabilities {
        FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("ffmpeg")),
            ffprobe_path: Some(PathBuf::from("ffprobe")),
        }
    }

    fn subscribe_downloads(&self) -> broadcast::Receiver<DownloadEvent> {
        self.events_tx.subscribe()
    }

    async fn list_downloads(&self) -> Result<Vec<DownloadJobRecord>, DomainError> {
        Ok(self.state.lock().await.jobs.clone())
    }

    async fn enqueue_downloads(
        &self,
        requests: Vec<DownloadRequest>,
    ) -> Result<Vec<DownloadJobRecord>, DomainError> {
        let mut guard = self.state.lock().await;
        let mut added = Vec::with_capacity(requests.len());
        let now = Timestamp::now();
        for req in requests {
            let job = DownloadJobRecord {
                id: Uuid::new_v4(),
                provider_id: req.provider_id,
                vod_id: req.vod_id,
                title: req.show_title,
                season_number: req.season_number,
                episode_number: req.episode_number,
                language: req.language,
                quality: req.quality,
                container: req.container,
                output_path: req.output_root.join("demo-output.mp4"),
                duration_secs: None,
                status: DownloadStatus::Downloading,
                error_message: None,
                subtitle_summary: None,
                subtitle_warning: None,
                resume_spec: None,
                downloaded_bytes: 24_000_000,
                total_bytes: Some(900_000_000),
                resumable: true,
                part_dir_name: None,
                paused_at: None,
                created_at: now,
                updated_at: now,
            };
            let _ = self
                .events_tx
                .send(DownloadEvent::Queued(Box::new(job.clone())));
            guard.jobs.insert(0, job.clone());
            added.push(job);
        }
        Ok(added)
    }

    async fn cancel_download(&self, job_id: Uuid, discard: bool) -> Result<(), DomainError> {
        let mut guard = self.state.lock().await;
        if let Some(job) = guard.jobs.iter_mut().find(|j| j.id == job_id) {
            job.status = DownloadStatus::Cancelled;
            if discard {
                job.downloaded_bytes = 0;
            }
            let _ = self.events_tx.send(DownloadEvent::Cancelled { job_id });
        }
        Ok(())
    }

    async fn pause_download(&self, job_id: Uuid) -> Result<(), DomainError> {
        let mut guard = self.state.lock().await;
        if let Some(job) = guard.jobs.iter_mut().find(|j| j.id == job_id) {
            job.status = DownloadStatus::Paused;
            job.paused_at = Some(Timestamp::now());
            let _ = self.events_tx.send(DownloadEvent::Paused {
                job_id,
                downloaded_bytes: job.downloaded_bytes,
                total_bytes: job.total_bytes,
                resumable: true,
            });
        }
        Ok(())
    }

    async fn pause_all_downloads(&self) -> usize {
        let mut guard = self.state.lock().await;
        let mut count = 0_usize;
        for job in &mut guard.jobs {
            if job.status == DownloadStatus::Downloading {
                job.status = DownloadStatus::Paused;
                job.paused_at = Some(Timestamp::now());
                count += 1;
            }
        }
        count
    }

    async fn resume_download(&self, job_id: Uuid) -> Result<DownloadJobRecord, DomainError> {
        let mut guard = self.state.lock().await;
        let job = guard
            .jobs
            .iter_mut()
            .find(|j| j.id == job_id)
            .ok_or_else(|| DomainError::ProviderNotFound(job_id.to_string()))?;
        job.status = DownloadStatus::Downloading;
        job.paused_at = None;
        let _ = self.events_tx.send(DownloadEvent::StageChanged {
            job_id,
            status: DownloadStatus::Downloading,
        });
        Ok(job.clone())
    }

    async fn clear_completed_downloads(&self) -> Result<u64, DomainError> {
        let mut guard = self.state.lock().await;
        let before = guard.jobs.len();
        guard.jobs.retain(|j| j.status != DownloadStatus::Completed);
        let delta = before.saturating_sub(guard.jobs.len());
        Ok(u64::try_from(delta).unwrap_or(0))
    }

    async fn clear_failed_downloads(&self) -> Result<u64, DomainError> {
        let mut guard = self.state.lock().await;
        let before = guard.jobs.len();
        guard.jobs.retain(|j| j.status != DownloadStatus::Failed);
        let delta = before.saturating_sub(guard.jobs.len());
        Ok(u64::try_from(delta).unwrap_or(0))
    }

    async fn delete_downloads(&self, ids: Vec<Uuid>) -> Result<u64, DomainError> {
        let mut guard = self.state.lock().await;
        let before = guard.jobs.len();
        guard.jobs.retain(|j| !ids.contains(&j.id));
        let delta = before.saturating_sub(guard.jobs.len());
        Ok(u64::try_from(delta).unwrap_or(0))
    }

    async fn load_subtitle_settings(&self) -> Result<SubtitleSettings, DomainError> {
        Ok(self.state.lock().await.subtitle_settings.clone())
    }

    async fn save_subtitle_settings(
        &self,
        mut settings: SubtitleSettings,
        api_key_patch: SecretPatch,
        password_patch: SecretPatch,
    ) -> Result<SubtitleSettings, DomainError> {
        match api_key_patch {
            SecretPatch::Replace(_) => settings.opensubtitles_has_api_key = true,
            SecretPatch::Clear => settings.opensubtitles_has_api_key = false,
            SecretPatch::Keep => {}
        }
        match password_patch {
            SecretPatch::Replace(_) => settings.opensubtitles_has_password = true,
            SecretPatch::Clear => settings.opensubtitles_has_password = false,
            SecretPatch::Keep => {}
        }
        self.state.lock().await.subtitle_settings = settings.clone();
        Ok(settings)
    }

    async fn test_opensubtitles(
        &self,
        _api_key_override: Option<SecretString>,
        _username_override: Option<String>,
        _password_override: Option<SecretString>,
    ) -> Result<OpenSubtitlesStatus, DomainError> {
        Ok(OpenSubtitlesStatus {
            ok: true,
            remaining_quota: Some(18),
            allowed_quota: Some(20),
            reset_at: Some("2026-12-30T00:00:00Z".to_owned()),
            message: "Demo connected · 18/20 left today (0 credits used)".to_owned(),
        })
    }

    async fn attach_subtitles(
        &self,
        _video_path: PathBuf,
        _title: String,
        _year: Option<u16>,
        _season_number: Option<u32>,
        _episode_number: Option<u32>,
        _imdb_id: Option<String>,
        _tmdb_id: Option<u64>,
        _languages: Vec<SubtitleLanguage>,
        _container: OutputContainer,
    ) -> Result<String, DomainError> {
        Ok("eng (mov_text), hin (OpenSubtitles)".to_owned())
    }
}

async fn simulate_five_stage_test(
    progress_tx: mpsc::Sender<DiagnosticStepUpdate>,
    cancel: CancellationToken,
) -> Result<ConnectionReport, DomainError> {
    let stages = [
        (
            DiagnosticStage::EndpointValidation,
            15_u64,
            "HTTPS endpoint valid",
        ),
        (
            DiagnosticStage::NetworkReachability,
            22,
            "Portal reachable (HTTP 200)",
        ),
        (
            DiagnosticStage::StbHandshake,
            31,
            "MAG524 token issued (RAM-only)",
        ),
        (
            DiagnosticStage::ProfileAndAuth,
            28,
            "Account active · expires 2027",
        ),
        (DiagnosticStage::CatalogProbe, 38, "12 VOD titles indexed"),
    ];
    let mut steps = Vec::new();
    for (stage, ms, detail) in stages {
        if cancel.is_cancelled() {
            return Err(DomainError::Cancelled);
        }
        let running = DiagnosticStepUpdate {
            stage,
            status: DiagnosticStatus::Running,
            latency_ms: None,
            detail: None,
        };
        let _ = progress_tx.send(running).await;
        tokio::time::sleep(Duration::from_millis(60)).await;
        let ok = DiagnosticStepUpdate {
            stage,
            status: DiagnosticStatus::Passed,
            latency_ms: Some(ms),
            detail: Some(detail.to_owned()),
        };
        let _ = progress_tx.send(ok.clone()).await;
        steps.push(ok);
    }
    Ok(ConnectionReport {
        overall_status: TestStatus::Ok,
        total_latency_ms: 134,
        summary: "All 5 demo stages passed (38ms catalog latency)".to_owned(),
        steps,
    })
}

fn seed_providers(now: Timestamp) -> Vec<ProviderProfile> {
    let q = QualityHeight::new(2160).unwrap_or_else(|_| unreachable!());
    let q1080 = QualityHeight::new(1080).unwrap_or_else(|_| unreachable!());
    vec![
        ProviderProfile {
            id: Uuid::from_u128(0xD001),
            name: "Living Room 4K".to_owned(),
            portal_url: PortalUrl::parse("https://demo.fedelm.invalid/server/load.php", false)
                .unwrap_or_else(|_| unreachable!()),
            allow_insecure_http: false,
            secret_backend: SecretBackend::Memory,
            has_portal_auth: false,
            portal_username: None,
            default_language: Some("English".to_owned()),
            default_quality: q,
            default_output_dir: Some(PathBuf::from("Downloads/Fedelm-Demo")),
            max_connections: 8,
            max_concurrent_jobs: 2,
            chunk_size_mb: 4,
            device_profile: DeviceProfile::from_preset(DevicePreset::Mag524),
            identity_summary: DeviceIdentitySummary {
                has_serial_number: true,
                has_device_id: true,
                has_device_id2: false,
                has_signature: false,
            },
            is_active: true,
            last_test_status: Some(TestStatus::Ok),
            last_test_latency_ms: Some(38),
            last_test_message: Some("All 5 demo stages passed".to_owned()),
            last_tested_at: Some(now),
            created_at: now,
            updated_at: now,
        },
        ProviderProfile {
            id: Uuid::from_u128(0xD002),
            name: "Studio Backup".to_owned(),
            portal_url: PortalUrl::parse("https://backup.fedelm.invalid/server/load.php", false)
                .unwrap_or_else(|_| unreachable!()),
            allow_insecure_http: false,
            secret_backend: SecretBackend::Memory,
            has_portal_auth: true,
            portal_username: Some("demo_backup".to_owned()),
            default_language: Some("Hindi".to_owned()),
            default_quality: q1080,
            default_output_dir: Some(PathBuf::from("Downloads/Fedelm-Backup")),
            max_connections: 4,
            max_concurrent_jobs: 1,
            chunk_size_mb: 4,
            device_profile: DeviceProfile::from_preset(DevicePreset::Mag254),
            identity_summary: DeviceIdentitySummary::default(),
            is_active: false,
            last_test_status: Some(TestStatus::Ok),
            last_test_latency_ms: Some(61),
            last_test_message: Some("All 5 demo stages passed".to_owned()),
            last_tested_at: Some(now),
            created_at: now,
            updated_at: now,
        },
    ]
}

fn seed_jobs(provider_id: Uuid, now: Timestamp) -> Vec<DownloadJobRecord> {
    let q1080 = QualityHeight::new(1080).unwrap_or_else(|_| unreachable!());
    let q2160 = QualityHeight::new(2160).unwrap_or_else(|_| unreachable!());
    vec![
        DownloadJobRecord {
            id: Uuid::from_u128(0xE001),
            provider_id,
            vod_id: "demo-1".to_owned(),
            title: "Orbital Signal S01E01".to_owned(),
            season_number: Some(1),
            episode_number: Some(1),
            language: Some("English".to_owned()),
            quality: q2160,
            container: OutputContainer::Mp4,
            output_path: PathBuf::from("Downloads/Fedelm-Demo/Orbital Signal/S01E01.mp4"),
            duration_secs: None,
            status: DownloadStatus::Downloading,
            error_message: None,
            subtitle_summary: None,
            subtitle_warning: None,
            resume_spec: None,
            downloaded_bytes: 420_000_000,
            total_bytes: Some(1_000_000_000),
            resumable: true,
            part_dir_name: None,
            paused_at: None,
            created_at: now,
            updated_at: now,
        },
        DownloadJobRecord {
            id: Uuid::from_u128(0xE002),
            provider_id,
            vod_id: "demo-1".to_owned(),
            title: "Orbital Signal S01E02".to_owned(),
            season_number: Some(1),
            episode_number: Some(2),
            language: Some("Hindi".to_owned()),
            quality: q1080,
            container: OutputContainer::Mp4,
            output_path: PathBuf::from("Downloads/Fedelm-Demo/Orbital Signal/S01E02.mp4"),
            duration_secs: None,
            status: DownloadStatus::Paused,
            error_message: None,
            subtitle_summary: None,
            subtitle_warning: None,
            resume_spec: None,
            downloaded_bytes: 540_000_000,
            total_bytes: Some(1_000_000_000),
            resumable: true,
            part_dir_name: None,
            paused_at: Some(now),
            created_at: now,
            updated_at: now,
        },
        DownloadJobRecord {
            id: Uuid::from_u128(0xE003),
            provider_id,
            vod_id: "demo-3".to_owned(),
            title: "Sintel (4K Remaster)".to_owned(),
            season_number: None,
            episode_number: None,
            language: Some("English".to_owned()),
            quality: q2160,
            container: OutputContainer::Mp4,
            output_path: PathBuf::from("Downloads/Fedelm-Demo/Sintel (4K Remaster).mp4"),
            duration_secs: Some(888.0),
            status: DownloadStatus::Completed,
            error_message: None,
            subtitle_summary: Some("eng (mov_text), hin (OpenSubtitles)".to_owned()),
            subtitle_warning: None,
            resume_spec: None,
            downloaded_bytes: 1_240_000_000,
            total_bytes: Some(1_240_000_000),
            resumable: true,
            part_dir_name: None,
            paused_at: None,
            created_at: now,
            updated_at: now,
        },
    ]
}

fn seed_categories() -> Vec<Category> {
    ["*", "Web Series", "4K Sci-Fi", "Documentaries", "Anime"]
        .into_iter()
        .map(|name| Category {
            id: name.to_owned(),
            title: if name == "*" {
                "All Categories".to_owned()
            } else {
                name.to_owned()
            },
            alias: name.to_lowercase(),
            censored: false,
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn vod(
    id: &str,
    name: &str,
    kind: VodKind,
    year: u16,
    rating: f32,
    genre: &str,
    director: &str,
    desc: &str,
) -> VodItem {
    VodItem {
        id: id.to_owned(),
        name: name.to_owned(),
        kind,
        year: Some(year),
        rating: Some(rating),
        genres: vec![genre.to_owned()],
        director: Some(director.to_owned()),
        actors: vec![
            "A. Rao".to_owned(),
            "M. Sato".to_owned(),
            "E. Vance".to_owned(),
        ],
        description: Some(desc.to_owned()),
        poster_url: None,
        added_at: Some("2026-12-28".to_owned()),
        cmd: (kind == VodKind::Movie).then(|| format!("demo_cmd_{id}")),
        legacy_series_episodes: Vec::new(),
        imdb_id: None,
        tmdb_id: None,
    }
}

#[allow(clippy::too_many_lines)]
fn seed_catalog() -> Vec<VodItem> {
    vec![
        vod(
            "demo-1",
            "Orbital Signal",
            VodKind::Series,
            2026,
            9.1,
            "Web Series",
            "N. Takahashi",
            "Deep-space telemetry engineers decode a repeating beacon from Lagrange point L4.",
        ),
        vod(
            "demo-2",
            "Harbor Watch",
            VodKind::Series,
            2025,
            8.4,
            "Web Series",
            "R. Kulkarni",
            "Coastline investigators trace a vanished freighter through monsoon nights.",
        ),
        vod(
            "demo-3",
            "Sintel (4K Remaster)",
            VodKind::Movie,
            2024,
            8.7,
            "4K Sci-Fi",
            "C. Levy",
            "Public-domain open movie classic remastered for HDR display calibration.",
        ),
        vod(
            "demo-4",
            "Tears of Steel",
            VodKind::Movie,
            2023,
            8.0,
            "4K Sci-Fi",
            "I. Hubert",
            "Open-source sci-fi short blending live action with Amsterdam robot vistas.",
        ),
        vod(
            "demo-5",
            "Glass Archipelago",
            VodKind::Movie,
            2025,
            8.6,
            "Documentaries",
            "L. Lindqvist",
            "Underwater cinematography exploring bioluminescent kelp forests.",
        ),
        vod(
            "demo-6",
            "Kepler Drift",
            VodKind::Movie,
            2026,
            8.9,
            "4K Sci-Fi",
            "S. Patel",
            "A solo navigator slingshots past a binary star using analog celestial charts.",
        ),
        vod(
            "demo-7",
            "Monsoon Radio",
            VodKind::Movie,
            2024,
            8.2,
            "Documentaries",
            "D. Menon",
            "Night-shift shortwave operators keeping mountain towns linked across storms.",
        ),
        vod(
            "demo-8",
            "Paper Lanterns of Uji",
            VodKind::Movie,
            2023,
            8.5,
            "Anime",
            "H. Fujimoto",
            "Hand-painted coming-of-age tale centered on a riverside tea guild.",
        ),
        vod(
            "demo-9",
            "Cloudline Express",
            VodKind::Movie,
            2025,
            8.8,
            "Anime",
            "K. Mori",
            "Courier pilots race high-altitude winds aboard solar gliders.",
        ),
        vod(
            "demo-10",
            "Quiet Circuits",
            VodKind::Movie,
            2022,
            7.8,
            "Documentaries",
            "T. Alvarez",
            "Inside independent audio synthesizer workshops crafting analog hardware.",
        ),
        vod(
            "demo-11",
            "Big Buck Bunny",
            VodKind::Movie,
            2019,
            7.6,
            "Anime",
            "S. Goedegebure",
            "Blender Foundation animated classic widely used for codec verification.",
        ),
        vod(
            "demo-12",
            "Meridian Zero",
            VodKind::Movie,
            2026,
            8.3,
            "4K Sci-Fi",
            "A. Bennett",
            "Cartographers discover an unmapped island vibrating at atomic clock frequency.",
        ),
    ]
}

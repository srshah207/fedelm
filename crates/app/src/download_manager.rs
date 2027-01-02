//! WHAT: Concurrent download queue with cross-process pause, resume, discard, and crash recovery.
//! WHY:  Persists secret-free `ResumeSpec` snapshots and re-mints fresh `create_link` URLs on resume.
//! FLOW: `DownloadRequest` / `resume(id)` -> `PortalResolverPort` -> Verify/Download/Mux -> Events.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use app_domain::chunk_planner::ParallelDownloadConfig;
use app_domain::download::{
    CancelMode, DownloadEvent, DownloadJobRecord, DownloadProgress, DownloadRequest,
    DownloadStatus, FfmpegCapabilities, MediaInspection, ResumeSpec,
};
use app_domain::error::DomainError;
use app_domain::ports::{
    DownloadHistoryStorePort, MediaDownloaderPort, MuxerPort, PortalResolverPort, StalkerPortalPort,
};
use app_domain::selection::{
    build_episode_output_path_with_container, build_movie_output_path_with_container,
};
use app_domain::subtitle::{
    format_subtitle_summary, OutputContainer, SubtitleLanguage, SubtitlePolicy,
};
use async_trait::async_trait;
use backon::{ExponentialBuilder, Retryable};
use jiff::Timestamp;
use sha1::{Digest, Sha1};
use tokio::sync::{broadcast, mpsc, watch, Mutex, Notify, Semaphore};
use tokio_util::sync::CancellationToken;
use tracing::{error, warn};
use uuid::Uuid;

use crate::subtitle_service::{SubtitleService, SubtitleVideoMeta};

const EVENT_CHANNEL_CAPACITY: usize = 256;
const CHECKPOINT_THROTTLE: Duration = Duration::from_secs(2);
const PAUSE_ALL_TIMEOUT: Duration = Duration::from_secs(5);

const MODE_PAUSE: u8 = 0;
const MODE_SOFT_CANCEL: u8 = 1;
const MODE_DISCARD: u8 = 2;

/// Deterministic sibling workspace so interrupted multi-GB downloads resume cleanly.
#[must_use]
pub fn partial_dir_for_target(target: &Path) -> PathBuf {
    let dir_name = part_dir_name_for_target(target);
    target
        .parent()
        .map_or_else(|| PathBuf::from(&dir_name), |p| p.join(&dir_name))
}

#[must_use]
pub fn part_dir_name_for_target(target: &Path) -> String {
    let name = target
        .file_name()
        .map_or_else(|| "item".to_owned(), |n| n.to_string_lossy().into_owned());
    let mut hasher = Sha1::new();
    hasher.update(name.as_bytes());
    let short_hash = &hex::encode(hasher.finalize())[..12];
    format!(".fedelm-part-{short_hash}")
}

struct StaticPortalResolver(Arc<dyn StalkerPortalPort>);

#[async_trait]
impl PortalResolverPort for StaticPortalResolver {
    async fn resolve_portal(
        &self,
        _provider_id: Uuid,
    ) -> Result<Arc<dyn StalkerPortalPort>, DomainError> {
        Ok(Arc::clone(&self.0))
    }
}

#[derive(Clone)]
struct ActiveHandle {
    cancel: CancellationToken,
    mode: Arc<AtomicU8>,
    done_rx: watch::Receiver<bool>,
}

impl ActiveHandle {
    fn request(&self, mode: CancelMode) {
        let code = match mode {
            CancelMode::Pause => MODE_PAUSE,
            CancelMode::SoftCancel => MODE_SOFT_CANCEL,
            CancelMode::Discard => MODE_DISCARD,
        };
        self.mode.store(code, Ordering::SeqCst);
        self.cancel.cancel();
    }

    fn mode(&self) -> CancelMode {
        match self.mode.load(Ordering::SeqCst) {
            MODE_PAUSE => CancelMode::Pause,
            MODE_DISCARD => CancelMode::Discard,
            _ => CancelMode::SoftCancel,
        }
    }
}

struct GateState {
    configured_limit: usize,
    active_limit: usize,
    in_flight: usize,
}

struct ProviderGate {
    // std::sync::Mutex keeps ProviderPermit::drop synchronous and race-free without async tasks.
    state: std::sync::Mutex<GateState>,
    notify: Notify,
}

impl ProviderGate {
    fn new(limit: usize) -> Self {
        Self {
            state: std::sync::Mutex::new(GateState {
                configured_limit: limit,
                active_limit: limit,
                in_flight: 0,
            }),
            notify: Notify::new(),
        }
    }

    fn sync_configured_limit(&self, configured: usize) {
        if let Ok(mut g) = self.state.lock() {
            if g.configured_limit != configured {
                g.configured_limit = configured;
                g.active_limit = configured;
                self.notify.notify_waiters();
            }
        }
    }

    fn step_down_to_one(&self) {
        if let Ok(mut g) = self.state.lock() {
            g.active_limit = 1;
            self.notify.notify_waiters();
        }
    }

    fn try_acquire(&self) -> Option<usize> {
        let mut g = self.state.lock().ok()?;
        if g.in_flight < g.active_limit {
            g.in_flight += 1;
            Some(g.active_limit)
        } else {
            None
        }
    }
}

struct ProviderPermit {
    gate: Arc<ProviderGate>,
}

impl Drop for ProviderPermit {
    fn drop(&mut self) {
        if let Ok(mut g) = self.gate.state.lock() {
            g.in_flight = g.in_flight.saturating_sub(1);
        }
        self.gate.notify.notify_waiters();
    }
}

type ProviderGateMap = Arc<Mutex<HashMap<Uuid, Arc<ProviderGate>>>>;

#[derive(Clone)]
struct JobDeps {
    portal_resolver: Arc<dyn PortalResolverPort>,
    downloader: Arc<dyn MediaDownloaderPort>,
    muxer: Arc<dyn MuxerPort>,
    history: Arc<dyn DownloadHistoryStorePort>,
    default_max_concurrent_jobs: usize,
    provider_gates: ProviderGateMap,
    // Separate local gate prevents ffmpeg/ffprobe bursts from blocking portal downloads.
    post_process_semaphore: Arc<Semaphore>,
    active_jobs: Arc<Mutex<HashMap<Uuid, ActiveHandle>>>,
    events_tx: broadcast::Sender<DownloadEvent>,
    parallel_config: ParallelDownloadConfig,
    subtitle_service: Option<Arc<SubtitleService>>,
}

pub struct DownloadManager {
    deps: JobDeps,
}

impl DownloadManager {
    #[must_use]
    pub fn new(
        portal: Arc<dyn StalkerPortalPort>,
        downloader: Arc<dyn MediaDownloaderPort>,
        muxer: Arc<dyn MuxerPort>,
        history: Arc<dyn DownloadHistoryStorePort>,
        max_concurrent_jobs: usize,
    ) -> Self {
        let (events_tx, _rx) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Self {
            deps: JobDeps {
                portal_resolver: Arc::new(StaticPortalResolver(portal)),
                downloader,
                muxer,
                history,
                default_max_concurrent_jobs: max_concurrent_jobs.clamp(1, 4),
                provider_gates: Arc::new(Mutex::new(HashMap::new())),
                post_process_semaphore: Arc::new(Semaphore::new(2)),
                active_jobs: Arc::new(Mutex::new(HashMap::new())),
                events_tx,
                parallel_config: ParallelDownloadConfig::default(),
                subtitle_service: None,
            },
        }
    }

    #[must_use]
    pub fn with_subtitle_service(mut self, service: Arc<SubtitleService>) -> Self {
        self.deps.subtitle_service = Some(service);
        self
    }

    #[must_use]
    pub fn with_portal_resolver(mut self, resolver: Arc<dyn PortalResolverPort>) -> Self {
        self.deps.portal_resolver = resolver;
        self
    }

    #[must_use]
    pub fn with_parallel_config(mut self, config: ParallelDownloadConfig) -> Self {
        self.deps.parallel_config = config;
        self
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<DownloadEvent> {
        self.deps.events_tx.subscribe()
    }

    /// Transitions stale active rows from a previous crashed run into resumable `Paused` state.
    pub async fn recover_interrupted_jobs(&self) -> Result<u64, DomainError> {
        self.deps
            .history
            .mark_interrupted_jobs_paused(Timestamp::now())
            .await
    }

    pub async fn pause(&self, job_id: Uuid) -> Result<(), DomainError> {
        let guard = self.deps.active_jobs.lock().await;
        if let Some(handle) = guard.get(&job_id) {
            handle.request(CancelMode::Pause);
            return Ok(());
        }
        Err(DomainError::Cancelled)
    }

    /// Pauses every active/queued job and waits (bounded) for checkpoint flushes before exit.
    pub async fn pause_all(&self) -> usize {
        let handles: Vec<ActiveHandle> = {
            let guard = self.deps.active_jobs.lock().await;
            guard
                .values()
                .map(|h| {
                    h.request(CancelMode::Pause);
                    h.clone()
                })
                .collect()
        };
        let count = handles.len();
        if count == 0 {
            return 0;
        }
        let _ = tokio::time::timeout(PAUSE_ALL_TIMEOUT, async move {
            for mut h in handles {
                while !*h.done_rx.borrow() {
                    if h.done_rx.changed().await.is_err() {
                        break;
                    }
                }
            }
        })
        .await;
        count
    }

    pub async fn cancel(&self, job_id: Uuid, discard: bool) -> Result<(), DomainError> {
        let mode = if discard {
            CancelMode::Discard
        } else {
            CancelMode::SoftCancel
        };
        if let Some(handle) = self.deps.active_jobs.lock().await.get(&job_id).cloned() {
            handle.request(mode);
            return Ok(());
        }
        if discard {
            if let Some(mut job) = self.deps.history.get_job(job_id).await? {
                let _ = tokio::fs::remove_dir_all(partial_dir_for_target(&job.output_path)).await;
                job.status = DownloadStatus::Cancelled;
                job.error_message = None;
                job.paused_at = None;
                job.downloaded_bytes = 0;
                job.updated_at = Timestamp::now();
                self.deps.history.update_job(&job).await?;
                let _ = self
                    .deps
                    .events_tx
                    .send(DownloadEvent::Cancelled { job_id });
            }
            return Ok(());
        }
        Err(DomainError::Cancelled)
    }

    pub async fn list_history(
        &self,
        provider_id: Option<Uuid>,
        limit: u32,
    ) -> Result<Vec<DownloadJobRecord>, DomainError> {
        self.deps.history.list_jobs(provider_id, limit).await
    }

    pub async fn clear_completed(&self, provider_id: Option<Uuid>) -> Result<u64, DomainError> {
        self.deps.history.delete_completed_jobs(provider_id).await
    }

    pub async fn clear_failed(&self, provider_id: Option<Uuid>) -> Result<u64, DomainError> {
        self.deps.history.delete_failed_jobs(provider_id).await
    }

    /// Cancels active selected jobs, cleans partial folders, and deletes their history rows.
    pub async fn delete_jobs(&self, ids: &[Uuid]) -> Result<u64, DomainError> {
        for &id in ids {
            if let Some(handle) = self.deps.active_jobs.lock().await.get(&id).cloned() {
                handle.request(CancelMode::Discard);
            }
            if let Ok(Some(job)) = self.deps.history.get_job(id).await {
                if !matches!(job.status, DownloadStatus::Completed) {
                    let _ =
                        tokio::fs::remove_dir_all(partial_dir_for_target(&job.output_path)).await;
                }
            }
        }
        self.deps.history.delete_jobs(ids).await
    }

    pub async fn enqueue(
        &self,
        request: DownloadRequest,
    ) -> Result<DownloadJobRecord, DomainError> {
        self.require_ffmpeg().await?;
        let target_path = target_path_for_request(&request);
        let eff_conns = request
            .max_connections
            .unwrap_or(self.deps.parallel_config.max_connections);
        let eff_chunk_mb = request.chunk_size_mb.unwrap_or(4);
        let now = Timestamp::now();
        let job = DownloadJobRecord {
            id: Uuid::new_v4(),
            provider_id: request.provider_id,
            vod_id: request.vod_id.clone(),
            title: request.show_title.clone(),
            season_number: request.season_number,
            episode_number: request.episode_number,
            language: request.language.clone(),
            quality: request.quality,
            container: request.container,
            output_path: target_path.clone(),
            duration_secs: None,
            status: DownloadStatus::Queued,
            error_message: None,
            subtitle_summary: None,
            subtitle_warning: None,
            resume_spec: Some(ResumeSpec {
                vod_id: request.vod_id.clone(),
                show_title: request.show_title.clone(),
                season_number: request.season_number,
                episode_number: request.episode_number,
                language: request.language.clone(),
                quality: request.quality,
                source_file: request.source_file.clone(),
                output_root: request.output_root.clone(),
                max_connections: eff_conns,
                chunk_size_mb: eff_chunk_mb,
                container: request.container,
                subtitle_policy: request.subtitle_policy,
                subtitle_languages: request.subtitle_languages.clone(),
                imdb_id: request.imdb_id.clone(),
                tmdb_id: request.tmdb_id,
                year: request.year,
            }),
            downloaded_bytes: 0,
            total_bytes: None,
            resumable: true,
            part_dir_name: Some(part_dir_name_for_target(&target_path)),
            paused_at: None,
            created_at: now,
            updated_at: now,
        };

        self.deps.history.insert_job(&job).await?;
        self.spawn_worker(job.clone(), request, target_path).await?;
        Ok(job)
    }

    /// Re-queues a paused, failed, or soft-cancelled job using its persisted `ResumeSpec`.
    pub async fn resume(&self, job_id: Uuid) -> Result<DownloadJobRecord, DomainError> {
        self.require_ffmpeg().await?;
        if self.deps.active_jobs.lock().await.contains_key(&job_id) {
            return Err(DomainError::JobAlreadyActive(job_id.to_string()));
        }
        let mut job = self
            .deps
            .history
            .get_job(job_id)
            .await?
            .ok_or_else(|| DomainError::ProviderNotFound(format!("download job {job_id}")))?;
        if !matches!(
            job.status,
            DownloadStatus::Paused | DownloadStatus::Failed | DownloadStatus::Cancelled
        ) {
            return Err(DomainError::JobAlreadyActive(job_id.to_string()));
        }
        let spec = job.resume_spec.clone().ok_or_else(|| {
            DomainError::InvalidProviderSetting(
                "Job has no saved resume specification; re-queue from Library".to_owned(),
            )
        })?;
        // Ensure owning provider adapter exists before flipping DB row back to Queued.
        let _ = self
            .deps
            .portal_resolver
            .resolve_portal(job.provider_id)
            .await?;

        job.status = DownloadStatus::Queued;
        job.error_message = None;
        job.paused_at = None;
        job.updated_at = Timestamp::now();
        self.deps.history.update_job(&job).await?;

        let target_path = job.output_path.clone();
        let req = DownloadRequest {
            provider_id: job.provider_id,
            vod_id: spec.vod_id,
            show_title: spec.show_title,
            season_number: spec.season_number,
            episode_number: spec.episode_number,
            language: spec.language,
            quality: spec.quality,
            source_file: spec.source_file,
            output_root: spec.output_root,
            max_connections: Some(spec.max_connections),
            chunk_size_mb: Some(spec.chunk_size_mb),
            container: spec.container,
            subtitle_policy: spec.subtitle_policy,
            subtitle_languages: spec.subtitle_languages,
            imdb_id: spec.imdb_id,
            tmdb_id: spec.tmdb_id,
            year: spec.year,
        };
        self.spawn_worker(job.clone(), req, target_path).await?;
        Ok(job)
    }

    pub async fn resume_all_paused(&self) -> Result<Vec<DownloadJobRecord>, DomainError> {
        let jobs = self.deps.history.list_jobs(None, 500).await?;
        let mut resumed = Vec::new();
        for job in jobs {
            if job.status == DownloadStatus::Paused {
                if let Ok(requeued) = self.resume(job.id).await {
                    resumed.push(requeued);
                }
            }
        }
        Ok(resumed)
    }

    /// Attaches soft subtitles to an existing local video using a Windows-safe atomic swap.
    #[allow(clippy::too_many_lines)]
    pub async fn attach_subtitles_to_existing(
        &self,
        video_path: &Path,
        meta: SubtitleVideoMeta,
        languages: Vec<SubtitleLanguage>,
        offset_ms: i64,
        container: Option<OutputContainer>,
        cancel: CancellationToken,
    ) -> Result<(MediaInspection, Vec<String>), DomainError> {
        let container = app_domain::subtitle::resolve_attach_container(video_path, container)?;
        self.require_ffmpeg().await?;
        let sub_svc = self.deps.subtitle_service.as_ref().ok_or_else(|| {
            DomainError::SubtitleProvider("subtitle service not configured".to_owned())
        })?;
        if !video_path.exists() {
            return Err(DomainError::Storage(format!(
                "video file not found: {}",
                video_path.display()
            )));
        }

        let parent = video_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let op_id = Uuid::new_v4();
        let work_dir = parent.join(format!(".fedelm-subwork-{op_id}"));
        let temp_out = parent.join(format!(".fedelm-subswap-{op_id}.{}", container.extension()));
        let backup_path = parent.join(format!(".fedelm-orig-{op_id}.bak"));

        let existing_info = self
            .deps
            .muxer
            .probe_video_info(video_path, container)
            .await?;
        let (external_subs, mut warnings) = sub_svc
            .resolve_subtitles_for_video(
                video_path,
                &work_dir,
                SubtitlePolicy::ProviderAndOpenSubtitles,
                &languages,
                &meta,
                &existing_info.subtitles,
                &[],
                offset_ms,
                &cancel,
            )
            .await;
        if external_subs.is_empty() {
            let _ = tokio::fs::remove_dir_all(&work_dir).await;
            let detail = if warnings.is_empty() {
                "no matching subtitles found".to_owned()
            } else {
                warnings.join("; ")
            };
            return Err(DomainError::InvalidSubtitle(detail));
        }

        let settings = sub_svc.default_settings_or_fallback().await;
        let mux_res = self
            .deps
            .muxer
            .remux_add_subtitles(
                video_path,
                &external_subs,
                &temp_out,
                container,
                settings.default_track_on,
                cancel,
            )
            .await;
        let mux_warnings = match mux_res {
            Ok(w) => w,
            Err(err) => {
                let _ = tokio::fs::remove_file(&temp_out).await;
                let _ = tokio::fs::remove_dir_all(&work_dir).await;
                return Err(err);
            }
        };
        warnings.extend(mux_warnings);

        let expected_h = app_domain::value_objects::QualityHeight::new(existing_info.video_height)?;
        let verified = match self
            .deps
            .muxer
            .verify_output(
                &temp_out,
                expected_h,
                Some(existing_info.duration_secs),
                container,
            )
            .await
        {
            Ok(v) => v,
            Err(err) => {
                let _ = tokio::fs::remove_file(&temp_out).await;
                let _ = tokio::fs::remove_dir_all(&work_dir).await;
                return Err(err);
            }
        };

        let target_path = if video_path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(container.extension()))
        {
            video_path.to_path_buf()
        } else {
            video_path.with_extension(container.extension())
        };
        let src_path = video_path.to_path_buf();
        let swap_res = tokio::task::spawn_blocking(move || {
            atomic_backup_swap(&src_path, &target_path, &temp_out, &backup_path)
        })
        .await
        .map_err(|e| DomainError::Storage(format!("swap task failed: {e}")))?;
        let _ = tokio::fs::remove_dir_all(&work_dir).await;
        swap_res?;

        Ok((verified, warnings))
    }

    async fn require_ffmpeg(&self) -> Result<(), DomainError> {
        if !self.deps.muxer.probe_binaries().await.is_ready() {
            return Err(DomainError::MissingFfmpeg(format!(
                "install with: {}",
                FfmpegCapabilities::install_hint()
            )));
        }
        Ok(())
    }

    async fn spawn_worker(
        &self,
        job: DownloadJobRecord,
        request: DownloadRequest,
        target_path: PathBuf,
    ) -> Result<(), DomainError> {
        let cancel = CancellationToken::new();
        let mode = Arc::new(AtomicU8::new(MODE_SOFT_CANCEL));
        let (done_tx, done_rx) = watch::channel(false);
        let handle = ActiveHandle {
            cancel: cancel.clone(),
            mode,
            done_rx,
        };
        {
            let mut guard = self.deps.active_jobs.lock().await;
            if guard.contains_key(&job.id) {
                return Err(DomainError::JobAlreadyActive(job.id.to_string()));
            }
            guard.insert(job.id, handle.clone());
        }
        let _ = self
            .deps
            .events_tx
            .send(DownloadEvent::Queued(Box::new(job.clone())));
        let deps = self.deps.clone();
        tokio::spawn(async move {
            run_job(deps, job, request, target_path, handle, done_tx).await;
        });
        Ok(())
    }
}

fn target_path_for_request(request: &DownloadRequest) -> PathBuf {
    match (request.season_number, request.episode_number) {
        (Some(season), Some(episode)) => build_episode_output_path_with_container(
            &request.output_root,
            &request.show_title,
            season,
            episode,
            request.language.as_deref(),
            request.quality,
            request.container,
        ),
        _ => build_movie_output_path_with_container(
            &request.output_root,
            &request.show_title,
            request.language.as_deref(),
            request.quality,
            request.container,
        ),
    }
}

fn atomic_backup_swap(
    original: &Path,
    target: &Path,
    temp_new: &Path,
    backup: &Path,
) -> Result<(), DomainError> {
    if original == target {
        std::fs::rename(original, backup)
            .map_err(|e| DomainError::Storage(format!("backup rename failed: {e}")))?;
        if let Err(err) = std::fs::rename(temp_new, target) {
            let _ = std::fs::rename(backup, original);
            let _ = std::fs::remove_file(temp_new);
            return Err(DomainError::Storage(format!("swap rename failed: {err}")));
        }
        let _ = std::fs::remove_file(backup);
        return Ok(());
    }
    std::fs::rename(temp_new, target)
        .map_err(|e| DomainError::Storage(format!("publish converted container failed: {e}")))
}

async fn run_job(
    deps: JobDeps,
    mut job: DownloadJobRecord,
    request: DownloadRequest,
    target_path: PathBuf,
    handle: ActiveHandle,
    done_tx: watch::Sender<bool>,
) {
    let result = execute_job(&deps, &mut job, &request, &target_path, &handle.cancel).await;
    finalize_job(&deps, &mut job, &target_path, handle.mode(), result).await;
    deps.active_jobs.lock().await.remove(&job.id);
    let _ = done_tx.send(true);
}

async fn finalize_job(
    deps: &JobDeps,
    job: &mut DownloadJobRecord,
    target_path: &Path,
    mode: CancelMode,
    result: Result<(f64, bool), DomainError>,
) {
    match result {
        Ok((duration_secs, verified_existing)) => {
            job.status = DownloadStatus::Completed;
            job.duration_secs = Some(duration_secs);
            job.error_message = None;
            job.paused_at = None;
            job.updated_at = Timestamp::now();
            let _ = deps.history.update_job(job).await;
            let _ = deps.events_tx.send(DownloadEvent::Completed {
                job_id: job.id,
                output_path: target_path.to_path_buf(),
                duration_secs,
                verified_existing,
            });
        }
        Err(DomainError::Paused {
            downloaded_bytes,
            total_bytes,
            resumable,
        }) => {
            job.downloaded_bytes = downloaded_bytes;
            job.total_bytes = total_bytes;
            job.resumable = resumable;
            apply_interrupted_mode(deps, job, target_path, mode).await;
        }
        Err(DomainError::Cancelled) => {
            apply_interrupted_mode(deps, job, target_path, mode).await;
        }
        Err(err) => {
            let msg = err.to_string();
            error!(job_id = %job.id, title = %job.title, error = %msg, "download job failed");
            job.status = DownloadStatus::Failed;
            job.error_message = Some(msg.clone());
            job.updated_at = Timestamp::now();
            let _ = deps.history.update_job(job).await;
            let _ = deps.events_tx.send(DownloadEvent::Failed {
                job_id: job.id,
                error: msg,
            });
        }
    }
}

async fn apply_interrupted_mode(
    deps: &JobDeps,
    job: &mut DownloadJobRecord,
    target_path: &Path,
    mode: CancelMode,
) {
    let now = Timestamp::now();
    job.updated_at = now;
    match mode {
        CancelMode::Pause => {
            job.status = DownloadStatus::Paused;
            job.error_message = None;
            job.paused_at = Some(now);
            let _ = deps.history.update_job(job).await;
            let _ = deps.events_tx.send(DownloadEvent::Paused {
                job_id: job.id,
                downloaded_bytes: job.downloaded_bytes,
                total_bytes: job.total_bytes,
                resumable: job.resumable,
            });
        }
        CancelMode::Discard => {
            let _ = tokio::fs::remove_dir_all(partial_dir_for_target(target_path)).await;
            job.status = DownloadStatus::Cancelled;
            job.error_message = None;
            job.paused_at = None;
            job.downloaded_bytes = 0;
            let _ = deps.history.update_job(job).await;
            let _ = deps
                .events_tx
                .send(DownloadEvent::Cancelled { job_id: job.id });
        }
        CancelMode::SoftCancel => {
            job.status = DownloadStatus::Cancelled;
            job.error_message = None;
            job.paused_at = None;
            let _ = deps.history.update_job(job).await;
            let _ = deps
                .events_tx
                .send(DownloadEvent::Cancelled { job_id: job.id });
        }
    }
}

async fn set_stage(deps: &JobDeps, job: &mut DownloadJobRecord, status: DownloadStatus) {
    job.status = status;
    job.updated_at = Timestamp::now();
    let _ = deps.history.update_job(job).await;
    let _ = deps.events_tx.send(DownloadEvent::StageChanged {
        job_id: job.id,
        status,
    });
}

fn is_http_403(err: &DomainError) -> bool {
    matches!(err, DomainError::Network(msg) if msg.contains("HTTP 403"))
}

async fn acquire_provider_permit(
    deps: &JobDeps,
    provider_id: Uuid,
    cancel: &CancellationToken,
    keep_runtime_cap: bool,
) -> Result<(Arc<ProviderGate>, ProviderPermit, usize), DomainError> {
    let configured = deps
        .portal_resolver
        .max_concurrent_jobs(provider_id)
        .await
        .unwrap_or(deps.default_max_concurrent_jobs)
        .clamp(1, 4);
    let gate = {
        let mut map = deps.provider_gates.lock().await;
        Arc::clone(
            map.entry(provider_id)
                .or_insert_with(|| Arc::new(ProviderGate::new(configured))),
        )
    };
    if !keep_runtime_cap {
        gate.sync_configured_limit(configured);
    }
    loop {
        let notified = gate.notify.notified();
        if let Some(active_limit) = gate.try_acquire() {
            let permit = ProviderPermit {
                gate: Arc::clone(&gate),
            };
            drop(notified);
            return Ok((gate, permit, active_limit));
        }
        tokio::select! {
            () = cancel.cancelled() => return Err(DomainError::Cancelled),
            () = notified => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn mint_and_download_once(
    deps: &JobDeps,
    job: &DownloadJobRecord,
    portal: &Arc<dyn StalkerPortalPort>,
    request: &DownloadRequest,
    raw_path: &Path,
    cfg: ParallelDownloadConfig,
    ep_num: u32,
    cancel: &CancellationToken,
) -> Result<
    (
        app_domain::subtitle::ResolvedMediaLink,
        app_domain::download::DownloadedMedia,
    ),
    DomainError,
> {
    let resolved_link = portal
        .create_link_with_subtitles(request.source_file.clone(), ep_num)
        .await?;
    let media_url = resolved_link.url.clone();
    let (prog_tx, mut prog_rx) = mpsc::channel::<DownloadProgress>(64);
    let tx_out = deps.events_tx.clone();
    let history = Arc::clone(&deps.history);
    let jid = job.id;
    let fwd = tokio::spawn(async move {
        let mut last_cp = Instant::now();
        while let Some(progress) = prog_rx.recv().await {
            if last_cp.elapsed() >= CHECKPOINT_THROTTLE {
                last_cp = Instant::now();
                let _ = history
                    .update_progress_checkpoint(
                        jid,
                        progress.bytes_downloaded,
                        progress.total_bytes,
                        progress.chunks_total.is_some() || progress.segments_total.is_some(),
                        Timestamp::now(),
                    )
                    .await;
            }
            let _ = tx_out.send(DownloadEvent::Progress(progress));
        }
    });

    let downloaded = deps
        .downloader
        .download_to_raw(
            &media_url,
            raw_path,
            request.quality,
            cfg,
            job.id,
            prog_tx,
            cancel.clone(),
        )
        .await;
    let _ = fwd.await;
    Ok((resolved_link, downloaded?))
}

#[allow(clippy::too_many_lines)]
async fn execute_job(
    deps: &JobDeps,
    job: &mut DownloadJobRecord,
    request: &DownloadRequest,
    target_path: &Path,
    cancel: &CancellationToken,
) -> Result<(f64, bool), DomainError> {
    let (gate, permit, effective_max_jobs) =
        acquire_provider_permit(deps, job.provider_id, cancel, false).await?;

    let portal = deps.portal_resolver.resolve_portal(job.provider_id).await?;
    // WHY: Movies must send `series=0`; sending `1` makes Stalker portals return episode 1 of another asset.
    let ep_num = request.episode_number.unwrap_or(0);

    if target_path.exists() {
        let resolved_link = portal
            .create_link_with_subtitles(request.source_file.clone(), ep_num)
            .await?;
        let media_url = resolved_link.url;
        set_stage(deps, job, DownloadStatus::Verifying).await;
        let expected_dur = deps
            .downloader
            .probe_hls_duration(&media_url, request.quality, cancel.clone())
            .await?;
        match deps
            .muxer
            .verify_output(
                target_path,
                request.quality,
                expected_dur,
                request.container,
            )
            .await
        {
            Ok(info) => {
                job.subtitle_summary = format_subtitle_summary(&info.subtitles);
                return Ok((info.duration_secs, true));
            }
            Err(_) => {
                return Err(DomainError::VerificationFailed(
                    "Existing file failed verification; move or delete it before retrying"
                        .to_owned(),
                ));
            }
        }
    }

    let partial_dir = partial_dir_for_target(target_path);
    tokio::fs::create_dir_all(&partial_dir)
        .await
        .map_err(|e| DomainError::Storage(format!("create partial dir failed: {e}")))?;
    let raw_path = partial_dir.join("source.part");
    let tmp_out = partial_dir.join(format!("remuxed.{}", request.container.extension()));

    let cfg = match (request.max_connections, request.chunk_size_mb) {
        (Some(mc), Some(cs)) => ParallelDownloadConfig::from_provider(mc, cs),
        (Some(mc), None) => ParallelDownloadConfig {
            max_connections: mc.clamp(1, 16),
            ..deps.parallel_config
        },
        _ => deps.parallel_config,
    };

    set_stage(deps, job, DownloadStatus::Downloading).await;
    // Release the IPTV portal slot before local subtitle/mux/verify so the next episode downloads now.
    let (resolved_link, downloaded, active_permit) = if effective_max_jobs == 1 {
        let backoff = ExponentialBuilder::default()
            .with_min_delay(Duration::from_millis(250))
            .with_max_delay(Duration::from_secs(2))
            .with_max_times(1);
        let (link, dl) = (|| {
            mint_and_download_once(deps, job, &portal, request, &raw_path, cfg, ep_num, cancel)
        })
        .retry(backoff)
        .sleep(tokio::time::sleep)
        .when(is_http_403)
        .notify(|err, dur| {
            warn!(
                job_id = %job.id,
                title = %job.title,
                retry_in_ms = dur.as_millis(),
                error = %err,
                "single-stream HTTP 403; retrying with fresh create_link"
            );
        })
        .await?;
        (link, dl, permit)
    } else {
        match mint_and_download_once(deps, job, &portal, request, &raw_path, cfg, ep_num, cancel)
            .await
        {
            Ok((link, dl)) => (link, dl, permit),
            Err(err) if is_http_403(&err) => {
                gate.step_down_to_one();
                warn!(
                    job_id = %job.id,
                    title = %job.title,
                    previous_limit = effective_max_jobs,
                    "HTTP 403 detected; auto-stepping provider to 1 active stream and retrying"
                );
                drop(permit);
                let (_gate1, serial_permit, _) =
                    acquire_provider_permit(deps, job.provider_id, cancel, true).await?;
                tokio::select! {
                    () = cancel.cancelled() => return Err(DomainError::Cancelled),
                    () = tokio::time::sleep(Duration::from_millis(250)) => {}
                }
                let (link, dl) = mint_and_download_once(
                    deps, job, &portal, request, &raw_path, cfg, ep_num, cancel,
                )
                .await?;
                (link, dl, serial_permit)
            }
            Err(err) => return Err(err),
        }
    };

    drop(active_permit);
    let _post_permit = tokio::select! {
        () = cancel.cancelled() => return Err(DomainError::Cancelled),
        p = deps.post_process_semaphore.acquire() => p.map_err(|_| DomainError::Cancelled)?,
    };

    let mut embedded_subs = Vec::new();
    let mut external_subs = if request.subtitle_policy == SubtitlePolicy::Off {
        Vec::new()
    } else {
        downloaded.subtitle_tracks.clone()
    };
    let hls_covered_langs: Vec<String> = external_subs
        .iter()
        .map(|s| s.language.iso639_2().to_owned())
        .collect();
    let mut sub_warnings = Vec::new();
    let mut default_track_on = false;

    if let Some(sub_svc) = &deps.subtitle_service {
        if request.subtitle_policy != SubtitlePolicy::Off {
            set_stage(deps, job, DownloadStatus::FetchingSubtitles).await;
            embedded_subs = deps
                .muxer
                .probe_source_streams(&downloaded.raw_path)
                .await
                .unwrap_or_default();
            let settings = sub_svc.default_settings_or_fallback().await;
            default_track_on = settings.default_track_on;
            let meta = SubtitleVideoMeta {
                title: request.show_title.clone(),
                year: request.year,
                is_episode: request.season_number.is_some() && request.episode_number.is_some(),
                season_number: request.season_number,
                episode_number: request.episode_number,
                imdb_id: request.imdb_id.clone(),
                tmdb_id: request.tmdb_id,
            };
            let (subs, warns) = sub_svc
                .resolve_subtitles_with_covered_langs(
                    &downloaded.raw_path,
                    &partial_dir.join("subs"),
                    request.subtitle_policy,
                    &request.subtitle_languages,
                    &meta,
                    &embedded_subs,
                    &resolved_link.subtitles,
                    &hls_covered_langs,
                    0,
                    cancel,
                )
                .await;
            external_subs.extend(subs);
            sub_warnings.extend(warns);
        }
    }

    set_stage(deps, job, DownloadStatus::Muxing).await;
    let mux_warnings = deps
        .muxer
        .mux_with_subtitles(
            &downloaded.raw_path,
            &embedded_subs,
            &external_subs,
            &tmp_out,
            request.container,
            default_track_on,
            cancel.clone(),
        )
        .await?;
    sub_warnings.extend(mux_warnings);

    set_stage(deps, job, DownloadStatus::Verifying).await;
    // Use the HLS variant height actually delivered when the portal lacked the requested tier.
    let verify_height = downloaded
        .resolved_height
        .and_then(|h| app_domain::value_objects::QualityHeight::new(h).ok())
        .unwrap_or(request.quality);
    let info = deps
        .muxer
        .verify_output(
            &tmp_out,
            verify_height,
            downloaded.expected_duration_secs,
            request.container,
        )
        .await?;
    job.subtitle_summary = format_subtitle_summary(&info.subtitles);
    job.subtitle_warning = (!sub_warnings.is_empty()).then(|| sub_warnings.join("; "));

    deps.muxer
        .atomic_publish_noclobber(&tmp_out, target_path)
        .await?;
    let _ = tokio::fs::remove_dir_all(&partial_dir).await;
    Ok((info.duration_secs, false))
}

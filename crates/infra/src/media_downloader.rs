//! WHAT: IDM-style parallel Range & sliding-window HLS media downloader.
//! WHY:  Saturates VOD links safely with zero-copy offset writes, AIMD, and resume.
//! FLOW: Single GET Range probe -> HLS / Parallel Range / 200 fallback -> `source.part`.

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use app_domain::chunk_planner::{
    downsample_chunk_states, parse_content_range, plan_byte_chunks, ByteChunk, ChunkVisualState,
    ParallelDownloadConfig, ParsedContentRange,
};
use app_domain::download::{DownloadProgress, DownloadedMedia};
use app_domain::error::DomainError;
use app_domain::hls::{
    concat_webvtt_segments, parse_hls_playlist, parse_hls_subtitle_payload, HlsPlaylist,
    HlsSubtitlePayload, HlsSubtitleTrack,
};
use app_domain::ports::MediaDownloaderPort;
use app_domain::subtitle::{
    normalize_subtitle_to_utf8, sanitize_track_title, ExternalSubtitleInput, SubtitleLanguage,
    MAX_SUBTITLE_BYTES,
};
use app_domain::value_objects::{MediaUrl, QualityHeight};
use async_trait::async_trait;
use backon::{ExponentialBuilder, Retryable};
use futures::stream::{self, StreamExt};
use reqwest::header::{HeaderValue, IF_RANGE, RANGE, USER_AGENT};
use reqwest::{redirect, Client, Response};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufWriter};
use tokio::sync::{mpsc, Mutex, Semaphore};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::adaptive_limiter::AdaptiveLimiter;
use crate::download_io::{
    checkpoint_path, extract_last_modified, extract_strong_etag, file_prefix_sha1_matches,
    hls_checkpoint_path, load_checkpoint, load_hls_checkpoint, parse_retry_after,
    remove_checkpoint, save_checkpoint_atomic, save_hls_checkpoint_atomic, sha1_hex,
    spawn_offset_writer, HlsCheckpoint, RangeCheckpoint, WriteOp,
};

const MEDIA_USER_AGENT: &str = "KSPlayer";
const PROBE_BYTES: usize = 4096;
const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;
const MAX_SEGMENT_BYTES: usize = 64 * 1024 * 1024;
const WRITE_COALESCE_BYTES: usize = 64 * 1024;
const BAR_SLOTS: usize = 24;

#[must_use]
pub fn is_loopback_host(url: &MediaUrl) -> bool {
    matches!(
        url.as_url().host_str(),
        Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
    )
}

/// Builds the pair of credential-free media HTTP clients (standard + loopback no-proxy).
pub fn build_media_clients() -> Result<(Client, Client), DomainError> {
    build_media_clients_with_headers(MEDIA_USER_AGENT, None)
}

/// Builds credential-free media HTTP clients honoring per-provider `User-Agent` and `Referer`.
pub fn build_media_clients_with_headers(
    user_agent: &str,
    referer: Option<&MediaUrl>,
) -> Result<(Client, Client), DomainError> {
    let ua = HeaderValue::from_str(user_agent)
        .map_err(|_| DomainError::InvalidProviderSetting("invalid media User-Agent".to_owned()))?;
    let ref_header = match referer {
        Some(url) => Some(HeaderValue::from_str(url.as_str()).map_err(|_| {
            DomainError::InvalidProviderSetting("invalid media Referer".to_owned())
        })?),
        None => None,
    };

    let build = |no_proxy: bool| -> Result<Client, DomainError> {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(USER_AGENT, ua.clone());
        if let Some(ref_val) = &ref_header {
            headers.insert(reqwest::header::REFERER, ref_val.clone());
        }
        let mut builder = Client::builder()
            .redirect(redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 5 {
                    return attempt.error("too many media redirects");
                }
                if MediaUrl::parse(attempt.url().as_str()).is_err() {
                    return attempt.error("media redirect blocked by URL policy");
                }
                attempt.follow()
            }))
            .pool_max_idle_per_host(16)
            .tcp_nodelay(true)
            .timeout(Duration::from_secs(60))
            .default_headers(headers);
        if no_proxy {
            builder = builder.no_proxy();
        }
        builder
            .build()
            .map_err(|e| DomainError::Network(format!("media client init failed: {e}")))
    };
    Ok((build(false)?, build(true)?))
}

struct FetchedHlsManifest {
    segments: Vec<MediaUrl>,
    total_duration_secs: f64,
    subtitles: Vec<HlsSubtitleTrack>,
    resolved_height: Option<u32>,
}

pub struct ParallelMediaDownloader {
    media_client: Client,
    loopback_media_client: Client,
    retry_min_delay: Duration,
    retry_max_delay: Duration,
}

impl ParallelMediaDownloader {
    #[must_use]
    pub fn new(media_client: Client, loopback_media_client: Client) -> Self {
        Self {
            media_client,
            loopback_media_client,
            retry_min_delay: Duration::from_secs(1),
            retry_max_delay: Duration::from_secs(4),
        }
    }

    #[must_use]
    pub const fn with_retry_delays(mut self, min_delay: Duration, max_delay: Duration) -> Self {
        self.retry_min_delay = min_delay;
        self.retry_max_delay = max_delay;
        self
    }

    #[must_use]
    pub fn client_for(&self, url: &MediaUrl) -> &Client {
        if is_loopback_host(url) {
            &self.loopback_media_client
        } else {
            &self.media_client
        }
    }

    fn backoff(&self, max_times: usize) -> ExponentialBuilder {
        ExponentialBuilder::default()
            .with_min_delay(self.retry_min_delay)
            .with_max_delay(self.retry_max_delay)
            .with_max_times(max_times)
    }

    async fn read_capped_body(
        &self,
        mut resp: Response,
        limit: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, DomainError> {
        let _ = self;
        if let Some(len) = resp.content_length() {
            if usize::try_from(len).is_ok_and(|n| n > limit) {
                return Err(DomainError::ResponseTooLarge {
                    limit_bytes: limit as u64,
                });
            }
        }
        let mut buf = Vec::new();
        loop {
            tokio::select! {
                () = cancel.cancelled() => return Err(DomainError::Cancelled),
                chunk = resp.chunk() => {
                    let Some(bytes) = chunk.map_err(|e| DomainError::Network(e.to_string()))? else {
                        break;
                    };
                    if buf.len().saturating_add(bytes.len()) > limit {
                        return Err(DomainError::ResponseTooLarge { limit_bytes: limit as u64 });
                    }
                    buf.extend_from_slice(&bytes);
                }
            }
        }
        Ok(buf)
    }

    async fn fetch_hls_manifest(
        &self,
        url: &MediaUrl,
        quality: QualityHeight,
        cancel: &CancellationToken,
    ) -> Result<FetchedHlsManifest, DomainError> {
        let mut current = url.clone();
        let mut discovered_subs = Vec::new();
        let mut resolved_height = None;
        for _ in 0..3 {
            let resp = self
                .client_for(&current)
                .get(current.as_str())
                .send()
                .await
                .map_err(|e| DomainError::Network(e.to_string()))?;
            if !resp.status().is_success() {
                return Err(DomainError::Network(format!(
                    "HTTP {}",
                    resp.status().as_u16()
                )));
            }
            let bytes = self
                .read_capped_body(resp, MAX_MANIFEST_BYTES, cancel)
                .await?;
            let text = std::str::from_utf8(&bytes)
                .map_err(|e| DomainError::InvalidHlsManifest(format!("invalid UTF-8: {e}")))?;
            match parse_hls_playlist(text, &current, Some(quality))? {
                HlsPlaylist::MasterVariant {
                    url: next,
                    height,
                    subtitles,
                    ..
                } => {
                    if height > 0 {
                        resolved_height = Some(height);
                    }
                    if !subtitles.is_empty() {
                        discovered_subs = subtitles;
                    }
                    current = next;
                }
                HlsPlaylist::Media {
                    segments,
                    total_duration_secs,
                } => {
                    return Ok(FetchedHlsManifest {
                        segments,
                        total_duration_secs,
                        subtitles: discovered_subs,
                        resolved_height,
                    });
                }
            }
        }
        Err(DomainError::InvalidHlsManifest(
            "too many nested master playlists".to_owned(),
        ))
    }

    /// Peeks an HLS master playlist for advertised `#EXT-X-MEDIA:TYPE=SUBTITLES` languages.
    pub async fn peek_hls_subtitle_langs(
        &self,
        url: &MediaUrl,
        quality: QualityHeight,
        cancel: &CancellationToken,
    ) -> Vec<SubtitleLanguage> {
        let mut current = url.clone();
        for _ in 0..2 {
            let Ok(resp) = self
                .client_for(&current)
                .get(current.as_str())
                .timeout(Duration::from_secs(3))
                .send()
                .await
            else {
                return Vec::new();
            };
            if !resp.status().is_success() {
                return Vec::new();
            }
            let Ok(bytes) = self
                .read_capped_body(resp, MAX_MANIFEST_BYTES, cancel)
                .await
            else {
                return Vec::new();
            };
            let Ok(text) = std::str::from_utf8(&bytes) else {
                return Vec::new();
            };
            match parse_hls_playlist(text, &current, Some(quality)) {
                Ok(HlsPlaylist::MasterVariant {
                    url: next,
                    subtitles,
                    ..
                }) => {
                    if !subtitles.is_empty() {
                        return subtitles.into_iter().filter_map(|s| s.language).collect();
                    }
                    current = next;
                }
                _ => return Vec::new(),
            }
        }
        Vec::new()
    }

    async fn fetch_hls_subtitle_tracks(
        &self,
        tracks: &[HlsSubtitleTrack],
        sub_dir: &Path,
        cancel: &CancellationToken,
    ) -> Vec<ExternalSubtitleInput> {
        let mut out = Vec::new();
        for (idx, track) in tracks.iter().enumerate() {
            if cancel.is_cancelled() {
                break;
            }
            let Some(sub_url) = &track.url else {
                continue;
            };
            let Ok(body) = self.fetch_hls_subtitle_body(sub_url, cancel).await else {
                continue;
            };
            let Ok((fmt, utf8)) = normalize_subtitle_to_utf8(body.as_bytes(), MAX_SUBTITLE_BYTES)
            else {
                continue;
            };
            if tokio::fs::create_dir_all(sub_dir).await.is_err() {
                break;
            }
            let lang = track
                .language
                .clone()
                .unwrap_or_else(|| SubtitleLanguage::parse("und").expect("und"));
            let path = sub_dir.join(format!("hls_{idx}_{}.{}", lang.iso639_2(), fmt.extension()));
            if tokio::fs::write(&path, utf8.as_bytes()).await.is_err() {
                continue;
            }
            let title = if track.name.trim().is_empty() {
                format!("{} (Provider HLS)", lang.display_name())
            } else {
                sanitize_track_title(&track.name, &lang)
            };
            out.push(ExternalSubtitleInput {
                path,
                language: lang,
                title,
                format: fmt,
                offset_ms: 0,
            });
        }
        out
    }

    async fn fetch_hls_subtitle_body(
        &self,
        sub_url: &MediaUrl,
        cancel: &CancellationToken,
    ) -> Result<String, DomainError> {
        let resp = self
            .client_for(sub_url)
            .get(sub_url.as_str())
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| DomainError::Network(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(DomainError::Network(format!(
                "HTTP {}",
                resp.status().as_u16()
            )));
        }
        let bytes = self
            .read_capped_body(resp, MAX_SUBTITLE_BYTES, cancel)
            .await?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        match parse_hls_subtitle_payload(&text, sub_url)? {
            HlsSubtitlePayload::Direct(vtt) => Ok(vtt),
            HlsSubtitlePayload::Segments(urls) => {
                let mut total_bytes = 0usize;
                let mut parts = Vec::with_capacity(urls.len());
                for seg_url in urls {
                    let s_resp = self
                        .client_for(&seg_url)
                        .get(seg_url.as_str())
                        .timeout(Duration::from_secs(15))
                        .send()
                        .await
                        .map_err(|e| DomainError::Network(e.to_string()))?;
                    if !s_resp.status().is_success() {
                        return Err(DomainError::Network(format!(
                            "HTTP {}",
                            s_resp.status().as_u16()
                        )));
                    }
                    let cap = MAX_SUBTITLE_BYTES.saturating_sub(total_bytes);
                    let seg_bytes = self.read_capped_body(s_resp, cap, cancel).await?;
                    total_bytes = total_bytes.saturating_add(seg_bytes.len());
                    parts.push(String::from_utf8_lossy(&seg_bytes).into_owned());
                }
                Ok(concat_webvtt_segments(&parts))
            }
        }
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    async fn download_hls_parallel(
        &self,
        manifest_url: &MediaUrl,
        initial_manifest_bytes: Option<Vec<u8>>,
        raw_dest: &Path,
        quality: QualityHeight,
        config: ParallelDownloadConfig,
        job_id: Uuid,
        progress_tx: mpsc::Sender<DownloadProgress>,
        cancel: CancellationToken,
    ) -> Result<DownloadedMedia, DomainError> {
        let manifest = if let Some(bytes) = initial_manifest_bytes {
            let text = std::str::from_utf8(&bytes)
                .map_err(|e| DomainError::InvalidHlsManifest(format!("invalid UTF-8: {e}")))?;
            match parse_hls_playlist(text, manifest_url, Some(quality))? {
                HlsPlaylist::MasterVariant {
                    url: next,
                    height,
                    subtitles,
                    ..
                } => {
                    let mut nested = self.fetch_hls_manifest(&next, quality, &cancel).await?;
                    if nested.subtitles.is_empty() {
                        nested.subtitles = subtitles;
                    }
                    if nested.resolved_height.is_none() && height > 0 {
                        nested.resolved_height = Some(height);
                    }
                    nested
                }
                HlsPlaylist::Media {
                    segments,
                    total_duration_secs,
                } => FetchedHlsManifest {
                    segments,
                    total_duration_secs,
                    subtitles: Vec::new(),
                    resolved_height: None,
                },
            }
        } else {
            self.fetch_hls_manifest(manifest_url, quality, &cancel)
                .await?
        };
        let FetchedHlsManifest {
            segments,
            total_duration_secs: total_duration,
            subtitles: hls_subs,
            resolved_height,
        } = manifest;

        let total_segs = segments.len();
        let tmp_dir = raw_dest
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        tokio::fs::create_dir_all(&tmp_dir)
            .await
            .map_err(|e| DomainError::Storage(format!("create HLS dir failed: {e}")))?;

        let hls_cp_path = hls_checkpoint_path(raw_dest);
        let existing_len = std::fs::metadata(raw_dest).map_or(0, |m| m.len());
        let resume_cp = load_hls_checkpoint(&hls_cp_path)
            .filter(|cp| cp.matches(quality.get(), total_segs, total_duration, existing_len));
        let (start_idx, initial_written, mut writer) =
            open_hls_writer(raw_dest, &hls_cp_path, resume_cp.as_ref()).await?;

        let limiter = Arc::new(AdaptiveLimiter::new(config.max_connections));
        let max_window = (usize::from(config.max_connections) * 2).max(16);
        let window_sem = Arc::new(Semaphore::new(max_window));
        let bytes_done = Arc::new(AtomicU64::new(initial_written));
        let started = Instant::now();

        let seg_stream = stream::iter(segments.into_iter().enumerate().skip(start_idx))
            .map(|(idx, seg_url)| {
                let client = self.client_for(&seg_url).clone();
                let limiter = Arc::clone(&limiter);
                let window_sem = Arc::clone(&window_sem);
                let cancel = cancel.clone();
                let seg_path = tmp_dir.join(format!("seg_{idx:06}.ts"));
                let backoff = self.backoff(3);
                async move {
                    let window_permit = tokio::select! {
                        () = cancel.cancelled() => return Err(DomainError::Cancelled),
                        p = window_sem.acquire_owned() => {
                            p.map_err(|_| DomainError::Cancelled)?
                        }
                    };
                    let seg_bytes =
                        fetch_ts_segment_with_retry(&client, &seg_url, &limiter, &backoff, &cancel)
                            .await?;
                    tokio::fs::write(&seg_path, &seg_bytes)
                        .await
                        .map_err(|e| DomainError::Storage(format!("write segment failed: {e}")))?;
                    Ok::<_, DomainError>((idx, seg_path, seg_bytes.len() as u64, window_permit))
                }
            })
            .buffer_unordered(usize::from(config.max_connections.max(1)));

        let mut ready =
            std::collections::BTreeMap::<usize, (PathBuf, tokio::sync::OwnedSemaphorePermit)>::new(
            );
        let mut next_idx = start_idx;
        let mut total_written = initial_written;
        let mut committed_since_cp = 0_usize;

        futures::pin_mut!(seg_stream);
        while let Some(res) = seg_stream.next().await {
            let (idx, seg_path, len, window_permit) = match res {
                Ok(v) => v,
                Err(DomainError::Cancelled) => {
                    flush_hls_writer(&mut writer).await?;
                    let _ = save_hls_checkpoint_atomic(
                        &hls_cp_path,
                        &HlsCheckpoint {
                            version: 1,
                            quality_height: quality.get(),
                            segment_count: total_segs,
                            expected_duration_secs: total_duration,
                            next_segment_index: next_idx,
                            committed_bytes: total_written,
                        },
                    );
                    return Err(DomainError::Paused {
                        downloaded_bytes: total_written,
                        total_bytes: None,
                        resumable: true,
                    });
                }
                Err(other) => return Err(other),
            };
            bytes_done.fetch_add(len, Ordering::Relaxed);
            ready.insert(idx, (seg_path, window_permit));

            while let Some((path, _permit)) = ready.remove(&next_idx) {
                let mut f = tokio::fs::File::open(&path)
                    .await
                    .map_err(|e| DomainError::Storage(format!("open segment failed: {e}")))?;
                let mut buf = Vec::new();
                f.read_to_end(&mut buf)
                    .await
                    .map_err(|e| DomainError::Storage(format!("read segment failed: {e}")))?;
                writer
                    .write_all(&buf)
                    .await
                    .map_err(|e| DomainError::Storage(format!("append segment failed: {e}")))?;
                total_written = total_written.saturating_add(buf.len() as u64);
                drop(f);
                let _ = tokio::fs::remove_file(&path).await;
                next_idx += 1;
                committed_since_cp += 1;
                if committed_since_cp >= 4 {
                    flush_hls_writer(&mut writer).await?;
                    let _ = save_hls_checkpoint_atomic(
                        &hls_cp_path,
                        &HlsCheckpoint {
                            version: 1,
                            quality_height: quality.get(),
                            segment_count: total_segs,
                            expected_duration_secs: total_duration,
                            next_segment_index: next_idx,
                            committed_bytes: total_written,
                        },
                    );
                    committed_since_cp = 0;
                }

                let speed = calc_speed(bytes_done.load(Ordering::Relaxed), started);
                let _ = progress_tx.try_send(DownloadProgress {
                    job_id,
                    bytes_downloaded: total_written,
                    total_bytes: None,
                    segments_completed: u32::try_from(next_idx).ok(),
                    segments_total: u32::try_from(total_segs).ok(),
                    active_connections: limiter.current_limit(),
                    target_connections: limiter.max_limit(),
                    chunks_completed: u32::try_from(next_idx).unwrap_or(u32::MAX),
                    chunks_total: u32::try_from(total_segs).ok(),
                    chunk_states: Vec::new(),
                    speed_bytes_per_sec: speed,
                    eta_secs: None,
                    throttle_notice: None,
                });
            }
        }

        flush_hls_writer(&mut writer).await?;
        remove_checkpoint(&hls_cp_path);

        let subtitle_tracks = if hls_subs.is_empty() {
            Vec::new()
        } else {
            self.fetch_hls_subtitle_tracks(&hls_subs, &tmp_dir.join("subs"), &cancel)
                .await
        };

        Ok(DownloadedMedia {
            raw_path: raw_dest.to_path_buf(),
            expected_duration_secs: Some(total_duration),
            bytes_written: total_written,
            subtitle_tracks,
            resolved_height,
        })
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    async fn download_range_parallel(
        &self,
        resolved_url: &MediaUrl,
        total_size: u64,
        prefix: &[u8],
        etag: Option<String>,
        last_modified: Option<String>,
        raw_dest: &Path,
        config: ParallelDownloadConfig,
        job_id: Uuid,
        progress_tx: mpsc::Sender<DownloadProgress>,
        cancel: CancellationToken,
    ) -> Result<DownloadedMedia, DomainError> {
        let chunks = plan_byte_chunks(prefix.len() as u64, total_size, &config);
        let chunk_count = chunks.len();
        let aligned_chunk_size = chunks.first().map_or(0, ByteChunk::len);

        let probe_sha1 = sha1_hex(prefix);
        let cp_path = checkpoint_path(raw_dest);
        let file_len_ok = std::fs::metadata(raw_dest).is_ok_and(|m| m.len() == total_size);
        let existing_cp = load_checkpoint(&cp_path).filter(|cp| {
            file_len_ok
                && cp.matches(
                    total_size,
                    &probe_sha1,
                    etag.as_deref(),
                    last_modified.as_deref(),
                    aligned_chunk_size,
                )
                && file_prefix_sha1_matches(raw_dest, prefix.len(), &probe_sha1)
        });
        let resuming = existing_cp.is_some();
        if !resuming {
            remove_checkpoint(&cp_path);
        }
        let checkpoint = existing_cp.unwrap_or(RangeCheckpoint {
            version: 1,
            total_bytes: total_size,
            first_4096_sha1: probe_sha1,
            etag: etag.clone(),
            last_modified: last_modified.clone(),
            chunk_size: aligned_chunk_size,
            completed_chunks: BTreeSet::new(),
        });

        let mut initial_states = vec![ChunkVisualState::Pending; chunk_count];
        let mut pending = VecDeque::new();
        let mut initial_done_bytes = prefix.len() as u64;
        for chunk in &chunks {
            if checkpoint.completed_chunks.contains(&chunk.index) {
                initial_states[chunk.index as usize] = ChunkVisualState::Done;
                initial_done_bytes = initial_done_bytes.saturating_add(chunk.len());
            } else {
                pending.push_back((*chunk, 0_u8));
            }
        }

        let (writer_tx, writer_handle) =
            spawn_offset_writer(raw_dest.to_path_buf(), total_size, !resuming);
        if !resuming {
            writer_tx
                .send(WriteOp {
                    offset: 0,
                    data: prefix.to_vec(),
                })
                .await
                .map_err(|_| DomainError::Storage("writer actor closed early".to_owned()))?;
        }

        let queue = Arc::new(Mutex::new(pending));
        let cp_state = Arc::new(Mutex::new(checkpoint));
        let visual_states = Arc::new(Mutex::new(initial_states));
        let limiter = Arc::new(AdaptiveLimiter::new(config.max_connections));
        let bytes_done = Arc::new(AtomicU64::new(initial_done_bytes));
        let started = Instant::now();
        let range_aborted = Arc::new(tokio::sync::Notify::new());
        let fatal_error: Arc<Mutex<Option<DomainError>>> = Arc::new(Mutex::new(None));
        let if_range = etag.or(last_modified);

        let workers = usize::from(config.max_connections.max(1)).min(chunk_count.max(1));
        let mut handles = Vec::with_capacity(workers);

        for _ in 0..workers {
            let client = self.client_for(resolved_url).clone();
            let url = resolved_url.clone();
            let queue = Arc::clone(&queue);
            let cp_state = Arc::clone(&cp_state);
            let visual_states = Arc::clone(&visual_states);
            let limiter = Arc::clone(&limiter);
            let bytes_done = Arc::clone(&bytes_done);
            let writer_tx = writer_tx.clone();
            let cancel = cancel.clone();
            let cp_path = cp_path.clone();
            let if_range = if_range.clone();
            let progress_tx = progress_tx.clone();
            let fatal_error = Arc::clone(&fatal_error);
            let range_aborted = Arc::clone(&range_aborted);
            let min_delay = self.retry_min_delay;

            handles.push(tokio::spawn(async move {
                loop {
                    if cancel.is_cancelled() {
                        break;
                    }
                    if fatal_error.lock().await.is_some() {
                        break;
                    }
                    let next = queue.lock().await.pop_front();
                    let Some((chunk, attempt)) = next else {
                        break;
                    };

                    let _permit = match limiter.acquire(&cancel).await {
                        Ok(p) => p,
                        Err(err) => {
                            let mut f = fatal_error.lock().await;
                            if f.is_none() {
                                *f = Some(err);
                            }
                            break;
                        }
                    };

                    visual_states.lock().await[chunk.index as usize] = ChunkVisualState::Active;
                    let res = fetch_single_chunk(
                        &client,
                        &url,
                        chunk,
                        total_size,
                        if_range.as_deref(),
                        &writer_tx,
                        &cancel,
                    )
                    .await;

                    match res {
                        Ok(written) => {
                            let done_total = bytes_done.fetch_add(written, Ordering::Relaxed) + written;
                            let mut cp = cp_state.lock().await;
                            cp.completed_chunks.insert(chunk.index);
                            let completed_count = cp.completed_chunks.len();
                            if let Err(err) = save_checkpoint_atomic(&cp_path, &cp) {
                                *fatal_error.lock().await = Some(err);
                                break;
                            }
                            drop(cp);

                            let mut vs = visual_states.lock().await;
                            vs[chunk.index as usize] = ChunkVisualState::Done;
                            let bar = downsample_chunk_states(&vs, BAR_SLOTS);
                            drop(vs);

                            let speed = calc_speed(done_total, started);
                            let eta = (speed > 0)
                                .then(|| total_size.saturating_sub(done_total) / speed);
                            let _ = progress_tx.try_send(DownloadProgress {
                                job_id,
                                bytes_downloaded: done_total,
                                total_bytes: Some(total_size),
                                segments_completed: None,
                                segments_total: None,
                                active_connections: limiter.current_limit(),
                                target_connections: limiter.max_limit(),
                                chunks_completed: u32::try_from(completed_count).unwrap_or(u32::MAX),
                                chunks_total: u32::try_from(chunk_count).ok(),
                                chunk_states: bar,
                                speed_bytes_per_sec: speed,
                                eta_secs: eta,
                                throttle_notice: None,
                            });
                        }
                        Err(DomainError::RangeNotHonored) => {
                            *fatal_error.lock().await = Some(DomainError::RangeNotHonored);
                            range_aborted.notify_waiters();
                            break;
                        }
                        Err(DomainError::Cancelled) => {
                            let mut f = fatal_error.lock().await;
                            if f.is_none() {
                                *f = Some(DomainError::Cancelled);
                            }
                            break;
                        }
                        Err(DomainError::RateLimited {
                            status,
                            retry_after_secs,
                        }) => {
                            let retry_after = retry_after_secs.map(Duration::from_secs);
                            let (prev, next_lim) = limiter.on_rate_limit(retry_after);
                            visual_states.lock().await[chunk.index as usize] =
                                ChunkVisualState::Retrying;
                            let bar = downsample_chunk_states(&visual_states.lock().await, BAR_SLOTS);
                            let done_now = bytes_done.load(Ordering::Relaxed);
                            let _ = progress_tx.try_send(DownloadProgress {
                                job_id,
                                bytes_downloaded: done_now,
                                total_bytes: Some(total_size),
                                segments_completed: None,
                                segments_total: None,
                                active_connections: next_lim,
                                target_connections: limiter.max_limit(),
                                chunks_completed: u32::try_from(
                                    cp_state.lock().await.completed_chunks.len(),
                                )
                                .unwrap_or(0),
                                chunks_total: u32::try_from(chunk_count).ok(),
                                chunk_states: bar,
                                speed_bytes_per_sec: calc_speed(done_now, started),
                                eta_secs: None,
                                throttle_notice: Some(format!(
                                    "Rate-limited (HTTP {status}): stepped down {prev} -> {next_lim} connections"
                                )),
                            });
                            if attempt < config.max_chunk_retries {
                                queue.lock().await.push_front((chunk, attempt + 1));
                                tokio::time::sleep(min_delay).await;
                            } else {
                                *fatal_error.lock().await = Some(DomainError::RateLimited {
                                    status,
                                    retry_after_secs,
                                });
                                break;
                            }
                        }
                        Err(err) if is_retryable_chunk_err(&err) && attempt < config.max_chunk_retries => {
                            visual_states.lock().await[chunk.index as usize] =
                                ChunkVisualState::Retrying;
                            queue.lock().await.push_back((chunk, attempt + 1));
                            let delay = min_delay * u32::from(attempt + 1);
                            tokio::time::sleep(delay).await;
                        }
                        Err(err) => {
                            *fatal_error.lock().await = Some(err);
                            break;
                        }
                    }
                }
            }));
        }

        for h in handles {
            let _ = h.await;
        }
        drop(writer_tx);
        let writer_res = writer_handle
            .await
            .map_err(|e| DomainError::Storage(format!("writer join failed: {e}")))?;
        writer_res?;

        if let Some(err) = fatal_error.lock().await.take() {
            if matches!(err, DomainError::Cancelled) {
                let cp = cp_state.lock().await;
                let _ = save_checkpoint_atomic(&cp_path, &cp);
                return Err(DomainError::Paused {
                    downloaded_bytes: bytes_done.load(Ordering::Relaxed),
                    total_bytes: Some(total_size),
                    resumable: true,
                });
            }
            return Err(err);
        }
        if cancel.is_cancelled() {
            let cp = cp_state.lock().await;
            let _ = save_checkpoint_atomic(&cp_path, &cp);
            return Err(DomainError::Paused {
                downloaded_bytes: bytes_done.load(Ordering::Relaxed),
                total_bytes: Some(total_size),
                resumable: true,
            });
        }

        let completed = cp_state.lock().await.completed_chunks.len();
        if completed != chunk_count {
            return Err(DomainError::IncompleteDownload {
                expected: total_size,
                received: bytes_done.load(Ordering::Relaxed),
            });
        }

        remove_checkpoint(&cp_path);
        Ok(DownloadedMedia {
            raw_path: raw_dest.to_path_buf(),
            expected_duration_secs: None,
            bytes_written: total_size,
            subtitle_tracks: Vec::new(),
            resolved_height: None,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn stream_sequential(
        &self,
        mut resp: Response,
        prefix: &[u8],
        raw_dest: &Path,
        expected_total: Option<u64>,
        resumable: bool,
        append_offset: u64,
        job_id: Uuid,
        progress_tx: mpsc::Sender<DownloadProgress>,
        cancel: &CancellationToken,
    ) -> Result<DownloadedMedia, DomainError> {
        let _ = self;
        if let Some(parent) = raw_dest.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| DomainError::Storage(format!("create output dir failed: {e}")))?;
        }
        let file = if append_offset > 0 {
            let mut f = tokio::fs::OpenOptions::new()
                .write(true)
                .open(raw_dest)
                .await
                .map_err(|e| DomainError::Storage(format!("open resume file failed: {e}")))?;
            tokio::io::AsyncSeekExt::seek(&mut f, std::io::SeekFrom::Start(append_offset))
                .await
                .map_err(|e| DomainError::Storage(format!("seek resume file failed: {e}")))?;
            f
        } else {
            tokio::fs::File::create(raw_dest)
                .await
                .map_err(|e| DomainError::Storage(format!("create raw file failed: {e}")))?
        };
        let mut writer = BufWriter::new(file);
        if append_offset == 0 && !prefix.is_empty() {
            writer
                .write_all(prefix)
                .await
                .map_err(|e| DomainError::Storage(format!("write prefix failed: {e}")))?;
        }

        let mut written = if append_offset > 0 {
            append_offset
        } else {
            prefix.len() as u64
        };
        let started = Instant::now();
        loop {
            tokio::select! {
                () = cancel.cancelled() => {
                    let _ = writer.flush().await;
                    let _ = writer.get_ref().sync_data().await;
                    return Err(DomainError::Paused {
                        downloaded_bytes: written,
                        total_bytes: expected_total,
                        resumable,
                    });
                }
                chunk = resp.chunk() => {
                    let Some(bytes) = chunk.map_err(|e| DomainError::Network(e.to_string()))? else {
                        break;
                    };
                    writer.write_all(&bytes).await.map_err(|e| DomainError::Storage(e.to_string()))?;
                    written = written.saturating_add(bytes.len() as u64);
                    let speed = calc_speed(written, started);
                    let _ = progress_tx.try_send(DownloadProgress {
                        job_id,
                        bytes_downloaded: written,
                        total_bytes: expected_total,
                        segments_completed: None,
                        segments_total: None,
                        active_connections: 1,
                        target_connections: 1,
                        chunks_completed: 0,
                        chunks_total: None,
                        chunk_states: Vec::new(),
                        speed_bytes_per_sec: speed,
                        eta_secs: expected_total.and_then(|t| (speed > 0).then(|| t.saturating_sub(written) / speed)),
                        throttle_notice: None,
                    });
                }
            }
        }
        writer
            .flush()
            .await
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        writer
            .get_ref()
            .sync_data()
            .await
            .map_err(|e| DomainError::Storage(e.to_string()))?;

        if let Some(exp) = expected_total {
            if written != exp {
                return Err(DomainError::IncompleteDownload {
                    expected: exp,
                    received: written,
                });
            }
        }
        Ok(DownloadedMedia {
            raw_path: raw_dest.to_path_buf(),
            expected_duration_secs: None,
            bytes_written: written,
            subtitle_tracks: Vec::new(),
            resolved_height: None,
        })
    }
}

async fn fetch_ts_segment_with_retry(
    client: &Client,
    seg_url: &MediaUrl,
    limiter: &AdaptiveLimiter,
    backoff: &ExponentialBuilder,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, DomainError> {
    let op = || async {
        let _permit = limiter.acquire(cancel).await?;
        let mut resp = client
            .get(seg_url.as_str())
            .send()
            .await
            .map_err(|e| DomainError::Network(e.to_string()))?;
        let status = resp.status();
        let code = status.as_u16();
        if matches!(code, 429 | 456 | 458 | 503 | 509) {
            let retry_after = parse_retry_after(&resp);
            let _ = limiter.on_rate_limit(retry_after);
            return Err(DomainError::RateLimited {
                status: code,
                retry_after_secs: retry_after.map(|d| d.as_secs()),
            });
        }
        if !status.is_success() {
            return Err(DomainError::Network(format!("HTTP {code}")));
        }
        let expected_len = resp.content_length();
        if expected_len.is_some_and(|n| usize::try_from(n).is_ok_and(|x| x > MAX_SEGMENT_BYTES)) {
            return Err(DomainError::ResponseTooLarge {
                limit_bytes: MAX_SEGMENT_BYTES as u64,
            });
        }
        let mut buf = Vec::new();
        loop {
            tokio::select! {
                () = cancel.cancelled() => return Err(DomainError::Cancelled),
                chunk = resp.chunk() => {
                    let Some(bytes) = chunk.map_err(|e| DomainError::Network(e.to_string()))? else {
                        break;
                    };
                    if buf.len().saturating_add(bytes.len()) > MAX_SEGMENT_BYTES {
                        return Err(DomainError::ResponseTooLarge { limit_bytes: MAX_SEGMENT_BYTES as u64 });
                    }
                    buf.extend_from_slice(&bytes);
                }
            }
        }
        if let Some(exp) = expected_len {
            if buf.len() as u64 != exp {
                return Err(DomainError::IncompleteDownload {
                    expected: exp,
                    received: buf.len() as u64,
                });
            }
        }
        // INVARIANT: MPEG-TS packets begin with sync byte 0x47; reject corrupt HTML/error bodies immediately.
        if buf.is_empty() || buf[0] != 0x47 {
            return Err(DomainError::InvalidSegment(
                "missing MPEG-TS 0x47 sync byte".to_owned(),
            ));
        }
        Ok(buf)
    };

    op.retry(*backoff)
        .sleep(tokio::time::sleep)
        .when(is_retryable_segment_err)
        .await
}

async fn fetch_single_chunk(
    client: &Client,
    url: &MediaUrl,
    chunk: ByteChunk,
    total_size: u64,
    if_range: Option<&str>,
    writer_tx: &mpsc::Sender<WriteOp>,
    cancel: &CancellationToken,
) -> Result<u64, DomainError> {
    let mut req = client
        .get(url.as_str())
        .header(RANGE, format!("bytes={}-{}", chunk.start, chunk.end));
    if let Some(val) = if_range {
        if let Ok(hv) = HeaderValue::from_str(val) {
            req = req.header(IF_RANGE, hv);
        }
    }
    let mut resp = req
        .send()
        .await
        .map_err(|e| DomainError::Network(e.to_string()))?;
    let code = resp.status().as_u16();
    if code == 200 {
        return Err(DomainError::RangeNotHonored);
    }
    if matches!(code, 429 | 456 | 458 | 503 | 509) {
        return Err(DomainError::RateLimited {
            status: code,
            retry_after_secs: parse_retry_after(&resp).map(|d| d.as_secs()),
        });
    }
    if code != 206 {
        return Err(DomainError::Network(format!("HTTP {code}")));
    }

    let cr_header = resp
        .headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| DomainError::InvalidContentRange("missing header".to_owned()))?;
    match parse_content_range(cr_header)? {
        ParsedContentRange::Bytes {
            first_byte,
            last_byte,
            complete_length,
        } if first_byte == chunk.start
            && last_byte == chunk.end
            && complete_length == total_size => {}
        _ => return Err(DomainError::RangeNotHonored),
    }

    let mut offset = chunk.start;
    let mut received = 0_u64;
    let mut pending = Vec::with_capacity(WRITE_COALESCE_BYTES);

    loop {
        tokio::select! {
            () = cancel.cancelled() => return Err(DomainError::Cancelled),
            next = resp.chunk() => {
                let Some(bytes) = next.map_err(|e| DomainError::Network(e.to_string()))? else {
                    break;
                };
                pending.extend_from_slice(&bytes);
                received = received.saturating_add(bytes.len() as u64);
                if pending.len() >= WRITE_COALESCE_BYTES {
                    let data = std::mem::take(&mut pending);
                    let len = data.len() as u64;
                    writer_tx
                        .send(WriteOp { offset, data })
                        .await
                        .map_err(|_| DomainError::Storage("writer actor closed".to_owned()))?;
                    offset = offset.saturating_add(len);
                }
            }
        }
    }

    if !pending.is_empty() {
        writer_tx
            .send(WriteOp {
                offset,
                data: pending,
            })
            .await
            .map_err(|_| DomainError::Storage("writer actor closed".to_owned()))?;
    }

    if received != chunk.len() {
        return Err(DomainError::IncompleteDownload {
            expected: chunk.len(),
            received,
        });
    }
    Ok(received)
}

fn is_retryable_segment_err(err: &DomainError) -> bool {
    match err {
        DomainError::RateLimited { .. } | DomainError::IncompleteDownload { .. } => true,
        DomainError::Network(msg) => {
            if let Some(code_str) = msg.strip_prefix("HTTP ") {
                matches!(
                    code_str.parse::<u16>(),
                    Ok(408 | 429 | 500 | 502 | 503 | 504 | 509)
                )
            } else {
                true
            }
        }
        _ => false,
    }
}

fn is_retryable_chunk_err(err: &DomainError) -> bool {
    is_retryable_segment_err(err)
}

fn is_hls_prefix(prefix: &[u8]) -> bool {
    let trimmed = prefix.strip_prefix(b"\xef\xbb\xbf").unwrap_or(prefix);
    trimmed.starts_with(b"#EXTM3U")
}

fn calc_speed(bytes: u64, started: Instant) -> u64 {
    let secs = started.elapsed().as_secs_f64().max(0.001);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::cast_sign_loss
    )]
    {
        (bytes as f64 / secs) as u64
    }
}

#[async_trait]
impl MediaDownloaderPort for ParallelMediaDownloader {
    async fn probe_hls_duration(
        &self,
        url: &MediaUrl,
        quality: QualityHeight,
        cancel: CancellationToken,
    ) -> Result<Option<f64>, DomainError> {
        let mut resp = self
            .client_for(url)
            .get(url.as_str())
            .header(RANGE, "bytes=0-4095")
            .send()
            .await
            .map_err(|e| DomainError::Network(e.to_string()))?;
        let mut prefix = Vec::with_capacity(PROBE_BYTES);
        while prefix.len() < PROBE_BYTES {
            let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| DomainError::Network(e.to_string()))?
            else {
                break;
            };
            prefix.extend_from_slice(&chunk);
        }
        if !is_hls_prefix(&prefix) {
            return Ok(None);
        }
        let manifest = self.fetch_hls_manifest(url, quality, &cancel).await?;
        Ok(Some(manifest.total_duration_secs))
    }

    #[allow(clippy::too_many_lines)]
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
        let mut resp = self
            .client_for(url)
            .get(url.as_str())
            .header(RANGE, format!("bytes=0-{}", PROBE_BYTES - 1))
            .send()
            .await
            .map_err(|e| DomainError::Network(e.to_string()))?;

        let status = resp.status();
        let resolved_url = MediaUrl::parse(resp.url().as_str()).unwrap_or_else(|_| url.clone());
        let etag = extract_strong_etag(resp.headers());
        let last_modified = extract_last_modified(resp.headers());
        let content_range = resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        let content_len = resp.content_length();

        if !status.is_success() {
            return Err(DomainError::Network(format!("HTTP {}", status.as_u16())));
        }

        let mut prefix = Vec::with_capacity(PROBE_BYTES);
        while prefix.len() < PROBE_BYTES {
            tokio::select! {
                () = cancel.cancelled() => return Err(DomainError::Cancelled),
                chunk = resp.chunk() => {
                    let Some(bytes) = chunk.map_err(|e| DomainError::Network(e.to_string()))? else {
                        break;
                    };
                    prefix.extend_from_slice(&bytes);
                }
            }
        }

        // Branch 1: HLS playlist.
        if is_hls_prefix(&prefix) {
            if status.as_u16() == 206 {
                return self
                    .download_hls_parallel(
                        &resolved_url,
                        None,
                        raw_dest,
                        quality,
                        config,
                        job_id,
                        progress_tx,
                        cancel,
                    )
                    .await;
            }
            let tail = self
                .read_capped_body(
                    resp,
                    MAX_MANIFEST_BYTES.saturating_sub(prefix.len()),
                    &cancel,
                )
                .await?;
            prefix.extend_from_slice(&tail);
            return self
                .download_hls_parallel(
                    &resolved_url,
                    Some(prefix),
                    raw_dest,
                    quality,
                    config,
                    job_id,
                    progress_tx,
                    cancel,
                )
                .await;
        }

        // Branch 2: IDM parallel Range download.
        if status.as_u16() == 206 {
            if let Some(cr_raw) = content_range.as_deref() {
                if let Ok(ParsedContentRange::Bytes {
                    first_byte: 0,
                    complete_length,
                    ..
                }) = parse_content_range(cr_raw)
                {
                    if complete_length >= config.min_parallel_bytes
                        && complete_length > prefix.len() as u64
                    {
                        match self
                            .download_range_parallel(
                                &resolved_url,
                                complete_length,
                                &prefix,
                                etag,
                                last_modified,
                                raw_dest,
                                config,
                                job_id,
                                progress_tx.clone(),
                                cancel.clone(),
                            )
                            .await
                        {
                            Ok(done) => return Ok(done),
                            Err(DomainError::RangeNotHonored) => {
                                remove_checkpoint(&checkpoint_path(raw_dest));
                                let full_resp = self
                                    .client_for(&resolved_url)
                                    .get(resolved_url.as_str())
                                    .send()
                                    .await
                                    .map_err(|e| DomainError::Network(e.to_string()))?;
                                if !full_resp.status().is_success() {
                                    return Err(DomainError::Network(format!(
                                        "HTTP {}",
                                        full_resp.status().as_u16()
                                    )));
                                }
                                let len = full_resp.content_length();
                                return self
                                    .stream_sequential(
                                        full_resp,
                                        &[],
                                        raw_dest,
                                        len,
                                        false,
                                        0,
                                        job_id,
                                        progress_tx,
                                        &cancel,
                                    )
                                    .await;
                            }
                            Err(other) => return Err(other),
                        }
                    }
                    // Single-stream Range resume for files smaller than min_parallel_bytes.
                    let existing_len = std::fs::metadata(raw_dest).map_or(0, |m| m.len());
                    let probe_sha1 = sha1_hex(&prefix);
                    if existing_len > prefix.len() as u64
                        && existing_len < complete_length
                        && file_prefix_sha1_matches(raw_dest, prefix.len(), &probe_sha1)
                    {
                        let resume_resp = self
                            .client_for(&resolved_url)
                            .get(resolved_url.as_str())
                            .header(RANGE, format!("bytes={existing_len}-"))
                            .send()
                            .await
                            .map_err(|e| DomainError::Network(e.to_string()))?;
                        if resume_resp.status().as_u16() == 206 {
                            return self
                                .stream_sequential(
                                    resume_resp,
                                    &[],
                                    raw_dest,
                                    Some(complete_length),
                                    true,
                                    existing_len,
                                    job_id,
                                    progress_tx,
                                    &cancel,
                                )
                                .await;
                        }
                    }
                }
            }
        }

        // Branch 3: Single-stream sequential fallback with zero extra probe request.
        let is_range = status.as_u16() == 206;
        self.stream_sequential(
            resp,
            &prefix,
            raw_dest,
            content_len,
            is_range,
            0,
            job_id,
            progress_tx,
            &cancel,
        )
        .await
    }
}

async fn open_hls_writer(
    raw_dest: &Path,
    cp_path: &Path,
    resume_cp: Option<&HlsCheckpoint>,
) -> Result<(usize, u64, BufWriter<tokio::fs::File>), DomainError> {
    if let Some(cp) = resume_cp {
        let mut f = tokio::fs::OpenOptions::new()
            .write(true)
            .open(raw_dest)
            .await
            .map_err(|e| DomainError::Storage(format!("open HLS resume file failed: {e}")))?;
        // WHY: Truncate any half-written tail bytes left by an abrupt process kill.
        f.set_len(cp.committed_bytes)
            .await
            .map_err(|e| DomainError::Storage(format!("truncate HLS resume file failed: {e}")))?;
        tokio::io::AsyncSeekExt::seek(&mut f, std::io::SeekFrom::End(0))
            .await
            .map_err(|e| DomainError::Storage(format!("seek HLS resume file failed: {e}")))?;
        return Ok((cp.next_segment_index, cp.committed_bytes, BufWriter::new(f)));
    }
    remove_checkpoint(cp_path);
    sweep_hls_segments(raw_dest);
    let f = tokio::fs::File::create(raw_dest)
        .await
        .map_err(|e| DomainError::Storage(format!("create raw HLS file failed: {e}")))?;
    Ok((0, 0, BufWriter::new(f)))
}

fn sweep_hls_segments(raw_dest: &Path) {
    let Some(dir) = raw_dest.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let lossy = name.to_string_lossy();
        if lossy.starts_with("seg_")
            && Path::new(&*lossy)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ts"))
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

async fn flush_hls_writer(writer: &mut BufWriter<tokio::fs::File>) -> Result<(), DomainError> {
    writer
        .flush()
        .await
        .map_err(|e| DomainError::Storage(format!("flush raw HLS file failed: {e}")))?;
    writer
        .get_ref()
        .sync_data()
        .await
        .map_err(|e| DomainError::Storage(format!("sync raw HLS file failed: {e}")))
}

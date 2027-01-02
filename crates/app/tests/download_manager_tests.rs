//! WHAT: Unit and end-to-end tests for `DownloadManager` lifecycle, resume, and limits.
//! WHY:  Verifies fail-fast `FFmpeg` check, resumable skip, cancel, concurrency cap, and real E2E.
//! FLOW: `DownloadRequest` -> `DownloadManager` -> Events, SQLite records, and verified MP4.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use app_core::download_manager::{partial_dir_for_target, DownloadManager};
use app_domain::download::{
    DownloadEvent, DownloadRequest, DownloadStatus, DownloadedMedia, FfmpegCapabilities,
    MediaInspection,
};
use app_domain::error::DomainError;
use app_domain::ports::{
    DownloadHistoryStorePort, MockDownloadHistoryStorePort, MockMediaDownloaderPort, MockMuxerPort,
    MockStalkerPortalPort, PortalResolverPort, ProviderStorePort, StalkerPortalPort,
};
use app_domain::provider::{ProviderProfile, SecretBackend};
use app_domain::selection::build_episode_output_path;
use app_domain::value_objects::{MediaUrl, PortalUrl, QualityHeight};
use app_domain::vod::MediaFile;
use app_infra::ffmpeg_muxer::FfmpegMuxer;
use app_infra::media_downloader::{build_media_clients, ParallelMediaDownloader};
use app_infra::sqlite_store::SqliteProviderStore;
use jiff::Timestamp;
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use wiremock::matchers::{path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct CancelAwareDownloader;

#[async_trait::async_trait]
impl app_domain::ports::MediaDownloaderPort for CancelAwareDownloader {
    async fn probe_hls_duration(
        &self,
        _url: &MediaUrl,
        _quality: QualityHeight,
        _cancel: CancellationToken,
    ) -> Result<Option<f64>, DomainError> {
        Ok(None)
    }

    async fn download_to_raw(
        &self,
        _url: &MediaUrl,
        raw_dest: &std::path::Path,
        _quality: QualityHeight,
        _config: app_domain::chunk_planner::ParallelDownloadConfig,
        _job_id: Uuid,
        _progress_tx: tokio::sync::mpsc::Sender<app_domain::download::DownloadProgress>,
        cancel: CancellationToken,
    ) -> Result<DownloadedMedia, DomainError> {
        std::fs::create_dir_all(raw_dest.parent().expect("parent")).expect("mkdir");
        std::fs::write(raw_dest, b"partial").expect("write");
        cancel.cancelled().await;
        Err(DomainError::Cancelled)
    }
}

struct SlowDownloader {
    in_flight: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl app_domain::ports::MediaDownloaderPort for SlowDownloader {
    async fn probe_hls_duration(
        &self,
        _url: &MediaUrl,
        _quality: QualityHeight,
        _cancel: CancellationToken,
    ) -> Result<Option<f64>, DomainError> {
        Ok(None)
    }

    async fn download_to_raw(
        &self,
        _url: &MediaUrl,
        raw_dest: &std::path::Path,
        _quality: QualityHeight,
        _config: app_domain::chunk_planner::ParallelDownloadConfig,
        _job_id: Uuid,
        _progress_tx: tokio::sync::mpsc::Sender<app_domain::download::DownloadProgress>,
        _cancel: CancellationToken,
    ) -> Result<DownloadedMedia, DomainError> {
        let n = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(n, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(40)).await;
        std::fs::create_dir_all(raw_dest.parent().expect("parent")).expect("mkdir");
        std::fs::write(raw_dest, b"ok").expect("write");
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        Ok(DownloadedMedia {
            raw_path: raw_dest.to_path_buf(),
            expected_duration_secs: Some(1.0),
            bytes_written: 2,
            subtitle_tracks: Vec::new(),
            resolved_height: None,
        })
    }
}

fn sample_req(root: &std::path::Path, provider_id: Uuid, ep: u32, height: u32) -> DownloadRequest {
    DownloadRequest {
        provider_id,
        vod_id: "10".to_owned(),
        show_title: "Demo Show".to_owned(),
        season_number: Some(1),
        episode_number: Some(ep),
        language: Some("Hindi".to_owned()),
        quality: QualityHeight::new(height).expect("valid quality"),
        source_file: MediaFile {
            id: format!("{ep}"),
            video_id: "10".to_owned(),
            series_id: format!("e{ep}"),
            name: format!("Demo.Hindi.{height}p"),
            cmd: format!("/media/file_{ep}.mpg"),
            protocol: "custom".to_owned(),
            quality: None,
        },
        output_root: root.to_path_buf(),
        max_connections: None,
        chunk_size_mb: None,
        container: app_domain::subtitle::OutputContainer::Mp4,
        subtitle_policy: app_domain::subtitle::SubtitlePolicy::Off,
        subtitle_languages: vec![],
        imdb_id: None,
        tmdb_id: None,
        year: None,
    }
}

async fn wait_terminal(rx: &mut broadcast::Receiver<DownloadEvent>, job_id: Uuid) -> DownloadEvent {
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("timed out waiting for job event")
            .expect("broadcast open");
        match &ev {
            DownloadEvent::Completed { job_id: id, .. }
            | DownloadEvent::Failed { job_id: id, .. }
            | DownloadEvent::Paused { job_id: id, .. }
            | DownloadEvent::Cancelled { job_id: id }
                if *id == job_id =>
            {
                return ev;
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn enqueue_fails_fast_when_ffmpeg_missing() {
    let tmp = TempDir::new().unwrap();
    let mut muxer = MockMuxerPort::new();
    muxer
        .expect_probe_binaries()
        .returning(|| FfmpegCapabilities {
            ffmpeg_path: None,
            ffprobe_path: None,
        });

    let mgr = DownloadManager::new(
        Arc::new(MockStalkerPortalPort::new()),
        Arc::new(MockMediaDownloaderPort::new()),
        Arc::new(muxer),
        Arc::new(MockDownloadHistoryStorePort::new()),
        2,
    );
    let err = mgr
        .enqueue(sample_req(tmp.path(), Uuid::new_v4(), 1, 1080))
        .await
        .unwrap_err();
    assert!(matches!(err, DomainError::MissingFfmpeg(_)));
}

#[tokio::test]
async fn resumable_skip_verifies_existing_mp4_without_downloading() {
    let tmp = TempDir::new().unwrap();
    let provider_id = Uuid::new_v4();
    let req = sample_req(tmp.path(), provider_id, 1, 1080);
    let target = build_episode_output_path(
        &req.output_root,
        &req.show_title,
        1,
        1,
        req.language.as_deref(),
        req.quality,
    );
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(&target, b"existing-mp4").unwrap();

    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/index.m3u8").expect("url"),
                subtitles: vec![],
            })
        });

    let mut downloader = MockMediaDownloaderPort::new();
    downloader
        .expect_probe_hls_duration()
        .times(1)
        .returning(|_, _, _| Ok(Some(60.0)));
    downloader.expect_download_to_raw().times(0);

    let mut muxer = MockMuxerPort::new();
    muxer
        .expect_probe_binaries()
        .returning(|| FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("ffmpeg")),
            ffprobe_path: Some(PathBuf::from("ffprobe")),
        });
    muxer
        .expect_verify_output()
        .times(1)
        .returning(|_, _, _, _| {
            Ok(MediaInspection {
                video_height: 1080,
                has_audio: true,
                duration_secs: 60.0,
                subtitles: vec![],
            })
        });

    let mut history = MockDownloadHistoryStorePort::new();
    history.expect_insert_job().returning(|_| Ok(()));
    history.expect_update_job().returning(|_| Ok(()));

    let mgr = DownloadManager::new(
        Arc::new(portal),
        Arc::new(downloader),
        Arc::new(muxer),
        Arc::new(history),
        2,
    );
    let mut rx = mgr.subscribe();
    let job = mgr.enqueue(req).await.unwrap();
    match wait_terminal(&mut rx, job.id).await {
        DownloadEvent::Completed {
            verified_existing, ..
        } => assert!(verified_existing),
        other => panic!("expected Completed, got {other:?}"),
    }
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn happy_path_transitions_all_stages_and_cleans_partial_dir() {
    let tmp = TempDir::new().unwrap();
    let req = sample_req(tmp.path(), Uuid::new_v4(), 2, 1080);
    let target = build_episode_output_path(
        &req.output_root,
        &req.show_title,
        1,
        2,
        req.language.as_deref(),
        req.quality,
    );

    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/v.mp4").expect("url"),
                subtitles: vec![],
            })
        });

    let mut downloader = MockMediaDownloaderPort::new();
    downloader
        .expect_download_to_raw()
        .times(1)
        .returning(|_, raw, _, _, _, _, _| {
            std::fs::create_dir_all(raw.parent().expect("parent")).expect("mkdir");
            std::fs::write(raw, b"raw-ts").expect("write");
            Ok(DownloadedMedia {
                raw_path: raw.to_path_buf(),
                expected_duration_secs: Some(30.0),
                bytes_written: 6,
                subtitle_tracks: Vec::new(),
                resolved_height: None,
            })
        });

    let mut muxer = MockMuxerPort::new();
    muxer
        .expect_probe_binaries()
        .returning(|| FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("ffmpeg")),
            ffprobe_path: Some(PathBuf::from("ffprobe")),
        });
    muxer
        .expect_mux_with_subtitles()
        .times(1)
        .returning(|_, _, _, mp4, _, _, _| {
            std::fs::write(mp4, b"mp4").expect("write");
            Ok(vec![])
        });
    muxer
        .expect_verify_output()
        .times(1)
        .returning(|_, _, _, _| {
            Ok(MediaInspection {
                video_height: 1080,
                has_audio: true,
                duration_secs: 30.0,
                subtitles: vec![],
            })
        });
    muxer
        .expect_atomic_publish_noclobber()
        .times(1)
        .returning(|src, dst| {
            std::fs::create_dir_all(dst.parent().expect("parent")).expect("mkdir");
            std::fs::copy(src, dst).expect("copy");
            Ok(())
        });

    let mut history = MockDownloadHistoryStorePort::new();
    history.expect_insert_job().returning(|_| Ok(()));
    history.expect_update_job().returning(|_| Ok(()));

    let mgr = DownloadManager::new(
        Arc::new(portal),
        Arc::new(downloader),
        Arc::new(muxer),
        Arc::new(history),
        2,
    );
    let mut rx = mgr.subscribe();
    let job = mgr.enqueue(req).await.unwrap();

    let mut stages = Vec::new();
    loop {
        match rx.recv().await.unwrap() {
            DownloadEvent::StageChanged { job_id, status } if job_id == job.id => {
                stages.push(status);
            }
            DownloadEvent::Completed { job_id, .. } if job_id == job.id => break,
            DownloadEvent::Failed { job_id, error } if job_id == job.id => {
                panic!("unexpected failure: {error}")
            }
            _ => {}
        }
    }
    assert_eq!(
        stages,
        vec![
            DownloadStatus::Downloading,
            DownloadStatus::Muxing,
            DownloadStatus::Verifying,
        ]
    );
    assert!(target.exists());
    assert!(!partial_dir_for_target(&target).exists());
}

#[tokio::test]
async fn cancel_aborts_active_job_and_retains_partial_dir() {
    let tmp = TempDir::new().unwrap();
    let req = sample_req(tmp.path(), Uuid::new_v4(), 3, 1080);
    let target = build_episode_output_path(
        &req.output_root,
        &req.show_title,
        1,
        3,
        req.language.as_deref(),
        req.quality,
    );

    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/v.mp4").expect("url"),
                subtitles: vec![],
            })
        });

    let mut muxer = MockMuxerPort::new();
    muxer
        .expect_probe_binaries()
        .returning(|| FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("ffmpeg")),
            ffprobe_path: Some(PathBuf::from("ffprobe")),
        });

    let mut history = MockDownloadHistoryStorePort::new();
    history.expect_insert_job().returning(|_| Ok(()));
    history.expect_update_job().returning(|_| Ok(()));

    let mgr = DownloadManager::new(
        Arc::new(portal),
        Arc::new(CancelAwareDownloader),
        Arc::new(muxer),
        Arc::new(history),
        2,
    );
    let mut rx = mgr.subscribe();
    let job = mgr.enqueue(req).await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    mgr.cancel(job.id, false).await.unwrap();

    assert!(matches!(
        wait_terminal(&mut rx, job.id).await,
        DownloadEvent::Cancelled { .. }
    ));
    assert!(partial_dir_for_target(&target).exists());
}

#[tokio::test]
async fn semaphore_limits_concurrent_downloads_to_configured_max() {
    let tmp = TempDir::new().unwrap();
    let in_flight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));

    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/v.mp4").expect("url"),
                subtitles: vec![],
            })
        });

    let downloader = SlowDownloader {
        in_flight: Arc::clone(&in_flight),
        peak: Arc::clone(&peak),
    };

    let mut muxer = MockMuxerPort::new();
    muxer
        .expect_probe_binaries()
        .returning(|| FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("ffmpeg")),
            ffprobe_path: Some(PathBuf::from("ffprobe")),
        });
    muxer
        .expect_mux_with_subtitles()
        .returning(|_, _, _, mp4, _, _, _| {
            std::fs::write(mp4, b"mp4").expect("write");
            Ok(vec![])
        });
    muxer.expect_verify_output().returning(|_, _, _, _| {
        Ok(MediaInspection {
            video_height: 1080,
            has_audio: true,
            duration_secs: 1.0,
            subtitles: vec![],
        })
    });
    muxer
        .expect_atomic_publish_noclobber()
        .returning(|_, _| Ok(()));

    let mut history = MockDownloadHistoryStorePort::new();
    history.expect_insert_job().returning(|_| Ok(()));
    history.expect_update_job().returning(|_| Ok(()));

    let mgr = DownloadManager::new(
        Arc::new(portal),
        Arc::new(downloader),
        Arc::new(muxer),
        Arc::new(history),
        2,
    );
    let mut rx = mgr.subscribe();
    let pid = Uuid::new_v4();
    let mut ids = Vec::new();
    for ep in 1..=4 {
        ids.push(
            mgr.enqueue(sample_req(tmp.path(), pid, ep, 1080))
                .await
                .unwrap()
                .id,
        );
    }
    let mut remaining: std::collections::HashSet<Uuid> = ids.into_iter().collect();
    while !remaining.is_empty() {
        let ev = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("timed out waiting for concurrent jobs")
            .expect("broadcast open");
        match ev {
            DownloadEvent::Completed { job_id, .. } => {
                remaining.remove(&job_id);
            }
            DownloadEvent::Failed { job_id, error } if remaining.contains(&job_id) => {
                panic!("job {job_id} failed: {error}");
            }
            _ => {}
        }
    }
    assert!(peak.load(Ordering::SeqCst) <= 2);
}

#[tokio::test]
async fn failed_download_retains_partial_dir_and_retry_completes() {
    let tmp = TempDir::new().unwrap();
    let req = sample_req(tmp.path(), Uuid::new_v4(), 4, 1080);
    let target = build_episode_output_path(
        &req.output_root,
        &req.show_title,
        1,
        4,
        req.language.as_deref(),
        req.quality,
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = Arc::clone(&calls);

    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/v.mp4").expect("url"),
                subtitles: vec![],
            })
        });

    let mut downloader = MockMediaDownloaderPort::new();
    downloader
        .expect_download_to_raw()
        .returning(move |_, raw, _, _, _, _, _| {
            std::fs::create_dir_all(raw.parent().expect("parent")).expect("mkdir");
            std::fs::write(raw, b"partial-data").expect("write");
            if calls_c.fetch_add(1, Ordering::SeqCst) == 0 {
                Err(DomainError::Network("dropped".to_owned()))
            } else {
                Ok(DownloadedMedia {
                    raw_path: raw.to_path_buf(),
                    expected_duration_secs: Some(1.0),
                    bytes_written: 12,
                    subtitle_tracks: Vec::new(),
                    resolved_height: None,
                })
            }
        });

    let mut muxer = MockMuxerPort::new();
    muxer
        .expect_probe_binaries()
        .returning(|| FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("ffmpeg")),
            ffprobe_path: Some(PathBuf::from("ffprobe")),
        });
    muxer
        .expect_mux_with_subtitles()
        .returning(|_, _, _, mp4, _, _, _| {
            std::fs::write(mp4, b"mp4").expect("write");
            Ok(vec![])
        });
    muxer.expect_verify_output().returning(|_, _, _, _| {
        Ok(MediaInspection {
            video_height: 1080,
            has_audio: true,
            duration_secs: 1.0,
            subtitles: vec![],
        })
    });
    muxer
        .expect_atomic_publish_noclobber()
        .returning(|src, dst| {
            std::fs::create_dir_all(dst.parent().expect("parent")).expect("mkdir");
            std::fs::copy(src, dst).expect("copy");
            Ok(())
        });

    let mut history = MockDownloadHistoryStorePort::new();
    history.expect_insert_job().returning(|_| Ok(()));
    history.expect_update_job().returning(|_| Ok(()));

    let mgr = DownloadManager::new(
        Arc::new(portal),
        Arc::new(downloader),
        Arc::new(muxer),
        Arc::new(history),
        1,
    );
    let mut rx = mgr.subscribe();
    let j1 = mgr.enqueue(req.clone()).await.unwrap();
    assert!(matches!(
        wait_terminal(&mut rx, j1.id).await,
        DownloadEvent::Failed { .. }
    ));
    assert!(partial_dir_for_target(&target).exists());

    let j2 = mgr.enqueue(req).await.unwrap();
    assert!(matches!(
        wait_terminal(&mut rx, j2.id).await,
        DownloadEvent::Completed { .. }
    ));
    assert!(target.exists());
    assert!(!partial_dir_for_target(&target).exists());
}

fn generate_segment_ts(dir: &TempDir, name: &str, freq: u32) -> Vec<u8> {
    let out = dir.path().join(name);
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x240:rate=25:duration=1",
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency={freq}:duration=1"),
            "-c:v",
            "mpeg2video",
            "-c:a",
            "mp2",
            "-f",
            "mpegts",
        ])
        .arg(&out)
        .status()
        .expect("ffmpeg must be available on PATH");
    assert!(status.success(), "segment generation failed");
    std::fs::read(&out).expect("read segment")
}

#[tokio::test]
async fn end_to_end_hls_wiremock_remux_ffprobe_and_sqlite_completed() {
    let tmp = TempDir::new().unwrap();
    let seg0 = generate_segment_ts(&tmp, "s0.ts", 440);
    let seg1 = generate_segment_ts(&tmp, "s1.ts", 660);

    let server = MockServer::start().await;
    Mock::given(query_param("action", "create_link"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": {"cmd": format!("ffmpeg {}/hls/index.m3u8", server.uri())}
        })))
        .mount(&server)
        .await;
    Mock::given(path("/hls/index.m3u8"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:2\n#EXTINF:1.0,\nseg0.ts\n#EXTINF:1.0,\nseg1.ts\n#EXT-X-ENDLIST\n",
        ))
        .mount(&server)
        .await;
    Mock::given(path("/hls/seg0.ts"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(seg0))
        .mount(&server)
        .await;
    Mock::given(path("/hls/seg1.ts"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(seg1))
        .mount(&server)
        .await;

    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    let pid = Uuid::new_v4();
    let now = Timestamp::now();
    let portal_url = PortalUrl::parse(&format!("{}/server/load.php", server.uri()), true).unwrap();
    store
        .create_provider(&ProviderProfile {
            id: pid,
            name: "E2E Portal".to_owned(),
            portal_url: portal_url.clone(),
            allow_insecure_http: true,
            secret_backend: SecretBackend::Memory,
            has_portal_auth: false,
            portal_username: None,
            default_language: None,
            default_quality: QualityHeight::new(240).unwrap(),
            default_output_dir: None,
            max_connections: 4,
            max_concurrent_jobs: 2,
            chunk_size_mb: 4,
            device_profile: app_domain::device_profile::DeviceProfile::default(),
            identity_summary: app_domain::device_profile::DeviceIdentitySummary::default(),
            is_active: true,
            last_test_status: None,
            last_test_latency_ms: None,
            last_test_message: None,
            last_tested_at: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .unwrap();

    let portal = Arc::new(
        app_infra::stalker_http::StalkerHttpAdapter::new(
            portal_url,
            app_domain::value_objects::MacAddress::parse("00:1A:79:00:00:01").unwrap(),
        )
        .unwrap(),
    );
    let (std_client, loop_client) = build_media_clients().unwrap();
    let downloader = Arc::new(ParallelMediaDownloader::new(std_client, loop_client));
    let muxer = Arc::new(FfmpegMuxer::from_path());
    let mgr = DownloadManager::new(portal, downloader, muxer.clone(), store.clone(), 2);

    let out_root = tmp.path().join("out");
    let req = sample_req(&out_root, pid, 1, 240);
    let target = build_episode_output_path(
        &out_root,
        &req.show_title,
        1,
        1,
        req.language.as_deref(),
        req.quality,
    );

    let mut rx = mgr.subscribe();
    let job = mgr.enqueue(req).await.unwrap();
    match wait_terminal(&mut rx, job.id).await {
        DownloadEvent::Completed {
            output_path,
            verified_existing,
            ..
        } => {
            assert_eq!(output_path, target);
            assert!(!verified_existing);
        }
        other => panic!("expected Completed, got {other:?}"),
    }

    assert!(target.exists());
    assert!(!partial_dir_for_target(&target).exists());
    let saved = store.get_job(job.id).await.unwrap().unwrap();
    assert_eq!(saved.status, DownloadStatus::Completed);
}

struct TestPortalResolver(Arc<dyn StalkerPortalPort>);

#[async_trait::async_trait]
impl PortalResolverPort for TestPortalResolver {
    async fn resolve_portal(
        &self,
        _provider_id: Uuid,
    ) -> Result<Arc<dyn StalkerPortalPort>, DomainError> {
        Ok(Arc::clone(&self.0))
    }
}

async fn insert_test_provider(store: &SqliteProviderStore, pid: Uuid) {
    let now = Timestamp::now();
    store
        .create_provider(&ProviderProfile {
            id: pid,
            name: format!("Test-{pid}"),
            portal_url: PortalUrl::parse("https://portal.example.test/server/load.php", false)
                .expect("url"),
            allow_insecure_http: false,
            secret_backend: SecretBackend::Memory,
            has_portal_auth: false,
            portal_username: None,
            default_language: None,
            default_quality: QualityHeight::new(1080).expect("height"),
            default_output_dir: None,
            max_connections: 4,
            max_concurrent_jobs: 2,
            chunk_size_mb: 4,
            device_profile: app_domain::device_profile::DeviceProfile::default(),
            identity_summary: app_domain::device_profile::DeviceIdentitySummary::default(),
            is_active: true,
            last_test_status: None,
            last_test_latency_ms: None,
            last_test_message: None,
            last_tested_at: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("insert provider");
}

fn ready_mock_muxer() -> Arc<MockMuxerPort> {
    let mut muxer = MockMuxerPort::new();
    muxer
        .expect_probe_binaries()
        .returning(|| FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("ffmpeg")),
            ffprobe_path: Some(PathBuf::from("ffprobe")),
        });
    muxer
        .expect_mux_with_subtitles()
        .returning(|_, _, _, mp4, _, _, _| {
            std::fs::write(mp4, b"mp4").expect("write");
            Ok(vec![])
        });
    muxer.expect_verify_output().returning(|_, _, _, _| {
        Ok(MediaInspection {
            video_height: 1080,
            has_audio: true,
            duration_secs: 1.0,
            subtitles: vec![],
        })
    });
    muxer
        .expect_atomic_publish_noclobber()
        .returning(|src, dst| {
            std::fs::create_dir_all(dst.parent().expect("parent")).expect("mkdir");
            std::fs::copy(src, dst).expect("copy");
            Ok(())
        });
    Arc::new(muxer)
}

#[tokio::test]
async fn cross_process_pause_and_resume_with_fresh_create_link() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("resume.db");
    let store = Arc::new(SqliteProviderStore::open(&db_path).unwrap());
    let pid = Uuid::new_v4();
    insert_test_provider(&store, pid).await;

    let req = sample_req(&tmp.path().join("out"), pid, 1, 1080);
    let target = build_episode_output_path(
        &req.output_root,
        &req.show_title,
        1,
        1,
        req.language.as_deref(),
        req.quality,
    );

    let mut portal1 = MockStalkerPortalPort::new();
    portal1
        .expect_create_link_with_subtitles()
        .times(1)
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/tok1.mp4").unwrap(),
                subtitles: vec![],
            })
        });
    let mgr1 = DownloadManager::new(
        Arc::new(portal1),
        Arc::new(CancelAwareDownloader),
        ready_mock_muxer(),
        store.clone(),
        1,
    );
    let mut rx1 = mgr1.subscribe();
    let job = mgr1.enqueue(req).await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    mgr1.pause(job.id).await.unwrap();
    assert!(matches!(
        wait_terminal(&mut rx1, job.id).await,
        DownloadEvent::Paused { .. }
    ));
    drop(mgr1);
    drop(store);

    // Simulate brand-new app process opening the same SQLite DB.
    let store2 = Arc::new(SqliteProviderStore::open(&db_path).unwrap());
    let mut portal2 = MockStalkerPortalPort::new();
    portal2
        .expect_create_link_with_subtitles()
        .times(1)
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/tok2.mp4").unwrap(),
                subtitles: vec![],
            })
        });
    let portal2: Arc<dyn StalkerPortalPort> = Arc::new(portal2);
    let mut dl2 = MockMediaDownloaderPort::new();
    dl2.expect_download_to_raw()
        .times(1)
        .returning(|url, raw, _, _, _, _, _| {
            assert_eq!(url.as_str(), "https://media.example.test/tok2.mp4");
            assert!(raw.exists(), "must reuse persisted partial dir");
            Ok(DownloadedMedia {
                raw_path: raw.to_path_buf(),
                expected_duration_secs: Some(1.0),
                bytes_written: 7,
                subtitle_tracks: Vec::new(),
                resolved_height: None,
            })
        });
    let mgr2 = DownloadManager::new(
        Arc::clone(&portal2),
        Arc::new(dl2),
        ready_mock_muxer(),
        store2.clone(),
        1,
    )
    .with_portal_resolver(Arc::new(TestPortalResolver(portal2)));

    let mut rx2 = mgr2.subscribe();
    mgr2.resume(job.id).await.unwrap();
    assert!(matches!(
        wait_terminal(&mut rx2, job.id).await,
        DownloadEvent::Completed { .. }
    ));
    assert!(target.exists());
    assert!(!partial_dir_for_target(&target).exists());
    assert_eq!(
        store2.get_job(job.id).await.unwrap().unwrap().status,
        DownloadStatus::Completed
    );
}

#[tokio::test]
async fn startup_crash_recovery_marks_stale_downloading_as_paused_and_resumes_cleanly() {
    let tmp = TempDir::new().unwrap();
    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    let pid = Uuid::new_v4();
    insert_test_provider(&store, pid).await;

    let req = sample_req(&tmp.path().join("out"), pid, 2, 1080);
    let target = build_episode_output_path(
        &req.output_root,
        &req.show_title,
        1,
        2,
        req.language.as_deref(),
        req.quality,
    );
    let now = Timestamp::now();
    let stale_id = Uuid::new_v4();
    store
        .insert_job(&app_domain::download::DownloadJobRecord {
            id: stale_id,
            provider_id: pid,
            vod_id: req.vod_id.clone(),
            title: req.show_title.clone(),
            season_number: req.season_number,
            episode_number: req.episode_number,
            language: req.language.clone(),
            quality: req.quality,
            container: app_domain::subtitle::OutputContainer::Mp4,
            output_path: target.clone(),
            duration_secs: None,
            status: DownloadStatus::Downloading,
            error_message: None,
            subtitle_summary: None,
            subtitle_warning: None,
            resume_spec: Some(app_domain::download::ResumeSpec {
                vod_id: req.vod_id.clone(),
                show_title: req.show_title.clone(),
                season_number: req.season_number,
                episode_number: req.episode_number,
                language: req.language.clone(),
                quality: req.quality,
                source_file: req.source_file.clone(),
                output_root: req.output_root.clone(),
                max_connections: 4,
                chunk_size_mb: 4,
                container: app_domain::subtitle::OutputContainer::Mp4,
                subtitle_policy: app_domain::subtitle::SubtitlePolicy::Off,
                subtitle_languages: vec![],
                imdb_id: None,
                tmdb_id: None,
                year: None,
            }),
            downloaded_bytes: 100,
            total_bytes: Some(500),
            resumable: true,
            part_dir_name: Some(".fedelm-part-demo".to_owned()),
            paused_at: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .unwrap();

    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/fresh.mp4").unwrap(),
                subtitles: vec![],
            })
        });
    let mut dl = MockMediaDownloaderPort::new();
    dl.expect_download_to_raw()
        .returning(|_, raw, _, _, _, _, _| {
            std::fs::create_dir_all(raw.parent().expect("parent")).expect("mkdir");
            std::fs::write(raw, b"ok").expect("write");
            Ok(DownloadedMedia {
                raw_path: raw.to_path_buf(),
                expected_duration_secs: Some(1.0),
                bytes_written: 2,
                subtitle_tracks: Vec::new(),
                resolved_height: None,
            })
        });
    let mgr = DownloadManager::new(
        Arc::new(portal),
        Arc::new(dl),
        ready_mock_muxer(),
        store.clone(),
        1,
    );
    assert_eq!(mgr.recover_interrupted_jobs().await.unwrap(), 1);
    assert_eq!(
        store.get_job(stale_id).await.unwrap().unwrap().status,
        DownloadStatus::Paused
    );

    let mut rx = mgr.subscribe();
    mgr.resume(stale_id).await.unwrap();
    assert!(matches!(
        wait_terminal(&mut rx, stale_id).await,
        DownloadEvent::Completed { .. }
    ));
}

#[tokio::test]
async fn cancel_with_discard_deletes_partial_directory() {
    let tmp = TempDir::new().unwrap();
    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    let pid = Uuid::new_v4();
    insert_test_provider(&store, pid).await;

    let req = sample_req(&tmp.path().join("out"), pid, 3, 1080);
    let target = build_episode_output_path(
        &req.output_root,
        &req.show_title,
        1,
        3,
        req.language.as_deref(),
        req.quality,
    );

    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/v.mp4").unwrap(),
                subtitles: vec![],
            })
        });
    let mgr = DownloadManager::new(
        Arc::new(portal),
        Arc::new(CancelAwareDownloader),
        ready_mock_muxer(),
        store.clone(),
        1,
    );
    let mut rx = mgr.subscribe();
    let job = mgr.enqueue(req).await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    mgr.cancel(job.id, true).await.unwrap();

    assert!(matches!(
        wait_terminal(&mut rx, job.id).await,
        DownloadEvent::Cancelled { .. }
    ));
    assert!(!partial_dir_for_target(&target).exists());
}

#[tokio::test]
async fn double_resume_guard_rejects_already_active_job() {
    let tmp = TempDir::new().unwrap();
    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    let pid = Uuid::new_v4();
    insert_test_provider(&store, pid).await;

    let req = sample_req(&tmp.path().join("out"), pid, 4, 1080);
    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/v.mp4").unwrap(),
                subtitles: vec![],
            })
        });
    let mgr = DownloadManager::new(
        Arc::new(portal),
        Arc::new(CancelAwareDownloader),
        ready_mock_muxer(),
        store,
        1,
    );
    let job = mgr.enqueue(req).await.unwrap();
    let err = mgr.resume(job.id).await.unwrap_err();
    assert!(matches!(err, DomainError::JobAlreadyActive(_)));
    let _ = mgr.cancel(job.id, true).await;
}

#[tokio::test]
async fn hls_provider_subtitle_tracks_pass_into_muxer_unless_policy_off() {
    let tmp = TempDir::new().unwrap();
    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    let pid = Uuid::new_v4();
    insert_test_provider(&store, pid).await;
    let mut req = sample_req(&tmp.path().join("out"), pid, 1, 1080);
    req.subtitle_policy = app_domain::subtitle::SubtitlePolicy::ProviderOnly;

    let sub_path = tmp.path().join("hls_0_eng.vtt");
    std::fs::write(&sub_path, "WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nHi\n").unwrap();
    let expected_sub = app_domain::subtitle::ExternalSubtitleInput {
        path: sub_path,
        language: app_domain::subtitle::SubtitleLanguage::parse("eng").unwrap(),
        title: "eng t1".to_owned(),
        format: app_domain::subtitle::NormalizedSubtitleFormat::WebVtt,
        offset_ms: 0,
    };

    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .times(1)
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/master.m3u8").unwrap(),
                subtitles: vec![],
            })
        });

    let mut dl = MockMediaDownloaderPort::new();
    let sub_clone = expected_sub.clone();
    dl.expect_download_to_raw()
        .times(1)
        .returning(move |_, raw, _, _, _, _, _| {
            std::fs::create_dir_all(raw.parent().unwrap()).unwrap();
            std::fs::write(raw, b"tsdata").unwrap();
            Ok(DownloadedMedia {
                raw_path: raw.to_path_buf(),
                expected_duration_secs: Some(1.0),
                bytes_written: 6,
                subtitle_tracks: vec![sub_clone.clone()],
                resolved_height: None,
            })
        });

    let mut muxer = MockMuxerPort::new();
    muxer
        .expect_probe_binaries()
        .returning(|| FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("/usr/bin/ffmpeg")),
            ffprobe_path: Some(PathBuf::from("/usr/bin/ffprobe")),
        });
    muxer
        .expect_mux_with_subtitles()
        .withf(|_, _, ext, _, _, _, _| ext.len() == 1 && ext[0].language.iso639_2() == "eng")
        .times(1)
        .returning(|_, _, _, out, _, _, _| {
            std::fs::create_dir_all(out.parent().unwrap()).unwrap();
            std::fs::write(out, b"mp4").unwrap();
            Ok(vec![])
        });
    muxer
        .expect_verify_output()
        .times(1)
        .returning(|_, _, _, _| {
            Ok(MediaInspection {
                video_height: 1080,
                has_audio: true,
                duration_secs: 1.0,
                subtitles: vec![],
            })
        });
    muxer
        .expect_atomic_publish_noclobber()
        .times(1)
        .returning(|src, dst| {
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::copy(src, dst).unwrap();
            Ok(())
        });

    let mgr = DownloadManager::new(Arc::new(portal), Arc::new(dl), Arc::new(muxer), store, 1);
    let mut rx = mgr.subscribe();
    let job = mgr.enqueue(req).await.unwrap();
    loop {
        match rx.recv().await.unwrap() {
            DownloadEvent::Completed { job_id, .. } if job_id == job.id => break,
            DownloadEvent::Failed { job_id, error } if job_id == job.id => {
                panic!("unexpected failure: {error}")
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn download_manager_verifies_against_resolved_hls_height_on_fallback() {
    let tmp = TempDir::new().unwrap();
    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    let pid = Uuid::new_v4();
    insert_test_provider(&store, pid).await;
    let req = sample_req(&tmp.path().join("out"), pid, 1, 1080);

    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .times(1)
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/master.m3u8").unwrap(),
                subtitles: vec![],
            })
        });

    let mut dl = MockMediaDownloaderPort::new();
    dl.expect_download_to_raw()
        .times(1)
        .returning(|_, raw, _, _, _, _, _| {
            std::fs::create_dir_all(raw.parent().unwrap()).unwrap();
            std::fs::write(raw, b"tsdata").unwrap();
            Ok(DownloadedMedia {
                raw_path: raw.to_path_buf(),
                expected_duration_secs: Some(1.0),
                bytes_written: 6,
                subtitle_tracks: vec![],
                resolved_height: Some(720),
            })
        });

    let mut muxer = MockMuxerPort::new();
    muxer
        .expect_probe_binaries()
        .returning(|| FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("/usr/bin/ffmpeg")),
            ffprobe_path: Some(PathBuf::from("/usr/bin/ffprobe")),
        });
    muxer
        .expect_mux_with_subtitles()
        .times(1)
        .returning(|_, _, _, out, _, _, _| {
            std::fs::create_dir_all(out.parent().unwrap()).unwrap();
            std::fs::write(out, b"mp4").unwrap();
            Ok(vec![])
        });
    muxer
        .expect_verify_output()
        .withf(|_, height, _, _| height.get() == 720)
        .times(1)
        .returning(|_, _, _, _| {
            Ok(MediaInspection {
                video_height: 720,
                has_audio: true,
                duration_secs: 1.0,
                subtitles: vec![],
            })
        });
    muxer
        .expect_atomic_publish_noclobber()
        .times(1)
        .returning(|src, dst| {
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::copy(src, dst).unwrap();
            Ok(())
        });

    let mgr = DownloadManager::new(Arc::new(portal), Arc::new(dl), Arc::new(muxer), store, 1);
    let mut rx = mgr.subscribe();
    let job = mgr.enqueue(req).await.unwrap();
    loop {
        match rx.recv().await.unwrap() {
            DownloadEvent::Completed { job_id, .. } if job_id == job.id => break,
            DownloadEvent::Failed { job_id, error } if job_id == job.id => {
                panic!("unexpected failure: {error}")
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn movie_download_passes_series_zero_to_create_link() {
    let tmp = TempDir::new().unwrap();
    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    let pid = Uuid::new_v4();
    insert_test_provider(&store, pid).await;
    let mut req = sample_req(&tmp.path().join("out"), pid, 1, 1080);
    req.season_number = None;
    req.episode_number = None;
    req.source_file.series_id = "0".to_owned();

    let seen_ep = Arc::new(std::sync::atomic::AtomicU32::new(u32::MAX));
    let seen_ep_cb = Arc::clone(&seen_ep);
    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .times(1)
        .returning(move |_, ep_num| {
            seen_ep_cb.store(ep_num, std::sync::atomic::Ordering::SeqCst);
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/movie.m3u8").unwrap(),
                subtitles: vec![],
            })
        });

    let mut dl = MockMediaDownloaderPort::new();
    dl.expect_download_to_raw()
        .times(1)
        .returning(|_, raw, _, _, _, _, _| {
            std::fs::create_dir_all(raw.parent().unwrap()).unwrap();
            std::fs::write(raw, b"tsdata").unwrap();
            Ok(DownloadedMedia {
                raw_path: raw.to_path_buf(),
                expected_duration_secs: Some(6000.0),
                bytes_written: 6,
                subtitle_tracks: vec![],
                resolved_height: Some(1080),
            })
        });

    let mut muxer = MockMuxerPort::new();
    muxer
        .expect_probe_binaries()
        .returning(|| FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("/usr/bin/ffmpeg")),
            ffprobe_path: Some(PathBuf::from("/usr/bin/ffprobe")),
        });
    muxer
        .expect_mux_with_subtitles()
        .times(1)
        .returning(|_, _, _, out, _, _, _| {
            std::fs::create_dir_all(out.parent().unwrap()).unwrap();
            std::fs::write(out, b"mp4").unwrap();
            Ok(vec![])
        });
    muxer
        .expect_verify_output()
        .times(1)
        .returning(|_, _, _, _| {
            Ok(MediaInspection {
                video_height: 1080,
                has_audio: true,
                duration_secs: 6000.0,
                subtitles: vec![],
            })
        });
    muxer
        .expect_atomic_publish_noclobber()
        .times(1)
        .returning(|src, dst| {
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::copy(src, dst).unwrap();
            Ok(())
        });

    let mgr = DownloadManager::new(Arc::new(portal), Arc::new(dl), Arc::new(muxer), store, 1);
    let mut rx = mgr.subscribe();
    let job = mgr.enqueue(req).await.unwrap();
    loop {
        match rx.recv().await.unwrap() {
            DownloadEvent::Completed { job_id, .. } if job_id == job.id => break,
            DownloadEvent::Failed { job_id, error } if job_id == job.id => {
                panic!("unexpected failure: {error}")
            }
            _ => {}
        }
    }
    assert_eq!(
        seen_ep.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "movie create_link must pass series=0 so Stalker portals do not return episode 1"
    );
}

struct FixedConcurrencyResolver {
    portal: Arc<dyn app_domain::ports::StalkerPortalPort>,
    max_jobs: usize,
}

#[async_trait::async_trait]
impl app_domain::ports::PortalResolverPort for FixedConcurrencyResolver {
    async fn resolve_portal(
        &self,
        _provider_id: Uuid,
    ) -> Result<Arc<dyn app_domain::ports::StalkerPortalPort>, DomainError> {
        Ok(Arc::clone(&self.portal))
    }

    async fn max_concurrent_jobs(&self, _provider_id: Uuid) -> Option<usize> {
        Some(self.max_jobs)
    }
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn provider_semaphore_serializes_when_max_concurrent_jobs_is_one() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let tmp = TempDir::new().unwrap();
    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    let pid = Uuid::new_v4();
    insert_test_provider(&store, pid).await;

    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .times(2)
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/ep.m3u8").unwrap(),
                subtitles: vec![],
            })
        });

    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let a_cb = Arc::clone(&active);
    let p_cb = Arc::clone(&peak);
    let mut dl = MockMediaDownloaderPort::new();
    dl.expect_download_to_raw()
        .times(2)
        .returning(move |_, raw, _, _, _, _, _| {
            let cur = a_cb.fetch_add(1, Ordering::SeqCst) + 1;
            p_cb.fetch_max(cur, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(80));
            a_cb.fetch_sub(1, Ordering::SeqCst);
            std::fs::create_dir_all(raw.parent().unwrap()).unwrap();
            std::fs::write(raw, b"tsdata").unwrap();
            Ok(DownloadedMedia {
                raw_path: raw.to_path_buf(),
                expected_duration_secs: Some(1.0),
                bytes_written: 6,
                subtitle_tracks: vec![],
                resolved_height: Some(1080),
            })
        });

    let mut muxer = MockMuxerPort::new();
    muxer
        .expect_probe_binaries()
        .returning(|| FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("/usr/bin/ffmpeg")),
            ffprobe_path: Some(PathBuf::from("/usr/bin/ffprobe")),
        });
    muxer
        .expect_mux_with_subtitles()
        .times(2)
        .returning(|_, _, _, out, _, _, _| {
            std::fs::create_dir_all(out.parent().unwrap()).unwrap();
            std::fs::write(out, b"mp4").unwrap();
            Ok(vec![])
        });
    muxer
        .expect_verify_output()
        .times(2)
        .returning(|_, _, _, _| {
            Ok(MediaInspection {
                video_height: 1080,
                has_audio: true,
                duration_secs: 1.0,
                subtitles: vec![],
            })
        });
    muxer
        .expect_atomic_publish_noclobber()
        .times(2)
        .returning(|src, dst| {
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::copy(src, dst).unwrap();
            Ok(())
        });

    let resolver: Arc<dyn app_domain::ports::PortalResolverPort> =
        Arc::new(FixedConcurrencyResolver {
            portal: Arc::new(portal),
            max_jobs: 1,
        });
    // Pass global=4 to prove the per-provider limit (1) takes precedence.
    let mgr = DownloadManager::new(
        Arc::new(MockStalkerPortalPort::new()),
        Arc::new(dl),
        Arc::new(muxer),
        store,
        4,
    )
    .with_portal_resolver(resolver);
    let mut rx = mgr.subscribe();
    let j1 = mgr
        .enqueue(sample_req(&tmp.path().join("out"), pid, 1, 1080))
        .await
        .unwrap();
    let j2 = mgr
        .enqueue(sample_req(&tmp.path().join("out"), pid, 2, 1080))
        .await
        .unwrap();
    let mut done = 0_usize;
    while done < 2 {
        match rx.recv().await.unwrap() {
            DownloadEvent::Completed { job_id, .. } if job_id == j1.id || job_id == j2.id => {
                done += 1;
            }
            DownloadEvent::Failed { error, .. } => panic!("unexpected failure: {error}"),
            _ => {}
        }
    }
    assert_eq!(peak.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn single_job_403_retries_with_fresh_create_link_and_succeeds() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let tmp = TempDir::new().unwrap();
    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    let pid = Uuid::new_v4();
    insert_test_provider(&store, pid).await;

    let link_calls = Arc::new(AtomicUsize::new(0));
    let lc = Arc::clone(&link_calls);
    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .times(2)
        .returning(move |_, _| {
            lc.fetch_add(1, Ordering::SeqCst);
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/ep.m3u8").unwrap(),
                subtitles: vec![],
            })
        });

    let dl_calls = Arc::new(AtomicUsize::new(0));
    let dc = Arc::clone(&dl_calls);
    let mut dl = MockMediaDownloaderPort::new();
    dl.expect_download_to_raw()
        .times(2)
        .returning(move |_, raw, _, _, _, _, _| {
            if dc.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(DomainError::Network("HTTP 403".to_owned()));
            }
            std::fs::create_dir_all(raw.parent().unwrap()).unwrap();
            std::fs::write(raw, b"tsdata").unwrap();
            Ok(DownloadedMedia {
                raw_path: raw.to_path_buf(),
                expected_duration_secs: Some(1.0),
                bytes_written: 6,
                subtitle_tracks: vec![],
                resolved_height: Some(1080),
            })
        });

    let mut muxer = MockMuxerPort::new();
    muxer
        .expect_probe_binaries()
        .returning(|| FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("/usr/bin/ffmpeg")),
            ffprobe_path: Some(PathBuf::from("/usr/bin/ffprobe")),
        });
    muxer
        .expect_mux_with_subtitles()
        .times(1)
        .returning(|_, _, _, out, _, _, _| {
            std::fs::create_dir_all(out.parent().unwrap()).unwrap();
            std::fs::write(out, b"mp4").unwrap();
            Ok(vec![])
        });
    muxer
        .expect_verify_output()
        .times(1)
        .returning(|_, _, _, _| {
            Ok(MediaInspection {
                video_height: 1080,
                has_audio: true,
                duration_secs: 1.0,
                subtitles: vec![],
            })
        });
    muxer
        .expect_atomic_publish_noclobber()
        .times(1)
        .returning(|src, dst| {
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::copy(src, dst).unwrap();
            Ok(())
        });

    let resolver: Arc<dyn app_domain::ports::PortalResolverPort> =
        Arc::new(FixedConcurrencyResolver {
            portal: Arc::new(portal),
            max_jobs: 1,
        });
    let mgr = DownloadManager::new(
        Arc::new(MockStalkerPortalPort::new()),
        Arc::new(dl),
        Arc::new(muxer),
        store,
        1,
    )
    .with_portal_resolver(resolver);
    let mut rx = mgr.subscribe();
    let job = mgr
        .enqueue(sample_req(&tmp.path().join("out"), pid, 1, 1080))
        .await
        .unwrap();
    loop {
        match rx.recv().await.unwrap() {
            DownloadEvent::Completed { job_id, .. } if job_id == job.id => break,
            DownloadEvent::Failed { job_id, error } if job_id == job.id => {
                panic!("expected single-job 403 retry to succeed, got: {error}")
            }
            _ => {}
        }
    }
    assert_eq!(link_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn multi_job_403_auto_steps_down_to_one_and_retries() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let tmp = TempDir::new().unwrap();
    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    let pid = Uuid::new_v4();
    insert_test_provider(&store, pid).await;

    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .times(2)
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/ep.m3u8").unwrap(),
                subtitles: vec![],
            })
        });

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_cb = Arc::clone(&calls);
    let mut dl = MockMediaDownloaderPort::new();
    dl.expect_download_to_raw()
        .times(2)
        .returning(move |_, raw, _, _, _, _, _| {
            if calls_cb.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(DomainError::Network("HTTP 403".to_owned()));
            }
            std::fs::create_dir_all(raw.parent().unwrap()).unwrap();
            std::fs::write(raw, b"tsdata").unwrap();
            Ok(DownloadedMedia {
                raw_path: raw.to_path_buf(),
                expected_duration_secs: Some(1.0),
                bytes_written: 6,
                subtitle_tracks: vec![],
                resolved_height: Some(1080),
            })
        });

    let mut muxer = MockMuxerPort::new();
    muxer
        .expect_probe_binaries()
        .returning(|| FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("/usr/bin/ffmpeg")),
            ffprobe_path: Some(PathBuf::from("/usr/bin/ffprobe")),
        });
    muxer
        .expect_mux_with_subtitles()
        .times(1)
        .returning(|_, _, _, out, _, _, _| {
            std::fs::create_dir_all(out.parent().unwrap()).unwrap();
            std::fs::write(out, b"mp4").unwrap();
            Ok(vec![])
        });
    muxer
        .expect_verify_output()
        .times(1)
        .returning(|_, _, _, _| {
            Ok(MediaInspection {
                video_height: 1080,
                has_audio: true,
                duration_secs: 1.0,
                subtitles: vec![],
            })
        });
    muxer
        .expect_atomic_publish_noclobber()
        .times(1)
        .returning(|src, dst| {
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::copy(src, dst).unwrap();
            Ok(())
        });

    let resolver: Arc<dyn app_domain::ports::PortalResolverPort> =
        Arc::new(FixedConcurrencyResolver {
            portal: Arc::new(portal),
            max_jobs: 2,
        });
    let mgr = DownloadManager::new(
        Arc::new(MockStalkerPortalPort::new()),
        Arc::new(dl),
        Arc::new(muxer),
        store,
        2,
    )
    .with_portal_resolver(resolver);
    let mut rx = mgr.subscribe();
    let job = mgr
        .enqueue(sample_req(&tmp.path().join("out"), pid, 1, 1080))
        .await
        .unwrap();
    loop {
        match rx.recv().await.unwrap() {
            DownloadEvent::Completed { job_id, .. } if job_id == job.id => break,
            DownloadEvent::Failed { job_id, error } if job_id == job.id => {
                panic!("expected auto step-down retry to succeed, got: {error}")
            }
            _ => {}
        }
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[allow(clippy::too_many_lines)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn download_permit_released_before_post_process_allows_next_download() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let tmp = TempDir::new().unwrap();
    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    let pid = Uuid::new_v4();
    insert_test_provider(&store, pid).await;

    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_create_link_with_subtitles()
        .times(2)
        .returning(|_, _| {
            Ok(app_domain::subtitle::ResolvedMediaLink {
                url: MediaUrl::parse("https://media.example.test/ep.m3u8").unwrap(),
                subtitles: vec![],
            })
        });

    let job2_started_dl = Arc::new(AtomicBool::new(false));
    let j2_flag_dl = Arc::clone(&job2_started_dl);
    let dl_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let dc = Arc::clone(&dl_count);
    let mut dl = MockMediaDownloaderPort::new();
    dl.expect_download_to_raw()
        .times(2)
        .returning(move |_, raw, _, _, _, _, _| {
            if dc.fetch_add(1, Ordering::SeqCst) == 1 {
                j2_flag_dl.store(true, Ordering::SeqCst);
            }
            std::fs::create_dir_all(raw.parent().unwrap()).unwrap();
            std::fs::write(raw, b"tsdata").unwrap();
            Ok(DownloadedMedia {
                raw_path: raw.to_path_buf(),
                expected_duration_secs: Some(1.0),
                bytes_written: 6,
                subtitle_tracks: vec![],
                resolved_height: Some(1080),
            })
        });

    let j2_flag_mux = Arc::clone(&job2_started_dl);
    let mux_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mc = Arc::clone(&mux_count);
    let mut muxer = MockMuxerPort::new();
    muxer
        .expect_probe_binaries()
        .returning(|| FfmpegCapabilities {
            ffmpeg_path: Some(PathBuf::from("/usr/bin/ffmpeg")),
            ffprobe_path: Some(PathBuf::from("/usr/bin/ffprobe")),
        });
    muxer
        .expect_mux_with_subtitles()
        .times(2)
        .returning(move |_, _, _, out, _, _, _| {
            if mc.fetch_add(1, Ordering::SeqCst) == 0 {
                // First job waits up to 2s for job 2 to start downloading concurrently.
                for _ in 0..40 {
                    if j2_flag_mux.load(Ordering::SeqCst) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                assert!(
                    j2_flag_mux.load(Ordering::SeqCst),
                    "job 2 must start downloading while job 1 is in local muxing"
                );
            }
            std::fs::create_dir_all(out.parent().unwrap()).unwrap();
            std::fs::write(out, b"mp4").unwrap();
            Ok(vec![])
        });
    muxer
        .expect_verify_output()
        .times(2)
        .returning(|_, _, _, _| {
            Ok(MediaInspection {
                video_height: 1080,
                has_audio: true,
                duration_secs: 1.0,
                subtitles: vec![],
            })
        });
    muxer
        .expect_atomic_publish_noclobber()
        .times(2)
        .returning(|src, dst| {
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::copy(src, dst).unwrap();
            Ok(())
        });

    let resolver: Arc<dyn app_domain::ports::PortalResolverPort> =
        Arc::new(FixedConcurrencyResolver {
            portal: Arc::new(portal),
            max_jobs: 1,
        });
    let mgr = DownloadManager::new(
        Arc::new(MockStalkerPortalPort::new()),
        Arc::new(dl),
        Arc::new(muxer),
        store,
        1,
    )
    .with_portal_resolver(resolver);
    let mut rx = mgr.subscribe();
    let j1 = mgr
        .enqueue(sample_req(&tmp.path().join("out"), pid, 1, 1080))
        .await
        .unwrap();
    let j2 = mgr
        .enqueue(sample_req(&tmp.path().join("out"), pid, 2, 1080))
        .await
        .unwrap();
    let mut done = 0_usize;
    tokio::time::timeout(Duration::from_secs(10), async {
        while done < 2 {
            match rx.recv().await.unwrap() {
                DownloadEvent::Completed { job_id, .. } if job_id == j1.id || job_id == j2.id => {
                    done += 1;
                }
                DownloadEvent::Failed { error, .. } => panic!("unexpected failure: {error}"),
                _ => {}
            }
        }
    })
    .await
    .expect("timed out waiting for pipelined jobs to complete");
}

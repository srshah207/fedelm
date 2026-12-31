//! WHAT: TDD unit and real E2E tests for `SubtitleService` and subtitle-enabled `DownloadManager`.
//! WHY:  Guarantees fallback skip, non-fatal quota warnings, 24h cache, and safe atomic swap.
//! FLOW: Mock/real adapters -> `SubtitleService` & `DownloadManager` -> `ffprobe` verification.

use std::process::Command;
use std::sync::Arc;

use app_core::download_manager::DownloadManager;
use app_core::subtitle_service::{
    SubtitleService, SubtitleVideoMeta, INTEGRATION_OPENSUBTITLES, SECRET_API_KEY,
};
use app_domain::device_profile::{DeviceIdentitySummary, DeviceProfile};
use app_domain::download::{DownloadEvent, DownloadRequest};
use app_domain::error::DomainError;
use app_domain::ports::{
    MockSettingsStorePort, MockSubtitleFetcherPort, MockSubtitleProviderPort, MuxerPort,
    ProviderStorePort, SecretStorePort, SettingsStorePort,
};
use app_domain::provider::{ProviderProfile, SecretBackend};
use app_domain::subtitle::{
    DownloadedSubtitle, OutputContainer, StreamSubtitleInfo, SubtitleCandidate, SubtitleLanguage,
    SubtitlePolicy, SubtitleSettings, SubtitleSource,
};
use app_domain::value_objects::{MacAddress, PortalUrl, QualityHeight};
use app_domain::vod::MediaFile;
use app_infra::ffmpeg_muxer::FfmpegMuxer;
use app_infra::media_downloader::{build_media_clients, ParallelMediaDownloader};
use app_infra::opensubtitles_http::{HttpSubtitleFetcher, OpenSubtitlesHttpAdapter};
use app_infra::secret_store::MemorySecretStore;
use app_infra::sqlite_store::SqliteProviderStore;
use app_infra::stalker_http::StalkerHttpAdapter;
use jiff::Timestamp;
use secrecy::SecretString;
use serde_json::json;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn meta_movie(title: &str) -> SubtitleVideoMeta {
    SubtitleVideoMeta {
        title: title.to_owned(),
        year: Some(2024),
        is_episode: false,
        season_number: None,
        episode_number: None,
        imdb_id: Some("1234567".to_owned()),
        tmdb_id: None,
    }
}

#[tokio::test]
async fn fallback_policy_skips_opensubtitles_when_provider_covers_preferred_lang() {
    let tmp = TempDir::new().unwrap();
    let raw = tmp.path().join("raw.part");
    std::fs::write(&raw, b"short").unwrap();

    let mut provider = MockSubtitleProviderPort::new();
    provider.expect_search().times(0);
    provider.expect_download_subtitle().times(0);

    let mut settings_store = MockSettingsStorePort::new();
    settings_store
        .expect_load_subtitle_settings()
        .returning(|| {
            Ok(SubtitleSettings {
                opensubtitles_enabled: true,
                opensubtitles_has_api_key: true,
                ..SubtitleSettings::default()
            })
        });

    let secrets = Arc::new(MemorySecretStore::new());
    secrets
        .set_integration_secret(
            INTEGRATION_OPENSUBTITLES,
            SECRET_API_KEY,
            &SecretString::from("test-api-key-placeholder".to_owned()),
        )
        .await
        .unwrap();

    let svc = SubtitleService::new(
        Arc::new(provider),
        Arc::new(settings_store),
        secrets,
        Arc::new(MockSubtitleFetcherPort::new()),
    );
    let embedded = vec![StreamSubtitleInfo {
        stream_index: 2,
        codec_name: "subrip".to_owned(),
        language: Some("eng".to_owned()),
        title: Some("Provider Eng".to_owned()),
        is_bitmap: false,
    }];
    let (subs, warnings) = svc
        .resolve_subtitles_for_video(
            &raw,
            tmp.path(),
            SubtitlePolicy::FallbackToOpenSubtitles,
            &[SubtitleLanguage::parse("eng").unwrap()],
            &meta_movie("Covered"),
            &embedded,
            &[],
            0,
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(subs, vec![]);
    assert_eq!(warnings, Vec::<String>::new());
}

#[tokio::test]
async fn opensubtitles_quota_error_still_completes_video_with_warning() {
    let tmp = TempDir::new().unwrap();
    let raw = tmp.path().join("raw.part");
    std::fs::write(&raw, b"short").unwrap();

    let mut provider = MockSubtitleProviderPort::new();
    provider.expect_search().times(1).returning(|_, _, _, _| {
        Ok(vec![SubtitleCandidate {
            file_id: 77,
            language: SubtitleLanguage::parse("eng").unwrap(),
            release: "Demo.1080p".to_owned(),
            source: SubtitleSource::OpenSubtitles,
            moviehash_match: false,
            season_number: None,
            episode_number: None,
            from_trusted: true,
            machine_translated: false,
            ai_translated: false,
            hearing_impaired: false,
            ratings: 9.0,
            download_count: 500,
        }])
    });
    provider
        .expect_download_subtitle()
        .times(1)
        .returning(|_, _, _, _| {
            Err(DomainError::SubtitleProvider(
                "OpenSubtitles daily download quota reached (HTTP 406)".to_owned(),
            ))
        });

    let mut settings_store = MockSettingsStorePort::new();
    settings_store
        .expect_load_subtitle_settings()
        .returning(|| {
            Ok(SubtitleSettings {
                opensubtitles_enabled: true,
                opensubtitles_has_api_key: true,
                ..SubtitleSettings::default()
            })
        });
    settings_store
        .expect_get_cached_subtitles()
        .returning(|_, _| Ok(None));
    settings_store
        .expect_put_cached_subtitles()
        .returning(|_, _, _, _| Ok(()));

    let secrets = Arc::new(MemorySecretStore::new());
    secrets
        .set_integration_secret(
            INTEGRATION_OPENSUBTITLES,
            SECRET_API_KEY,
            &SecretString::from("test-api-key-placeholder".to_owned()),
        )
        .await
        .unwrap();

    let svc = SubtitleService::new(
        Arc::new(provider),
        Arc::new(settings_store),
        secrets,
        Arc::new(MockSubtitleFetcherPort::new()),
    );
    let (subs, warnings) = svc
        .resolve_subtitles_for_video(
            &raw,
            tmp.path(),
            SubtitlePolicy::FallbackToOpenSubtitles,
            &[SubtitleLanguage::parse("eng").unwrap()],
            &meta_movie("Quota Film"),
            &[],
            &[],
            0,
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(subs, vec![]);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("406") || warnings[0].to_lowercase().contains("quota"));
}

fn generate_ts_file(dir: &TempDir, name: &str) -> std::path::PathBuf {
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
            "sine=frequency=440:duration=1",
            "-c:v",
            "mpeg2video",
            "-c:a",
            "mp2",
            "-f",
            "mpegts",
        ])
        .arg(&out)
        .status()
        .expect("ffmpeg available");
    assert!(status.success());
    out
}

async fn mount_opensubtitles_mock(os_api: &MockServer, cdn: &MockServer) {
    let srt = "1\n00:00:00,100 --> 00:00:00,900\nEmbedded subtitle works\n";
    Mock::given(method("GET"))
        .and(path("/api/v1/subtitles"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{
                "attributes": {
                    "language": "en",
                    "release": "SubDemo.240p",
                    "moviehash_match": false,
                    "from_trusted": true,
                    "machine_translated": false,
                    "ai_translated": false,
                    "hearing_impaired": false,
                    "ratings": 9.0,
                    "download_count": 300,
                    "files": [{ "file_id": 501, "file_name": "subdemo.srt" }]
                }
            }]
        })))
        .mount(os_api)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v1/download"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "link": format!("{}/subdemo.srt", cdn.uri()),
            "file_name": "subdemo.srt",
            "remaining": 19,
            "reset_time": "2026-12-30T00:00:00Z"
        })))
        .mount(os_api)
        .await;
    Mock::given(method("GET"))
        .and(path("/subdemo.srt"))
        .respond_with(ResponseTemplate::new(200).set_body_string(srt))
        .mount(cdn)
        .await;
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn end_to_end_wiremock_download_embeds_verified_mov_text_and_attach_swaps_safely() {
    let tmp = TempDir::new().unwrap();
    let ts_path = generate_ts_file(&tmp, "s0.ts");
    let ts_bytes = std::fs::read(&ts_path).unwrap();

    let portal_srv = MockServer::start().await;
    let os_srv = MockServer::start().await;
    let cdn_srv = MockServer::start().await;
    mount_opensubtitles_mock(&os_srv, &cdn_srv).await;

    Mock::given(query_param("action", "create_link"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": { "cmd": format!("ffmpeg {}/video.ts", portal_srv.uri()) }
        })))
        .mount(&portal_srv)
        .await;
    Mock::given(path("/video.ts"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(ts_bytes))
        .mount(&portal_srv)
        .await;

    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    let secrets = Arc::new(MemorySecretStore::new());
    let pid = Uuid::new_v4();
    let now = Timestamp::now();
    let portal_url =
        PortalUrl::parse(&format!("{}/server/load.php", portal_srv.uri()), true).unwrap();
    store
        .create_provider(&ProviderProfile {
            id: pid,
            name: "Sub E2E".to_owned(),
            portal_url: portal_url.clone(),
            allow_insecure_http: true,
            secret_backend: SecretBackend::Memory,
            has_portal_auth: false,
            portal_username: None,
            default_language: None,
            default_quality: QualityHeight::new(240).unwrap(),
            default_output_dir: None,
            max_connections: 2,
            max_concurrent_jobs: 1,
            chunk_size_mb: 4,
            device_profile: DeviceProfile::default(),
            identity_summary: DeviceIdentitySummary::default(),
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
    store
        .save_subtitle_settings(&SubtitleSettings {
            opensubtitles_enabled: true,
            opensubtitles_has_api_key: true,
            ..SubtitleSettings::default()
        })
        .await
        .unwrap();
    secrets
        .set_integration_secret(
            INTEGRATION_OPENSUBTITLES,
            SECRET_API_KEY,
            &SecretString::from("test-api-key-placeholder".to_owned()),
        )
        .await
        .unwrap();

    let os_adapter = Arc::new(
        OpenSubtitlesHttpAdapter::with_base_url_for_test(&format!("{}/api/v1", os_srv.uri()))
            .unwrap(),
    );
    let sub_svc = Arc::new(SubtitleService::new(
        os_adapter,
        store.clone(),
        secrets,
        Arc::new(HttpSubtitleFetcher::new().unwrap()),
    ));
    let portal = Arc::new(
        StalkerHttpAdapter::new(portal_url, MacAddress::parse("00:1A:79:00:00:01").unwrap())
            .unwrap(),
    );
    let (std_c, loop_c) = build_media_clients().unwrap();
    let muxer = Arc::new(FfmpegMuxer::from_path());
    let mgr = DownloadManager::new(
        portal,
        Arc::new(ParallelMediaDownloader::new(std_c, loop_c)),
        muxer.clone(),
        store.clone(),
        1,
    )
    .with_subtitle_service(sub_svc);

    let out_root = tmp.path().join("out");
    let mut rx = mgr.subscribe();
    let job = mgr
        .enqueue(DownloadRequest {
            provider_id: pid,
            vod_id: "v1".to_owned(),
            show_title: "Sub Demo".to_owned(),
            season_number: None,
            episode_number: None,
            language: None,
            quality: QualityHeight::new(240).unwrap(),
            source_file: MediaFile {
                id: "f1".to_owned(),
                video_id: "v1".to_owned(),
                series_id: "0".to_owned(),
                name: "240p".to_owned(),
                cmd: "cmd_1".to_owned(),
                protocol: "http".to_owned(),
                quality: Some(QualityHeight::new(240).unwrap()),
            },
            output_root: out_root.clone(),
            max_connections: Some(2),
            chunk_size_mb: Some(4),
            container: OutputContainer::Mp4,
            subtitle_policy: SubtitlePolicy::FallbackToOpenSubtitles,
            subtitle_languages: vec![SubtitleLanguage::parse("eng").unwrap()],
            imdb_id: Some("1234567".to_owned()),
            tmdb_id: None,
            year: Some(2024),
        })
        .await
        .unwrap();

    let final_path = loop {
        match rx.recv().await.unwrap() {
            DownloadEvent::Completed {
                job_id,
                output_path,
                ..
            } if job_id == job.id => break output_path,
            DownloadEvent::Failed { job_id, error } if job_id == job.id => {
                panic!("download failed: {error}")
            }
            _ => {}
        }
    };

    let info = muxer
        .verify_output(
            &final_path,
            QualityHeight::new(240).unwrap(),
            Some(1.0),
            OutputContainer::Mp4,
        )
        .await
        .unwrap();
    assert_eq!(info.subtitles.len(), 1);
    assert_eq!(info.subtitles[0].codec_name, "mov_text");
    assert_eq!(info.subtitles[0].language.as_deref(), Some("eng"));

    // Post-hoc safe swap on a fresh subtitle-free MP4.
    let plain_mp4 = tmp.path().join("plain.mp4");
    muxer
        .remux_to_mp4(&ts_path, &plain_mp4, CancellationToken::new())
        .await
        .unwrap();
    let (swapped_info, _) = mgr
        .attach_subtitles_to_existing(
            &plain_mp4,
            meta_movie("Sub Demo"),
            vec![SubtitleLanguage::parse("eng").unwrap()],
            0,
            Some(OutputContainer::Mp4),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(swapped_info.subtitles.len(), 1);
    assert_eq!(swapped_info.subtitles[0].codec_name, "mov_text");

    // Ensure no leftover .bak file exists next to swapped target.
    let leftovers: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains(".fedelm-"))
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
}

#[tokio::test]
async fn subtitle_service_uses_downloaded_mock_bytes_and_caches_search() {
    let tmp = TempDir::new().unwrap();
    let raw = tmp.path().join("raw.part");
    std::fs::write(&raw, b"short").unwrap();
    let mut provider = MockSubtitleProviderPort::new();
    provider.expect_search().times(1).returning(|_, _, _, _| {
        Ok(vec![SubtitleCandidate {
            file_id: 9,
            language: SubtitleLanguage::parse("eng").unwrap(),
            release: "R".to_owned(),
            source: SubtitleSource::OpenSubtitles,
            moviehash_match: false,
            season_number: None,
            episode_number: None,
            from_trusted: true,
            machine_translated: false,
            ai_translated: false,
            hearing_impaired: false,
            ratings: 5.0,
            download_count: 1,
        }])
    });
    provider
        .expect_download_subtitle()
        .times(2)
        .returning(|_, _, _, _| {
            Ok(DownloadedSubtitle {
                bytes: b"1\n00:00:00,000 --> 00:00:01,000\nHi\n".to_vec(),
                file_name: Some("r.srt".to_owned()),
                remaining_quota: Some(15),
                reset_at: None,
            })
        });
    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    store
        .save_subtitle_settings(&SubtitleSettings {
            opensubtitles_enabled: true,
            opensubtitles_has_api_key: true,
            ..SubtitleSettings::default()
        })
        .await
        .unwrap();
    let secrets = Arc::new(MemorySecretStore::new());
    secrets
        .set_integration_secret(
            INTEGRATION_OPENSUBTITLES,
            SECRET_API_KEY,
            &SecretString::from("test-api-key-placeholder".to_owned()),
        )
        .await
        .unwrap();
    let svc = SubtitleService::new(
        Arc::new(provider),
        store.clone(),
        secrets,
        Arc::new(MockSubtitleFetcherPort::new()),
    );
    let langs = [SubtitleLanguage::parse("eng").unwrap()];
    for _ in 0..2 {
        let (subs, warns) = svc
            .resolve_subtitles_for_video(
                &raw,
                tmp.path(),
                SubtitlePolicy::FallbackToOpenSubtitles,
                &langs,
                &meta_movie("Cached Movie"),
                &[],
                &[],
                0,
                &CancellationToken::new(),
            )
            .await;
        assert_eq!(subs.len(), 1);
        assert_eq!(warns, Vec::<String>::new());
    }
    assert_eq!(
        store
            .load_subtitle_settings()
            .await
            .unwrap()
            .opensubtitles_remaining_quota,
        Some(15)
    );
}

#[tokio::test]
async fn resolve_subtitles_with_covered_langs_skips_opensubtitles_in_fallback_mode() {
    let tmp = TempDir::new().unwrap();
    let mut provider = MockSubtitleProviderPort::new();
    provider.expect_search().times(0);
    let store = Arc::new(SqliteProviderStore::open_in_memory().unwrap());
    store
        .save_subtitle_settings(&SubtitleSettings {
            opensubtitles_enabled: true,
            opensubtitles_has_api_key: true,
            ..SubtitleSettings::default()
        })
        .await
        .unwrap();
    let secrets = Arc::new(MemorySecretStore::new());
    secrets
        .set_integration_secret(
            INTEGRATION_OPENSUBTITLES,
            SECRET_API_KEY,
            &SecretString::from("test-api-key-placeholder".to_owned()),
        )
        .await
        .unwrap();
    let svc = SubtitleService::new(
        Arc::new(provider),
        store,
        secrets,
        Arc::new(MockSubtitleFetcherPort::new()),
    );
    let langs = [SubtitleLanguage::parse("eng").unwrap()];
    let (subs, warns) = svc
        .resolve_subtitles_with_covered_langs(
            std::path::Path::new(""),
            tmp.path(),
            SubtitlePolicy::FallbackToOpenSubtitles,
            &langs,
            &meta_movie("Live HLS Show"),
            &[],
            &[],
            &["eng".to_owned()],
            0,
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(subs, Vec::new());
    assert_eq!(warns, Vec::<String>::new());
}

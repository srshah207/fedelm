//! WHAT: Integration tests for SQLite reversible `up`/`down` migrations, CRUD, and history.
//! WHY:  Verifies `rusqlite_migration` integrity, `V2<->V1<->V0` rollback safety, and ISP port.
//! FLOW: In-memory SQLite -> Migrate do/undo & CRUD -> Schema & relational assertions.

use std::path::PathBuf;

use app_domain::device_profile::{DeviceIdentitySummary, DeviceProfile};
use app_domain::download::{DownloadJobRecord, DownloadStatus, ResumeSpec};
use app_domain::error::DomainError;
use app_domain::ports::{
    DownloadHistoryStorePort, ProviderPatch, ProviderStorePort, SettingsStorePort,
};
use app_domain::provider::{ProviderProfile, SecretBackend, TestStatus};
use app_domain::subtitle::{OutputContainer, SubtitleLanguage, SubtitlePolicy, SubtitleSettings};
use app_domain::value_objects::{PortalUrl, QualityHeight};
use app_domain::vod::MediaFile;
use app_infra::sqlite_store::SqliteProviderStore;
use jiff::Timestamp;
use rusqlite::Connection;
use uuid::Uuid;

fn sample_provider(name: &str, is_active: bool) -> ProviderProfile {
    let now = Timestamp::now();
    ProviderProfile {
        id: Uuid::new_v4(),
        name: name.to_owned(),
        portal_url: PortalUrl::parse("https://portal.example.test/server/load.php", false)
            .expect("valid test portal URL"),
        allow_insecure_http: false,
        secret_backend: SecretBackend::Memory,
        has_portal_auth: false,
        portal_username: None,
        default_language: Some("English".to_owned()),
        default_quality: QualityHeight::new(1080).expect("valid quality"),
        default_output_dir: None,
        max_connections: 8,
        max_concurrent_jobs: 2,
        chunk_size_mb: 4,
        device_profile: DeviceProfile::default(),
        identity_summary: DeviceIdentitySummary::default(),
        is_active,
        last_test_status: None,
        last_test_latency_ms: None,
        last_test_message: None,
        last_tested_at: None,
        created_at: now,
        updated_at: now,
    }
}

fn sample_job(
    provider_id: Uuid,
    title: &str,
    status: DownloadStatus,
    ts: Timestamp,
) -> DownloadJobRecord {
    DownloadJobRecord {
        id: Uuid::new_v4(),
        provider_id,
        vod_id: "42".to_owned(),
        title: title.to_owned(),
        season_number: Some(1),
        episode_number: Some(2),
        language: Some("Hindi".to_owned()),
        quality: QualityHeight::new(1080).expect("valid quality"),
        container: OutputContainer::Mp4,
        output_path: PathBuf::from(format!("{title}.mp4")),
        duration_secs: Some(1800.0),
        status,
        error_message: None,
        subtitle_summary: None,
        subtitle_warning: None,
        resume_spec: Some(ResumeSpec {
            vod_id: "42".to_owned(),
            show_title: title.to_owned(),
            season_number: Some(1),
            episode_number: Some(2),
            language: Some("Hindi".to_owned()),
            quality: QualityHeight::new(1080).expect("valid quality"),
            source_file: MediaFile {
                id: "f1".to_owned(),
                video_id: "42".to_owned(),
                series_id: "e2".to_owned(),
                name: "1080p".to_owned(),
                cmd: "ffmpeg /media/ep2".to_owned(),
                protocol: "hls".to_owned(),
                quality: Some(QualityHeight::new(1080).expect("valid quality")),
            },
            output_root: PathBuf::from("D:/Downloads"),
            max_connections: 8,
            chunk_size_mb: 4,
            container: OutputContainer::Mp4,
            subtitle_policy: SubtitlePolicy::FallbackToOpenSubtitles,
            subtitle_languages: vec![],
            imdb_id: None,
            tmdb_id: None,
            year: None,
        }),
        downloaded_bytes: 0,
        total_bytes: None,
        resumable: true,
        part_dir_name: Some(".fedelm-part-abc123def456".to_owned()),
        paused_at: None,
        created_at: ts,
        updated_at: ts,
    }
}

#[test]
fn migrations_validate() {
    SqliteProviderStore::migrations().validate().unwrap();
}

#[allow(clippy::too_many_lines)]
#[test]
fn migrations_do_undo_roundtrip_v5_to_v0_and_back() {
    let migrations = SqliteProviderStore::migrations();
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();

    // Up to latest (V6)
    migrations.to_latest(&mut conn).unwrap();
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 6);

    let now = Timestamp::now().to_string();
    conn.execute(
        "INSERT INTO providers (id, name, portal_url, created_at, updated_at, max_connections, max_concurrent_jobs, chunk_size_mb, device_preset, stb_type, has_serial_number) \
         VALUES (?1, 'Undo Test', 'https://portal.example.test/server/load.php', ?2, ?2, 12, 3, 8, 'mag254', 'MAG254', 1)",
        [Uuid::new_v4().to_string(), now.clone()],
    )
    .unwrap();
    // Legacy untouched row (8, 2) must migrate to safe defaults (4, 1) when stepping V5 -> V6.
    let legacy_id = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO providers (id, name, portal_url, created_at, updated_at, max_connections, max_concurrent_jobs, chunk_size_mb, device_preset, stb_type, has_serial_number) \
         VALUES (?1, 'Legacy Default', 'https://legacy.example.test/server/load.php', ?2, ?2, 8, 2, 4, 'mag250', 'MAG250', 0)",
        [legacy_id.clone(), now],
    )
    .unwrap();
    migrations.to_version(&mut conn, 5).unwrap();
    migrations.to_latest(&mut conn).unwrap();
    let (legacy_conns, legacy_jobs): (i64, i64) = conn
        .query_row(
            "SELECT max_connections, max_concurrent_jobs FROM providers WHERE id = ?1",
            [legacy_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((legacy_conns, legacy_jobs), (4, 1));
    let (custom_conns, custom_jobs): (i64, i64) = conn
        .query_row(
            "SELECT max_connections, max_concurrent_jobs FROM providers WHERE name = 'Undo Test'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((custom_conns, custom_jobs), (12, 3));

    // Down to V4 (undo V5): drops app_settings, subtitle_cache, and 3 download_history cols.
    migrations.to_version(&mut conn, 4).unwrap();
    assert_eq!(
        conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        4
    );
    let has_settings_tbl: i64 = conn
        .query_row(
            "SELECT COUNT(1) FROM sqlite_master WHERE type='table' AND name='app_settings'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(has_settings_tbl, 0);

    // Down to V3 (undo V4): drops V4 download_history columns while keeping V3 providers.
    migrations.to_version(&mut conn, 3).unwrap();
    assert_eq!(
        conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
    let cols_dl_v3: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(download_history)").unwrap();
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        rows
    };
    assert!(!cols_dl_v3.contains(&"resume_spec_json".to_owned()));
    assert!(!cols_dl_v3.contains(&"paused_at".to_owned()));

    // Down to V2 (undo V3): drops V3 columns while preserving V2 row.
    migrations.to_version(&mut conn, 2).unwrap();
    let v2: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v2, 2);
    let cols_v2: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(providers)").unwrap();
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        rows
    };
    assert!(!cols_v2.contains(&"device_preset".to_owned()));
    assert!(!cols_v2.contains(&"has_serial_number".to_owned()));
    assert!(cols_v2.contains(&"max_connections".to_owned()));

    // Down to V1 (undo V2): drops V2 columns while preserving V1 data.
    migrations.to_version(&mut conn, 1).unwrap();
    let v1: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v1, 1);
    let kept: i64 = conn
        .query_row("SELECT COUNT(1) FROM providers", [], |r| r.get(0))
        .unwrap();
    assert_eq!(kept, 2);

    // Down to V0 (undo V1): removes all schema tables cleanly.
    migrations.to_version(&mut conn, 0).unwrap();
    let v0: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v0, 0);

    // Re-apply latest (V1..V6): schema cleanly rebuilt.
    migrations.to_latest(&mut conn).unwrap();
    let reapplied: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(reapplied, 6);

    // Verify upgrading an existing V2 row populates V3 defaults smoothly.
    migrations.to_version(&mut conn, 2).unwrap();
    let legacy_ts = Timestamp::now().to_string();
    let legacy_id = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO providers (id, name, portal_url, created_at, updated_at) \
         VALUES (?1, 'Legacy V2', 'https://portal.example.test/server/load.php', ?2, ?2)",
        [legacy_id.clone(), legacy_ts],
    )
    .unwrap();
    migrations.to_latest(&mut conn).unwrap();
    let (preset, hd, has_sn): (String, i64, i64) = conn
        .query_row(
            "SELECT device_preset, hd, has_serial_number FROM providers WHERE id = ?1",
            [legacy_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(preset, "mag250");
    assert_eq!(hd, 1);
    assert_eq!(has_sn, 0);
}

#[tokio::test]
async fn settings_store_roundtrips_subtitle_settings_and_cache_expiry() {
    let store = SqliteProviderStore::open_in_memory().unwrap();
    let defaults = store.load_subtitle_settings().await.unwrap();
    assert_eq!(defaults.default_container, OutputContainer::Mp4);

    let custom = SubtitleSettings {
        default_container: OutputContainer::Mkv,
        policy: SubtitlePolicy::ProviderAndOpenSubtitles,
        preferred_languages: vec![
            SubtitleLanguage::parse("eng").unwrap(),
            SubtitleLanguage::parse("hin").unwrap(),
        ],
        opensubtitles_enabled: true,
        opensubtitles_username: Some("demo".to_owned()),
        opensubtitles_has_api_key: true,
        opensubtitles_remaining_quota: Some(18),
        ..SubtitleSettings::default()
    };
    store.save_subtitle_settings(&custom).await.unwrap();
    let loaded = store.load_subtitle_settings().await.unwrap();
    assert_eq!(loaded, custom);

    let now: Timestamp = "2026-12-29T10:00:00Z".parse().unwrap();
    let expires: Timestamp = "2026-12-30T10:00:00Z".parse().unwrap();
    let after: Timestamp = "2026-12-30T12:00:00Z".parse().unwrap();
    store
        .put_cached_subtitles("hash:abc", r#"[{"file_id":1}]"#, now, expires)
        .await
        .unwrap();
    assert_eq!(
        store.get_cached_subtitles("hash:abc", now).await.unwrap(),
        Some(r#"[{"file_id":1}]"#.to_owned())
    );
    assert_eq!(
        store.get_cached_subtitles("hash:abc", after).await.unwrap(),
        None
    );
}

#[tokio::test]
async fn crud_duplicate_guard_test_result_and_cascade_delete() {
    let store = SqliteProviderStore::open_in_memory().unwrap();
    let provider = sample_provider("Living Room", true);
    let duplicate = sample_provider("Living Room", false);

    store.create_provider(&provider).await.unwrap();
    assert!(matches!(
        store.create_provider(&duplicate).await,
        Err(DomainError::DuplicateProviderName(_))
    ));

    let fetched = store.get_provider(provider.id).await.unwrap();
    assert_eq!(fetched.name, "Living Room");
    assert_eq!(fetched.max_connections, 8);
    assert_eq!(fetched.chunk_size_mb, 4);

    let updated = store
        .update_provider(
            provider.id,
            &ProviderPatch {
                name: Some("Study IPTV".to_owned()),
                portal_username: Some(Some("demo_user".to_owned())),
                has_portal_auth: Some(true),
                default_language: Some(Some("Hindi".to_owned())),
                default_quality: Some(QualityHeight::new(720).unwrap()),
                max_connections: Some(12),
                max_concurrent_jobs: Some(3),
                chunk_size_mb: Some(8),
                ..ProviderPatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.name, "Study IPTV");
    assert_eq!(updated.max_connections, 12);
    assert_eq!(updated.max_concurrent_jobs, 3);
    assert_eq!(updated.chunk_size_mb, 8);

    let tested_at = Timestamp::now();
    store
        .record_test_result(provider.id, TestStatus::Ok, 142, "Connected", tested_at)
        .await
        .unwrap();
    let after_test = store.get_provider(provider.id).await.unwrap();
    assert_eq!(after_test.last_test_status, Some(TestStatus::Ok));
    assert_eq!(after_test.last_test_latency_ms, Some(142));

    let job = sample_job(
        provider.id,
        "Sample Show",
        DownloadStatus::Completed,
        tested_at,
    );
    store.insert_job(&job).await.unwrap();
    assert_eq!(
        store.list_jobs(Some(provider.id), 20).await.unwrap().len(),
        1
    );

    store.delete_provider(provider.id).await.unwrap();
    assert!(matches!(
        store.get_provider(provider.id).await,
        Err(DomainError::ProviderNotFound(_))
    ));
    assert_eq!(store.list_jobs(None, 20).await.unwrap().len(), 0);
}

#[tokio::test]
async fn download_history_updates_filters_and_clears_completed_only() {
    let store = SqliteProviderStore::open_in_memory().unwrap();
    let p = sample_provider("Portal A", true);
    store.create_provider(&p).await.unwrap();

    let t1 = "2026-12-28T10:00:00Z".parse::<Timestamp>().unwrap();
    let t2 = "2026-12-28T11:00:00Z".parse::<Timestamp>().unwrap();
    let mut j_done = sample_job(p.id, "Done", DownloadStatus::Queued, t1);
    let j_fail = sample_job(p.id, "Fail", DownloadStatus::Failed, t2);
    let j_active = sample_job(p.id, "Active", DownloadStatus::Downloading, t2);

    store.insert_job(&j_done).await.unwrap();
    store.insert_job(&j_fail).await.unwrap();
    store.insert_job(&j_active).await.unwrap();

    j_done.status = DownloadStatus::Completed;
    j_done.duration_secs = Some(99.5);
    j_done.updated_at = t2;
    store.update_job(&j_done).await.unwrap();

    let got = store.get_job(j_done.id).await.unwrap().unwrap();
    assert_eq!(got.status, DownloadStatus::Completed);
    assert_eq!(got.duration_secs, Some(99.5));

    let deleted = store.delete_completed_jobs(Some(p.id)).await.unwrap();
    assert_eq!(deleted, 1);

    let remaining = store.list_jobs(Some(p.id), 10).await.unwrap();
    assert_eq!(remaining.len(), 2);
    assert!(remaining
        .iter()
        .all(|j| j.status != DownloadStatus::Completed));

    let failed_deleted = store.delete_failed_jobs(Some(p.id)).await.unwrap();
    assert_eq!(failed_deleted, 1);
    let after_failed = store.list_jobs(Some(p.id), 10).await.unwrap();
    assert_eq!(after_failed.len(), 1);
    assert_eq!(after_failed[0].status, DownloadStatus::Downloading);
}

#[tokio::test]
async fn set_active_provider_switches_atomically() {
    let store = SqliteProviderStore::open_in_memory().unwrap();
    let first = sample_provider("Portal A", true);
    let second = sample_provider("Portal B", false);

    store.create_provider(&first).await.unwrap();
    store.create_provider(&second).await.unwrap();

    store.set_active_provider(second.id).await.unwrap();
    assert!(!store.get_provider(first.id).await.unwrap().is_active);
    assert!(store.get_provider(second.id).await.unwrap().is_active);

    assert!(matches!(
        store.set_active_provider(Uuid::new_v4()).await,
        Err(DomainError::ProviderNotFound(_))
    ));
    assert!(store.get_provider(second.id).await.unwrap().is_active);
}

#[tokio::test]
async fn resume_spec_roundtrips_and_crash_recovery_marks_active_paused() {
    let store = SqliteProviderStore::open_in_memory().unwrap();
    let p = sample_provider("Portal R", true);
    store.create_provider(&p).await.unwrap();

    let t1 = "2026-12-28T10:00:00Z".parse::<Timestamp>().unwrap();
    let t2 = "2026-12-28T12:00:00Z".parse::<Timestamp>().unwrap();
    let j_dl = sample_job(p.id, "InFlight", DownloadStatus::Downloading, t1);
    let j_q = sample_job(p.id, "Queued", DownloadStatus::Queued, t1);
    let j_done = sample_job(p.id, "Done", DownloadStatus::Completed, t1);
    let j_fail = sample_job(p.id, "Fail", DownloadStatus::Failed, t1);
    for j in [&j_dl, &j_q, &j_done, &j_fail] {
        store.insert_job(j).await.unwrap();
    }

    store
        .update_progress_checkpoint(j_dl.id, 12_345, Some(50_000), true, t2)
        .await
        .unwrap();
    let recovered = store.mark_interrupted_jobs_paused(t2).await.unwrap();
    assert_eq!(recovered, 2);

    let got_dl = store.get_job(j_dl.id).await.unwrap().unwrap();
    assert_eq!(got_dl.status, DownloadStatus::Paused);
    assert_eq!(got_dl.downloaded_bytes, 12_345);
    assert_eq!(got_dl.total_bytes, Some(50_000));
    assert!(got_dl.resumable);
    assert_eq!(got_dl.paused_at, Some(t2));
    assert_eq!(
        got_dl.error_message.as_deref(),
        Some("Interrupted — ready to resume")
    );
    assert_eq!(got_dl.resume_spec, j_dl.resume_spec);
    assert_eq!(
        store.get_job(j_done.id).await.unwrap().unwrap().status,
        DownloadStatus::Completed
    );
    assert_eq!(
        store.get_job(j_fail.id).await.unwrap().unwrap().status,
        DownloadStatus::Failed
    );
}

//! WHAT: SQLite persistence adapter with reversible `up`/`down` schema migrations.
//! WHY:  Stores non-secret provider profiles and download history safely across upgrades.
//! FLOW: `ProviderStorePort` / `DownloadHistoryStorePort` -> `spawn_blocking` SQLite txn.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use app_domain::device_profile::{DeviceIdentitySummary, DevicePreset, DeviceProfile};
use app_domain::download::{DownloadJobRecord, DownloadStatus, ResumeSpec};
use app_domain::error::DomainError;
use app_domain::ports::{
    DownloadHistoryStorePort, ProviderPatch, ProviderStorePort, SettingsStorePort,
};
use app_domain::provider::{ProviderProfile, SecretBackend, TestStatus};
use app_domain::subtitle::{OutputContainer, SubtitleSettings};
use app_domain::value_objects::{MediaUrl, PortalUrl, QualityHeight};
use async_trait::async_trait;
use jiff::Timestamp;
use rusqlite::{params, Connection, ErrorCode, Row};
use rusqlite_migration::{Migrations, M};
use uuid::Uuid;

const V1_UP: &str = "
CREATE TABLE providers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    portal_url TEXT NOT NULL,
    allow_insecure_http INTEGER NOT NULL DEFAULT 0,
    secret_backend TEXT NOT NULL DEFAULT 'keyring',
    has_portal_auth INTEGER NOT NULL DEFAULT 0,
    portal_username TEXT,
    default_language TEXT,
    default_quality INTEGER NOT NULL DEFAULT 1080,
    default_output_dir TEXT,
    is_active INTEGER NOT NULL DEFAULT 0,
    last_test_status TEXT,
    last_test_latency_ms INTEGER,
    last_test_message TEXT,
    last_tested_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE download_history (
    id TEXT PRIMARY KEY,
    provider_id TEXT NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
    vod_id TEXT NOT NULL,
    title TEXT NOT NULL,
    season_number INTEGER,
    episode_number INTEGER,
    language TEXT,
    quality_height INTEGER NOT NULL,
    output_path TEXT NOT NULL,
    duration_secs REAL,
    status TEXT NOT NULL,
    error_message TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX idx_download_history_provider ON download_history(provider_id);
";

const V1_DOWN: &str = "
DROP INDEX IF EXISTS idx_download_history_provider;
DROP TABLE IF EXISTS download_history;
DROP TABLE IF EXISTS providers;
";

const V2_UP: &str = "
ALTER TABLE providers ADD COLUMN max_connections INTEGER NOT NULL DEFAULT 8;
ALTER TABLE providers ADD COLUMN max_concurrent_jobs INTEGER NOT NULL DEFAULT 2;
ALTER TABLE providers ADD COLUMN chunk_size_mb INTEGER NOT NULL DEFAULT 4;
";

const V2_DOWN: &str = "
ALTER TABLE providers DROP COLUMN chunk_size_mb;
ALTER TABLE providers DROP COLUMN max_concurrent_jobs;
ALTER TABLE providers DROP COLUMN max_connections;
";

const V3_UP: &str = "
ALTER TABLE providers ADD COLUMN device_preset TEXT NOT NULL DEFAULT 'mag250';
ALTER TABLE providers ADD COLUMN stb_type TEXT;
ALTER TABLE providers ADD COLUMN portal_user_agent TEXT;
ALTER TABLE providers ADD COLUMN x_user_agent TEXT;
ALTER TABLE providers ADD COLUMN media_user_agent TEXT;
ALTER TABLE providers ADD COLUMN firmware_ver TEXT;
ALTER TABLE providers ADD COLUMN hw_version TEXT;
ALTER TABLE providers ADD COLUMN hw_version_2 TEXT;
ALTER TABLE providers ADD COLUMN image_version TEXT;
ALTER TABLE providers ADD COLUMN api_signature TEXT;
ALTER TABLE providers ADD COLUMN stb_lang TEXT;
ALTER TABLE providers ADD COLUMN timezone TEXT;
ALTER TABLE providers ADD COLUMN client_type TEXT;
ALTER TABLE providers ADD COLUMN num_banks TEXT;
ALTER TABLE providers ADD COLUMN video_out TEXT;
ALTER TABLE providers ADD COLUMN hd INTEGER NOT NULL DEFAULT 1;
ALTER TABLE providers ADD COLUMN media_referer TEXT;
ALTER TABLE providers ADD COLUMN has_serial_number INTEGER NOT NULL DEFAULT 0;
ALTER TABLE providers ADD COLUMN has_device_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE providers ADD COLUMN has_device_id2 INTEGER NOT NULL DEFAULT 0;
ALTER TABLE providers ADD COLUMN has_signature INTEGER NOT NULL DEFAULT 0;
";

const V3_DOWN: &str = "
ALTER TABLE providers DROP COLUMN has_signature;
ALTER TABLE providers DROP COLUMN has_device_id2;
ALTER TABLE providers DROP COLUMN has_device_id;
ALTER TABLE providers DROP COLUMN has_serial_number;
ALTER TABLE providers DROP COLUMN media_referer;
ALTER TABLE providers DROP COLUMN hd;
ALTER TABLE providers DROP COLUMN video_out;
ALTER TABLE providers DROP COLUMN num_banks;
ALTER TABLE providers DROP COLUMN client_type;
ALTER TABLE providers DROP COLUMN timezone;
ALTER TABLE providers DROP COLUMN stb_lang;
ALTER TABLE providers DROP COLUMN api_signature;
ALTER TABLE providers DROP COLUMN image_version;
ALTER TABLE providers DROP COLUMN hw_version_2;
ALTER TABLE providers DROP COLUMN hw_version;
ALTER TABLE providers DROP COLUMN firmware_ver;
ALTER TABLE providers DROP COLUMN media_user_agent;
ALTER TABLE providers DROP COLUMN x_user_agent;
ALTER TABLE providers DROP COLUMN portal_user_agent;
ALTER TABLE providers DROP COLUMN stb_type;
ALTER TABLE providers DROP COLUMN device_preset;
";

const V4_UP: &str = "
ALTER TABLE download_history ADD COLUMN resume_spec_json TEXT;
ALTER TABLE download_history ADD COLUMN downloaded_bytes INTEGER NOT NULL DEFAULT 0;
ALTER TABLE download_history ADD COLUMN total_bytes INTEGER;
ALTER TABLE download_history ADD COLUMN resumable INTEGER NOT NULL DEFAULT 1;
ALTER TABLE download_history ADD COLUMN part_dir_name TEXT;
ALTER TABLE download_history ADD COLUMN paused_at TEXT;
";

const V4_DOWN: &str = "
ALTER TABLE download_history DROP COLUMN paused_at;
ALTER TABLE download_history DROP COLUMN part_dir_name;
ALTER TABLE download_history DROP COLUMN resumable;
ALTER TABLE download_history DROP COLUMN total_bytes;
ALTER TABLE download_history DROP COLUMN downloaded_bytes;
ALTER TABLE download_history DROP COLUMN resume_spec_json;
";

const V5_UP: &str = "
CREATE TABLE app_settings (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE subtitle_cache (
    cache_key TEXT PRIMARY KEY,
    response_json TEXT NOT NULL,
    fetched_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);

CREATE INDEX idx_subtitle_cache_expires ON subtitle_cache(expires_at);

ALTER TABLE download_history ADD COLUMN container TEXT NOT NULL DEFAULT 'mp4';
ALTER TABLE download_history ADD COLUMN subtitle_summary TEXT;
ALTER TABLE download_history ADD COLUMN subtitle_warning TEXT;
";

const V5_DOWN: &str = "
ALTER TABLE download_history DROP COLUMN subtitle_warning;
ALTER TABLE download_history DROP COLUMN subtitle_summary;
ALTER TABLE download_history DROP COLUMN container;
DROP INDEX IF EXISTS idx_subtitle_cache_expires;
DROP TABLE IF EXISTS subtitle_cache;
DROP TABLE IF EXISTS app_settings;
";

// Move untouched legacy defaults (8 conns, 2 jobs) to safe single-stream defaults (4 conns, 1 job).
const V6_UP: &str = "
UPDATE providers
SET max_connections = 4, max_concurrent_jobs = 1
WHERE max_connections = 8 AND max_concurrent_jobs = 2;
";

const V6_DOWN: &str = "SELECT 1;";

const SUBTITLE_SETTINGS_KEY: &str = "subtitle_settings";

const PROVIDER_COLS: &str = "\
    id, name, portal_url, allow_insecure_http, secret_backend, has_portal_auth, \
    portal_username, default_language, default_quality, default_output_dir, \
    max_connections, max_concurrent_jobs, chunk_size_mb, is_active, \
    last_test_status, last_test_latency_ms, last_test_message, last_tested_at, \
    created_at, updated_at, \
    device_preset, stb_type, portal_user_agent, x_user_agent, media_user_agent, \
    firmware_ver, hw_version, hw_version_2, image_version, api_signature, \
    stb_lang, timezone, client_type, num_banks, video_out, hd, media_referer, \
    has_serial_number, has_device_id, has_device_id2, has_signature";

const DOWNLOAD_COLS: &str = "\
    id, provider_id, vod_id, title, season_number, episode_number, language, \
    quality_height, output_path, duration_secs, status, error_message, created_at, updated_at, \
    resume_spec_json, downloaded_bytes, total_bytes, resumable, part_dir_name, paused_at, \
    container, subtitle_summary, subtitle_warning";

#[derive(Clone)]
pub struct SqliteProviderStore {
    conn: Arc<Mutex<Connection>>,
}

impl SqliteProviderStore {
    /// Reversible schema migrations (`up` apply / `down` undo).
    #[must_use]
    pub fn migrations() -> Migrations<'static> {
        Migrations::new(vec![
            M::up(V1_UP).down(V1_DOWN),
            M::up(V2_UP).down(V2_DOWN),
            M::up(V3_UP).down(V3_DOWN),
            M::up(V4_UP).down(V4_DOWN),
            M::up(V5_UP).down(V5_DOWN),
            M::up(V6_UP).down(V6_DOWN),
        ])
    }

    pub fn open(path: &Path) -> Result<Self, DomainError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| DomainError::Storage(format!("create db dir failed: {e}")))?;
        }
        let mut conn = Connection::open(path).map_err(map_sqlite_err)?;
        configure_and_migrate(&mut conn, true)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn open_in_memory() -> Result<Self, DomainError> {
        let mut conn = Connection::open_in_memory().map_err(map_sqlite_err)?;
        configure_and_migrate(&mut conn, false)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    async fn with_conn<T, F>(&self, op: F) -> Result<T, DomainError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, DomainError> + Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut guard = conn
                .lock()
                .map_err(|_| DomainError::Storage("sqlite lock poisoned".to_owned()))?;
            op(&mut guard)
        })
        .await
        .map_err(|e| DomainError::Storage(format!("sqlite task failed: {e}")))?
    }
}

fn configure_and_migrate(conn: &mut Connection, enable_wal: bool) -> Result<(), DomainError> {
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(map_sqlite_err)?;
    if enable_wal {
        conn.execute_batch("PRAGMA journal_mode = WAL;")
            .map_err(map_sqlite_err)?;
    }
    SqliteProviderStore::migrations()
        .to_latest(conn)
        .map_err(|e| DomainError::Storage(format!("migration failed: {e}")))
}

#[allow(clippy::needless_pass_by_value)]
fn map_sqlite_err(err: rusqlite::Error) -> DomainError {
    DomainError::Storage(err.to_string())
}

fn parse_uuid(raw: &str) -> rusqlite::Result<Uuid> {
    Uuid::parse_str(raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

fn parse_dt(raw: &str) -> rusqlite::Result<Timestamp> {
    raw.parse::<Timestamp>().map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

fn map_provider_row(row: &Row<'_>) -> rusqlite::Result<ProviderProfile> {
    let allow_http = row.get::<_, i64>(3)? != 0;
    let url_raw: String = row.get(2)?;
    let portal_url = PortalUrl::parse(&url_raw, allow_http).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let backend_raw: String = row.get(4)?;
    let secret_backend = if backend_raw == "memory" {
        SecretBackend::Memory
    } else {
        SecretBackend::Keyring
    };
    let default_quality = QualityHeight::new(row.get::<_, u32>(8)?).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(8, rusqlite::types::Type::Integer, Box::new(e))
    })?;
    let max_connections = u8::try_from(row.get::<_, i64>(10)?).unwrap_or(8);
    let max_concurrent_jobs = u8::try_from(row.get::<_, i64>(11)?).unwrap_or(2);
    let chunk_size_mb = u8::try_from(row.get::<_, i64>(12)?).unwrap_or(4);
    let last_test_status = row
        .get::<_, Option<String>>(14)?
        .and_then(|s| match s.as_str() {
            "ok" => Some(TestStatus::Ok),
            "failed" => Some(TestStatus::Failed),
            _ => None,
        });
    let last_tested_at = row
        .get::<_, Option<String>>(17)?
        .map(|s| parse_dt(&s))
        .transpose()?;

    let preset_raw: String = row.get(20)?;
    let preset = DevicePreset::parse(&preset_raw).unwrap_or_default();
    let media_referer = row
        .get::<_, Option<String>>(36)?
        .and_then(|s| MediaUrl::parse(&s).ok());
    let device_profile = DeviceProfile {
        preset,
        stb_type: row.get(21)?,
        portal_user_agent: row.get(22)?,
        x_user_agent: row.get(23)?,
        media_user_agent: row.get(24)?,
        firmware_ver: row.get(25)?,
        hw_version: row.get(26)?,
        hw_version_2: row.get(27)?,
        image_version: row.get(28)?,
        api_signature: row.get(29)?,
        stb_lang: row.get(30)?,
        timezone: row.get(31)?,
        client_type: row.get(32)?,
        num_banks: row.get(33)?,
        video_out: row.get(34)?,
        hd: row.get::<_, i64>(35)? != 0,
        media_referer,
    };
    let identity_summary = DeviceIdentitySummary {
        has_serial_number: row.get::<_, i64>(37)? != 0,
        has_device_id: row.get::<_, i64>(38)? != 0,
        has_device_id2: row.get::<_, i64>(39)? != 0,
        has_signature: row.get::<_, i64>(40)? != 0,
    };

    Ok(ProviderProfile {
        id: parse_uuid(&row.get::<_, String>(0)?)?,
        name: row.get(1)?,
        portal_url,
        allow_insecure_http: allow_http,
        secret_backend,
        has_portal_auth: row.get::<_, i64>(5)? != 0,
        portal_username: row.get(6)?,
        default_language: row.get(7)?,
        default_quality,
        default_output_dir: row.get::<_, Option<String>>(9)?.map(PathBuf::from),
        max_connections,
        max_concurrent_jobs,
        chunk_size_mb,
        device_profile,
        identity_summary,
        is_active: row.get::<_, i64>(13)? != 0,
        last_test_status,
        last_test_latency_ms: row
            .get::<_, Option<i64>>(15)?
            .and_then(|v| u64::try_from(v).ok()),
        last_test_message: row.get(16)?,
        last_tested_at,
        created_at: parse_dt(&row.get::<_, String>(18)?)?,
        updated_at: parse_dt(&row.get::<_, String>(19)?)?,
    })
}

fn map_download_row(row: &Row<'_>) -> rusqlite::Result<DownloadJobRecord> {
    let quality = QualityHeight::new(row.get::<_, u32>(7)?).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Integer, Box::new(e))
    })?;
    let status = match row.get::<_, String>(10)?.as_str() {
        "downloading" => DownloadStatus::Downloading,
        "fetching_subtitles" => DownloadStatus::FetchingSubtitles,
        "muxing" => DownloadStatus::Muxing,
        "verifying" => DownloadStatus::Verifying,
        "paused" => DownloadStatus::Paused,
        "completed" => DownloadStatus::Completed,
        "failed" => DownloadStatus::Failed,
        "cancelled" => DownloadStatus::Cancelled,
        _ => DownloadStatus::Queued,
    };
    let resume_spec: Option<ResumeSpec> = row
        .get::<_, Option<String>>(14)?
        .and_then(|raw| serde_json::from_str(&raw).ok());
    let downloaded_bytes = u64::try_from(row.get::<_, i64>(15)?).unwrap_or(0);
    let total_bytes = row
        .get::<_, Option<i64>>(16)?
        .and_then(|v| u64::try_from(v).ok());
    let resumable = row.get::<_, i64>(17)? != 0;
    let part_dir_name: Option<String> = row.get(18)?;
    let paused_at = row
        .get::<_, Option<String>>(19)?
        .map(|s| parse_dt(&s))
        .transpose()?;
    let container = row
        .get::<_, Option<String>>(20)?
        .and_then(|raw| OutputContainer::parse(&raw).ok())
        .unwrap_or_default();
    let subtitle_summary: Option<String> = row.get(21)?;
    let subtitle_warning: Option<String> = row.get(22)?;

    Ok(DownloadJobRecord {
        id: parse_uuid(&row.get::<_, String>(0)?)?,
        provider_id: parse_uuid(&row.get::<_, String>(1)?)?,
        vod_id: row.get(2)?,
        title: row.get(3)?,
        season_number: row.get(4)?,
        episode_number: row.get(5)?,
        language: row.get(6)?,
        quality,
        container,
        output_path: PathBuf::from(row.get::<_, String>(8)?),
        duration_secs: row.get(9)?,
        status,
        error_message: row.get(11)?,
        subtitle_summary,
        subtitle_warning,
        resume_spec,
        downloaded_bytes,
        total_bytes,
        resumable,
        part_dir_name,
        paused_at,
        created_at: parse_dt(&row.get::<_, String>(12)?)?,
        updated_at: parse_dt(&row.get::<_, String>(13)?)?,
    })
}

fn get_provider_sync(conn: &Connection, id: Uuid) -> Result<ProviderProfile, DomainError> {
    let sql = format!("SELECT {PROVIDER_COLS} FROM providers WHERE id = ?1");
    conn.query_row(&sql, [id.to_string()], map_provider_row)
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => DomainError::ProviderNotFound(id.to_string()),
            other => map_sqlite_err(other),
        })
}

fn apply_provider_patch_to_profile(current: &mut ProviderProfile, patch: ProviderPatch) {
    if let Some(name) = patch.name {
        current.name = name;
    }
    if let Some(url) = patch.portal_url {
        current.portal_url = url;
    }
    if let Some(allow_http) = patch.allow_insecure_http {
        current.allow_insecure_http = allow_http;
    }
    if let Some(username) = patch.portal_username {
        current.portal_username = username;
    }
    if let Some(has_auth) = patch.has_portal_auth {
        current.has_portal_auth = has_auth;
    }
    if let Some(lang) = patch.default_language {
        current.default_language = lang;
    }
    if let Some(quality) = patch.default_quality {
        current.default_quality = quality;
    }
    if let Some(dir) = patch.default_output_dir {
        current.default_output_dir = dir;
    }
    if let Some(mc) = patch.max_connections {
        current.max_connections = mc;
    }
    if let Some(mj) = patch.max_concurrent_jobs {
        current.max_concurrent_jobs = mj;
    }
    if let Some(cs) = patch.chunk_size_mb {
        current.chunk_size_mb = cs;
    }
    if let Some(dp) = patch.device_profile {
        current.device_profile = dp;
    }
    if let Some(ids) = patch.identity_summary {
        current.identity_summary = ids;
    }
    current.updated_at = Timestamp::now();
}

fn update_provider_sync(
    conn: &Connection,
    id: Uuid,
    patch: ProviderPatch,
) -> Result<ProviderProfile, DomainError> {
    let mut current = get_provider_sync(conn, id)?;
    apply_provider_patch_to_profile(&mut current, patch);

    let output_dir = current
        .default_output_dir
        .as_ref()
        .map(|d| d.to_string_lossy().into_owned());
    let dp = &current.device_profile;
    let ids = current.identity_summary;
    conn.execute(
        "UPDATE providers SET \
         name=?1, portal_url=?2, allow_insecure_http=?3, portal_username=?4, has_portal_auth=?5, \
         default_language=?6, default_quality=?7, default_output_dir=?8, \
         max_connections=?9, max_concurrent_jobs=?10, chunk_size_mb=?11, updated_at=?12, \
         device_preset=?13, stb_type=?14, portal_user_agent=?15, x_user_agent=?16, \
         media_user_agent=?17, firmware_ver=?18, hw_version=?19, hw_version_2=?20, \
         image_version=?21, api_signature=?22, stb_lang=?23, timezone=?24, \
         client_type=?25, num_banks=?26, video_out=?27, hd=?28, media_referer=?29, \
         has_serial_number=?30, has_device_id=?31, has_device_id2=?32, has_signature=?33 \
         WHERE id=?34",
        params![
            current.name,
            current.portal_url.as_str(),
            i64::from(current.allow_insecure_http),
            current.portal_username,
            i64::from(current.has_portal_auth),
            current.default_language,
            current.default_quality.get(),
            output_dir,
            i64::from(current.max_connections),
            i64::from(current.max_concurrent_jobs),
            i64::from(current.chunk_size_mb),
            current.updated_at.to_string(),
            dp.preset.as_str(),
            dp.stb_type,
            dp.portal_user_agent,
            dp.x_user_agent,
            dp.media_user_agent,
            dp.firmware_ver,
            dp.hw_version,
            dp.hw_version_2,
            dp.image_version,
            dp.api_signature,
            dp.stb_lang,
            dp.timezone,
            dp.client_type,
            dp.num_banks,
            dp.video_out,
            i64::from(dp.hd),
            dp.media_referer.as_ref().map(MediaUrl::as_str),
            i64::from(ids.has_serial_number),
            i64::from(ids.has_device_id),
            i64::from(ids.has_device_id2),
            i64::from(ids.has_signature),
            id.to_string(),
        ],
    )
    .map_err(|e| match &e {
        rusqlite::Error::SqliteFailure(inner, _)
            if inner.code == ErrorCode::ConstraintViolation =>
        {
            DomainError::DuplicateProviderName(current.name.clone())
        }
        _ => map_sqlite_err(e),
    })?;
    Ok(current)
}

#[async_trait]
impl ProviderStorePort for SqliteProviderStore {
    async fn create_provider(&self, profile: &ProviderProfile) -> Result<(), DomainError> {
        let p = profile.clone();
        self.with_conn(move |conn| {
            let output_dir = p
                .default_output_dir
                .as_ref()
                .map(|d| d.to_string_lossy().into_owned());
            let sql = format!(
                "INSERT INTO providers ({PROVIDER_COLS}) VALUES \
                 (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,\
                  ?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35,?36,?37,?38,?39,?40,?41)"
            );
            let latency = p.last_test_latency_ms.and_then(|v| i64::try_from(v).ok());
            let dp = &p.device_profile;
            let ids = p.identity_summary;
            conn.execute(
                &sql,
                params![
                    p.id.to_string(),
                    p.name,
                    p.portal_url.as_str(),
                    i64::from(p.allow_insecure_http),
                    p.secret_backend.as_str(),
                    i64::from(p.has_portal_auth),
                    p.portal_username,
                    p.default_language,
                    p.default_quality.get(),
                    output_dir,
                    i64::from(p.max_connections),
                    i64::from(p.max_concurrent_jobs),
                    i64::from(p.chunk_size_mb),
                    i64::from(p.is_active),
                    p.last_test_status.map(TestStatus::as_str),
                    latency,
                    p.last_test_message,
                    p.last_tested_at.map(|d| d.to_string()),
                    p.created_at.to_string(),
                    p.updated_at.to_string(),
                    dp.preset.as_str(),
                    dp.stb_type,
                    dp.portal_user_agent,
                    dp.x_user_agent,
                    dp.media_user_agent,
                    dp.firmware_ver,
                    dp.hw_version,
                    dp.hw_version_2,
                    dp.image_version,
                    dp.api_signature,
                    dp.stb_lang,
                    dp.timezone,
                    dp.client_type,
                    dp.num_banks,
                    dp.video_out,
                    i64::from(dp.hd),
                    dp.media_referer.as_ref().map(MediaUrl::as_str),
                    i64::from(ids.has_serial_number),
                    i64::from(ids.has_device_id),
                    i64::from(ids.has_device_id2),
                    i64::from(ids.has_signature),
                ],
            )
            .map_err(|e| match &e {
                rusqlite::Error::SqliteFailure(inner, _)
                    if inner.code == ErrorCode::ConstraintViolation =>
                {
                    DomainError::DuplicateProviderName(p.name.clone())
                }
                _ => map_sqlite_err(e),
            })?;
            Ok(())
        })
        .await
    }

    async fn list_providers(&self) -> Result<Vec<ProviderProfile>, DomainError> {
        self.with_conn(|conn| {
            let sql =
                format!("SELECT {PROVIDER_COLS} FROM providers ORDER BY name COLLATE NOCASE ASC");
            let mut stmt = conn.prepare(&sql).map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map([], map_provider_row)
                .map_err(map_sqlite_err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(map_sqlite_err)?;
            Ok(rows)
        })
        .await
    }

    async fn get_provider(&self, id: Uuid) -> Result<ProviderProfile, DomainError> {
        self.with_conn(move |conn| get_provider_sync(conn, id))
            .await
    }

    async fn update_provider(
        &self,
        id: Uuid,
        patch: &ProviderPatch,
    ) -> Result<ProviderProfile, DomainError> {
        let patch = patch.clone();
        self.with_conn(move |conn| update_provider_sync(conn, id, patch))
            .await
    }

    async fn set_active_provider(&self, id: Uuid) -> Result<(), DomainError> {
        self.with_conn(move |conn| {
            let tx = conn.transaction().map_err(map_sqlite_err)?;
            let exists: i64 = tx
                .query_row(
                    "SELECT COUNT(1) FROM providers WHERE id = ?1",
                    [id.to_string()],
                    |r| r.get(0),
                )
                .map_err(map_sqlite_err)?;
            if exists == 0 {
                return Err(DomainError::ProviderNotFound(id.to_string()));
            }
            // INVARIANT: Reset + activate run inside one transaction so active flag stays unique.
            tx.execute("UPDATE providers SET is_active = 0", [])
                .map_err(map_sqlite_err)?;
            tx.execute(
                "UPDATE providers SET is_active = 1, updated_at = ?1 WHERE id = ?2",
                params![Timestamp::now().to_string(), id.to_string()],
            )
            .map_err(map_sqlite_err)?;
            tx.commit().map_err(map_sqlite_err)?;
            Ok(())
        })
        .await
    }

    async fn record_test_result(
        &self,
        id: Uuid,
        status: TestStatus,
        latency_ms: u64,
        message: &str,
        tested_at: Timestamp,
    ) -> Result<(), DomainError> {
        let message = message.to_owned();
        self.with_conn(move |conn| {
            let latency = i64::try_from(latency_ms).unwrap_or(i64::MAX);
            let changed = conn
                .execute(
                    "UPDATE providers SET \
                     last_test_status=?1, last_test_latency_ms=?2, last_test_message=?3, \
                     last_tested_at=?4, updated_at=?4 WHERE id=?5",
                    params![
                        status.as_str(),
                        latency,
                        message,
                        tested_at.to_string(),
                        id.to_string(),
                    ],
                )
                .map_err(map_sqlite_err)?;
            if changed == 0 {
                return Err(DomainError::ProviderNotFound(id.to_string()));
            }
            Ok(())
        })
        .await
    }

    async fn delete_provider(&self, id: Uuid) -> Result<(), DomainError> {
        self.with_conn(move |conn| {
            let changed = conn
                .execute("DELETE FROM providers WHERE id = ?1", [id.to_string()])
                .map_err(map_sqlite_err)?;
            if changed == 0 {
                return Err(DomainError::ProviderNotFound(id.to_string()));
            }
            Ok(())
        })
        .await
    }
}

#[async_trait]
impl DownloadHistoryStorePort for SqliteProviderStore {
    async fn insert_job(&self, job: &DownloadJobRecord) -> Result<(), DomainError> {
        let j = job.clone();
        self.with_conn(move |conn| insert_job_sync(conn, &j)).await
    }

    async fn update_job(&self, job: &DownloadJobRecord) -> Result<(), DomainError> {
        let j = job.clone();
        self.with_conn(move |conn| update_job_sync(conn, &j)).await
    }

    async fn get_job(&self, id: Uuid) -> Result<Option<DownloadJobRecord>, DomainError> {
        self.with_conn(move |conn| {
            let sql = format!("SELECT {DOWNLOAD_COLS} FROM download_history WHERE id = ?1");
            match conn.query_row(&sql, [id.to_string()], map_download_row) {
                Ok(job) => Ok(Some(job)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(other) => Err(map_sqlite_err(other)),
            }
        })
        .await
    }

    async fn list_jobs(
        &self,
        provider_id: Option<Uuid>,
        limit: u32,
    ) -> Result<Vec<DownloadJobRecord>, DomainError> {
        self.with_conn(move |conn| {
            let cap = i64::from(limit.max(1));
            let rows = if let Some(pid) = provider_id {
                let sql = format!(
                    "SELECT {DOWNLOAD_COLS} FROM download_history WHERE provider_id = ?1 \
                     ORDER BY created_at DESC LIMIT ?2"
                );
                let mut stmt = conn.prepare(&sql).map_err(map_sqlite_err)?;
                let collected = stmt
                    .query_map(params![pid.to_string(), cap], map_download_row)
                    .map_err(map_sqlite_err)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(map_sqlite_err)?;
                collected
            } else {
                let sql = format!(
                    "SELECT {DOWNLOAD_COLS} FROM download_history ORDER BY created_at DESC LIMIT ?1"
                );
                let mut stmt = conn.prepare(&sql).map_err(map_sqlite_err)?;
                let collected = stmt
                    .query_map([cap], map_download_row)
                    .map_err(map_sqlite_err)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(map_sqlite_err)?;
                collected
            };
            Ok(rows)
        })
        .await
    }

    async fn delete_completed_jobs(&self, provider_id: Option<Uuid>) -> Result<u64, DomainError> {
        self.with_conn(move |conn| {
            let deleted = if let Some(pid) = provider_id {
                conn.execute(
                    "DELETE FROM download_history WHERE status = 'completed' AND provider_id = ?1",
                    [pid.to_string()],
                )
            } else {
                conn.execute(
                    "DELETE FROM download_history WHERE status = 'completed'",
                    [],
                )
            }
            .map_err(map_sqlite_err)?;
            Ok(deleted as u64)
        })
        .await
    }

    async fn delete_failed_jobs(&self, provider_id: Option<Uuid>) -> Result<u64, DomainError> {
        self.with_conn(move |conn| {
            let deleted = if let Some(pid) = provider_id {
                conn.execute(
                    "DELETE FROM download_history WHERE status = 'failed' AND provider_id = ?1",
                    [pid.to_string()],
                )
            } else {
                conn.execute("DELETE FROM download_history WHERE status = 'failed'", [])
            }
            .map_err(map_sqlite_err)?;
            Ok(deleted as u64)
        })
        .await
    }

    async fn delete_jobs(&self, ids: &[Uuid]) -> Result<u64, DomainError> {
        let owned: Vec<String> = ids.iter().map(Uuid::to_string).collect();
        if owned.is_empty() {
            return Ok(0);
        }
        self.with_conn(move |conn| {
            let tx = conn.transaction().map_err(map_sqlite_err)?;
            let mut total = 0_u64;
            for id in owned {
                let n = tx
                    .execute("DELETE FROM download_history WHERE id = ?1", [id])
                    .map_err(map_sqlite_err)?;
                total = total.saturating_add(n as u64);
            }
            tx.commit().map_err(map_sqlite_err)?;
            Ok(total)
        })
        .await
    }

    async fn mark_interrupted_jobs_paused(&self, now: Timestamp) -> Result<u64, DomainError> {
        let ts = now.to_string();
        self.with_conn(move |conn| {
            let changed = conn
                .execute(
                    "UPDATE download_history SET \
                     status = 'paused', error_message = 'Interrupted — ready to resume', \
                     paused_at = ?1, updated_at = ?1 \
                     WHERE status IN ('queued', 'downloading', 'fetching_subtitles', 'muxing', 'verifying')",
                    [ts],
                )
                .map_err(map_sqlite_err)?;
            Ok(changed as u64)
        })
        .await
    }

    async fn update_progress_checkpoint(
        &self,
        id: Uuid,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        resumable: bool,
        updated_at: Timestamp,
    ) -> Result<(), DomainError> {
        let dl = i64::try_from(downloaded_bytes).unwrap_or(i64::MAX);
        let tot = total_bytes.map(|v| i64::try_from(v).unwrap_or(i64::MAX));
        let ts = updated_at.to_string();
        self.with_conn(move |conn| {
            conn.execute(
                "UPDATE download_history SET \
                 downloaded_bytes = ?1, total_bytes = ?2, resumable = ?3, updated_at = ?4 \
                 WHERE id = ?5",
                params![dl, tot, i64::from(resumable), ts, id.to_string()],
            )
            .map_err(map_sqlite_err)?;
            Ok(())
        })
        .await
    }
}

fn insert_job_sync(conn: &Connection, j: &DownloadJobRecord) -> Result<(), DomainError> {
    let spec_json = j
        .resume_spec
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|e| DomainError::Storage(format!("serialize resume_spec failed: {e}")))?;
    let dl = i64::try_from(j.downloaded_bytes).unwrap_or(i64::MAX);
    let tot = j.total_bytes.map(|v| i64::try_from(v).unwrap_or(i64::MAX));
    let sql = format!(
        "INSERT INTO download_history ({DOWNLOAD_COLS}) VALUES \
         (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)"
    );
    conn.execute(
        &sql,
        params![
            j.id.to_string(),
            j.provider_id.to_string(),
            j.vod_id,
            j.title,
            j.season_number,
            j.episode_number,
            j.language,
            j.quality.get(),
            j.output_path.to_string_lossy().into_owned(),
            j.duration_secs,
            j.status.as_str(),
            j.error_message,
            j.created_at.to_string(),
            j.updated_at.to_string(),
            spec_json,
            dl,
            tot,
            i64::from(j.resumable),
            j.part_dir_name,
            j.paused_at.map(|d| d.to_string()),
            j.container.as_str(),
            j.subtitle_summary,
            j.subtitle_warning,
        ],
    )
    .map_err(map_sqlite_err)?;
    Ok(())
}

fn update_job_sync(conn: &Connection, j: &DownloadJobRecord) -> Result<(), DomainError> {
    let spec_json = j
        .resume_spec
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|e| DomainError::Storage(format!("serialize resume_spec failed: {e}")))?;
    let dl = i64::try_from(j.downloaded_bytes).unwrap_or(i64::MAX);
    let tot = j.total_bytes.map(|v| i64::try_from(v).unwrap_or(i64::MAX));
    conn.execute(
        "UPDATE download_history SET \
         output_path=?1, duration_secs=?2, status=?3, error_message=?4, updated_at=?5, \
         resume_spec_json=?6, downloaded_bytes=?7, total_bytes=?8, resumable=?9, \
         part_dir_name=?10, paused_at=?11, container=?12, subtitle_summary=?13, \
         subtitle_warning=?14 \
         WHERE id=?15",
        params![
            j.output_path.to_string_lossy().into_owned(),
            j.duration_secs,
            j.status.as_str(),
            j.error_message,
            j.updated_at.to_string(),
            spec_json,
            dl,
            tot,
            i64::from(j.resumable),
            j.part_dir_name,
            j.paused_at.map(|d| d.to_string()),
            j.container.as_str(),
            j.subtitle_summary,
            j.subtitle_warning,
            j.id.to_string(),
        ],
    )
    .map_err(map_sqlite_err)?;
    Ok(())
}

#[async_trait]
impl SettingsStorePort for SqliteProviderStore {
    async fn load_subtitle_settings(&self) -> Result<SubtitleSettings, DomainError> {
        self.with_conn(|conn| {
            let raw: Option<String> = match conn.query_row(
                "SELECT value_json FROM app_settings WHERE key = ?1",
                [SUBTITLE_SETTINGS_KEY],
                |r| r.get(0),
            ) {
                Ok(v) => Some(v),
                Err(rusqlite::Error::QueryReturnedNoRows) => None,
                Err(e) => return Err(map_sqlite_err(e)),
            };
            match raw {
                Some(json) => serde_json::from_str(&json).map_err(|e| {
                    DomainError::Storage(format!("invalid subtitle settings JSON: {e}"))
                }),
                None => Ok(SubtitleSettings::default()),
            }
        })
        .await
    }

    async fn save_subtitle_settings(&self, settings: &SubtitleSettings) -> Result<(), DomainError> {
        let json = serde_json::to_string(settings).map_err(|e| {
            DomainError::Storage(format!("serialize subtitle settings failed: {e}"))
        })?;
        let now = Timestamp::now().to_string();
        self.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO app_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
                params![SUBTITLE_SETTINGS_KEY, json, now],
            )
            .map_err(map_sqlite_err)?;
            Ok(())
        })
        .await
    }

    async fn get_cached_subtitles(
        &self,
        cache_key: &str,
        now: Timestamp,
    ) -> Result<Option<String>, DomainError> {
        let key = cache_key.to_owned();
        let now_str = now.to_string();
        self.with_conn(move |conn| {
            match conn.query_row(
                "SELECT response_json FROM subtitle_cache WHERE cache_key = ?1 AND expires_at > ?2",
                params![key, now_str],
                |r| r.get(0),
            ) {
                Ok(v) => Ok(Some(v)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => Err(map_sqlite_err(e)),
            }
        })
        .await
    }

    async fn put_cached_subtitles(
        &self,
        cache_key: &str,
        response_json: &str,
        fetched_at: Timestamp,
        expires_at: Timestamp,
    ) -> Result<(), DomainError> {
        let key = cache_key.to_owned();
        let body = response_json.to_owned();
        let f_ts = fetched_at.to_string();
        let e_ts = expires_at.to_string();
        self.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO subtitle_cache (cache_key, response_json, fetched_at, expires_at) \
                 VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(cache_key) DO UPDATE SET \
                 response_json = excluded.response_json, \
                 fetched_at = excluded.fetched_at, \
                 expires_at = excluded.expires_at",
                params![key, body, f_ts, e_ts],
            )
            .map_err(map_sqlite_err)?;
            Ok(())
        })
        .await
    }
}

impl SqliteProviderStore {
    pub async fn load_update_check(
        &self,
    ) -> Result<Option<app_domain::update::UpdateCheckCache>, DomainError> {
        self.with_conn(|conn| {
            let raw: Option<String> = match conn.query_row(
                "SELECT value_json FROM app_settings WHERE key = ?1",
                [app_domain::update::UPDATE_CHECK_CACHE_KEY],
                |r| r.get(0),
            ) {
                Ok(v) => Some(v),
                Err(rusqlite::Error::QueryReturnedNoRows) => None,
                Err(e) => return Err(map_sqlite_err(e)),
            };
            match raw {
                Some(json) => serde_json::from_str(&json).map(Some).map_err(|e| {
                    DomainError::Storage(format!("invalid update_check cache JSON: {e}"))
                }),
                None => Ok(None),
            }
        })
        .await
    }

    pub async fn save_update_check(
        &self,
        cache: &app_domain::update::UpdateCheckCache,
    ) -> Result<(), DomainError> {
        let json = serde_json::to_string(cache)
            .map_err(|e| DomainError::Storage(format!("serialize update_check failed: {e}")))?;
        let now = Timestamp::now().to_string();
        self.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO app_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
                params![app_domain::update::UPDATE_CHECK_CACHE_KEY, json, now],
            )
            .map_err(map_sqlite_err)?;
            Ok(())
        })
        .await
    }
}

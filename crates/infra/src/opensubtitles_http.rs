//! WHAT: `OpenSubtitles` REST v1 adapter and credential-free sidecar subtitle HTTP fetcher.
//! WHY:  Prevents SSRF host injection, 401 login storms, and Api-Key leaks to subtitle CDNs.
//! FLOW: `SubtitleProviderPort` -> `api_client` (`no redirect`) / `media_client` (`no creds`).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use app_domain::error::DomainError;
use app_domain::ports::{SubtitleFetcherPort, SubtitleProviderPort};
use app_domain::subtitle::{
    validate_opensubtitles_base_host, DownloadedSubtitle, OpenSubtitlesStatus, SubtitleCandidate,
    SubtitleLanguage, SubtitleSearchQuery, SubtitleSource, MAX_SUBTITLE_BYTES,
};
use app_domain::value_objects::MediaUrl;
use async_trait::async_trait;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE, USER_AGENT};
use reqwest::{redirect, Client, Response};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::media_downloader::{build_media_clients, is_loopback_host};

const DEFAULT_API_BASE: &str = "https://api.opensubtitles.com/api/v1";
const API_TIMEOUT_SECS: u64 = 15;
const MAX_API_JSON_BYTES: usize = 4 * 1024 * 1024;
const USER_AGENT_VALUE: &str = concat!("Fedelm v", env!("CARGO_PKG_VERSION"));

#[derive(Clone)]
struct CachedJwt {
    token: SecretString,
    base_host: String,
    username: String,
}

pub struct OpenSubtitlesHttpAdapter {
    api_base_override: Option<String>,
    api_client: Client,
    media_client: Client,
    loopback_media_client: Client,
    jwt_cache: Arc<Mutex<Option<CachedJwt>>>,
}

impl OpenSubtitlesHttpAdapter {
    pub fn new() -> Result<Self, DomainError> {
        Self::build(None)
    }

    /// Configures an explicit API base URL (used for local `wiremock` tests).
    pub fn with_base_url_for_test(base_url: &str) -> Result<Self, DomainError> {
        let trimmed = base_url.trim_end_matches('/').to_owned();
        Self::build(Some(trimmed))
    }

    fn build(api_base_override: Option<String>) -> Result<Self, DomainError> {
        let mut headers = HeaderMap::new();
        headers.insert(USER_AGENT, HeaderValue::from_static(USER_AGENT_VALUE));
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));

        let mut builder = Client::builder()
            .redirect(redirect::Policy::none())
            .timeout(Duration::from_secs(API_TIMEOUT_SECS))
            .default_headers(headers);
        if api_base_override.as_deref().is_some_and(|u| {
            u.contains("127.0.0.1") || u.contains("localhost") || u.contains("[::1]")
        }) {
            builder = builder.no_proxy();
        }
        let api_client = builder
            .build()
            .map_err(|e| DomainError::SubtitleProvider(format!("API client init failed: {e}")))?;

        let (media_client, loopback_media_client) = build_media_clients()?;
        Ok(Self {
            api_base_override,
            api_client,
            media_client,
            loopback_media_client,
            jwt_cache: Arc::new(Mutex::new(None)),
        })
    }

    fn endpoint(&self, base_host: Option<&str>, path: &str) -> String {
        if let Some(override_base) = &self.api_base_override {
            return format!("{override_base}{path}");
        }
        if let Some(host) = base_host {
            return format!("https://{host}/api/v1{path}");
        }
        format!("{DEFAULT_API_BASE}{path}")
    }

    fn media_client_for(&self, url: &MediaUrl) -> &Client {
        if is_loopback_host(url) {
            &self.loopback_media_client
        } else {
            &self.media_client
        }
    }

    async fn login(
        &self,
        api_key: &SecretString,
        username: &str,
        password: &SecretString,
    ) -> Result<CachedJwt, DomainError> {
        if let Some(cached) = self.jwt_cache.lock().await.clone() {
            if cached.username == username {
                return Ok(cached);
            }
        }
        let url = self.endpoint(None, "/login");
        let resp = self
            .api_client
            .post(&url)
            .header("Api-Key", api_key.expose_secret())
            .header(CONTENT_TYPE, "application/json")
            .json(&json!({
                "username": username,
                "password": password.expose_secret()
            }))
            .send()
            .await
            .map_err(|e| DomainError::SubtitleProvider(format!("login request failed: {e}")))?;

        let status = resp.status().as_u16();
        // INVARIANT: /login is strictly rate-limited (1 req/s); NEVER auto-retry 401.
        if status == 401 || status == 403 {
            return Err(DomainError::SubtitleProvider(format!(
                "OpenSubtitles authentication rejected (HTTP {status})"
            )));
        }
        if status == 429 {
            return Err(map_rate_limit(status, &resp));
        }
        if !resp.status().is_success() {
            return Err(DomainError::SubtitleProvider(format!(
                "OpenSubtitles login failed (HTTP {status})"
            )));
        }

        let body = read_capped(resp, MAX_API_JSON_BYTES, &CancellationToken::new()).await?;
        let parsed: LoginResponse = serde_json::from_slice(&body)
            .map_err(|e| DomainError::SubtitleProvider(format!("invalid login JSON: {e}")))?;
        let base_host = validate_opensubtitles_base_host(&parsed.base_url)?;
        let cached = CachedJwt {
            token: SecretString::from(parsed.token),
            base_host,
            username: username.to_owned(),
        };
        *self.jwt_cache.lock().await = Some(cached.clone());
        Ok(cached)
    }

    async fn resolve_optional_jwt(
        &self,
        api_key: &SecretString,
        username: Option<String>,
        password: Option<SecretString>,
    ) -> Result<Option<CachedJwt>, DomainError> {
        match (username, password) {
            (Some(u), Some(p)) if !u.trim().is_empty() => {
                self.login(api_key, u.trim(), &p).await.map(Some)
            }
            _ => Ok(None),
        }
    }
}

#[derive(Debug, Deserialize)]
struct LoginResponse {
    token: String,
    base_url: String,
}

#[derive(Debug, Deserialize)]
struct UserInfoResponse {
    data: UserInfoData,
}

#[derive(Debug, Deserialize)]
struct UserInfoData {
    #[serde(default)]
    remaining_downloads: Option<u32>,
    #[serde(default)]
    allowed_downloads: Option<u32>,
    #[serde(default)]
    reset_time: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DownloadLinkResponse {
    link: String,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default)]
    remaining: Option<u32>,
    #[serde(default)]
    reset_time: Option<String>,
}

fn map_rate_limit(status: u16, resp: &Response) -> DomainError {
    let retry_hint = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(after) = retry_hint {
        DomainError::SubtitleProvider(format!(
            "OpenSubtitles rate/quota limit (HTTP {status}, retry after {after}s)"
        ))
    } else {
        DomainError::SubtitleProvider(format!("OpenSubtitles rate/quota limit (HTTP {status})"))
    }
}

fn check_api_status(resp: &Response) -> Result<(), DomainError> {
    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        return Err(DomainError::SubtitleProvider(format!(
            "OpenSubtitles API key or auth rejected (HTTP {status})"
        )));
    }
    if status == 406 {
        return Err(DomainError::SubtitleProvider(
            "OpenSubtitles daily download quota reached (HTTP 406)".to_owned(),
        ));
    }
    if status == 429 {
        return Err(map_rate_limit(status, resp));
    }
    if !resp.status().is_success() {
        return Err(DomainError::SubtitleProvider(format!(
            "OpenSubtitles HTTP {status}"
        )));
    }
    Ok(())
}

async fn read_capped(
    mut resp: Response,
    limit: usize,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, DomainError> {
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

fn build_search_params(query: &SubtitleSearchQuery) -> BTreeMap<&'static str, String> {
    let mut params = BTreeMap::new();
    if !query.languages.is_empty() {
        let langs: Vec<&str> = query
            .languages
            .iter()
            .map(SubtitleLanguage::opensubtitles_code)
            .collect();
        params.insert("languages", langs.join(","));
    }
    if let Some(hash) = &query.moviehash {
        params.insert("moviehash", hash.to_ascii_lowercase());
    }
    if let Some(size) = query.moviebytesize {
        params.insert("moviebytesize", size.to_string());
    }
    if let Some(imdb) = &query.imdb_id {
        params.insert("imdb_id", imdb.to_owned());
    }
    if let Some(tmdb) = query.tmdb_id {
        params.insert("tmdb_id", tmdb.to_string());
    }
    if let Some(title) = &query.title {
        let trimmed = title.trim();
        if !trimmed.is_empty() {
            params.insert("query", trimmed.to_ascii_lowercase());
        }
    }
    if let Some(year) = query.year {
        params.insert("year", year.to_string());
    }
    if query.is_episode {
        params.insert("type", "episode".to_owned());
        if let Some(s) = query.season_number {
            params.insert("season_number", s.to_string());
        }
        if let Some(e) = query.episode_number {
            params.insert("episode_number", e.to_string());
        }
    } else if query.title.is_some() {
        params.insert("type", "movie".to_owned());
    }
    if query.exclude_hearing_impaired {
        params.insert("hearing_impaired", "exclude".to_owned());
    }
    if query.exclude_machine_translated {
        params.insert("machine_translated", "exclude".to_owned());
    }
    params
}

fn parse_candidates(json: &Value) -> Vec<SubtitleCandidate> {
    let Some(items) = json.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(attrs) = item.get("attributes") else {
            continue;
        };
        let Some(file_id) = attrs
            .get("files")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|f| f.get("file_id"))
            .and_then(Value::as_u64)
        else {
            continue;
        };
        let Some(lang) = attrs
            .get("language")
            .and_then(Value::as_str)
            .and_then(|raw| SubtitleLanguage::parse(raw).ok())
        else {
            continue;
        };
        let details = attrs.get("feature_details");
        #[allow(clippy::cast_possible_truncation)]
        let ratings = attrs.get("ratings").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        out.push(SubtitleCandidate {
            file_id,
            language: lang,
            release: attrs
                .get("release")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            source: SubtitleSource::OpenSubtitles,
            moviehash_match: attrs
                .get("moviehash_match")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            season_number: details
                .and_then(|d| d.get("season_number"))
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok()),
            episode_number: details
                .and_then(|d| d.get("episode_number"))
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok()),
            from_trusted: attrs
                .get("from_trusted")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            machine_translated: attrs
                .get("machine_translated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            ai_translated: attrs
                .get("ai_translated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            hearing_impaired: attrs
                .get("hearing_impaired")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            ratings,
            download_count: attrs
                .get("download_count")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        });
    }
    out
}

#[async_trait]
impl SubtitleProviderPort for OpenSubtitlesHttpAdapter {
    async fn test_connection(
        &self,
        api_key: &SecretString,
        username: Option<String>,
        password: Option<SecretString>,
    ) -> Result<OpenSubtitlesStatus, DomainError> {
        let jwt = self
            .resolve_optional_jwt(api_key, username, password)
            .await?;
        if let Some(auth) = jwt {
            let url = self.endpoint(Some(&auth.base_host), "/infos/user");
            let bearer = format!("Bearer {}", auth.token.expose_secret());
            let resp = self
                .api_client
                .get(&url)
                .header("Api-Key", api_key.expose_secret())
                .header(AUTHORIZATION, bearer)
                .send()
                .await
                .map_err(|e| DomainError::SubtitleProvider(e.to_string()))?;
            check_api_status(&resp)?;
            let body = read_capped(resp, MAX_API_JSON_BYTES, &CancellationToken::new()).await?;
            let info: UserInfoResponse = serde_json::from_slice(&body)
                .map_err(|e| DomainError::SubtitleProvider(format!("invalid user JSON: {e}")))?;
            let rem = info.data.remaining_downloads;
            let allowed = info.data.allowed_downloads;
            let msg = match (rem, allowed) {
                (Some(r), Some(a)) => format!("Connected · {r}/{a} downloads remaining"),
                _ => "Connected to OpenSubtitles".to_owned(),
            };
            return Ok(OpenSubtitlesStatus {
                ok: true,
                remaining_quota: rem,
                allowed_quota: allowed,
                reset_at: info.data.reset_time,
                message: msg,
            });
        }

        // API-key-only check uses zero download credits.
        let url = self.endpoint(None, "/infos/languages");
        let resp = self
            .api_client
            .get(&url)
            .header("Api-Key", api_key.expose_secret())
            .send()
            .await
            .map_err(|e| DomainError::SubtitleProvider(e.to_string()))?;
        check_api_status(&resp)?;
        Ok(OpenSubtitlesStatus {
            ok: true,
            remaining_quota: None,
            allowed_quota: None,
            reset_at: None,
            message: "API key verified (0 credits used)".to_owned(),
        })
    }

    async fn search(
        &self,
        api_key: &SecretString,
        username: Option<String>,
        password: Option<SecretString>,
        query: SubtitleSearchQuery,
    ) -> Result<Vec<SubtitleCandidate>, DomainError> {
        let jwt = self
            .resolve_optional_jwt(api_key, username, password)
            .await?;
        let base_host = jwt.as_ref().map(|j| j.base_host.as_str());
        let url = self.endpoint(base_host, "/subtitles");
        let params = build_search_params(&query);
        let mut req = self
            .api_client
            .get(&url)
            .header("Api-Key", api_key.expose_secret())
            .query(&params);
        if let Some(auth) = jwt {
            req = req.header(
                AUTHORIZATION,
                format!("Bearer {}", auth.token.expose_secret()),
            );
        }
        let resp = req
            .send()
            .await
            .map_err(|e| DomainError::SubtitleProvider(e.to_string()))?;
        check_api_status(&resp)?;
        let body = read_capped(resp, MAX_API_JSON_BYTES, &CancellationToken::new()).await?;
        let json: Value = serde_json::from_slice(&body)
            .map_err(|e| DomainError::SubtitleProvider(format!("invalid search JSON: {e}")))?;
        Ok(parse_candidates(&json))
    }

    async fn download_subtitle(
        &self,
        api_key: &SecretString,
        username: Option<String>,
        password: Option<SecretString>,
        file_id: u64,
    ) -> Result<DownloadedSubtitle, DomainError> {
        let jwt = self
            .resolve_optional_jwt(api_key, username, password)
            .await?;
        let base_host = jwt.as_ref().map(|j| j.base_host.as_str());
        let url = self.endpoint(base_host, "/download");
        let mut req = self
            .api_client
            .post(&url)
            .header("Api-Key", api_key.expose_secret())
            .header(CONTENT_TYPE, "application/json")
            .json(&json!({ "file_id": file_id, "sub_format": "srt" }));
        if let Some(auth) = jwt {
            req = req.header(
                AUTHORIZATION,
                format!("Bearer {}", auth.token.expose_secret()),
            );
        }
        let resp = req
            .send()
            .await
            .map_err(|e| DomainError::SubtitleProvider(e.to_string()))?;
        check_api_status(&resp)?;
        let body = read_capped(resp, MAX_API_JSON_BYTES, &CancellationToken::new()).await?;
        let dl: DownloadLinkResponse = serde_json::from_slice(&body)
            .map_err(|e| DomainError::SubtitleProvider(format!("invalid download JSON: {e}")))?;
        let link = MediaUrl::parse(&dl.link)?;

        // INVARIANT: Signed CDN fetch uses credential-free media client (NO Api-Key / NO Bearer).
        let cdn_resp = self
            .media_client_for(&link)
            .get(link.as_str())
            .timeout(Duration::from_secs(API_TIMEOUT_SECS))
            .send()
            .await
            .map_err(|e| {
                DomainError::SubtitleProvider(format!("subtitle CDN fetch failed: {e}"))
            })?;
        if !cdn_resp.status().is_success() {
            return Err(DomainError::SubtitleProvider(format!(
                "subtitle CDN returned HTTP {}",
                cdn_resp.status().as_u16()
            )));
        }
        let bytes = read_capped(cdn_resp, MAX_SUBTITLE_BYTES, &CancellationToken::new()).await?;
        Ok(DownloadedSubtitle {
            bytes,
            file_name: dl.file_name,
            remaining_quota: dl.remaining,
            reset_at: dl.reset_time,
        })
    }
}

/// Credential-free HTTP byte fetcher for provider sidecar subtitle links.
pub struct HttpSubtitleFetcher {
    media_client: Client,
    loopback_media_client: Client,
}

impl HttpSubtitleFetcher {
    pub fn new() -> Result<Self, DomainError> {
        let (media_client, loopback_media_client) = build_media_clients()?;
        Ok(Self {
            media_client,
            loopback_media_client,
        })
    }
}

#[async_trait]
impl SubtitleFetcherPort for HttpSubtitleFetcher {
    async fn fetch_bytes(
        &self,
        url: &MediaUrl,
        max_bytes: usize,
        cancel: CancellationToken,
    ) -> Result<Vec<u8>, DomainError> {
        let client = if is_loopback_host(url) {
            &self.loopback_media_client
        } else {
            &self.media_client
        };
        let resp = client
            .get(url.as_str())
            .timeout(Duration::from_secs(API_TIMEOUT_SECS))
            .send()
            .await
            .map_err(|e| DomainError::Network(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(DomainError::Network(format!(
                "sidecar subtitle HTTP {}",
                resp.status().as_u16()
            )));
        }
        read_capped(resp, max_bytes, &cancel).await
    }
}

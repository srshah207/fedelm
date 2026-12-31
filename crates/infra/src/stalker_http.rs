//! WHAT: Dual-client Stalker/Ministra HTTP adapter with single-flight 401 rehandshake.
//! WHY:  Isolates portal credentials from media fetches and prevents auth stampedes.
//! FLOW: `StalkerPortalPort` -> `call_with_reauth` + `stalker_codec` -> Domain catalog/links.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use app_domain::device_profile::{DeviceProfile, DeviceSecrets};
use app_domain::error::DomainError;
use app_domain::ports::{HandshakeInfo, ProfileOutcome, StalkerPortalPort};
use app_domain::stalker_codec::{
    encode_stalker_query, resolve_create_link_url, resolve_custom_cmd, serde_stalker,
};
use app_domain::value_objects::{MacAddress, MediaUrl, PortalUrl};
use app_domain::vod::{
    parse_vod_item_value_with_base, CatalogPage, CatalogQuery, Category, Episode, MediaFile, Season,
};
use async_trait::async_trait;
use futures::stream::{self, StreamExt};
use rand::RngCore;
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, COOKIE, USER_AGENT};
use reqwest::{redirect, Client, Response};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_json::Value;
use sha1::{Digest, Sha1};
use tokio::sync::Mutex;

use crate::media_downloader::{build_media_clients_with_headers, is_loopback_host};

const PORTAL_TIMEOUT_SECS: u64 = 30;
const MAX_PORTAL_BODY_BYTES: usize = 8 * 1024 * 1024;
const MAX_PAGINATION_PAGES: u32 = 300;
const VOD_PAGE_FETCH_CONCURRENCY: usize = 4;
const VOD_MAX_PAGE_ITEMS: &str = "100";

struct SessionState {
    token: Option<SecretString>,
    epoch: u64,
}

/// Dual-transport HTTP adapter keeping portal credentials isolated from media redirects.
pub struct StalkerHttpAdapter {
    portal_url: PortalUrl,
    mac: MacAddress,
    device_profile: DeviceProfile,
    device_secrets: DeviceSecrets,
    portal_client: Client,
    media_client: Client,
    loopback_media_client: Client,
    session: Arc<Mutex<SessionState>>,
    reauth_lock: Arc<Mutex<()>>,
    stored_creds: Arc<Mutex<Option<(String, SecretString)>>>,
}

impl StalkerHttpAdapter {
    pub fn new(portal_url: PortalUrl, mac: MacAddress) -> Result<Self, DomainError> {
        Self::with_identity(
            portal_url,
            mac,
            DeviceProfile::default(),
            DeviceSecrets::default(),
        )
    }

    pub fn with_identity(
        portal_url: PortalUrl,
        mac: MacAddress,
        device_profile: DeviceProfile,
        device_secrets: DeviceSecrets,
    ) -> Result<Self, DomainError> {
        device_profile.validate()?;
        device_secrets.validate()?;

        let mut portal_headers = HeaderMap::new();
        let ua =
            HeaderValue::from_str(device_profile.effective_portal_user_agent()).map_err(|_| {
                DomainError::InvalidProviderSetting("invalid portal User-Agent".to_owned())
            })?;
        let x_ua =
            HeaderValue::from_str(device_profile.effective_x_user_agent()).map_err(|_| {
                DomainError::InvalidProviderSetting("invalid portal X-User-Agent".to_owned())
            })?;
        portal_headers.insert(USER_AGENT, ua);
        portal_headers.insert("X-User-Agent", x_ua);

        // INVARIANT: Portal client MUST never follow redirects to prevent cookie/token exfiltration.
        let mut portal_builder = Client::builder()
            .redirect(redirect::Policy::none())
            .timeout(Duration::from_secs(PORTAL_TIMEOUT_SECS))
            .default_headers(portal_headers)
            .cookie_store(true);
        if matches!(
            portal_url.as_url().host_str(),
            Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
        ) {
            portal_builder = portal_builder.no_proxy();
        }
        let portal_client = portal_builder
            .build()
            .map_err(|e| DomainError::Network(format!("portal client init failed: {e}")))?;

        let (media_client, loopback_media_client) = build_media_clients_with_headers(
            device_profile.effective_media_user_agent(),
            device_profile.media_referer.as_ref(),
        )?;

        Ok(Self {
            portal_url,
            mac,
            device_profile,
            device_secrets,
            portal_client,
            media_client,
            loopback_media_client,
            session: Arc::new(Mutex::new(SessionState {
                token: None,
                epoch: 0,
            })),
            reauth_lock: Arc::new(Mutex::new(())),
            stored_creds: Arc::new(Mutex::new(None)),
        })
    }

    #[must_use]
    pub fn media_client_for(&self, url: &MediaUrl) -> &Client {
        if is_loopback_host(url) {
            &self.loopback_media_client
        } else {
            &self.media_client
        }
    }

    #[must_use]
    pub fn clone_media_clients(&self) -> (Client, Client) {
        (
            self.media_client.clone(),
            self.loopback_media_client.clone(),
        )
    }

    fn build_request_url(&self, params: &[(&str, &str)]) -> String {
        let query = encode_stalker_query(params);
        format!("{}?{query}", self.portal_url.as_str())
    }

    fn mac_cookie_header(&self) -> Result<HeaderValue, DomainError> {
        let value = format!(
            "mac={}; stb_lang={}; timezone={}",
            self.mac.expose(),
            self.device_profile.effective_stb_lang(),
            self.device_profile.effective_timezone(),
        );
        HeaderValue::from_str(&value)
            .map_err(|_| DomainError::InvalidProviderSetting("invalid cookie header".to_owned()))
    }

    fn redact(&self, text: &str, token: Option<&SecretString>) -> String {
        let mut out = text.replace(self.mac.expose(), "[REDACTED]");
        out = self.device_secrets.redact(&out);
        if let Some(tok) = token {
            out = out.replace(tok.expose_secret(), "[REDACTED]");
        }
        out
    }

    async fn snapshot_session(&self) -> (Option<SecretString>, u64) {
        let guard = self.session.lock().await;
        (guard.token.clone(), guard.epoch)
    }

    async fn send_portal_get(
        &self,
        params: &[(&str, &str)],
        bearer: Option<&SecretString>,
    ) -> Result<String, DomainError> {
        let url = self.build_request_url(params);
        let mut req = self
            .portal_client
            .get(&url)
            .header(COOKIE, self.mac_cookie_header()?);

        if let Some(token) = bearer {
            let auth = format!("Bearer {}", token.expose_secret());
            if let Ok(val) = HeaderValue::from_str(&auth) {
                req = req.header(AUTHORIZATION, val);
            }
        }

        let resp = req
            .send()
            .await
            .map_err(|e| DomainError::Network(self.redact(&e.to_string(), bearer)))?;

        let status = resp.status();
        if status.is_redirection() {
            return Err(DomainError::PortalRedirected {
                status: status.as_u16(),
            });
        }
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(DomainError::Unauthorized);
        }
        if !status.is_success() {
            return Err(DomainError::Network(format!("HTTP {}", status.as_u16())));
        }

        let bytes = read_capped_bytes(resp, MAX_PORTAL_BODY_BYTES).await?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if text.to_ascii_lowercase().contains("authorization failed") {
            return Err(DomainError::Unauthorized);
        }
        Ok(text)
    }

    /// Executes an authenticated portal call with single-flight 1x auto-rehandshake on 401.
    async fn call_with_reauth(&self, params: &[(&str, &str)]) -> Result<Value, DomainError> {
        let (tok, epoch) = self.snapshot_session().await;
        match self.send_portal_get(params, tok.as_ref()).await {
            Ok(body) => extract_js_value(&body),
            Err(DomainError::Unauthorized) => {
                // WHY: Serialize concurrent 401s so only one task triggers stb/handshake.
                let reauth_guard = self.reauth_lock.lock().await;
                let (current_tok, current_epoch) = self.snapshot_session().await;
                let fresh_tok = if current_epoch == epoch {
                    let _ = self.handshake().await?;
                    let creds = self.stored_creds.lock().await.clone();
                    let (user, pass) = match creds {
                        Some((u, p)) => (Some(u), Some(p)),
                        None => (None, None),
                    };
                    let _ = self.verify_profile(user, pass).await?;
                    let mut guard = self.session.lock().await;
                    guard.epoch = guard.epoch.saturating_add(1);
                    guard.token.clone()
                } else {
                    current_tok
                };
                drop(reauth_guard);

                let body = self.send_portal_get(params, fresh_tok.as_ref()).await?;
                extract_js_value(&body)
            }
            Err(err) => Err(err),
        }
    }

    async fn fetch_profile(&self, auth_second_step: &str) -> Result<Value, DomainError> {
        let dp = &self.device_profile;
        let ds = &self.device_secrets;
        let metrics = build_metrics_json(&self.mac, dp, ds);
        let prehash = mac_prehash(&self.mac);
        let hd = if dp.hd { "1" } else { "0" };

        let mut params = vec![
            ("type", "stb"),
            ("action", "get_profile"),
            ("hd", hd),
            ("auth_second_step", auth_second_step),
            ("num_banks", dp.effective_num_banks()),
            ("stb_type", dp.effective_stb_type()),
            ("client_type", dp.effective_client_type()),
            ("video_out", dp.effective_video_out()),
            ("ver", dp.effective_firmware_ver()),
            ("hw_version", dp.effective_hw_version()),
            ("image_version", dp.effective_image_version()),
            ("prehash", prehash.as_str()),
            ("metrics", metrics.as_str()),
        ];
        // INVARIANT: Omit unset optional identity fields; fake IDs break locked portals.
        if let Some(sn) = ds.serial_number.as_ref() {
            params.push(("sn", sn.expose_secret()));
        }
        if let Some(did) = ds.device_id.as_ref() {
            params.push(("device_id", did.expose_secret()));
        }
        if let Some(did2) = ds.device_id2.as_ref() {
            params.push(("device_id2", did2.expose_secret()));
        }
        if let Some(sig) = ds.signature.as_ref() {
            params.push(("signature", sig.expose_secret()));
        }
        if let Some(hw2) = dp.hw_version_2.as_deref() {
            params.push(("hw_version_2", hw2));
        }
        if let Some(api_sig) = dp.api_signature.as_deref() {
            params.push(("api_signature", api_sig));
        }

        let (tok, _) = self.snapshot_session().await;
        let body = self.send_portal_get(&params, tok.as_ref()).await?;
        extract_js_value(&body)
    }

    async fn fetch_vod_page(
        &self,
        base_params: &[(&str, &str)],
        page: u32,
    ) -> Result<(u64, Vec<Value>), DomainError> {
        let page_str = page.to_string();
        let mut params = base_params.to_vec();
        params.push(("max_page_items", VOD_MAX_PAGE_ITEMS));
        params.push(("p", page_str.as_str()));

        let js = self.call_with_reauth(&params).await?;
        let total_items = parse_json_u64(js.get("total_items")).unwrap_or(0);
        let data = js
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok((total_items, data))
    }

    async fn fetch_all_vod_rows(
        &self,
        base_params: &[(&str, &str)],
    ) -> Result<Vec<Value>, DomainError> {
        let (total_items, first_page) = self.fetch_vod_page(base_params, 1).await?;
        let page1_len = first_page.len();
        let mut seen_ids = HashSet::new();
        let mut rows = Vec::new();
        for item in first_page {
            if let Some(id) = item.get("id").map(json_id_string) {
                if seen_ids.insert(id) {
                    rows.push(item);
                }
            }
        }
        if total_items == 0 || page1_len == 0 || rows.len() as u64 >= total_items {
            return Ok(rows);
        }

        // Compute remaining page count from actual page 1 size (portals often clamp to 14/page).
        let remaining_items = total_items.saturating_sub(page1_len as u64);
        let remaining_pages = remaining_items.div_ceil(page1_len as u64);
        let total_pages = 1_u64.saturating_add(remaining_pages);
        if total_pages > u64::from(MAX_PAGINATION_PAGES) {
            return Err(DomainError::IncompleteCatalog(
                "exceeded pagination safety cap".to_owned(),
            ));
        }
        let last_page = u32::try_from(total_pages).unwrap_or(MAX_PAGINATION_PAGES);
        let fetched = stream::iter(2..=last_page)
            .map(|page| async move {
                let (_, data) = self.fetch_vod_page(base_params, page).await?;
                Ok::<(u32, Vec<Value>), DomainError>((page, data))
            })
            .buffer_unordered(VOD_PAGE_FETCH_CONCURRENCY)
            .collect::<Vec<_>>()
            .await;

        let mut ordered = Vec::with_capacity(fetched.len());
        for res in fetched {
            ordered.push(res?);
        }
        ordered.sort_by_key(|(page, _)| *page);
        merge_ordered_vod_pages(&mut rows, &mut seen_ids, total_items, ordered)?;
        Ok(rows)
    }

    fn check_profile_block(js: &Value) -> Result<(), DomainError> {
        if let Some(msg) = js
            .get("block_msg")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Err(DomainError::ProfileRefused(msg.to_owned()));
        }
        Ok(())
    }

    fn profile_requires_auth(js: &Value) -> bool {
        match js.get("status") {
            Some(Value::String(s)) => s.trim() == "2",
            Some(Value::Number(n)) => n.as_i64() == Some(2),
            _ => false,
        }
    }
}

fn merge_ordered_vod_pages(
    rows: &mut Vec<Value>,
    seen_ids: &mut HashSet<String>,
    total_items: u64,
    ordered: Vec<(u32, Vec<Value>)>,
) -> Result<(), DomainError> {
    for (_, data) in ordered {
        if data.is_empty() {
            if total_items > rows.len() as u64 {
                return Err(DomainError::IncompleteCatalog(format!(
                    "server reported {total_items} items, stopped at {}",
                    rows.len()
                )));
            }
            break;
        }
        let mut added_this_page = 0_usize;
        for item in data {
            if let Some(id) = item.get("id").map(json_id_string) {
                if seen_ids.insert(id) {
                    rows.push(item);
                    added_this_page += 1;
                }
            }
        }
        if added_this_page == 0 {
            return Err(DomainError::IncompleteCatalog(
                "pagination stalled with zero new unique items".to_owned(),
            ));
        }
        if rows.len() as u64 >= total_items {
            break;
        }
    }
    Ok(())
}

async fn read_capped_bytes(mut resp: Response, limit: usize) -> Result<Vec<u8>, DomainError> {
    if let Some(len) = resp.content_length() {
        if usize::try_from(len).is_ok_and(|n| n > limit) {
            return Err(DomainError::ResponseTooLarge {
                limit_bytes: limit as u64,
            });
        }
    }

    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| DomainError::Network(format!("stream read failed: {e}")))?
    {
        if buf.len().saturating_add(chunk.len()) > limit {
            return Err(DomainError::ResponseTooLarge {
                limit_bytes: limit as u64,
            });
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

fn extract_js_value(body: &str) -> Result<Value, DomainError> {
    let root: Value = serde_json::from_str(body)
        .map_err(|e| DomainError::Protocol(format!("invalid portal JSON: {e}")))?;
    root.get("js")
        .cloned()
        .ok_or_else(|| DomainError::Protocol("portal JSON missing 'js' envelope".to_owned()))
}

fn parse_json_u64(val: Option<&Value>) -> Option<u64> {
    match val {
        Some(Value::Number(n)) => n.as_u64(),
        Some(Value::String(s)) => s.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn json_id_string(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn parse_leading_digits(val: Option<&Value>) -> Option<u32> {
    let raw = match val {
        Some(Value::Number(n)) => return n.as_u64().and_then(|v| u32::try_from(v).ok()),
        Some(Value::String(s)) => s.trim(),
        _ => return None,
    };
    let digits: String = raw
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse::<u32>().ok().filter(|&n| n > 0)
}

fn mac_prehash(mac: &MacAddress) -> String {
    let mut hasher = Sha1::new();
    hasher.update(mac.expose().as_bytes());
    hex::encode(hasher.finalize())
}

fn build_metrics_json(mac: &MacAddress, dp: &DeviceProfile, ds: &DeviceSecrets) -> String {
    let mut raw = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut raw);
    let nonce = hex::encode(raw);
    let mut map = serde_json::Map::new();
    map.insert("mac".to_owned(), Value::String(mac.expose().to_owned()));
    map.insert(
        "model".to_owned(),
        Value::String(dp.effective_stb_type().to_owned()),
    );
    map.insert(
        "type".to_owned(),
        Value::String(dp.effective_client_type().to_owned()),
    );
    map.insert("random".to_owned(), Value::String(nonce));
    if let Some(sn) = ds.serial_number.as_ref() {
        map.insert(
            "sn".to_owned(),
            Value::String(sn.expose_secret().to_owned()),
        );
    }
    if let Some(did) = ds.device_id.as_ref() {
        map.insert(
            "uid".to_owned(),
            Value::String(did.expose_secret().to_owned()),
        );
    }
    Value::Object(map).to_string()
}

#[derive(Debug, Deserialize)]
struct RawCategory {
    #[serde(deserialize_with = "serde_stalker::deserialize_id")]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    alias: String,
    #[serde(default, deserialize_with = "serde_stalker::deserialize_flag")]
    censored: bool,
}

#[derive(Debug, Deserialize)]
struct RawHierarchyRow {
    #[serde(deserialize_with = "serde_stalker::deserialize_id")]
    id: String,
    #[serde(default)]
    video_id: Option<Value>,
    #[serde(default)]
    series_id: Option<Value>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    cmd: String,
    #[serde(default)]
    protocol: String,
    #[serde(default)]
    file_type: Option<String>,
    #[serde(default, deserialize_with = "serde_stalker::deserialize_flag")]
    is_season: bool,
    #[serde(default, deserialize_with = "serde_stalker::deserialize_flag")]
    is_episode: bool,
    #[serde(default, deserialize_with = "serde_stalker::deserialize_flag")]
    is_file: bool,
    #[serde(default)]
    season_number: Option<Value>,
    #[serde(default)]
    series_number: Option<Value>,
    #[serde(default)]
    episode_num: Option<Value>,
}

#[async_trait]
impl StalkerPortalPort for StalkerHttpAdapter {
    async fn probe_reachability(&self) -> Result<(), DomainError> {
        let url = self.build_request_url(&[("type", "itv"), ("action", "get_genres")]);
        let resp = self
            .portal_client
            .get(&url)
            .header(COOKIE, self.mac_cookie_header()?)
            .send()
            .await
            .map_err(|e| DomainError::Network(self.redact(&e.to_string(), None)))?;
        let status = resp.status();
        if status.is_redirection() {
            return Err(DomainError::PortalRedirected {
                status: status.as_u16(),
            });
        }
        if status.is_server_error() {
            return Err(DomainError::Network(format!("HTTP {}", status.as_u16())));
        }
        Ok(())
    }

    async fn handshake(&self) -> Result<HandshakeInfo, DomainError> {
        if let Ok(body) = self
            .send_portal_get(&[("type", "itv"), ("action", "get_genres")], None)
            .await
        {
            if extract_js_value(&body).is_ok() {
                return Ok(HandshakeInfo {
                    cookie_only: true,
                    token_present: false,
                });
            }
        }

        let prehash = mac_prehash(&self.mac);
        let body = self
            .send_portal_get(
                &[
                    ("type", "stb"),
                    ("action", "handshake"),
                    ("token", ""),
                    ("prehash", prehash.as_str()),
                ],
                None,
            )
            .await?;
        let js = extract_js_value(&body)?;
        let token = js
            .get("token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(DomainError::Unauthorized)?;
        self.session.lock().await.token = Some(SecretString::from(token.to_owned()));

        Ok(HandshakeInfo {
            cookie_only: false,
            token_present: true,
        })
    }

    async fn verify_profile(
        &self,
        username: Option<String>,
        password: Option<SecretString>,
    ) -> Result<ProfileOutcome, DomainError> {
        let js = self.fetch_profile("0").await?;
        Self::check_profile_block(&js)?;
        if !Self::profile_requires_auth(&js) {
            return Ok(ProfileOutcome {
                requires_second_step: false,
            });
        }

        let (Some(login), Some(pass)) = (username, password) else {
            return Err(DomainError::RequiresAccountAuth);
        };
        let (tok, _) = self.snapshot_session().await;
        let auth_body = self
            .send_portal_get(
                &[
                    ("type", "stb"),
                    ("action", "do_auth"),
                    ("login", login.as_str()),
                    ("password", pass.expose_secret()),
                    ("device_id", ""),
                    ("device_id2", ""),
                ],
                tok.as_ref(),
            )
            .await?;
        let auth_js = extract_js_value(&auth_body)?;
        let accepted = match auth_js {
            Value::Bool(b) => b,
            Value::Number(n) => n.as_i64().is_some_and(|v| v != 0),
            Value::String(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true"),
            _ => false,
        };
        if !accepted {
            return Err(DomainError::Unauthorized);
        }

        let second_js = self.fetch_profile("1").await?;
        Self::check_profile_block(&second_js)?;
        if Self::profile_requires_auth(&second_js) {
            return Err(DomainError::Unauthorized);
        }
        *self.stored_creds.lock().await = Some((login, pass));

        Ok(ProfileOutcome {
            requires_second_step: true,
        })
    }

    async fn list_categories(&self) -> Result<Vec<Category>, DomainError> {
        let js = self
            .call_with_reauth(&[("type", "vod"), ("action", "get_categories")])
            .await?;
        let items = js.as_array().cloned().unwrap_or_default();
        Ok(items
            .into_iter()
            .filter_map(|v| serde_json::from_value::<RawCategory>(v).ok())
            .map(|r| Category {
                id: r.id,
                title: r.title,
                alias: r.alias,
                censored: r.censored,
            })
            .collect())
    }

    async fn get_catalog_page(&self, query: CatalogQuery) -> Result<CatalogPage, DomainError> {
        let page = query.page.max(1);
        let page_size = query.page_size.clamp(1, 100);
        let page_str = page.to_string();
        let size_str = page_size.to_string();
        let mut params = vec![
            ("type", "vod"),
            ("action", "get_ordered_list"),
            ("p", page_str.as_str()),
            ("max_page_items", size_str.as_str()),
            ("sortby", query.sort.field.sortby_param()),
            ("category", query.category_id.as_str()),
            ("genre", query.genre_id.as_str()),
        ];
        if let Some(q) = query.search.as_deref().filter(|s| !s.trim().is_empty()) {
            params.push(("search", q));
        }

        let js = self.call_with_reauth(&params).await?;
        let total_items = parse_json_u64(js.get("total_items")).unwrap_or(0);
        let items: Vec<_> = js
            .get("data")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| parse_vod_item_value_with_base(v, Some(&self.portal_url)))
                    .collect()
            })
            .unwrap_or_default();
        let effective_page_size = parse_json_u64(js.get("max_page_items"))
            .filter(|&n| n > 0)
            .unwrap_or(u64::from(page_size));
        let loaded_so_far = u64::from(page - 1) * effective_page_size + items.len() as u64;
        let has_more = loaded_so_far < total_items && !items.is_empty();

        Ok(CatalogPage {
            items,
            total_items,
            page,
            page_size,
            has_more,
        })
    }

    async fn list_seasons(&self, vod_id: String) -> Result<Vec<Season>, DomainError> {
        let rows = self
            .fetch_all_vod_rows(&[
                ("type", "vod"),
                ("action", "get_ordered_list"),
                ("movie_id", vod_id.as_str()),
                ("season_id", "0"),
                ("episode_id", "0"),
            ])
            .await?;
        let mut seasons = Vec::new();
        for row in rows {
            let Ok(raw) = serde_json::from_value::<RawHierarchyRow>(row) else {
                continue;
            };
            if !raw.is_season {
                continue;
            }
            let Some(number) = parse_leading_digits(raw.season_number.as_ref()) else {
                continue;
            };
            let video_id = raw
                .video_id
                .as_ref()
                .map(json_id_string)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| vod_id.clone());
            seasons.push(Season {
                id: raw.id,
                video_id,
                name: raw.name,
                number,
            });
        }
        seasons.sort_by_key(|s| s.number);
        Ok(seasons)
    }

    async fn list_episodes(
        &self,
        video_id: String,
        season_id: String,
    ) -> Result<Vec<Episode>, DomainError> {
        let rows = self
            .fetch_all_vod_rows(&[
                ("type", "vod"),
                ("action", "get_ordered_list"),
                ("movie_id", video_id.as_str()),
                ("season_id", season_id.as_str()),
                ("episode_id", "0"),
            ])
            .await?;
        let mut episodes = Vec::new();
        let mut seen_numbers = HashSet::new();
        for row in rows {
            let Ok(raw) = serde_json::from_value::<RawHierarchyRow>(row) else {
                continue;
            };
            if !raw.is_episode {
                continue;
            }
            let Some(number) = parse_leading_digits(raw.series_number.as_ref())
                .or_else(|| parse_leading_digits(raw.episode_num.as_ref()))
            else {
                continue;
            };
            if !seen_numbers.insert(number) {
                return Err(DomainError::DuplicateEpisode(number));
            }
            episodes.push(Episode {
                id: raw.id,
                video_id: video_id.clone(),
                season_id: season_id.clone(),
                number,
                name: raw.name,
                cmd: raw.cmd,
                protocol: raw.protocol,
            });
        }
        episodes.sort_by_key(|e| e.number);
        Ok(episodes)
    }

    async fn list_files(
        &self,
        video_id: String,
        season_id: String,
        episode_id: String,
    ) -> Result<Vec<MediaFile>, DomainError> {
        let rows = self
            .fetch_all_vod_rows(&[
                ("type", "vod"),
                ("action", "get_ordered_list"),
                ("movie_id", video_id.as_str()),
                ("season_id", season_id.as_str()),
                ("episode_id", episode_id.as_str()),
            ])
            .await?;
        let mut files = Vec::new();
        for row in rows {
            let Ok(raw) = serde_json::from_value::<RawHierarchyRow>(row) else {
                continue;
            };
            if !raw.is_file {
                continue;
            }
            let is_video = matches!(
                raw.file_type
                    .as_deref()
                    .map(str::trim)
                    .map(str::to_ascii_lowercase)
                    .as_deref(),
                None | Some("" | "video")
            );
            if !is_video {
                continue;
            }
            let row_vid = raw
                .video_id
                .as_ref()
                .map(json_id_string)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| video_id.clone());
            let row_episode = raw
                .series_id
                .as_ref()
                .map(json_id_string)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| episode_id.clone());
            if row_vid != video_id || row_episode != episode_id {
                continue;
            }
            files.push(MediaFile {
                id: raw.id,
                video_id: row_vid,
                series_id: row_episode,
                name: raw.name,
                cmd: raw.cmd,
                protocol: raw.protocol,
                quality: None,
            });
        }
        Ok(files)
    }

    async fn create_link(
        &self,
        source: MediaFile,
        episode_number: u32,
    ) -> Result<MediaUrl, DomainError> {
        let effective_cmd = resolve_custom_cmd(&source.protocol, &source.id)?.unwrap_or(source.cmd);
        let ep_str = episode_number.to_string();
        let js = self
            .call_with_reauth(&[
                ("type", "vod"),
                ("action", "create_link"),
                ("cmd", effective_cmd.as_str()),
                ("series", ep_str.as_str()),
                ("forced_storage", "0"),
                ("disable_ad", "0"),
                ("download", "0"),
            ])
            .await?;
        let returned = js.get("cmd").and_then(Value::as_str).ok_or_else(|| {
            DomainError::InvalidCreateLinkUrl("missing cmd in response".to_owned())
        })?;
        resolve_create_link_url(&self.portal_url, &effective_cmd, returned)
    }

    async fn create_link_with_subtitles(
        &self,
        source: MediaFile,
        episode_number: u32,
    ) -> Result<app_domain::subtitle::ResolvedMediaLink, DomainError> {
        let effective_cmd = resolve_custom_cmd(&source.protocol, &source.id)?.unwrap_or(source.cmd);
        let ep_str = episode_number.to_string();
        let js = self
            .call_with_reauth(&[
                ("type", "vod"),
                ("action", "create_link"),
                ("cmd", effective_cmd.as_str()),
                ("series", ep_str.as_str()),
                ("forced_storage", "0"),
                ("disable_ad", "0"),
                ("download", "0"),
            ])
            .await?;
        let returned = js.get("cmd").and_then(Value::as_str).ok_or_else(|| {
            DomainError::InvalidCreateLinkUrl("missing cmd in response".to_owned())
        })?;
        let url = resolve_create_link_url(&self.portal_url, &effective_cmd, returned)?;
        let subtitles = extract_sidecar_subtitles(&js);
        Ok(app_domain::subtitle::ResolvedMediaLink { url, subtitles })
    }
}

fn extract_sidecar_subtitles(js: &Value) -> Vec<app_domain::subtitle::ProviderSubtitleHint> {
    let raw_list = js
        .get("subtitles")
        .or_else(|| js.get("subtitle"))
        .or_else(|| js.get("subs"))
        .and_then(Value::as_array);
    let Some(items) = raw_list else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(url_str) = item
            .get("url")
            .or_else(|| item.get("file"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Ok(url) = MediaUrl::parse(url_str) else {
            continue;
        };
        let lang = item
            .get("lang")
            .or_else(|| item.get("language"))
            .and_then(Value::as_str)
            .and_then(|raw| app_domain::subtitle::SubtitleLanguage::parse(raw).ok())
            .unwrap_or_else(|| app_domain::subtitle::SubtitleLanguage::parse("und").expect("und"));
        let label = item
            .get("label")
            .or_else(|| item.get("title"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        out.push(app_domain::subtitle::ProviderSubtitleHint {
            url,
            language: lang,
            label,
        });
    }
    out
}

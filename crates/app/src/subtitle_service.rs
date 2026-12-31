//! WHAT: Non-fatal subtitle coordinator (sidecars, `OpenSubtitles` 3-tier cascade, 24h cache).
//! WHY:  Embeds VLC-toggleable soft subtitles safely without ever failing a video download.
//! FLOW: `SubtitlePolicy` + raw video -> hash/ID/title lookup -> UTF-8 normalized temp files.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use app_domain::device_profile::SecretPatch;
use app_domain::error::DomainError;
use app_domain::ports::{
    SecretStorePort, SettingsStorePort, SubtitleFetcherPort, SubtitleProviderPort,
};
use app_domain::subtitle::{
    compute_movie_hash, normalize_subtitle_to_utf8, rank_subtitle_candidates, sanitize_track_title,
    ExternalSubtitleInput, OpenSubtitlesStatus, ProviderSubtitleHint, StreamSubtitleInfo,
    SubtitleCandidate, SubtitleLanguage, SubtitlePolicy, SubtitleSearchQuery, SubtitleSettings,
    MAX_SUBTITLE_BYTES, MOVIE_HASH_CHUNK_BYTES,
};
use jiff::{SignedDuration, Timestamp};
use secrecy::SecretString;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::sync::CancellationToken;

pub const INTEGRATION_OPENSUBTITLES: &str = "opensubtitles";
pub const SECRET_API_KEY: &str = "api_key";
pub const SECRET_PASSWORD: &str = "password";
const CACHE_TTL_SECS: i64 = 86_400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleVideoMeta {
    pub title: String,
    pub year: Option<u16>,
    pub is_episode: bool,
    pub season_number: Option<u32>,
    pub episode_number: Option<u32>,
    pub imdb_id: Option<String>,
    pub tmdb_id: Option<u64>,
}

pub struct SubtitleService {
    provider: Arc<dyn SubtitleProviderPort>,
    settings_store: Arc<dyn SettingsStorePort>,
    secrets: Arc<dyn SecretStorePort>,
    fetcher: Arc<dyn SubtitleFetcherPort>,
}

impl SubtitleService {
    #[must_use]
    pub fn new(
        provider: Arc<dyn SubtitleProviderPort>,
        settings_store: Arc<dyn SettingsStorePort>,
        secrets: Arc<dyn SecretStorePort>,
        fetcher: Arc<dyn SubtitleFetcherPort>,
    ) -> Self {
        Self {
            provider,
            settings_store,
            secrets,
            fetcher,
        }
    }

    pub async fn load_settings(&self) -> Result<SubtitleSettings, DomainError> {
        let mut settings = self.settings_store.load_subtitle_settings().await?;
        settings.opensubtitles_has_api_key = self
            .secrets
            .get_integration_secret(INTEGRATION_OPENSUBTITLES, SECRET_API_KEY)
            .await?
            .is_some();
        settings.opensubtitles_has_password = self
            .secrets
            .get_integration_secret(INTEGRATION_OPENSUBTITLES, SECRET_PASSWORD)
            .await?
            .is_some();
        Ok(settings)
    }

    /// Saves non-secret settings and applies tri-state vault patches with DB-failure rollback.
    pub async fn save_settings(
        &self,
        settings: &SubtitleSettings,
        api_key_patch: SecretPatch,
        password_patch: SecretPatch,
    ) -> Result<SubtitleSettings, DomainError> {
        let prev_key = if matches!(api_key_patch, SecretPatch::Keep) {
            None
        } else {
            Some(
                self.secrets
                    .get_integration_secret(INTEGRATION_OPENSUBTITLES, SECRET_API_KEY)
                    .await?,
            )
        };
        let prev_pass = if matches!(password_patch, SecretPatch::Keep) {
            None
        } else {
            Some(
                self.secrets
                    .get_integration_secret(INTEGRATION_OPENSUBTITLES, SECRET_PASSWORD)
                    .await?,
            )
        };

        let mut next = settings.clone();
        self.apply_vault_patch(SECRET_API_KEY, &api_key_patch)
            .await?;
        if let Err(err) = self
            .apply_vault_patch(SECRET_PASSWORD, &password_patch)
            .await
        {
            self.restore_opt(SECRET_API_KEY, prev_key.as_ref()).await;
            return Err(err);
        }
        next.opensubtitles_has_api_key = self
            .secrets
            .get_integration_secret(INTEGRATION_OPENSUBTITLES, SECRET_API_KEY)
            .await?
            .is_some();
        next.opensubtitles_has_password = self
            .secrets
            .get_integration_secret(INTEGRATION_OPENSUBTITLES, SECRET_PASSWORD)
            .await?
            .is_some();

        if let Err(err) = self.settings_store.save_subtitle_settings(&next).await {
            self.restore_opt(SECRET_API_KEY, prev_key.as_ref()).await;
            self.restore_opt(SECRET_PASSWORD, prev_pass.as_ref()).await;
            return Err(err);
        }
        Ok(next)
    }

    async fn apply_vault_patch(&self, field: &str, patch: &SecretPatch) -> Result<(), DomainError> {
        match patch {
            SecretPatch::Keep => Ok(()),
            SecretPatch::Replace(val) => {
                self.secrets
                    .set_integration_secret(INTEGRATION_OPENSUBTITLES, field, val)
                    .await
            }
            SecretPatch::Clear => {
                self.secrets
                    .delete_integration_secret(INTEGRATION_OPENSUBTITLES, field)
                    .await
            }
        }
    }

    async fn restore_opt(&self, field: &str, snapshot: Option<&Option<SecretString>>) {
        let Some(entry) = snapshot else {
            return;
        };
        match entry {
            Some(secret) => {
                let _ = self
                    .secrets
                    .set_integration_secret(INTEGRATION_OPENSUBTITLES, field, secret)
                    .await;
            }
            None => {
                let _ = self
                    .secrets
                    .delete_integration_secret(INTEGRATION_OPENSUBTITLES, field)
                    .await;
            }
        }
    }

    pub async fn test_opensubtitles(
        &self,
        api_key_override: Option<SecretString>,
        username_override: Option<String>,
        password_override: Option<SecretString>,
    ) -> Result<OpenSubtitlesStatus, DomainError> {
        let settings = self.settings_store.load_subtitle_settings().await?;
        let has_override = api_key_override.is_some()
            || username_override.is_some()
            || password_override.is_some();
        let api_key = match api_key_override {
            Some(k) => k,
            None => self
                .secrets
                .get_integration_secret(INTEGRATION_OPENSUBTITLES, SECRET_API_KEY)
                .await?
                .ok_or_else(|| {
                    DomainError::SubtitleProvider("OpenSubtitles API key not configured".to_owned())
                })?,
        };
        let username = username_override.or(settings.opensubtitles_username.clone());
        let password = match password_override {
            Some(p) => Some(p),
            None => {
                self.secrets
                    .get_integration_secret(INTEGRATION_OPENSUBTITLES, SECRET_PASSWORD)
                    .await?
            }
        };

        let status = self
            .provider
            .test_connection(&api_key, username, password)
            .await?;
        if !has_override && (status.remaining_quota.is_some() || status.reset_at.is_some()) {
            let mut updated = settings;
            if status.remaining_quota.is_some() {
                updated.opensubtitles_remaining_quota = status.remaining_quota;
            }
            if status.reset_at.is_some() {
                updated
                    .opensubtitles_quota_reset_at
                    .clone_from(&status.reset_at);
            }
            let _ = self.settings_store.save_subtitle_settings(&updated).await;
        }
        Ok(status)
    }

    #[must_use]
    pub async fn default_settings_or_fallback(&self) -> SubtitleSettings {
        self.settings_store
            .load_subtitle_settings()
            .await
            .unwrap_or_default()
    }

    /// Resolves sidecar and `OpenSubtitles` tracks non-fatally (returns tracks + warnings).
    #[allow(clippy::too_many_arguments)]
    pub async fn resolve_subtitles_for_video(
        &self,
        raw_video: &Path,
        sub_dir: &Path,
        policy: SubtitlePolicy,
        requested_langs: &[SubtitleLanguage],
        meta: &SubtitleVideoMeta,
        embedded_subs: &[StreamSubtitleInfo],
        sidecars: &[ProviderSubtitleHint],
        offset_ms: i64,
        cancel: &CancellationToken,
    ) -> (Vec<ExternalSubtitleInput>, Vec<String>) {
        self.resolve_subtitles_with_covered_langs(
            raw_video,
            sub_dir,
            policy,
            requested_langs,
            meta,
            embedded_subs,
            sidecars,
            &[],
            offset_ms,
            cancel,
        )
        .await
    }

    /// Resolves sidecar and `OpenSubtitles` tracks while treating `extra_covered_langs` as already supplied.
    #[allow(clippy::too_many_arguments)]
    pub async fn resolve_subtitles_with_covered_langs(
        &self,
        raw_video: &Path,
        sub_dir: &Path,
        policy: SubtitlePolicy,
        requested_langs: &[SubtitleLanguage],
        meta: &SubtitleVideoMeta,
        embedded_subs: &[StreamSubtitleInfo],
        sidecars: &[ProviderSubtitleHint],
        extra_covered_langs: &[String],
        offset_ms: i64,
        cancel: &CancellationToken,
    ) -> (Vec<ExternalSubtitleInput>, Vec<String>) {
        if policy == SubtitlePolicy::Off {
            return (Vec::new(), Vec::new());
        }
        let mut tracks = Vec::new();
        let mut warnings = Vec::new();
        let mut covered_langs = HashSet::<String>::new();

        for code in extra_covered_langs {
            if let Ok(lang) = SubtitleLanguage::parse(code) {
                covered_langs.insert(lang.iso639_2().to_owned());
            }
        }

        for sub in embedded_subs {
            if sub.is_mp4_text_convertible() {
                if let Some(lang) = sub
                    .language
                    .as_deref()
                    .and_then(|l| SubtitleLanguage::parse(l).ok())
                {
                    covered_langs.insert(lang.iso639_2().to_owned());
                }
            }
        }

        // Fetch provider sidecars first (credential-free).
        for (idx, hint) in sidecars.iter().enumerate() {
            match self
                .fetch_and_store_sidecar(sub_dir, idx, hint, offset_ms, cancel)
                .await
            {
                Ok(input) => {
                    covered_langs.insert(input.language.iso639_2().to_owned());
                    tracks.push(input);
                }
                Err(err) => warnings.push(format!("Sidecar subtitle skipped: {err}")),
            }
        }

        if policy == SubtitlePolicy::ProviderOnly {
            return (tracks, warnings);
        }

        let settings = match self.settings_store.load_subtitle_settings().await {
            Ok(s) => s,
            Err(err) => {
                warnings.push(format!("Subtitle settings unavailable: {err}"));
                return (tracks, warnings);
            }
        };
        if !settings.opensubtitles_enabled {
            return (tracks, warnings);
        }

        let preferred = if requested_langs.is_empty() {
            settings.preferred_languages.clone()
        } else {
            requested_langs.to_vec()
        };
        let target_langs: Vec<SubtitleLanguage> =
            if policy == SubtitlePolicy::FallbackToOpenSubtitles {
                preferred
                    .into_iter()
                    .filter(|l| !covered_langs.contains(l.iso639_2()))
                    .collect()
            } else {
                preferred
            };
        if target_langs.is_empty() {
            return (tracks, warnings);
        }

        self.resolve_from_opensubtitles(
            raw_video,
            sub_dir,
            &settings,
            &target_langs,
            meta,
            offset_ms,
            &mut tracks,
            &mut warnings,
        )
        .await;

        (tracks, warnings)
    }

    async fn fetch_and_store_sidecar(
        &self,
        sub_dir: &Path,
        idx: usize,
        hint: &ProviderSubtitleHint,
        offset_ms: i64,
        cancel: &CancellationToken,
    ) -> Result<ExternalSubtitleInput, DomainError> {
        let bytes = self
            .fetcher
            .fetch_bytes(&hint.url, MAX_SUBTITLE_BYTES, cancel.clone())
            .await?;
        let (fmt, utf8) = normalize_subtitle_to_utf8(&bytes, MAX_SUBTITLE_BYTES)?;
        tokio::fs::create_dir_all(sub_dir)
            .await
            .map_err(|e| DomainError::Storage(format!("create subtitle dir failed: {e}")))?;
        let out_path = sub_dir.join(format!(
            "sidecar_{idx}_{}.{}",
            hint.language.iso639_2(),
            fmt.extension()
        ));
        tokio::fs::write(&out_path, utf8.as_bytes())
            .await
            .map_err(|e| DomainError::Storage(format!("write sidecar failed: {e}")))?;
        let title = hint.label.as_deref().map_or_else(
            || format!("{} (Provider)", hint.language.display_name()),
            |l| sanitize_track_title(l, &hint.language),
        );
        Ok(ExternalSubtitleInput {
            path: out_path,
            language: hint.language.clone(),
            title,
            format: fmt,
            offset_ms,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_from_opensubtitles(
        &self,
        raw_video: &Path,
        sub_dir: &Path,
        settings: &SubtitleSettings,
        target_langs: &[SubtitleLanguage],
        meta: &SubtitleVideoMeta,
        offset_ms: i64,
        tracks: &mut Vec<ExternalSubtitleInput>,
        warnings: &mut Vec<String>,
    ) {
        let api_key = match self
            .secrets
            .get_integration_secret(INTEGRATION_OPENSUBTITLES, SECRET_API_KEY)
            .await
        {
            Ok(Some(k)) => k,
            Ok(None) => {
                warnings.push("OpenSubtitles enabled but API key is missing".to_owned());
                return;
            }
            Err(err) => {
                warnings.push(format!("OpenSubtitles vault read failed: {err}"));
                return;
            }
        };
        let password = self
            .secrets
            .get_integration_secret(INTEGRATION_OPENSUBTITLES, SECRET_PASSWORD)
            .await
            .ok()
            .flatten();
        let username = settings.opensubtitles_username.clone();

        let (moviehash, moviebytesize) = hash_video_file(raw_video).await;
        let query = SubtitleSearchQuery {
            moviehash,
            moviebytesize,
            imdb_id: meta.imdb_id.clone(),
            tmdb_id: meta.tmdb_id,
            title: Some(meta.title.clone()),
            year: meta.year,
            is_episode: meta.is_episode,
            season_number: meta.season_number,
            episode_number: meta.episode_number,
            languages: target_langs.to_vec(),
            exclude_hearing_impaired: settings.exclude_hearing_impaired,
            exclude_machine_translated: settings.exclude_machine_translated,
        };

        let candidates = match self
            .search_cascade_cached(
                &api_key,
                username.clone(),
                password.clone(),
                &query,
                warnings,
            )
            .await
        {
            Some(c) => rank_subtitle_candidates(c, &query),
            None => return,
        };

        let max_dls = usize::from(settings.max_opensubtitles_per_video.max(1));
        let mut downloaded_count = 0_usize;
        let mut used_langs = HashSet::<String>::new();

        for cand in candidates {
            if downloaded_count >= max_dls {
                break;
            }
            if !target_langs.contains(&cand.language)
                || !used_langs.insert(cand.language.iso639_2().to_owned())
            {
                continue;
            }
            match self
                .provider
                .download_subtitle(&api_key, username.clone(), password.clone(), cand.file_id)
                .await
            {
                Ok(dl) => {
                    if let Some(track) = self
                        .persist_and_build_track(sub_dir, settings, cand, dl, offset_ms, warnings)
                        .await
                    {
                        tracks.push(track);
                        downloaded_count += 1;
                    }
                }
                Err(err) => {
                    warnings.push(format!("OpenSubtitles download failed: {err}"));
                    break;
                }
            }
        }
    }

    async fn persist_and_build_track(
        &self,
        sub_dir: &Path,
        settings: &SubtitleSettings,
        cand: SubtitleCandidate,
        dl: app_domain::subtitle::DownloadedSubtitle,
        offset_ms: i64,
        warnings: &mut Vec<String>,
    ) -> Option<ExternalSubtitleInput> {
        if dl.remaining_quota.is_some() || dl.reset_at.is_some() {
            let mut updated = settings.clone();
            if dl.remaining_quota.is_some() {
                updated.opensubtitles_remaining_quota = dl.remaining_quota;
            }
            if dl.reset_at.is_some() {
                updated.opensubtitles_quota_reset_at = dl.reset_at;
            }
            let _ = self.settings_store.save_subtitle_settings(&updated).await;
        }
        let (fmt, utf8) = match normalize_subtitle_to_utf8(&dl.bytes, MAX_SUBTITLE_BYTES) {
            Ok(v) => v,
            Err(err) => {
                warnings.push(format!("Invalid subtitle skipped: {err}"));
                return None;
            }
        };
        if let Err(err) = tokio::fs::create_dir_all(sub_dir).await {
            warnings.push(format!("Create subtitle dir failed: {err}"));
            return None;
        }
        let path = sub_dir.join(format!(
            "os_{}_{}.{}",
            cand.file_id,
            cand.language.iso639_2(),
            fmt.extension()
        ));
        if let Err(err) = tokio::fs::write(&path, utf8.as_bytes()).await {
            warnings.push(format!("Write subtitle failed: {err}"));
            return None;
        }
        Some(ExternalSubtitleInput {
            path,
            title: format!("{} (OpenSubtitles)", cand.language.display_name()),
            language: cand.language,
            format: fmt,
            offset_ms,
        })
    }

    async fn search_cascade_cached(
        &self,
        api_key: &SecretString,
        username: Option<String>,
        password: Option<SecretString>,
        base: &SubtitleSearchQuery,
        warnings: &mut Vec<String>,
    ) -> Option<Vec<SubtitleCandidate>> {
        let langs_key: Vec<&str> = base
            .languages
            .iter()
            .map(SubtitleLanguage::iso639_2)
            .collect();
        let langs_joined = langs_key.join(",");

        let mut tiers = Vec::new();
        if let (Some(h), Some(sz)) = (&base.moviehash, base.moviebytesize) {
            tiers.push((
                format!("os:hash:{h}:{sz}:{langs_joined}"),
                SubtitleSearchQuery {
                    moviehash: Some(h.clone()),
                    moviebytesize: Some(sz),
                    imdb_id: None,
                    tmdb_id: None,
                    title: None,
                    year: None,
                    ..base.clone()
                },
            ));
        }
        if base.imdb_id.is_some() || base.tmdb_id.is_some() {
            tiers.push((
                format!(
                    "os:id:{:?}:{:?}:{:?}:{:?}:{langs_joined}",
                    base.imdb_id, base.tmdb_id, base.season_number, base.episode_number
                ),
                SubtitleSearchQuery {
                    moviehash: None,
                    moviebytesize: None,
                    title: None,
                    year: None,
                    ..base.clone()
                },
            ));
        }
        if base.title.is_some() {
            tiers.push((
                format!(
                    "os:title:{:?}:{:?}:{:?}:{:?}:{langs_joined}",
                    base.title, base.year, base.season_number, base.episode_number
                ),
                SubtitleSearchQuery {
                    moviehash: None,
                    moviebytesize: None,
                    imdb_id: None,
                    tmdb_id: None,
                    ..base.clone()
                },
            ));
        }

        for (cache_key, query) in tiers {
            let now = Timestamp::now();
            if let Ok(Some(json)) = self
                .settings_store
                .get_cached_subtitles(&cache_key, now)
                .await
            {
                if let Ok(cached) = serde_json::from_str::<Vec<SubtitleCandidate>>(&json) {
                    if !cached.is_empty() {
                        return Some(cached);
                    }
                    continue;
                }
            }
            match self
                .provider
                .search(api_key, username.clone(), password.clone(), query)
                .await
            {
                Ok(found) => {
                    if let Ok(serialized) = serde_json::to_string(&found) {
                        let expires = now + SignedDuration::from_secs(CACHE_TTL_SECS);
                        let _ = self
                            .settings_store
                            .put_cached_subtitles(&cache_key, &serialized, now, expires)
                            .await;
                    }
                    if !found.is_empty() {
                        return Some(found);
                    }
                }
                Err(err) => {
                    warnings.push(format!("OpenSubtitles search failed: {err}"));
                    return None;
                }
            }
        }
        None
    }
}

async fn hash_video_file(path: &Path) -> (Option<String>, Option<u64>) {
    let Ok(meta) = tokio::fs::metadata(path).await else {
        return (None, None);
    };
    let file_size = meta.len();
    if file_size < MOVIE_HASH_CHUNK_BYTES as u64 {
        return (None, None);
    }
    let Ok(mut f) = tokio::fs::File::open(path).await else {
        return (None, None);
    };
    let mut head = vec![0u8; MOVIE_HASH_CHUNK_BYTES];
    if f.read_exact(&mut head).await.is_err() {
        return (None, None);
    }
    let mut tail = vec![0u8; MOVIE_HASH_CHUNK_BYTES];
    #[allow(clippy::cast_possible_wrap)]
    let tail_offset = -(MOVIE_HASH_CHUNK_BYTES as i64);
    if f.seek(std::io::SeekFrom::End(tail_offset)).await.is_err()
        || f.read_exact(&mut tail).await.is_err()
    {
        return (None, None);
    }
    (compute_movie_hash(file_size, &head, &tail), Some(file_size))
}

//! WHAT: Pure subtitle domain models, encoding normalizer, ranking, and `FFmpeg` mux arg builder.
//! WHY:  Centralizes VLC-toggleable soft-subtitle rules with zero IO, BOM-first UTF-16, and SSRF guards.
//! FLOW: Raw subtitle bytes / metadata -> Validation & normalization -> Safe `FFmpeg` argument vector.

use std::cmp::Ordering;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use encoding_rs::Encoding;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::DomainError;
use crate::value_objects::MediaUrl;

pub const MAX_SUBTITLE_BYTES: usize = 10 * 1024 * 1024;
pub const MOVIE_HASH_CHUNK_BYTES: usize = 65_536;
const MAX_TRACK_TITLE_CHARS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputContainer {
    #[default]
    Mp4,
    Mkv,
}

impl OutputContainer {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
        }
    }

    #[must_use]
    pub const fn extension(self) -> &'static str {
        self.as_str()
    }

    #[must_use]
    pub const fn ffprobe_format(self) -> &'static str {
        match self {
            Self::Mp4 => "mov",
            Self::Mkv => "matroska",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4 (mov_text)",
            Self::Mkv => "MKV (Lossless)",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mp4" => Ok(Self::Mp4),
            "mkv" | "matroska" => Ok(Self::Mkv),
            other => Err(DomainError::InvalidProviderSetting(format!(
                "unsupported container '{other}' (expected mp4 or mkv)"
            ))),
        }
    }
}

impl fmt::Display for OutputContainer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitlePolicy {
    Off,
    ProviderOnly,
    #[default]
    FallbackToOpenSubtitles,
    ProviderAndOpenSubtitles,
}

impl SubtitlePolicy {
    pub const ALL: [Self; 4] = [
        Self::Off,
        Self::ProviderOnly,
        Self::FallbackToOpenSubtitles,
        Self::ProviderAndOpenSubtitles,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::ProviderOnly => "provider",
            Self::FallbackToOpenSubtitles => "fallback",
            Self::ProviderAndOpenSubtitles => "both",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::ProviderOnly => "Provider Only",
            Self::FallbackToOpenSubtitles => "Fallback to OpenSubtitles",
            Self::ProviderAndOpenSubtitles => "Provider + OpenSubtitles",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Ok(Self::Off),
            "provider" | "provider_only" => Ok(Self::ProviderOnly),
            "fallback" | "fallback_to_open_subtitles" => Ok(Self::FallbackToOpenSubtitles),
            "both" | "provider_and_open_subtitles" => Ok(Self::ProviderAndOpenSubtitles),
            other => Err(DomainError::InvalidProviderSetting(format!(
                "unsupported subtitle policy '{other}' (expected off|provider|fallback|both)"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleSource {
    ProviderEmbedded,
    ProviderSidecar,
    OpenSubtitles,
    LocalFile,
}

struct LangEntry {
    iso1: &'static str,
    iso2: &'static str,
    name: &'static str,
}

const KNOWN_LANGUAGES: &[LangEntry] = &[
    LangEntry {
        iso1: "en",
        iso2: "eng",
        name: "English",
    },
    LangEntry {
        iso1: "hi",
        iso2: "hin",
        name: "Hindi",
    },
    LangEntry {
        iso1: "es",
        iso2: "spa",
        name: "Spanish",
    },
    LangEntry {
        iso1: "fr",
        iso2: "fra",
        name: "French",
    },
    LangEntry {
        iso1: "de",
        iso2: "deu",
        name: "German",
    },
    LangEntry {
        iso1: "ar",
        iso2: "ara",
        name: "Arabic",
    },
    LangEntry {
        iso1: "ja",
        iso2: "jpn",
        name: "Japanese",
    },
    LangEntry {
        iso1: "ko",
        iso2: "kor",
        name: "Korean",
    },
    LangEntry {
        iso1: "zh",
        iso2: "zho",
        name: "Chinese",
    },
    LangEntry {
        iso1: "pt",
        iso2: "por",
        name: "Portuguese",
    },
    LangEntry {
        iso1: "ru",
        iso2: "rus",
        name: "Russian",
    },
    LangEntry {
        iso1: "it",
        iso2: "ita",
        name: "Italian",
    },
    LangEntry {
        iso1: "tr",
        iso2: "tur",
        name: "Turkish",
    },
    LangEntry {
        iso1: "nl",
        iso2: "nld",
        name: "Dutch",
    },
    LangEntry {
        iso1: "pl",
        iso2: "pol",
        name: "Polish",
    },
    LangEntry {
        iso1: "sv",
        iso2: "swe",
        name: "Swedish",
    },
    LangEntry {
        iso1: "da",
        iso2: "dan",
        name: "Danish",
    },
    LangEntry {
        iso1: "no",
        iso2: "nor",
        name: "Norwegian",
    },
    LangEntry {
        iso1: "fi",
        iso2: "fin",
        name: "Finnish",
    },
    LangEntry {
        iso1: "cs",
        iso2: "ces",
        name: "Czech",
    },
    LangEntry {
        iso1: "el",
        iso2: "ell",
        name: "Greek",
    },
    LangEntry {
        iso1: "he",
        iso2: "heb",
        name: "Hebrew",
    },
    LangEntry {
        iso1: "hu",
        iso2: "hun",
        name: "Hungarian",
    },
    LangEntry {
        iso1: "id",
        iso2: "ind",
        name: "Indonesian",
    },
    LangEntry {
        iso1: "ms",
        iso2: "msa",
        name: "Malay",
    },
    LangEntry {
        iso1: "ro",
        iso2: "ron",
        name: "Romanian",
    },
    LangEntry {
        iso1: "sk",
        iso2: "slk",
        name: "Slovak",
    },
    LangEntry {
        iso1: "th",
        iso2: "tha",
        name: "Thai",
    },
    LangEntry {
        iso1: "uk",
        iso2: "ukr",
        name: "Ukrainian",
    },
    LangEntry {
        iso1: "vi",
        iso2: "vie",
        name: "Vietnamese",
    },
    LangEntry {
        iso1: "fa",
        iso2: "fas",
        name: "Persian",
    },
    LangEntry {
        iso1: "bg",
        iso2: "bul",
        name: "Bulgarian",
    },
    LangEntry {
        iso1: "hr",
        iso2: "hrv",
        name: "Croatian",
    },
    LangEntry {
        iso1: "sr",
        iso2: "srp",
        name: "Serbian",
    },
    LangEntry {
        iso1: "ta",
        iso2: "tam",
        name: "Tamil",
    },
    LangEntry {
        iso1: "te",
        iso2: "tel",
        name: "Telugu",
    },
    LangEntry {
        iso1: "ml",
        iso2: "mal",
        name: "Malayalam",
    },
    LangEntry {
        iso1: "kn",
        iso2: "kan",
        name: "Kannada",
    },
    LangEntry {
        iso1: "mr",
        iso2: "mar",
        name: "Marathi",
    },
    LangEntry {
        iso1: "bn",
        iso2: "ben",
        name: "Bengali",
    },
    LangEntry {
        iso1: "gu",
        iso2: "guj",
        name: "Gujarati",
    },
    LangEntry {
        iso1: "pa",
        iso2: "pan",
        name: "Punjabi",
    },
    LangEntry {
        iso1: "ur",
        iso2: "urd",
        name: "Urdu",
    },
];

/// Bibliographic aliases seen in IPTV streams and `FFprobe` tags.
fn canonical_alias(code: &str) -> &str {
    match code {
        "fre" => "fra",
        "ger" => "deu",
        "chi" => "zho",
        "dut" => "nld",
        "cze" => "ces",
        "gre" => "ell",
        "may" => "msa",
        "rum" => "ron",
        "slo" => "slk",
        "per" => "fas",
        _ => code,
    }
}

/// Validated lowercase ASCII subtitle language code (`en`/`eng`, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SubtitleLanguage(String);

impl SubtitleLanguage {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let lower = raw.trim().to_ascii_lowercase();
        if !(2..=3).contains(&lower.len()) || !lower.bytes().all(|b| b.is_ascii_lowercase()) {
            return Err(DomainError::InvalidSubtitle(format!(
                "invalid language code '{raw}' (expected 2-3 ASCII letters)"
            )));
        }
        let canon = canonical_alias(&lower);
        if let Some(entry) = KNOWN_LANGUAGES
            .iter()
            .find(|e| e.iso1 == canon || e.iso2 == canon)
        {
            return Ok(Self(entry.iso2.to_owned()));
        }
        Ok(Self(canon.to_owned()))
    }

    #[must_use]
    pub fn iso639_2(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn opensubtitles_code(&self) -> &str {
        KNOWN_LANGUAGES
            .iter()
            .find(|e| e.iso2 == self.0)
            .map_or(self.0.as_str(), |e| e.iso1)
    }

    #[must_use]
    pub fn display_name(&self) -> &str {
        KNOWN_LANGUAGES
            .iter()
            .find(|e| e.iso2 == self.0)
            .map_or(self.0.as_str(), |e| e.name)
    }
}

impl fmt::Display for SubtitleLanguage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for SubtitleLanguage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SubtitleLanguage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Parses a comma-separated language list like `"eng,hin"` with deduplication.
pub fn parse_language_list_csv(raw: &str) -> Result<Vec<SubtitleLanguage>, DomainError> {
    let mut out = Vec::new();
    for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let lang = SubtitleLanguage::parse(part)?;
        if !out.contains(&lang) {
            out.push(lang);
        }
    }
    Ok(out)
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleSettings {
    #[serde(default)]
    pub default_container: OutputContainer,
    #[serde(default)]
    pub policy: SubtitlePolicy,
    #[serde(default)]
    pub preferred_languages: Vec<SubtitleLanguage>,
    #[serde(default = "default_max_subs")]
    pub max_opensubtitles_per_video: u8,
    #[serde(default)]
    pub default_track_on: bool,
    #[serde(default)]
    pub exclude_hearing_impaired: bool,
    #[serde(default = "default_true")]
    pub exclude_machine_translated: bool,
    #[serde(default)]
    pub opensubtitles_enabled: bool,
    #[serde(default)]
    pub opensubtitles_username: Option<String>,
    #[serde(default)]
    pub opensubtitles_has_api_key: bool,
    #[serde(default)]
    pub opensubtitles_has_password: bool,
    #[serde(default)]
    pub opensubtitles_remaining_quota: Option<u32>,
    #[serde(default)]
    pub opensubtitles_quota_reset_at: Option<String>,
}

const fn default_max_subs() -> u8 {
    1
}

const fn default_true() -> bool {
    true
}

impl Default for SubtitleSettings {
    fn default() -> Self {
        Self {
            default_container: OutputContainer::Mp4,
            policy: SubtitlePolicy::FallbackToOpenSubtitles,
            preferred_languages: vec![SubtitleLanguage("eng".to_owned())],
            max_opensubtitles_per_video: 1,
            default_track_on: false,
            exclude_hearing_impaired: false,
            exclude_machine_translated: true,
            opensubtitles_enabled: false,
            opensubtitles_username: None,
            opensubtitles_has_api_key: false,
            opensubtitles_has_password: false,
            opensubtitles_remaining_quota: None,
            opensubtitles_quota_reset_at: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderSubtitleHint {
    pub url: MediaUrl,
    pub language: SubtitleLanguage,
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedMediaLink {
    pub url: MediaUrl,
    pub subtitles: Vec<ProviderSubtitleHint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamSubtitleInfo {
    pub stream_index: u32,
    pub codec_name: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_bitmap: bool,
}

impl StreamSubtitleInfo {
    #[must_use]
    pub fn is_bitmap_codec(codec: &str) -> bool {
        matches!(
            codec.trim().to_ascii_lowercase().as_str(),
            "dvb_subtitle" | "hdmv_pgs_subtitle" | "dvd_subtitle" | "xsub" | "dvb_teletext"
        )
    }

    #[must_use]
    pub fn is_mp4_text_convertible(&self) -> bool {
        if self.is_bitmap {
            return false;
        }
        matches!(
            self.codec_name.trim().to_ascii_lowercase().as_str(),
            "subrip" | "srt" | "webvtt" | "ass" | "ssa" | "mov_text" | "text"
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NormalizedSubtitleFormat {
    Srt,
    WebVtt,
    Ass,
}

impl NormalizedSubtitleFormat {
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Srt => "srt",
            Self::WebVtt => "vtt",
            Self::Ass => "ass",
        }
    }

    #[must_use]
    pub const fn ffmpeg_format_name(self) -> &'static str {
        match self {
            Self::Srt => "srt",
            Self::WebVtt => "webvtt",
            Self::Ass => "ass",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalSubtitleInput {
    pub path: PathBuf,
    pub language: SubtitleLanguage,
    pub title: String,
    pub format: NormalizedSubtitleFormat,
    pub offset_ms: i64,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtitleCandidate {
    pub file_id: u64,
    pub language: SubtitleLanguage,
    pub release: String,
    pub source: SubtitleSource,
    pub moviehash_match: bool,
    pub season_number: Option<u32>,
    pub episode_number: Option<u32>,
    pub from_trusted: bool,
    pub machine_translated: bool,
    pub ai_translated: bool,
    pub hearing_impaired: bool,
    pub ratings: f32,
    pub download_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleSearchQuery {
    pub moviehash: Option<String>,
    pub moviebytesize: Option<u64>,
    pub imdb_id: Option<String>,
    pub tmdb_id: Option<u64>,
    pub title: Option<String>,
    pub year: Option<u16>,
    pub is_episode: bool,
    pub season_number: Option<u32>,
    pub episode_number: Option<u32>,
    pub languages: Vec<SubtitleLanguage>,
    pub exclude_hearing_impaired: bool,
    pub exclude_machine_translated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedSubtitle {
    pub bytes: Vec<u8>,
    pub file_name: Option<String>,
    pub remaining_quota: Option<u32>,
    pub reset_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenSubtitlesStatus {
    pub ok: bool,
    pub remaining_quota: Option<u32>,
    pub allowed_quota: Option<u32>,
    pub reset_at: Option<String>,
    pub message: String,
}

/// Computes the `OpenSubtitles` 64-bit wrapping little-endian movie hash (16 lowercase hex chars).
#[must_use]
pub fn compute_movie_hash(file_size: u64, head_64k: &[u8], tail_64k: &[u8]) -> Option<String> {
    if file_size < MOVIE_HASH_CHUNK_BYTES as u64
        || head_64k.len() < MOVIE_HASH_CHUNK_BYTES
        || tail_64k.len() < MOVIE_HASH_CHUNK_BYTES
    {
        return None;
    }
    let mut hash = file_size;
    for chunk in head_64k[..MOVIE_HASH_CHUNK_BYTES].as_chunks::<8>().0 {
        hash = hash.wrapping_add(u64::from_le_bytes(*chunk));
    }
    for chunk in tail_64k[..MOVIE_HASH_CHUNK_BYTES].as_chunks::<8>().0 {
        hash = hash.wrapping_add(u64::from_le_bytes(*chunk));
    }
    Some(format!("{hash:016x}"))
}

/// Decodes arbitrary subtitle bytes (BOM-first UTF-16/UTF-8, then `chardetng`) to normalized UTF-8.
pub fn normalize_subtitle_to_utf8(
    raw: &[u8],
    max_bytes: usize,
) -> Result<(NormalizedSubtitleFormat, String), DomainError> {
    if raw.is_empty() {
        return Err(DomainError::InvalidSubtitle(
            "subtitle payload is empty".to_owned(),
        ));
    }
    if raw.len() > max_bytes {
        return Err(DomainError::InvalidSubtitle(format!(
            "subtitle exceeds {max_bytes} byte cap"
        )));
    }

    // INVARIANT: chardetng does NOT detect UTF-16; always inspect BOM first via encoding_rs.
    let decoded = if let Some((enc, bom_len)) = Encoding::for_bom(raw) {
        let (text, _) = enc.decode_without_bom_handling(&raw[bom_len..]);
        text.into_owned()
    } else if let Ok(utf8) = std::str::from_utf8(raw) {
        utf8.to_owned()
    } else {
        let mut detector = chardetng::EncodingDetector::new();
        detector.feed(raw, true);
        let enc = detector.guess(None, true);
        let (text, _) = enc.decode_without_bom_handling(raw);
        text.into_owned()
    };

    if decoded.contains('\0') {
        return Err(DomainError::InvalidSubtitle(
            "subtitle contains NUL/binary bytes".to_owned(),
        ));
    }

    let normalized = decoded
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let lower_head: String = normalized
        .trim_start()
        .chars()
        .take(32)
        .collect::<String>()
        .to_ascii_lowercase();
    if lower_head.starts_with("<!doctype") || lower_head.starts_with("<html") {
        return Err(DomainError::InvalidSubtitle(
            "received HTML page instead of subtitle file".to_owned(),
        ));
    }

    let fmt = detect_subtitle_format(&normalized)?;
    Ok((fmt, normalized))
}

fn detect_subtitle_format(text: &str) -> Result<NormalizedSubtitleFormat, DomainError> {
    let trimmed = text.trim_start();
    if trimmed.starts_with("WEBVTT") && trimmed.contains("-->") {
        return Ok(NormalizedSubtitleFormat::WebVtt);
    }
    if text.contains("[Script Info]") && text.contains("[Events]") {
        return Ok(NormalizedSubtitleFormat::Ass);
    }
    if text.contains("-->") {
        return Ok(NormalizedSubtitleFormat::Srt);
    }
    Err(DomainError::InvalidSubtitle(
        "unrecognized or cue-less subtitle payload".to_owned(),
    ))
}

/// Orders subtitle candidates deterministically from best hash/episode match to fallback.
#[must_use]
pub fn rank_subtitle_candidates(
    mut candidates: Vec<SubtitleCandidate>,
    query: &SubtitleSearchQuery,
) -> Vec<SubtitleCandidate> {
    candidates.sort_by(|a, b| {
        let ep_match = |c: &SubtitleCandidate| {
            if !query.is_episode {
                return true;
            }
            c.season_number == query.season_number && c.episode_number == query.episode_number
        };
        let human = |c: &SubtitleCandidate| !c.machine_translated && !c.ai_translated;
        b.moviehash_match
            .cmp(&a.moviehash_match)
            .then_with(|| ep_match(b).cmp(&ep_match(a)))
            .then_with(|| b.from_trusted.cmp(&a.from_trusted))
            .then_with(|| human(b).cmp(&human(a)))
            .then_with(|| b.ratings.total_cmp(&a.ratings))
            .then_with(|| b.download_count.cmp(&a.download_count))
            .then_with(|| a.file_id.cmp(&b.file_id))
            .then(Ordering::Equal)
    });
    candidates
}

#[must_use]
pub fn sanitize_track_title(raw: &str, fallback_lang: &SubtitleLanguage) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_TRACK_TITLE_CHARS)
        .collect();
    if cleaned.trim().is_empty() {
        fallback_lang.display_name().to_owned()
    } else {
        cleaned.trim().to_owned()
    }
}

/// Validates `OpenSubtitles` `/login` hostname-only `base_url` strictly against `*.opensubtitles.com`.
pub fn validate_opensubtitles_base_host(raw_host: &str) -> Result<String, DomainError> {
    if raw_host.is_empty() || raw_host != raw_host.trim() {
        return Err(DomainError::InvalidSubtitle(
            "invalid OpenSubtitles base host".to_owned(),
        ));
    }
    if !raw_host.is_ascii()
        || raw_host.contains(':')
        || raw_host.contains('/')
        || raw_host.contains('@')
        || raw_host.contains('?')
        || raw_host.contains('#')
        || raw_host.contains('\\')
    {
        return Err(DomainError::InvalidSubtitle(format!(
            "rejected unsafe OpenSubtitles base host '{raw_host}'"
        )));
    }
    let lower = raw_host.to_ascii_lowercase();
    let valid_domain = lower == "api.opensubtitles.com"
        || lower
            .strip_suffix(".opensubtitles.com")
            .is_some_and(|prefix| {
                !prefix.is_empty()
                    && prefix.split('.').all(|label| {
                        !label.is_empty()
                            && !label.starts_with('-')
                            && !label.ends_with('-')
                            && label
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
            });
    if !valid_domain {
        return Err(DomainError::InvalidSubtitle(format!(
            "rejected non-OpenSubtitles host '{raw_host}'"
        )));
    }
    Ok(lower)
}

fn format_offset_seconds(offset_ms: i64) -> String {
    let sign = if offset_ms < 0 { "-" } else { "" };
    let abs = offset_ms.unsigned_abs();
    let secs = abs / 1000;
    let ms = abs % 1000;
    format!("{sign}{secs}.{ms:03}")
}

/// Builds lossless, protocol/format-whitelisted `FFmpeg` args for VLC-toggleable soft subtitles.
#[must_use]
pub fn build_ffmpeg_mux_args(
    raw_video: &Path,
    embedded_subs: &[StreamSubtitleInfo],
    external_subs: &[ExternalSubtitleInput],
    output_path: &Path,
    container: OutputContainer,
    default_track_on: bool,
) -> (Vec<OsString>, Vec<String>) {
    let mut args = vec![
        OsString::from("-y"),
        OsString::from("-nostdin"),
        OsString::from("-v"),
        OsString::from("error"),
        OsString::from("-protocol_whitelist"),
        OsString::from("file"),
        OsString::from("-format_whitelist"),
        OsString::from("mpegts,mov,matroska,webm,avi"),
        OsString::from("-i"),
        raw_video.as_os_str().to_owned(),
    ];

    for sub in external_subs {
        if sub.offset_ms != 0 {
            args.push(OsString::from("-itsoffset"));
            args.push(OsString::from(format_offset_seconds(sub.offset_ms)));
        }
        args.push(OsString::from("-protocol_whitelist"));
        args.push(OsString::from("file"));
        args.push(OsString::from("-format_whitelist"));
        args.push(OsString::from(sub.format.ffmpeg_format_name()));
        args.push(OsString::from("-i"));
        args.push(sub.path.as_os_str().to_owned());
    }

    args.extend([
        OsString::from("-map"),
        OsString::from("0:v:0"),
        OsString::from("-map"),
        OsString::from("0:a:0"),
    ]);

    let mut warnings = Vec::new();
    let mut out_idx = 0_usize;
    let mut track_meta = Vec::<(usize, String, String)>::new();

    for sub in embedded_subs {
        if container == OutputContainer::Mp4 && !sub.is_mp4_text_convertible() {
            warnings.push(format!(
                "Skipped bitmap subtitle stream #{} ({}) for MP4; use MKV to preserve it",
                sub.stream_index, sub.codec_name
            ));
            continue;
        }
        let lang = sub
            .language
            .as_deref()
            .and_then(|l| SubtitleLanguage::parse(l).ok())
            .unwrap_or_else(|| SubtitleLanguage("und".to_owned()));
        let title = sub.title.as_deref().map_or_else(
            || lang.display_name().to_owned(),
            |t| sanitize_track_title(t, &lang),
        );
        args.push(OsString::from("-map"));
        args.push(OsString::from(format!("0:{}", sub.stream_index)));
        track_meta.push((out_idx, lang.iso639_2().to_owned(), title));
        out_idx += 1;
    }

    for (input_idx, sub) in external_subs.iter().enumerate() {
        let title = sanitize_track_title(&sub.title, &sub.language);
        args.push(OsString::from("-map"));
        args.push(OsString::from(format!("{}:0", input_idx + 1)));
        track_meta.push((out_idx, sub.language.iso639_2().to_owned(), title));
        out_idx += 1;
    }

    args.extend([
        OsString::from("-c:v"),
        OsString::from("copy"),
        OsString::from("-c:a"),
        OsString::from("copy"),
    ]);

    let sub_codec = match container {
        OutputContainer::Mp4 => "mov_text",
        OutputContainer::Mkv => "copy",
    };
    for (idx, lang_code, title) in track_meta {
        args.push(OsString::from(format!("-c:s:{idx}")));
        args.push(OsString::from(sub_codec));
        args.push(OsString::from(format!("-metadata:s:s:{idx}")));
        args.push(OsString::from(format!("language={lang_code}")));
        args.push(OsString::from(format!("-metadata:s:s:{idx}")));
        args.push(OsString::from(format!("title={title}")));
        args.push(OsString::from(format!("-metadata:s:s:{idx}")));
        args.push(OsString::from(format!("handler_name={title}")));
        args.push(OsString::from(format!("-disposition:s:{idx}")));
        args.push(OsString::from(if default_track_on && idx == 0 {
            "default"
        } else {
            "0"
        }));
    }

    if container == OutputContainer::Mp4 {
        args.push(OsString::from("-movflags"));
        args.push(OsString::from("+faststart"));
    }
    args.push(output_path.as_os_str().to_owned());

    (args, warnings)
}

/// Infers the container for in-place subtitle attachment and rejects extension mismatches.
pub fn resolve_attach_container(
    video_path: &Path,
    requested: Option<OutputContainer>,
) -> Result<OutputContainer, DomainError> {
    let inferred = match video_path
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("mkv") => OutputContainer::Mkv,
        Some("mp4" | "m4v") => OutputContainer::Mp4,
        _ => {
            return Err(DomainError::InvalidSubtitle(
                "unsupported video extension; expected .mp4, .m4v, or .mkv".to_owned(),
            ));
        }
    };
    if let Some(req) = requested {
        if req != inferred {
            return Err(DomainError::InvalidSubtitle(format!(
                "requested --container {} does not match .{} file extension for in-place subtitle attachment",
                req.as_str(),
                inferred.extension()
            )));
        }
    }
    Ok(inferred)
}

#[must_use]
pub fn format_subtitle_summary(tracks: &[StreamSubtitleInfo]) -> Option<String> {
    if tracks.is_empty() {
        return None;
    }
    let parts: Vec<String> = tracks
        .iter()
        .map(|t| {
            let lang = t.language.as_deref().unwrap_or("und");
            format!("{lang} ({})", t.codec_name)
        })
        .collect();
    Some(parts.join(", "))
}

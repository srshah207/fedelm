//! WHAT: VOD catalog models, query/pagination containers, JSON parsing, and sorting.
//! WHY:  Shared across portal adapter, application services, TUI tables, and CLI output.
//! FLOW: Portal JSON -> `VodItem`/`Season`/`Episode`/`MediaFile` -> Filtered & sorted pages.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::stalker_codec::serde_stalker;
use crate::value_objects::{MediaUrl, PortalUrl, QualityHeight};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VodKind {
    Series,
    Movie,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    pub title: String,
    pub alias: String,
    pub censored: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VodItem {
    pub id: String,
    pub name: String,
    pub kind: VodKind,
    pub year: Option<u16>,
    pub rating: Option<f32>,
    pub genres: Vec<String>,
    pub director: Option<String>,
    pub actors: Vec<String>,
    pub description: Option<String>,
    pub poster_url: Option<MediaUrl>,
    pub added_at: Option<String>,
    pub cmd: Option<String>,
    pub legacy_series_episodes: Vec<u32>,
    #[serde(default)]
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub tmdb_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Season {
    pub id: String,
    pub video_id: String,
    pub name: String,
    pub number: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Episode {
    pub id: String,
    pub video_id: String,
    pub season_id: String,
    pub number: u32,
    pub name: String,
    pub cmd: String,
    pub protocol: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaFile {
    pub id: String,
    pub video_id: String,
    pub series_id: String,
    pub name: String,
    pub cmd: String,
    pub protocol: String,
    pub quality: Option<QualityHeight>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SortField {
    #[default]
    Added,
    Name,
    Rating,
    Year,
}

impl SortField {
    #[must_use]
    pub const fn sortby_param(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Name => "name",
            Self::Rating => "rating",
            Self::Year => "year",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SortDirection {
    Asc,
    #[default]
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SortSpec {
    pub field: SortField,
    pub direction: SortDirection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogQuery {
    pub search: Option<String>,
    pub category_id: String,
    pub genre_id: String,
    pub sort: SortSpec,
    pub page: u32,
    pub page_size: u32,
}

impl Default for CatalogQuery {
    fn default() -> Self {
        Self {
            search: None,
            category_id: "*".to_owned(),
            genre_id: "0".to_owned(),
            sort: SortSpec::default(),
            page: 1,
            page_size: 50,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogPage {
    pub items: Vec<VodItem>,
    pub total_items: u64,
    pub page: u32,
    pub page_size: u32,
    pub has_more: bool,
}

#[derive(Debug, Deserialize)]
struct RawVodItem {
    #[serde(deserialize_with = "serde_stalker::deserialize_id")]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    cmd: Option<String>,
    #[serde(default, deserialize_with = "serde_stalker::deserialize_flag")]
    is_series: bool,
    #[serde(default)]
    series: Option<Value>,
    #[serde(default, deserialize_with = "serde_stalker::deserialize_opt_u32")]
    year: Option<u32>,
    #[serde(default, deserialize_with = "serde_stalker::deserialize_opt_f32")]
    rating_imdb: Option<f32>,
    #[serde(default, deserialize_with = "serde_stalker::deserialize_opt_f32")]
    rating_kinopoisk: Option<f32>,
    #[serde(default)]
    genres_str: Option<String>,
    #[serde(default)]
    director: Option<String>,
    #[serde(default)]
    actors: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    screenshot_uri: Option<String>,
    #[serde(default)]
    screenshot: Option<String>,
    #[serde(default)]
    pic: Option<String>,
    #[serde(default)]
    poster: Option<String>,
    #[serde(default)]
    poster_uri: Option<String>,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    logo: Option<String>,
    #[serde(default)]
    added: Option<String>,
    #[serde(default)]
    imdb_id: Option<Value>,
    #[serde(default)]
    tmdb_id: Option<Value>,
}

/// Parses a single Stalker VOD JSON object tolerantly, preserving valid fields.
#[must_use]
pub fn parse_vod_item_value(value: &Value) -> Option<VodItem> {
    parse_vod_item_value_with_base(value, None)
}

/// Parses a Stalker VOD JSON object and resolves relative poster paths against `base_portal_url`.
#[must_use]
pub fn parse_vod_item_value_with_base(
    value: &Value,
    base_portal_url: Option<&PortalUrl>,
) -> Option<VodItem> {
    let raw: RawVodItem = serde_json::from_value(value.clone()).ok()?;
    let legacy_series_episodes = parse_legacy_series_list(raw.series.as_ref());
    let kind = if raw.is_series || !legacy_series_episodes.is_empty() {
        VodKind::Series
    } else {
        VodKind::Movie
    };
    let poster_url = resolve_poster_url(&raw, base_portal_url);
    let cmd = raw
        .cmd
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let imdb_id = parse_imdb_id(raw.imdb_id.as_ref());
    let tmdb_id = parse_tmdb_id(raw.tmdb_id.as_ref());

    Some(VodItem {
        id: raw.id,
        name: raw.name,
        kind,
        year: raw.year.and_then(|y| u16::try_from(y).ok()),
        rating: raw.rating_imdb.or(raw.rating_kinopoisk),
        genres: split_csv(raw.genres_str.as_deref()),
        director: non_empty(raw.director),
        actors: split_csv(raw.actors.as_deref()),
        description: non_empty(raw.description),
        poster_url,
        added_at: non_empty(raw.added),
        cmd,
        legacy_series_episodes,
        imdb_id,
        tmdb_id,
    })
}

fn parse_imdb_id(val: Option<&Value>) -> Option<String> {
    let raw = match val {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return None,
    };
    let digits = raw
        .strip_prefix("tt")
        .or_else(|| raw.strip_prefix("TT"))
        .unwrap_or(&raw);
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        Some(digits.to_owned())
    } else {
        None
    }
}

fn parse_tmdb_id(val: Option<&Value>) -> Option<u64> {
    match val {
        Some(Value::Number(n)) => n.as_u64().filter(|&v| v > 0),
        Some(Value::String(s)) => s.trim().parse::<u64>().ok().filter(|&v| v > 0),
        _ => None,
    }
}

fn parse_legacy_series_list(value: Option<&Value>) -> Vec<u32> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|v| match v {
            Value::Number(n) => n.as_u64().and_then(|x| u32::try_from(x).ok()),
            Value::String(s) => s.trim().parse::<u32>().ok(),
            _ => None,
        })
        .filter(|&n| n > 0)
        .collect()
}

fn split_csv(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn resolve_poster_url(raw: &RawVodItem, base_portal_url: Option<&PortalUrl>) -> Option<MediaUrl> {
    let candidates = [
        raw.screenshot_uri.as_deref(),
        raw.screenshot.as_deref(),
        raw.pic.as_deref(),
        raw.poster.as_deref(),
        raw.poster_uri.as_deref(),
        raw.cover.as_deref(),
        raw.logo.as_deref(),
    ];
    let candidate = candidates
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|s| !s.is_empty())?;
    if let Ok(url) = MediaUrl::parse(candidate) {
        return Some(url);
    }
    base_portal_url
        .and_then(|base| base.as_url().join(candidate).ok())
        .and_then(|joined| MediaUrl::parse(joined.as_str()).ok())
}

fn non_empty(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// Pure client-side VOD sorting with deterministic case-insensitive name tie-breaking.
pub fn sort_vod_items(items: &mut [VodItem], spec: SortSpec) {
    items.sort_by(|a, b| {
        let primary = match spec.field {
            SortField::Added => cmp_opt_str(a.added_at.as_deref(), b.added_at.as_deref()),
            SortField::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortField::Rating => cmp_opt_f32(a.rating, b.rating),
            SortField::Year => a.year.cmp(&b.year),
        };
        let ordered = match spec.direction {
            SortDirection::Asc => primary,
            SortDirection::Desc => primary.reverse(),
        };
        ordered.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

fn cmp_opt_str(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (Some(left), Some(right)) => left.cmp(right),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
}

fn cmp_opt_f32(a: Option<f32>, b: Option<f32>) -> Ordering {
    match (a, b) {
        (Some(left), Some(right)) => left.total_cmp(&right),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
}

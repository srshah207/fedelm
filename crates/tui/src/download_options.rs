//! WHAT: Download options modal state, live `EpisodeSelection` validation, and request builder.
//! WHY:  Keeps modal form rules pure and unit-testable outside rendering and runtime code.
//! FLOW: Active provider + VOD/episodes -> Pre-filled form -> Validated `Vec<DownloadRequest>`.

use std::path::PathBuf;

use app_domain::download::DownloadRequest;
use app_domain::provider::ProviderProfile;
use app_domain::subtitle::{
    parse_language_list_csv, OutputContainer, SubtitlePolicy, SubtitleSettings,
};
use app_domain::value_objects::{EpisodeSelection, QualityHeight};
use app_domain::vod::{MediaFile, VodItem, VodKind};
use ratatui_textarea::TextArea;
use uuid::Uuid;

use crate::state::{opt_text, single_line, text_val, QUALITY_PRESETS};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadOptionField {
    Language,
    Quality,
    EpisodeRange,
    MaxConnections,
    Container,
    SubtitlePolicy,
    SubtitleLanguages,
    OutputDir,
}

const MOVIE_FIELDS: &[DownloadOptionField] = &[
    DownloadOptionField::Language,
    DownloadOptionField::Quality,
    DownloadOptionField::MaxConnections,
    DownloadOptionField::Container,
    DownloadOptionField::SubtitlePolicy,
    DownloadOptionField::SubtitleLanguages,
    DownloadOptionField::OutputDir,
];

const SERIES_FIELDS: &[DownloadOptionField] = &[
    DownloadOptionField::Language,
    DownloadOptionField::Quality,
    DownloadOptionField::EpisodeRange,
    DownloadOptionField::MaxConnections,
    DownloadOptionField::Container,
    DownloadOptionField::SubtitlePolicy,
    DownloadOptionField::SubtitleLanguages,
    DownloadOptionField::OutputDir,
];

#[derive(Debug, Clone)]
pub struct CandidateEpisode {
    pub season_number: u32,
    pub episode_number: u32,
    pub file: Option<MediaFile>,
}

#[derive(Debug, Clone)]
pub struct DownloadOptionsState {
    pub provider_id: Uuid,
    pub vod: VodItem,
    pub season_number: Option<u32>,
    pub candidates: Vec<CandidateEpisode>,
    pub language_input: TextArea<'static>,
    pub quality: u32,
    pub episode_range_input: TextArea<'static>,
    pub max_connections: u8,
    pub container: OutputContainer,
    pub subtitle_policy: SubtitlePolicy,
    pub sub_languages_input: TextArea<'static>,
    pub output_dir_input: TextArea<'static>,
    pub focused_field: DownloadOptionField,
    pub validation_error: Option<String>,
}

impl DownloadOptionsState {
    #[must_use]
    pub fn for_movie(provider: &ProviderProfile, vod: VodItem) -> Self {
        let mut language_input = single_line("Any / default audio");
        if let Some(lang) = &provider.default_language {
            language_input.insert_str(lang);
        }
        let mut output_dir_input = single_line("./Downloads");
        if let Some(dir) = &provider.default_output_dir {
            output_dir_input.insert_str(dir.to_string_lossy());
        }
        let mut sub_languages_input = single_line("eng, hin");
        sub_languages_input.insert_str("eng");
        Self {
            provider_id: provider.id,
            vod,
            season_number: None,
            candidates: Vec::new(),
            language_input,
            quality: provider.default_quality.get(),
            episode_range_input: single_line("1"),
            max_connections: provider.max_connections.clamp(1, 16),
            container: OutputContainer::Mp4,
            subtitle_policy: SubtitlePolicy::FallbackToOpenSubtitles,
            sub_languages_input,
            output_dir_input,
            focused_field: DownloadOptionField::Language,
            validation_error: None,
        }
    }

    #[must_use]
    pub fn with_subtitle_settings(mut self, settings: &SubtitleSettings) -> Self {
        self.container = settings.default_container;
        self.subtitle_policy = settings.policy;
        self.sub_languages_input.select_all();
        self.sub_languages_input.delete_char();
        let langs: Vec<&str> = settings
            .preferred_languages
            .iter()
            .map(app_domain::subtitle::SubtitleLanguage::iso639_2)
            .collect();
        if !langs.is_empty() {
            self.sub_languages_input.insert_str(langs.join(", "));
        }
        self
    }

    #[must_use]
    pub fn for_series(
        provider: &ProviderProfile,
        vod: VodItem,
        season_number: u32,
        episodes: Vec<(u32, u32, Option<MediaFile>)>,
    ) -> Self {
        let mut state = Self::for_movie(provider, vod);
        state.season_number = Some(season_number);
        let range_hint = compress_episode_numbers(
            episodes
                .iter()
                .map(|(_, ep_num, _)| *ep_num)
                .collect::<Vec<_>>(),
        );
        if !range_hint.is_empty() {
            state.episode_range_input.insert_str(&range_hint);
        }
        state.candidates = episodes
            .into_iter()
            .map(|(s, e, file)| CandidateEpisode {
                season_number: s,
                episode_number: e,
                file,
            })
            .collect();
        state.refresh_validation();
        state
    }

    #[must_use]
    pub const fn visible_fields(&self) -> &'static [DownloadOptionField] {
        if self.season_number.is_some() {
            SERIES_FIELDS
        } else {
            MOVIE_FIELDS
        }
    }

    #[must_use]
    pub fn header_summary(&self) -> String {
        match self.season_number {
            Some(season) => format!(
                "{} · Season {} · {} episode(s)",
                self.vod.name,
                season,
                self.candidates.len()
            ),
            None => format!("{} · Movie", self.vod.name),
        }
    }

    #[must_use]
    pub fn language_value(&self) -> Option<String> {
        opt_text(&self.language_input)
    }

    #[must_use]
    pub fn output_dir_value(&self) -> &str {
        let raw = text_val(&self.output_dir_input).trim();
        if raw.is_empty() {
            "./Downloads"
        } else {
            raw
        }
    }

    pub fn set_episode_range(&mut self, value: &str) {
        self.episode_range_input.select_all();
        self.episode_range_input.delete_char();
        self.episode_range_input.insert_str(value);
    }

    pub fn cycle_quality(&mut self, forward: bool) {
        let cur = QUALITY_PRESETS
            .iter()
            .position(|&q| q == self.quality)
            .unwrap_or(1);
        let next = if forward {
            (cur + 1) % QUALITY_PRESETS.len()
        } else {
            cur.checked_sub(1).unwrap_or(QUALITY_PRESETS.len() - 1)
        };
        self.quality = QUALITY_PRESETS[next];
    }

    pub fn adjust_connections(&mut self, delta: i8) {
        let next = i16::from(self.max_connections) + i16::from(delta);
        self.max_connections = u8::try_from(next.clamp(1, 16)).unwrap_or(8);
    }

    pub fn toggle_container(&mut self) {
        self.container = match self.container {
            OutputContainer::Mp4 => OutputContainer::Mkv,
            OutputContainer::Mkv => OutputContainer::Mp4,
        };
    }

    pub fn cycle_subtitle_policy(&mut self, forward: bool) {
        let all = SubtitlePolicy::ALL;
        let idx = all
            .iter()
            .position(|&p| p == self.subtitle_policy)
            .unwrap_or(0);
        let next = if forward {
            (idx + 1) % all.len()
        } else {
            idx.checked_sub(1).unwrap_or(all.len() - 1)
        };
        self.subtitle_policy = all[next];
    }

    pub fn advance_field(&mut self, forward: bool) {
        let fields = self.visible_fields();
        let idx = fields
            .iter()
            .position(|&f| f == self.focused_field)
            .unwrap_or(0);
        let next = if forward {
            (idx + 1) % fields.len()
        } else {
            idx.checked_sub(1).unwrap_or(fields.len() - 1)
        };
        self.focused_field = fields[next];
    }

    pub fn active_textarea_mut(&mut self) -> Option<&mut TextArea<'static>> {
        match self.focused_field {
            DownloadOptionField::Language => Some(&mut self.language_input),
            DownloadOptionField::EpisodeRange => Some(&mut self.episode_range_input),
            DownloadOptionField::SubtitleLanguages => Some(&mut self.sub_languages_input),
            DownloadOptionField::OutputDir => Some(&mut self.output_dir_input),
            DownloadOptionField::Quality
            | DownloadOptionField::MaxConnections
            | DownloadOptionField::Container
            | DownloadOptionField::SubtitlePolicy => None,
        }
    }

    pub fn refresh_validation(&mut self) {
        self.validation_error =
            if let Err(err) = parse_language_list_csv(text_val(&self.sub_languages_input)) {
                Some(err.to_string())
            } else if self.season_number.is_some() {
                EpisodeSelection::parse(text_val(&self.episode_range_input))
                    .err()
                    .map(|e| e.to_string())
            } else if self.vod.kind == VodKind::Movie
                && self.vod.cmd.as_deref().is_none_or(|c| c.trim().is_empty())
            {
                Some("No playable command available for this movie".to_owned())
            } else {
                None
            };
    }

    pub fn build_requests(&self, ffmpeg_ready: bool) -> Result<Vec<DownloadRequest>, String> {
        if !ffmpeg_ready {
            return Err("FFmpeg and FFprobe are required before queueing downloads".to_owned());
        }
        let quality = QualityHeight::new(self.quality).map_err(|e| e.to_string())?;
        let subtitle_languages = parse_language_list_csv(text_val(&self.sub_languages_input))
            .map_err(|e| e.to_string())?;
        let output_root = PathBuf::from(self.output_dir_value());
        let language = self.language_value();

        if let Some(season_no) = self.season_number {
            let selection = EpisodeSelection::parse(text_val(&self.episode_range_input))
                .map_err(|e| e.to_string())?;
            let requests: Vec<DownloadRequest> = self
                .candidates
                .iter()
                .filter(|c| selection.contains(c.episode_number))
                .filter_map(|c| {
                    c.file.clone().map(|source_file| DownloadRequest {
                        provider_id: self.provider_id,
                        vod_id: self.vod.id.clone(),
                        show_title: self.vod.name.clone(),
                        season_number: Some(season_no),
                        episode_number: Some(c.episode_number),
                        language: language.clone(),
                        quality,
                        source_file,
                        output_root: output_root.clone(),
                        max_connections: Some(self.max_connections),
                        chunk_size_mb: None,
                        container: self.container,
                        subtitle_policy: self.subtitle_policy,
                        subtitle_languages: subtitle_languages.clone(),
                        imdb_id: self.vod.imdb_id.clone(),
                        tmdb_id: self.vod.tmdb_id,
                        year: self.vod.year,
                    })
                })
                .collect();
            if requests.is_empty() {
                return Err(
                    "No loaded episode files match that range; expand episodes first".to_owned(),
                );
            }
            return Ok(requests);
        }

        let cmd = self
            .vod
            .cmd
            .clone()
            .filter(|c| !c.trim().is_empty())
            .ok_or_else(|| "No playable command available for this movie".to_owned())?;
        Ok(vec![DownloadRequest {
            provider_id: self.provider_id,
            vod_id: self.vod.id.clone(),
            show_title: self.vod.name.clone(),
            season_number: None,
            episode_number: None,
            language,
            quality,
            source_file: MediaFile {
                id: self.vod.id.clone(),
                video_id: self.vod.id.clone(),
                series_id: String::new(),
                name: self.vod.name.clone(),
                cmd,
                protocol: "hls".to_owned(),
                quality: Some(quality),
            },
            output_root,
            max_connections: Some(self.max_connections),
            chunk_size_mb: None,
            container: self.container,
            subtitle_policy: self.subtitle_policy,
            subtitle_languages,
            imdb_id: self.vod.imdb_id.clone(),
            tmdb_id: self.vod.tmdb_id,
            year: self.vod.year,
        }])
    }
}

fn compress_episode_numbers(mut nums: Vec<u32>) -> String {
    if nums.is_empty() {
        return String::new();
    }
    nums.sort_unstable();
    nums.dedup();
    let mut parts = Vec::new();
    let mut start = nums[0];
    let mut prev = nums[0];
    for &n in &nums[1..] {
        if n == prev.saturating_add(1) {
            prev = n;
        } else {
            push_range(&mut parts, start, prev);
            start = n;
            prev = n;
        }
    }
    push_range(&mut parts, start, prev);
    parts.join(",")
}

fn push_range(parts: &mut Vec<String>, start: u32, end: u32) {
    if start == end {
        parts.push(start.to_string());
    } else {
        parts.push(format!("{start}-{end}"));
    }
}

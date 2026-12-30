//! WHAT: Cross-OS safe filename sanitization and language/quality media file selection.
//! WHY:  Prevents Windows reserved-name bugs, traversal characters, and ambiguous picks.
//! FLOW: Raw title or file list -> `clean_name` / `pick_file` -> Safe name or selected `MediaFile`.

use std::path::{Path, PathBuf};

use sanitize_filename::{sanitize_with_options, Options};

use crate::error::DomainError;
use crate::subtitle::OutputContainer;
use crate::value_objects::QualityHeight;
use crate::vod::MediaFile;

const MAX_FILENAME_CHARS: usize = 120;
const KNOWN_HEIGHT_TOKENS: &[&str] = &[
    "240", "360", "480", "540", "576", "720", "1080", "1440", "2160", "4k",
];

/// Sanitizes a title into a cross-OS filename capped at 120 chars and safe on Windows.
#[must_use]
pub fn clean_name(raw: &str) -> String {
    let options = Options {
        truncate: false,
        windows: false,
        replacement: "",
    };
    let sanitized = sanitize_with_options(raw, options);
    let cleaned: String = sanitized
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        .collect();

    let trimmed = cleaned.trim_matches(|c: char| c.is_whitespace() || c == '.');
    if trimmed.is_empty() {
        return "Untitled".to_owned();
    }

    let guarded = if is_windows_reserved(trimmed) {
        format!("_{trimmed}")
    } else {
        trimmed.to_owned()
    };

    let capped: String = guarded.chars().take(MAX_FILENAME_CHARS).collect();
    let final_name = capped.trim_end_matches(|c: char| c.is_whitespace() || c == '.');
    if final_name.is_empty() {
        "Untitled".to_owned()
    } else {
        final_name.to_owned()
    }
}

fn is_windows_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Selects the unique media file matching optional language and required quality height.
pub fn pick_file<'a>(
    files: &'a [MediaFile],
    language: Option<&str>,
    quality: QualityHeight,
) -> Result<&'a MediaFile, DomainError> {
    let available = || files.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
    let target_lang = language.map(str::trim).filter(|s| !s.is_empty());

    let matches: Vec<&MediaFile> = files
        .iter()
        .filter(|file| {
            let lang_ok = target_lang.is_none_or(|lang| contains_word_ci(&file.name, lang));
            let quality_ok = file.quality.is_some_and(|q| q == quality)
                || contains_quality_token(&file.name, quality);
            lang_ok && quality_ok
        })
        .collect();

    match matches.as_slice() {
        [only] => Ok(*only),
        [] if files.len() == 1
            && !has_any_quality_label(&files[0].name)
            && files[0].quality.is_none() =>
        {
            Ok(&files[0])
        }
        [] => Err(DomainError::NoMatchingMediaFile {
            available: available(),
        }),
        _ => Err(DomainError::AmbiguousMediaFile {
            available: available(),
        }),
    }
}

fn contains_word_ci(haystack: &str, needle: &str) -> bool {
    let hay = haystack.to_ascii_lowercase();
    let pat = needle.to_ascii_lowercase();
    let mut start = 0;

    while let Some(offset) = hay[start..].find(&pat) {
        let abs = start + offset;
        let end = abs + pat.len();
        let before_ok = hay[..abs]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        let after_ok = hay[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        start = end;
    }
    false
}

fn contains_quality_token(name: &str, quality: QualityHeight) -> bool {
    let hay = name.to_ascii_lowercase();
    let pat = quality.get().to_string();
    let mut start = 0;

    while let Some(offset) = hay[start..].find(&pat) {
        let abs = start + offset;
        let end = abs + pat.len();
        let before_ok = hay[..abs]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        let mut after_chars = hay[end..].chars();
        let after_ok = match after_chars.next() {
            None => true,
            Some('p' | 'i') => after_chars
                .next()
                .is_none_or(|c| !c.is_ascii_alphanumeric()),
            Some(c) => !c.is_ascii_alphanumeric(),
        };
        if before_ok && after_ok {
            return true;
        }
        start = end;
    }
    false
}

fn has_any_quality_label(name: &str) -> bool {
    let hay = name.to_ascii_lowercase();
    KNOWN_HEIGHT_TOKENS.iter().any(|token| {
        let mut start = 0;
        while let Some(offset) = hay[start..].find(token) {
            let abs = start + offset;
            let end = abs + token.len();
            let before_ok = hay[..abs]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_ascii_alphanumeric());
            let mut after_chars = hay[end..].chars();
            let after_ok = match after_chars.next() {
                None => true,
                Some('p' | 'i') => after_chars
                    .next()
                    .is_none_or(|c| !c.is_ascii_alphanumeric()),
                Some(c) => !c.is_ascii_alphanumeric(),
            };
            if before_ok && after_ok {
                return true;
            }
            start = end;
        }
        false
    })
}

/// Builds a safe cross-OS episode output path matching the reference naming contract.
#[must_use]
pub fn build_episode_output_path(
    output_root: &Path,
    show_title: &str,
    season_number: u32,
    episode_number: u32,
    language: Option<&str>,
    quality: QualityHeight,
) -> PathBuf {
    build_episode_output_path_with_container(
        output_root,
        show_title,
        season_number,
        episode_number,
        language,
        quality,
        OutputContainer::Mp4,
    )
}

/// Builds a safe cross-OS episode output path using `container`'s file extension (`.mp4`/`.mkv`).
#[must_use]
pub fn build_episode_output_path_with_container(
    output_root: &Path,
    show_title: &str,
    season_number: u32,
    episode_number: u32,
    language: Option<&str>,
    quality: QualityHeight,
    container: OutputContainer,
) -> PathBuf {
    let title = clean_name(show_title);
    let lang = language
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(clean_name);

    let folder = match &lang {
        Some(l) => format!("{title} ({l}) - Season {season_number}"),
        None => format!("{title} - Season {season_number}"),
    };
    let lang_suffix = lang
        .as_deref()
        .map_or_else(String::new, |l| format!(" - {l}"));
    let quality_suffix = if quality.get() == 1080 {
        String::new()
    } else {
        format!(" - {}p", quality.get())
    };
    let ext = container.extension();
    let filename = format!(
        "{title} - S{season_number:02}E{episode_number:02}{lang_suffix}{quality_suffix}.{ext}"
    );

    output_root.join(folder).join(filename)
}

/// Builds a safe cross-OS movie output path omitting `1080p` suffix by default.
#[must_use]
pub fn build_movie_output_path(
    output_root: &Path,
    title: &str,
    language: Option<&str>,
    quality: QualityHeight,
) -> PathBuf {
    build_movie_output_path_with_container(
        output_root,
        title,
        language,
        quality,
        OutputContainer::Mp4,
    )
}

/// Builds a safe cross-OS movie output path using `container`'s file extension (`.mp4`/`.mkv`).
#[must_use]
pub fn build_movie_output_path_with_container(
    output_root: &Path,
    title: &str,
    language: Option<&str>,
    quality: QualityHeight,
    container: OutputContainer,
) -> PathBuf {
    let clean_title = clean_name(title);
    let lang = language
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(clean_name);
    let lang_suffix = lang
        .as_deref()
        .map_or_else(String::new, |l| format!(" - {l}"));
    let quality_suffix = if quality.get() == 1080 {
        String::new()
    } else {
        format!(" - {}p", quality.get())
    };
    let ext = container.extension();
    let filename = format!("{clean_title}{lang_suffix}{quality_suffix}.{ext}");
    output_root.join(clean_title).join(filename)
}

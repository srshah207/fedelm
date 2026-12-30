//! WHAT: Pure HLS manifest validation, variant selection, and segment URL resolution.
//! WHY:  Rejects encrypted, live, or split-track playlists before downloading any segments.
//! FLOW: Raw M3U8 text + base URL -> m3u8-rs parse & checks -> Variant URL or segments.

use m3u8_rs::{KeyMethod, Playlist};

use crate::error::DomainError;
use crate::subtitle::SubtitleLanguage;
use crate::value_objects::{MediaUrl, QualityHeight};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsSubtitleTrack {
    pub url: Option<MediaUrl>,
    pub language: Option<SubtitleLanguage>,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HlsPlaylist {
    MasterVariant {
        url: MediaUrl,
        bandwidth: u64,
        height: u32,
        subtitles: Vec<HlsSubtitleTrack>,
    },
    Media {
        segments: Vec<MediaUrl>,
        total_duration_secs: f64,
    },
}

/// Parses and validates an HLS master or VOD media playlist.
pub fn parse_hls_playlist(
    body: &str,
    base_url: &MediaUrl,
    preferred_height: Option<QualityHeight>,
) -> Result<HlsPlaylist, DomainError> {
    let trimmed = body.trim_start_matches('\u{feff}').trim_start();
    if !trimmed.starts_with("#EXTM3U") {
        return Err(DomainError::InvalidHlsManifest(
            "missing #EXTM3U header".to_owned(),
        ));
    }

    reject_unsupported_tags(trimmed)?;

    let playlist = m3u8_rs::parse_playlist_res(trimmed.as_bytes())
        .map_err(|e| DomainError::InvalidHlsManifest(e.to_string()))?;

    match playlist {
        Playlist::MasterPlaylist(master) => {
            select_master_variant(&master, base_url, preferred_height)
        }
        Playlist::MediaPlaylist(media) => extract_media_segments(&media, base_url),
    }
}

fn reject_unsupported_tags(body: &str) -> Result<(), DomainError> {
    for line in body.lines().map(str::trim) {
        if line.starts_with("#EXT-X-MAP") {
            return Err(DomainError::UnsupportedHlsFeature("#EXT-X-MAP".to_owned()));
        }
        if line.starts_with("#EXT-X-BYTERANGE") {
            return Err(DomainError::UnsupportedHlsFeature(
                "#EXT-X-BYTERANGE".to_owned(),
            ));
        }
        if line.starts_with("#EXT-X-DISCONTINUITY") {
            return Err(DomainError::UnsupportedHlsFeature(
                "#EXT-X-DISCONTINUITY".to_owned(),
            ));
        }
        if line.starts_with("#EXT-X-MEDIA:") && line.contains("TYPE=AUDIO") {
            return Err(DomainError::UnsupportedHlsFeature(
                "separate AUDIO rendition".to_owned(),
            ));
        }
        if line.starts_with("#EXT-X-STREAM-INF:") && line.contains("AUDIO=") {
            return Err(DomainError::UnsupportedHlsFeature(
                "separate AUDIO group".to_owned(),
            ));
        }
    }
    Ok(())
}

fn select_master_variant(
    master: &m3u8_rs::MasterPlaylist,
    base_url: &MediaUrl,
    preferred_height: Option<QualityHeight>,
) -> Result<HlsPlaylist, DomainError> {
    if master
        .alternatives
        .iter()
        .any(|alt| matches!(alt.media_type, m3u8_rs::AlternativeMediaType::Audio))
    {
        return Err(DomainError::UnsupportedHlsFeature(
            "separate AUDIO rendition".to_owned(),
        ));
    }

    let target = preferred_height.map(QualityHeight::get);
    let chosen = master
        .variants
        .iter()
        .filter(|v| v.audio.is_none())
        .filter(|v| match target {
            Some(want) => v
                .resolution
                .is_some_and(|r| u32::try_from(r.height).ok() == Some(want)),
            None => true,
        })
        .max_by_key(|v| v.bandwidth)
        .ok_or_else(|| DomainError::InvalidHlsManifest("no matching stream variant".to_owned()))?;

    let url = base_url.join(&chosen.uri)?;
    let height = chosen
        .resolution
        .and_then(|r| u32::try_from(r.height).ok())
        .unwrap_or(0);

    let subtitles = master
        .alternatives
        .iter()
        .filter(|alt| matches!(alt.media_type, m3u8_rs::AlternativeMediaType::Subtitles))
        .map(|alt| HlsSubtitleTrack {
            url: alt.uri.as_deref().and_then(|u| base_url.join(u).ok()),
            language: alt
                .language
                .as_deref()
                .and_then(|l| SubtitleLanguage::parse(l).ok()),
            name: alt.name.clone(),
        })
        .collect();

    Ok(HlsPlaylist::MasterVariant {
        url,
        bandwidth: chosen.bandwidth,
        height,
        subtitles,
    })
}

fn extract_media_segments(
    media: &m3u8_rs::MediaPlaylist,
    base_url: &MediaUrl,
) -> Result<HlsPlaylist, DomainError> {
    if !media.end_list {
        return Err(DomainError::UnsupportedHlsFeature(
            "live playlist missing #EXT-X-ENDLIST".to_owned(),
        ));
    }

    let mut segments = Vec::with_capacity(media.segments.len());
    let mut total_duration_secs = 0.0_f64;

    for seg in &media.segments {
        if let Some(key) = &seg.key {
            if key.method != KeyMethod::None {
                return Err(DomainError::UnsupportedHlsFeature(format!(
                    "encrypted segment ({:?})",
                    key.method
                )));
            }
        }
        if seg.map.is_some() {
            return Err(DomainError::UnsupportedHlsFeature("#EXT-X-MAP".to_owned()));
        }
        if seg.byte_range.is_some() {
            return Err(DomainError::UnsupportedHlsFeature(
                "#EXT-X-BYTERANGE".to_owned(),
            ));
        }
        if seg.discontinuity {
            return Err(DomainError::UnsupportedHlsFeature(
                "#EXT-X-DISCONTINUITY".to_owned(),
            ));
        }

        segments.push(base_url.join(&seg.uri)?);
        total_duration_secs += f64::from(seg.duration);
    }

    if segments.is_empty() {
        return Err(DomainError::InvalidHlsManifest(
            "playlist contains no segments".to_owned(),
        ));
    }

    Ok(HlsPlaylist::Media {
        segments,
        total_duration_secs,
    })
}

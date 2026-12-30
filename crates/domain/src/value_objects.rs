//! WHAT: Validated domain value objects with secret redaction and scheme guards.
//! WHY:  Enforces invariants once at the boundary so inner logic stays simple and safe.
//! FLOW: Raw user/portal strings -> Strict validation -> Immutable typed values.

use std::collections::BTreeSet;
use std::fmt;

use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::DomainError;

const MAX_EPISODE_NUMBER: u32 = 100_000;
const MAX_QUALITY_HEIGHT: u32 = 8_640;

/// Validated 6-byte Stalker device MAC address, always redacted in logs/Debug/Display.
#[derive(Clone)]
pub struct MacAddress(SecretString);

impl MacAddress {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let trimmed = raw.trim();
        let sep = if trimmed.contains(':') && !trimmed.contains('-') {
            ':'
        } else if trimmed.contains('-') && !trimmed.contains(':') {
            '-'
        } else {
            return Err(DomainError::InvalidMacAddress);
        };

        let parts: Vec<&str> = trimmed.split(sep).collect();
        if parts.len() != 6
            || !parts
                .iter()
                .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()))
        {
            return Err(DomainError::InvalidMacAddress);
        }

        let normalized = parts
            .iter()
            .map(|p| p.to_ascii_uppercase())
            .collect::<Vec<_>>()
            .join(":");
        Ok(Self(SecretString::from(normalized)))
    }

    #[must_use]
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }
}

impl fmt::Debug for MacAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MacAddress([REDACTED])")
    }
}

impl fmt::Display for MacAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl PartialEq for MacAddress {
    fn eq(&self, other: &Self) -> bool {
        self.expose() == other.expose()
    }
}

impl Eq for MacAddress {}

/// Normalized portal endpoint URL with HTTPS-by-default and credential stripping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortalUrl(Url);

impl Serialize for PortalUrl {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for PortalUrl {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        // INVARIANT: Allow HTTP here because per-provider policy flag is validated on load/use.
        Self::parse(&raw, true).map_err(serde::de::Error::custom)
    }
}

impl PortalUrl {
    pub fn parse(raw: &str, allow_insecure_http: bool) -> Result<Self, DomainError> {
        let url =
            Url::parse(raw.trim()).map_err(|e| DomainError::InvalidPortalUrl(e.to_string()))?;

        match url.scheme() {
            "https" => {}
            "http" if allow_insecure_http => {}
            "http" => {
                return Err(DomainError::InvalidPortalUrl(
                    "HTTP portal URL requires allow_insecure_http".to_owned(),
                ));
            }
            other => {
                return Err(DomainError::InvalidPortalUrl(format!(
                    "disallowed scheme: {other}"
                )));
            }
        }

        if url.host_str().is_none() {
            return Err(DomainError::InvalidPortalUrl("missing host".to_owned()));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(DomainError::InvalidPortalUrl(
                "embedded credentials are not allowed".to_owned(),
            ));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(DomainError::InvalidPortalUrl(
                "query string and fragment are not allowed".to_owned(),
            ));
        }

        Ok(Self(url))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    #[must_use]
    pub const fn as_url(&self) -> &Url {
        &self.0
    }
}

/// Validated media stream/asset URL allowing only HTTP/HTTPS without embedded userinfo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaUrl(Url);

impl Serialize for MediaUrl {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for MediaUrl {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

impl MediaUrl {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let url =
            Url::parse(raw.trim()).map_err(|e| DomainError::InvalidMediaUrl(e.to_string()))?;
        Self::validate(url)
    }

    pub fn join(&self, relative: &str) -> Result<Self, DomainError> {
        let joined = self
            .0
            .join(relative.trim())
            .map_err(|e| DomainError::InvalidMediaUrl(e.to_string()))?;
        Self::validate(joined)
    }

    fn validate(url: Url) -> Result<Self, DomainError> {
        match url.scheme() {
            "http" | "https" => {}
            other => {
                return Err(DomainError::InvalidMediaUrl(format!(
                    "disallowed scheme: {other}"
                )));
            }
        }
        if url.host_str().is_none() {
            return Err(DomainError::InvalidMediaUrl("missing host".to_owned()));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(DomainError::InvalidMediaUrl(
                "embedded credentials are not allowed".to_owned(),
            ));
        }
        Ok(Self(url))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    #[must_use]
    pub const fn as_url(&self) -> &Url {
        &self.0
    }
}

/// Parsed, deduplicated set of 1-indexed episode numbers (e.g. `"1,3-5"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeSelection(BTreeSet<u32>);

impl EpisodeSelection {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(DomainError::InvalidEpisodeSelection(
                "empty selection".to_owned(),
            ));
        }

        let mut selected = BTreeSet::new();
        for token in trimmed.split(',') {
            let part = token.trim();
            if part.is_empty() {
                return Err(DomainError::InvalidEpisodeSelection(
                    "empty item in list".to_owned(),
                ));
            }
            if let Some((start_raw, end_raw)) = part.split_once('-') {
                if end_raw.contains('-') {
                    return Err(DomainError::InvalidEpisodeSelection(format!(
                        "malformed range: {part}"
                    )));
                }
                let start = parse_episode_num(start_raw)?;
                let end = parse_episode_num(end_raw)?;
                if end < start {
                    return Err(DomainError::InvalidEpisodeSelection(format!(
                        "range start exceeds end: {part}"
                    )));
                }
                selected.extend(start..=end);
            } else {
                selected.insert(parse_episode_num(part)?);
            }
        }

        Ok(Self(selected))
    }

    #[must_use]
    pub const fn episodes(&self) -> &BTreeSet<u32> {
        &self.0
    }

    #[must_use]
    pub fn contains(&self, episode: u32) -> bool {
        self.0.contains(&episode)
    }
}

fn parse_episode_num(raw: &str) -> Result<u32, DomainError> {
    let part = raw.trim();
    if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
        return Err(DomainError::InvalidEpisodeSelection(format!(
            "invalid number: {part}"
        )));
    }
    let value = part
        .parse::<u32>()
        .map_err(|_| DomainError::InvalidEpisodeSelection(format!("number too large: {part}")))?;
    if value == 0 || value > MAX_EPISODE_NUMBER {
        return Err(DomainError::InvalidEpisodeSelection(format!(
            "episode out of range (1..={MAX_EPISODE_NUMBER}): {value}"
        )));
    }
    Ok(value)
}

/// Validated video resolution height in pixels (e.g. 480, 720, 1080, 2160).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct QualityHeight(u32);

impl QualityHeight {
    pub fn new(height: u32) -> Result<Self, DomainError> {
        if height == 0 || height > MAX_QUALITY_HEIGHT {
            return Err(DomainError::InvalidQualityHeight(height));
        }
        Ok(Self(height))
    }

    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

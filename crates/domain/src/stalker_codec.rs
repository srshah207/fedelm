//! WHAT: Stalker query encoder, `create_link` URL resolver, and mixed-type JSON helpers.
//! WHY:  Preserves MAG STB `cmd` encoding rules and survives inconsistent PHP serialization.
//! FLOW: Raw params/JSON responses -> Codec helpers -> Safe encoded query / URL / typed fields.

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};

use crate::error::DomainError;
use crate::value_objects::{MediaUrl, PortalUrl};

const NORMAL_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

// GOTCHA: MAG STBs expect pre-encoded `cmd` delimiters verbatim; double-encoding `%` breaks create_link.
const CMD_SET: &AsciiSet = &NORMAL_SET
    .remove(b'/')
    .remove(b':')
    .remove(b'?')
    .remove(b'=')
    .remove(b'%')
    .remove(b'+');

const PLAYER_PREFIXES: &[&str] = &["ffmpeg ", "ffrt3 ", "auto "];

/// Encodes Stalker API query parameters, preserving `/:?=%+` only inside `cmd`.
#[must_use]
pub fn encode_stalker_query(params: &[(&str, &str)]) -> String {
    params
        .iter()
        .map(|(key, value)| {
            let enc_key = utf8_percent_encode(key, NORMAL_SET);
            let value_set = if *key == "cmd" { CMD_SET } else { NORMAL_SET };
            let enc_val = utf8_percent_encode(value, value_set);
            format!("{enc_key}={enc_val}")
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// Normalizes a `create_link` response `cmd` into a validated HTTP/HTTPS [`MediaUrl`].
pub fn resolve_create_link_url(
    portal: &PortalUrl,
    original_cmd: &str,
    returned_cmd: &str,
) -> Result<MediaUrl, DomainError> {
    let mut stripped = returned_cmd.trim();
    if stripped.is_empty() {
        return Err(DomainError::InvalidCreateLinkUrl(
            "empty command".to_owned(),
        ));
    }

    for prefix in PLAYER_PREFIXES {
        if stripped.len() >= prefix.len() && stripped[..prefix.len()].eq_ignore_ascii_case(prefix) {
            stripped = stripped[prefix.len()..].trim();
            break;
        }
    }

    if stripped.is_empty() {
        return Err(DomainError::InvalidCreateLinkUrl(
            "command empty after stripping player prefix".to_owned(),
        ));
    }

    if let Some(query) = stripped.strip_prefix('?') {
        let mut base = portal
            .as_url()
            .join(original_cmd.trim())
            .map_err(|e| DomainError::InvalidCreateLinkUrl(e.to_string()))?;
        base.set_query(Some(query));
        return MediaUrl::parse(base.as_str());
    }

    if stripped.starts_with('/') {
        let joined = portal
            .as_url()
            .join(stripped)
            .map_err(|e| DomainError::InvalidCreateLinkUrl(e.to_string()))?;
        return MediaUrl::parse(joined.as_str());
    }

    MediaUrl::parse(stripped)
}

/// Synthesizes `/media/file_{id}.mpg` for Stalker `custom` protocol entries.
pub fn resolve_custom_cmd(protocol: &str, id: &str) -> Result<Option<String>, DomainError> {
    if !protocol.eq_ignore_ascii_case("custom") {
        return Ok(None);
    }

    let trimmed = id.trim();
    let valid_positive_int = !trimmed.is_empty()
        && !trimmed.starts_with('0')
        && trimmed.chars().all(|c| c.is_ascii_digit());
    if !valid_positive_int {
        return Err(DomainError::InvalidCustomId);
    }

    Ok(Some(format!("/media/file_{trimmed}.mpg")))
}

/// Serde deserializers tolerant of Stalker/Ministra PHP mixed JSON types.
pub mod serde_stalker {
    use serde::{Deserialize, Deserializer};
    use serde_json::Value;

    /// Parses booleans represented as `bool`, integer (`!= 0`), or `"1"`/`"true"`/`"yes"`.
    pub fn deserialize_flag<'de, D>(deserializer: D) -> Result<bool, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Option::<Value>::deserialize(deserializer)?;
        Ok(match value {
            Some(Value::Bool(b)) => b,
            Some(Value::Number(n)) => n.as_i64().is_some_and(|v| v != 0),
            Some(Value::String(s)) => {
                matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
            }
            _ => false,
        })
    }

    /// Parses an identifier serialized as either a JSON string or number.
    pub fn deserialize_id<'de, D>(deserializer: D) -> Result<String, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        match value {
            Value::String(s) => Ok(s),
            Value::Number(n) => Ok(n.to_string()),
            other => Err(serde::de::Error::custom(format!(
                "expected string or number id, got {other}"
            ))),
        }
    }

    /// Parses positive optional integers; maps `0`, `""`, `null`, and invalid strings to `None`.
    pub fn deserialize_opt_u32<'de, D>(deserializer: D) -> Result<Option<u32>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Option::<Value>::deserialize(deserializer)?;
        let parsed = match value {
            Some(Value::Number(n)) => n.as_u64().and_then(|v| u32::try_from(v).ok()),
            Some(Value::String(s)) => s.trim().parse::<u32>().ok(),
            _ => None,
        };
        Ok(parsed.filter(|&v| v > 0))
    }

    /// Parses positive finite optional floats; maps `0`, `""`, `null`, and invalid strings to `None`.
    #[allow(clippy::cast_possible_truncation)]
    pub fn deserialize_opt_f32<'de, D>(deserializer: D) -> Result<Option<f32>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Option::<Value>::deserialize(deserializer)?;
        let parsed = match value {
            Some(Value::Number(n)) => n.as_f64().map(|v| v as f32),
            Some(Value::String(s)) => s.trim().parse::<f32>().ok(),
            _ => None,
        };
        Ok(parsed.filter(|v| v.is_finite() && *v > 0.0))
    }
}

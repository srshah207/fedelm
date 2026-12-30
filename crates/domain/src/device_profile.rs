//! WHAT: Stalker/Ministra device presets, header/cookie validators, and redacted identity secrets.
//! WHY:  Supports locked MAG/Ministra portals while blocking CRLF/cookie injection and leaks.
//! FLOW: User overrides / preset -> Validated value objects -> `DeviceProfile` + `DeviceSecrets`.

use std::fmt;

use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};

use crate::error::DomainError;
use crate::value_objects::MediaUrl;

pub const DEFAULT_MAG250_USER_AGENT: &str =
    "Mozilla/5.0 (QtEmbedded; U; Linux; C) AppleWebKit/533.3 \
    (KHTML, like Gecko) MAG200 stbapp ver: 2 rev: 250 Safari/533.3";
pub const DEFAULT_MAG250_FIRMWARE: &str = "ImageDescription: 0.2.18-r14-pub-250; \
    ImageDate: Fri Jan 15 15:20:44 EET 2016; \
    PORTAL version: 5.1.0; API Version: JS API version: 328; STB API version: 134; \
    Player Engine version: 0x566";
pub const DEFAULT_MEDIA_USER_AGENT: &str = "KSPlayer";
pub const DEFAULT_STB_LANG: &str = "en_US@rg=dezzzz";
pub const DEFAULT_TIMEZONE: &str = "Europe/Berlin";
pub const DEFAULT_CLIENT_TYPE: &str = "STB";
pub const DEFAULT_NUM_BANKS: &str = "2";
pub const DEFAULT_VIDEO_OUT: &str = "hdmi";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DevicePreset {
    #[default]
    Mag250,
    Mag254,
    Mag270,
    Mag322,
    Mag420,
    Mag524,
    Custom,
}

impl DevicePreset {
    pub const ALL: [Self; 7] = [
        Self::Mag250,
        Self::Mag254,
        Self::Mag270,
        Self::Mag322,
        Self::Mag420,
        Self::Mag524,
        Self::Custom,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mag250 => "mag250",
            Self::Mag254 => "mag254",
            Self::Mag270 => "mag270",
            Self::Mag322 => "mag322",
            Self::Mag420 => "mag420",
            Self::Mag524 => "mag524",
            Self::Custom => "custom",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mag250 => "MAG250",
            Self::Mag254 => "MAG254",
            Self::Mag270 => "MAG270",
            Self::Mag322 => "MAG322",
            Self::Mag420 => "MAG420",
            Self::Mag524 => "MAG524",
            Self::Custom => "Custom",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mag250" => Some(Self::Mag250),
            "mag254" => Some(Self::Mag254),
            "mag270" => Some(Self::Mag270),
            "mag322" => Some(Self::Mag322),
            "mag420" => Some(Self::Mag420),
            "mag524" => Some(Self::Mag524),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    #[must_use]
    pub const fn defaults(self) -> PresetDefaults {
        match self {
            Self::Mag254 => PresetDefaults {
                stb_type: "MAG254",
                portal_user_agent: DEFAULT_MAG250_USER_AGENT,
                x_user_agent: Some("Model: MAG254; Link: Ethernet"),
                firmware_ver: "ImageDescription: 0.2.18-r23-254; PORTAL version: 5.5.0; API Version: JS API version: 343; STB API version: 146; Player Engine version: 0x58c",
                hw_version: "1.7-BD-00",
                image_version: "218",
            },
            Self::Mag270 => PresetDefaults {
                stb_type: "MAG270",
                portal_user_agent: DEFAULT_MAG250_USER_AGENT,
                x_user_agent: Some("Model: MAG270; Link: Ethernet"),
                firmware_ver: "ImageDescription: 0.2.18-r23-270; PORTAL version: 5.5.0; API Version: JS API version: 343; STB API version: 146; Player Engine version: 0x58c",
                hw_version: "1.7-BD-00",
                image_version: "218",
            },
            Self::Mag322 => PresetDefaults {
                stb_type: "MAG322",
                portal_user_agent: "Mozilla/5.0 (QtEmbedded; U; Linux; C) AppleWebKit/533.3 (KHTML, like Gecko) MAG200 stbapp ver: 2 rev: 250 Safari/533.3",
                x_user_agent: Some("Model: MAG322; Link: Ethernet"),
                firmware_ver: "ImageDescription: 2.20.05-322; PORTAL version: 5.6.1; API Version: JS API version: 343; STB API version: 146; Player Engine version: 0x58c",
                hw_version: "1.11-BD-00",
                image_version: "220",
            },
            Self::Mag420 => PresetDefaults {
                stb_type: "MAG420",
                portal_user_agent: "Mozilla/5.0 (QtEmbedded; U; Linux; C) AppleWebKit/533.3 (KHTML, like Gecko) MAG200 stbapp ver: 2 rev: 250 Safari/533.3",
                x_user_agent: Some("Model: MAG420; Link: Ethernet"),
                firmware_ver: "ImageDescription: 2.20.08-420; PORTAL version: 5.6.5; API Version: JS API version: 343; STB API version: 146; Player Engine version: 0x58c",
                hw_version: "1.12-BD-00",
                image_version: "220",
            },
            Self::Mag524 => PresetDefaults {
                stb_type: "MAG524",
                portal_user_agent: "Mozilla/5.0 (QtEmbedded; U; Linux; C) AppleWebKit/533.3 (KHTML, like Gecko) MAG200 stbapp ver: 2 rev: 250 Safari/533.3",
                x_user_agent: Some("Model: MAG524; Link: Ethernet"),
                firmware_ver: "ImageDescription: 2.20.11-524; PORTAL version: 5.6.9; API Version: JS API version: 343; STB API version: 146; Player Engine version: 0x58c",
                hw_version: "1.13-BD-00",
                image_version: "220",
            },
            Self::Mag250 | Self::Custom => PresetDefaults {
                stb_type: "MAG250",
                portal_user_agent: DEFAULT_MAG250_USER_AGENT,
                x_user_agent: None,
                firmware_ver: DEFAULT_MAG250_FIRMWARE,
                hw_version: "1.7-BD-00",
                image_version: "218",
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresetDefaults {
    pub stb_type: &'static str,
    pub portal_user_agent: &'static str,
    pub x_user_agent: Option<&'static str>,
    pub firmware_ver: &'static str,
    pub hw_version: &'static str,
    pub image_version: &'static str,
}

/// Printable ASCII HTTP header value rejecting CRLF, NUL, and control characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeaderValueText(String);

impl HeaderValueText {
    pub fn parse(raw: &str, max_len: usize) -> Result<Self, DomainError> {
        if raw.contains('\r') || raw.contains('\n') || raw.contains('\0') {
            return Err(DomainError::InvalidProviderSetting(
                "header value must not contain CRLF or NUL".to_owned(),
            ));
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(DomainError::InvalidProviderSetting(
                "header value cannot be empty".to_owned(),
            ));
        }
        if trimmed.len() > max_len {
            return Err(DomainError::InvalidProviderSetting(format!(
                "header value exceeds {max_len} characters"
            )));
        }
        if !trimmed.bytes().all(|b| (0x20..=0x7E).contains(&b)) {
            return Err(DomainError::InvalidProviderSetting(
                "header value must contain printable ASCII without CRLF".to_owned(),
            ));
        }
        Ok(Self(trimmed.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Strict cookie token rejecting `;`, `=`, whitespace, and non-printable ASCII.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CookieToken(String);

impl CookieToken {
    pub fn parse(raw: &str, max_len: usize) -> Result<Self, DomainError> {
        if raw.is_empty() || raw.len() > max_len {
            return Err(DomainError::InvalidProviderSetting(format!(
                "cookie token must be 1..={max_len} characters"
            )));
        }
        if !raw
            .bytes()
            .all(|b| (0x21..=0x7E).contains(&b) && b != b';' && b != b'=')
        {
            return Err(DomainError::InvalidProviderSetting(
                "cookie token cannot contain ';', '=', spaces, or control chars".to_owned(),
            ));
        }
        Ok(Self(raw.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceSecretKind {
    SerialNumber,
    DeviceId,
    DeviceId2,
    Signature,
}

impl DeviceSecretKind {
    #[must_use]
    pub const fn max_len(self) -> usize {
        match self {
            Self::Signature => 256,
            Self::SerialNumber | Self::DeviceId | Self::DeviceId2 => 128,
        }
    }
}

/// Secret box-cloning identifier (`sn`, `device_id`, `device_id2`, `signature`), always redacted.
#[derive(Clone)]
pub struct DeviceSecretId(SecretString);

impl DeviceSecretId {
    pub fn parse(raw: &str, max_len: usize) -> Result<Self, DomainError> {
        if raw.contains('\r') || raw.contains('\n') || raw.contains('\0') {
            return Err(DomainError::InvalidProviderSetting(
                "device identifier must not contain CRLF or NUL".to_owned(),
            ));
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > max_len {
            return Err(DomainError::InvalidProviderSetting(format!(
                "device identifier must be 1..={max_len} characters"
            )));
        }
        if !trimmed.bytes().all(|b| (0x21..=0x7E).contains(&b)) {
            return Err(DomainError::InvalidProviderSetting(
                "device identifier must be non-whitespace printable ASCII".to_owned(),
            ));
        }
        Ok(Self(SecretString::from(trimmed.to_owned())))
    }

    #[must_use]
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }

    #[must_use]
    pub fn into_secret(self) -> SecretString {
        self.0
    }

    /// Non-blocking soft format hint for common Stalker box hardware values.
    #[must_use]
    pub fn format_hint(&self, kind: DeviceSecretKind) -> Option<&'static str> {
        let s = self.expose();
        match kind {
            DeviceSecretKind::SerialNumber if s.len() != 13 => {
                Some("Tip: MAG serial numbers are commonly 13 characters")
            }
            DeviceSecretKind::DeviceId | DeviceSecretKind::DeviceId2
                if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                Some("Tip: MAG device IDs are commonly 64 hex characters")
            }
            DeviceSecretKind::Signature
                if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                Some("Tip: MAG signatures are commonly 64 hex characters")
            }
            _ => None,
        }
    }
}

impl fmt::Debug for DeviceSecretId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeviceSecretId([REDACTED])")
    }
}

/// All 6 secret keys stored inside `SecretStorePort` for a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProviderSecretKind {
    Mac,
    Password,
    SerialNumber,
    DeviceId,
    DeviceId2,
    Signature,
}

impl ProviderSecretKind {
    pub const ALL: [Self; 6] = [
        Self::Mac,
        Self::Password,
        Self::SerialNumber,
        Self::DeviceId,
        Self::DeviceId2,
        Self::Signature,
    ];

    #[must_use]
    pub const fn key_suffix(self) -> &'static str {
        match self {
            Self::Mac => "mac",
            Self::Password => "password",
            Self::SerialNumber => "serial_number",
            Self::DeviceId => "device_id",
            Self::DeviceId2 => "device_id2",
            Self::Signature => "signature",
        }
    }
}

/// Non-secret Stalker/Ministra device spoofing & HTTP fingerprint settings persisted in SQLite V3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceProfile {
    pub preset: DevicePreset,
    pub stb_type: Option<String>,
    pub portal_user_agent: Option<String>,
    pub x_user_agent: Option<String>,
    pub media_user_agent: Option<String>,
    pub firmware_ver: Option<String>,
    pub hw_version: Option<String>,
    pub hw_version_2: Option<String>,
    pub image_version: Option<String>,
    pub api_signature: Option<String>,
    pub stb_lang: Option<String>,
    pub timezone: Option<String>,
    pub client_type: Option<String>,
    pub num_banks: Option<String>,
    pub video_out: Option<String>,
    pub hd: bool,
    pub media_referer: Option<MediaUrl>,
}

impl Default for DeviceProfile {
    fn default() -> Self {
        Self::from_preset(DevicePreset::Mag250)
    }
}

impl DeviceProfile {
    #[must_use]
    pub const fn from_preset(preset: DevicePreset) -> Self {
        Self {
            preset,
            stb_type: None,
            portal_user_agent: None,
            x_user_agent: None,
            media_user_agent: None,
            firmware_ver: None,
            hw_version: None,
            hw_version_2: None,
            image_version: None,
            api_signature: None,
            stb_lang: None,
            timezone: None,
            client_type: None,
            num_banks: None,
            video_out: None,
            hd: true,
            media_referer: None,
        }
    }

    pub fn validate(&self) -> Result<(), DomainError> {
        validate_opt_header(self.stb_type.as_deref(), 32)?;
        validate_opt_header(self.portal_user_agent.as_deref(), 256)?;
        validate_opt_header(self.x_user_agent.as_deref(), 256)?;
        validate_opt_header(self.media_user_agent.as_deref(), 256)?;
        validate_opt_header(self.firmware_ver.as_deref(), 512)?;
        validate_opt_header(self.hw_version.as_deref(), 64)?;
        validate_opt_header(self.hw_version_2.as_deref(), 128)?;
        validate_opt_header(self.image_version.as_deref(), 32)?;
        validate_opt_header(self.api_signature.as_deref(), 32)?;
        validate_opt_header(self.client_type.as_deref(), 16)?;
        validate_opt_header(self.num_banks.as_deref(), 16)?;
        validate_opt_header(self.video_out.as_deref(), 32)?;
        if let Some(lang) = self.stb_lang.as_deref() {
            let _ = CookieToken::parse(lang, 32)?;
        }
        if let Some(tz) = self.timezone.as_deref() {
            let _ = CookieToken::parse(tz, 64)?;
        }
        Ok(())
    }

    #[must_use]
    pub fn effective_stb_type(&self) -> &str {
        self.stb_type
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.preset.defaults().stb_type)
    }

    #[must_use]
    pub fn effective_portal_user_agent(&self) -> &str {
        self.portal_user_agent
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.preset.defaults().portal_user_agent)
    }

    #[must_use]
    pub fn effective_x_user_agent(&self) -> &str {
        self.x_user_agent
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.preset.defaults().x_user_agent)
            .unwrap_or_else(|| self.effective_portal_user_agent())
    }

    #[must_use]
    pub fn effective_media_user_agent(&self) -> &str {
        self.media_user_agent
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_MEDIA_USER_AGENT)
    }

    #[must_use]
    pub fn effective_firmware_ver(&self) -> &str {
        self.firmware_ver
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.preset.defaults().firmware_ver)
    }

    #[must_use]
    pub fn effective_hw_version(&self) -> &str {
        self.hw_version
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.preset.defaults().hw_version)
    }

    #[must_use]
    pub fn effective_image_version(&self) -> &str {
        self.image_version
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.preset.defaults().image_version)
    }

    #[must_use]
    pub fn effective_stb_lang(&self) -> &str {
        self.stb_lang
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_STB_LANG)
    }

    #[must_use]
    pub fn effective_timezone(&self) -> &str {
        self.timezone
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_TIMEZONE)
    }

    #[must_use]
    pub fn effective_client_type(&self) -> &str {
        self.client_type
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_CLIENT_TYPE)
    }

    #[must_use]
    pub fn effective_num_banks(&self) -> &str {
        self.num_banks
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_NUM_BANKS)
    }

    #[must_use]
    pub fn effective_video_out(&self) -> &str {
        self.video_out
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_VIDEO_OUT)
    }
}

fn validate_opt_header(val: Option<&str>, max_len: usize) -> Result<(), DomainError> {
    if let Some(raw) = val {
        let _ = HeaderValueText::parse(raw, max_len)?;
    }
    Ok(())
}

/// Optional sensitive device-cloning identifiers kept exclusively in `SecretStorePort`.
#[derive(Clone, Default)]
pub struct DeviceSecrets {
    pub serial_number: Option<SecretString>,
    pub device_id: Option<SecretString>,
    pub device_id2: Option<SecretString>,
    pub signature: Option<SecretString>,
}

impl DeviceSecrets {
    #[must_use]
    pub fn summary(&self) -> DeviceIdentitySummary {
        DeviceIdentitySummary {
            has_serial_number: self.serial_number.is_some(),
            has_device_id: self.device_id.is_some(),
            has_device_id2: self.device_id2.is_some(),
            has_signature: self.signature.is_some(),
        }
    }

    #[must_use]
    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for secret in [
            self.serial_number.as_ref(),
            self.device_id.as_ref(),
            self.device_id2.as_ref(),
            self.signature.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            let val = secret.expose_secret();
            if !val.is_empty() {
                out = out.replace(val, "[REDACTED]");
            }
        }
        out
    }

    #[must_use]
    pub fn configured_labels(&self) -> Vec<&'static str> {
        let mut labels = Vec::new();
        if self.serial_number.is_some() {
            labels.push("SN");
        }
        if self.device_id.is_some() {
            labels.push("Device ID");
        }
        if self.device_id2.is_some() {
            labels.push("Device ID 2");
        }
        if self.signature.is_some() {
            labels.push("Signature");
        }
        labels
    }

    pub fn validate(&self) -> Result<(), DomainError> {
        for (secret, kind) in [
            (&self.serial_number, DeviceSecretKind::SerialNumber),
            (&self.device_id, DeviceSecretKind::DeviceId),
            (&self.device_id2, DeviceSecretKind::DeviceId2),
            (&self.signature, DeviceSecretKind::Signature),
        ] {
            if let Some(s) = secret {
                let _ = DeviceSecretId::parse(s.expose_secret(), kind.max_len())?;
            }
        }
        Ok(())
    }
}

impl fmt::Debug for DeviceSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceSecrets")
            .field(
                "serial_number",
                &self.serial_number.as_ref().map(|_| "[REDACTED]"),
            )
            .field("device_id", &self.device_id.as_ref().map(|_| "[REDACTED]"))
            .field(
                "device_id2",
                &self.device_id2.as_ref().map(|_| "[REDACTED]"),
            )
            .field("signature", &self.signature.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// Non-secret presence indicators persisted in SQLite `V3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct DeviceIdentitySummary {
    pub has_serial_number: bool,
    pub has_device_id: bool,
    pub has_device_id2: bool,
    pub has_signature: bool,
}

/// Tri-state update for vault secrets so blank edit fields preserve stored credentials.
#[derive(Clone, Default)]
pub enum SecretPatch {
    #[default]
    Keep,
    Replace(SecretString),
    Clear,
}

impl fmt::Debug for SecretPatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Keep => f.write_str("Keep"),
            Self::Replace(_) => f.write_str("Replace([REDACTED])"),
            Self::Clear => f.write_str("Clear"),
        }
    }
}

impl PartialEq for SecretPatch {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Keep, Self::Keep) | (Self::Clear, Self::Clear) => true,
            (Self::Replace(a), Self::Replace(b)) => a.expose_secret() == b.expose_secret(),
            _ => false,
        }
    }
}

impl Eq for SecretPatch {}

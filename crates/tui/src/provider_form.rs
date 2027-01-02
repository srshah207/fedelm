//! WHAT: 3-tab macOS Preferences provider form state, validation, and patch/draft builders.
//! WHY:  Progressive disclosure prevents 28-field overload while keeping secrets masked/preserved.
//! FLOW: Tabbed `TextArea`/toggle fields -> Live validate/soft hints -> `ProviderDraft`/`ProviderPatch`.

use std::path::PathBuf;

use app_domain::device_profile::{
    DeviceIdentitySummary, DevicePreset, DeviceProfile, DeviceSecretId, DeviceSecretKind,
    DeviceSecrets, SecretPatch,
};
use app_domain::ports::ProviderPatch;
use app_domain::provider::{
    validate_provider_concurrency, ProviderDraft, ProviderProfile, SecretBackend,
    DEFAULT_CHUNK_SIZE_MB, DEFAULT_MAX_CONCURRENT_JOBS, DEFAULT_MAX_CONNECTIONS,
};
use app_domain::value_objects::{MacAddress, MediaUrl, PortalUrl, QualityHeight};
use ratatui_textarea::TextArea;
use secrecy::SecretString;
use uuid::Uuid;

use crate::state::{opt_text, single_line, text_val, QUALITY_PRESETS};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProviderFormTab {
    #[default]
    Basic,
    DeviceIdentity,
    AuthAndDefaults,
}

impl ProviderFormTab {
    pub const ALL: [Self; 3] = [Self::Basic, Self::DeviceIdentity, Self::AuthAndDefaults];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Basic => "1. Basic",
            Self::DeviceIdentity => "2. Device Identity",
            Self::AuthAndDefaults => "3. Auth & Defaults",
        }
    }

    #[must_use]
    pub const fn fields(self) -> &'static [ProviderFormField] {
        match self {
            Self::Basic => &[
                ProviderFormField::Name,
                ProviderFormField::PortalUrl,
                ProviderFormField::Mac,
                ProviderFormField::AllowInsecureHttp,
                ProviderFormField::SecretBackend,
            ],
            Self::DeviceIdentity => &[
                ProviderFormField::DevicePreset,
                ProviderFormField::StbType,
                ProviderFormField::SerialNumber,
                ProviderFormField::DeviceId,
                ProviderFormField::DeviceId2,
                ProviderFormField::Signature,
                ProviderFormField::PortalUserAgent,
                ProviderFormField::XUserAgent,
                ProviderFormField::MediaUserAgent,
                ProviderFormField::FirmwareVer,
                ProviderFormField::HwVersion,
                ProviderFormField::HwVersion2,
                ProviderFormField::ImageVersion,
                ProviderFormField::ApiSignature,
                ProviderFormField::MediaReferer,
            ],
            Self::AuthAndDefaults => &[
                ProviderFormField::Username,
                ProviderFormField::Password,
                ProviderFormField::StbLang,
                ProviderFormField::Timezone,
                ProviderFormField::ClientType,
                ProviderFormField::NumBanks,
                ProviderFormField::VideoOut,
                ProviderFormField::Hd,
                ProviderFormField::Language,
                ProviderFormField::Quality,
                ProviderFormField::MaxConnections,
                ProviderFormField::MaxConcurrentJobs,
                ProviderFormField::ChunkSizeMb,
                ProviderFormField::OutputDir,
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProviderFormField {
    #[default]
    Name,
    PortalUrl,
    Mac,
    AllowInsecureHttp,
    SecretBackend,
    DevicePreset,
    StbType,
    SerialNumber,
    DeviceId,
    DeviceId2,
    Signature,
    PortalUserAgent,
    XUserAgent,
    MediaUserAgent,
    FirmwareVer,
    HwVersion,
    HwVersion2,
    ImageVersion,
    ApiSignature,
    MediaReferer,
    Username,
    Password,
    StbLang,
    Timezone,
    ClientType,
    NumBanks,
    VideoOut,
    Hd,
    Language,
    Quality,
    MaxConnections,
    MaxConcurrentJobs,
    ChunkSizeMb,
    OutputDir,
}

#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
pub struct ProviderFormState {
    pub edit_id: Option<Uuid>,
    pub active_tab: ProviderFormTab,
    pub focused_field: ProviderFormField,
    pub name_input: TextArea<'static>,
    pub url_input: TextArea<'static>,
    pub mac_input: TextArea<'static>,
    pub mac_masked: bool,
    pub allow_insecure_http: bool,
    pub secret_backend: SecretBackend,
    pub device_preset: DevicePreset,
    pub stb_type_input: TextArea<'static>,
    pub sn_input: TextArea<'static>,
    pub device_id_input: TextArea<'static>,
    pub device_id2_input: TextArea<'static>,
    pub signature_input: TextArea<'static>,
    pub device_secrets_masked: bool,
    pub clear_password: bool,
    pub clear_sn: bool,
    pub clear_device_id: bool,
    pub clear_device_id2: bool,
    pub clear_signature: bool,
    pub saved_has_password: bool,
    pub saved_identity: DeviceIdentitySummary,
    pub portal_ua_input: TextArea<'static>,
    pub x_ua_input: TextArea<'static>,
    pub media_ua_input: TextArea<'static>,
    pub firmware_ver_input: TextArea<'static>,
    pub hw_version_input: TextArea<'static>,
    pub hw_version2_input: TextArea<'static>,
    pub image_version_input: TextArea<'static>,
    pub api_signature_input: TextArea<'static>,
    pub media_referer_input: TextArea<'static>,
    pub username_input: TextArea<'static>,
    pub password_input: TextArea<'static>,
    pub password_masked: bool,
    pub stb_lang_input: TextArea<'static>,
    pub timezone_input: TextArea<'static>,
    pub client_type_input: TextArea<'static>,
    pub num_banks_input: TextArea<'static>,
    pub video_out_input: TextArea<'static>,
    pub hd: bool,
    pub language_input: TextArea<'static>,
    pub quality: u32,
    pub max_connections: u8,
    pub max_concurrent_jobs: u8,
    pub chunk_size_mb: u8,
    pub output_dir_input: TextArea<'static>,
    pub device_scroll: u16,
    pub validation_errors: Vec<String>,
    pub soft_hints: Vec<String>,
}

impl ProviderFormState {
    #[must_use]
    pub fn new_empty() -> Self {
        let mut mac_input = single_line("00:1A:79:XX:XX:XX");
        mac_input.set_mask_char('●');
        let mut password_input = single_line("Optional portal password");
        password_input.set_mask_char('●');
        let mut sn_input = single_line("Optional serial number (omit if unused)");
        sn_input.set_mask_char('●');
        let mut device_id_input = single_line("Optional 64-hex Device ID");
        device_id_input.set_mask_char('●');
        let mut secondary_id_input = single_line("Optional 64-hex Device ID 2");
        secondary_id_input.set_mask_char('●');
        let mut signature_input = single_line("Optional 64-hex Signature");
        signature_input.set_mask_char('●');

        Self {
            edit_id: None,
            active_tab: ProviderFormTab::Basic,
            focused_field: ProviderFormField::Name,
            name_input: single_line("Living Room IPTV"),
            url_input: single_line("https://portal.example.test/server/load.php"),
            mac_input,
            mac_masked: true,
            allow_insecure_http: false,
            secret_backend: SecretBackend::Keyring,
            device_preset: DevicePreset::Mag250,
            stb_type_input: single_line("MAG250"),
            sn_input,
            device_id_input,
            device_id2_input: secondary_id_input,
            signature_input,
            device_secrets_masked: true,
            clear_password: false,
            clear_sn: false,
            clear_device_id: false,
            clear_device_id2: false,
            clear_signature: false,
            saved_has_password: false,
            saved_identity: DeviceIdentitySummary::default(),
            portal_ua_input: single_line("Preset default QtEmbedded UA"),
            x_ua_input: single_line("Inherits Portal User-Agent"),
            media_ua_input: single_line("KSPlayer"),
            firmware_ver_input: single_line("Preset default firmware"),
            hw_version_input: single_line("1.7-BD-00"),
            hw_version2_input: single_line("Optional (omit if unused)"),
            image_version_input: single_line("218"),
            api_signature_input: single_line("Optional (omit if unused)"),
            media_referer_input: single_line("Optional HTTP/HTTPS Referer"),
            username_input: single_line("Optional username"),
            password_input,
            password_masked: true,
            stb_lang_input: single_line("en_US@rg=dezzzz"),
            timezone_input: single_line("Europe/Berlin"),
            client_type_input: single_line("STB"),
            num_banks_input: single_line("2"),
            video_out_input: single_line("hdmi"),
            hd: true,
            language_input: single_line("English"),
            quality: 1080,
            max_connections: DEFAULT_MAX_CONNECTIONS,
            max_concurrent_jobs: DEFAULT_MAX_CONCURRENT_JOBS,
            chunk_size_mb: DEFAULT_CHUNK_SIZE_MB,
            output_dir_input: single_line("Default Downloads directory"),
            device_scroll: 0,
            validation_errors: Vec::new(),
            soft_hints: Vec::new(),
        }
    }

    #[must_use]
    pub fn for_edit(profile: &ProviderProfile) -> Self {
        let mut form = Self::new_empty();
        form.edit_id = Some(profile.id);
        form.name_input.insert_str(&profile.name);
        form.url_input.insert_str(profile.portal_url.as_str());
        form.allow_insecure_http = profile.allow_insecure_http;
        form.secret_backend = profile.secret_backend;
        form.saved_has_password = profile.has_portal_auth;
        form.saved_identity = profile.identity_summary;

        let dp = &profile.device_profile;
        form.device_preset = dp.preset;
        set_opt(&mut form.stb_type_input, dp.stb_type.as_deref());
        set_opt(&mut form.portal_ua_input, dp.portal_user_agent.as_deref());
        set_opt(&mut form.x_ua_input, dp.x_user_agent.as_deref());
        set_opt(&mut form.media_ua_input, dp.media_user_agent.as_deref());
        set_opt(&mut form.firmware_ver_input, dp.firmware_ver.as_deref());
        set_opt(&mut form.hw_version_input, dp.hw_version.as_deref());
        set_opt(&mut form.hw_version2_input, dp.hw_version_2.as_deref());
        set_opt(&mut form.image_version_input, dp.image_version.as_deref());
        set_opt(&mut form.api_signature_input, dp.api_signature.as_deref());
        set_opt(
            &mut form.media_referer_input,
            dp.media_referer.as_ref().map(MediaUrl::as_str),
        );
        set_opt(&mut form.username_input, profile.portal_username.as_deref());
        set_opt(&mut form.stb_lang_input, dp.stb_lang.as_deref());
        set_opt(&mut form.timezone_input, dp.timezone.as_deref());
        set_opt(&mut form.client_type_input, dp.client_type.as_deref());
        set_opt(&mut form.num_banks_input, dp.num_banks.as_deref());
        set_opt(&mut form.video_out_input, dp.video_out.as_deref());
        form.hd = dp.hd;
        set_opt(
            &mut form.language_input,
            profile.default_language.as_deref(),
        );
        form.quality = profile.default_quality.get();
        form.max_connections = profile.max_connections;
        form.max_concurrent_jobs = profile.max_concurrent_jobs;
        form.chunk_size_mb = profile.chunk_size_mb;
        if let Some(dir) = &profile.default_output_dir {
            form.output_dir_input.insert_str(dir.to_string_lossy());
        }
        form
    }

    pub fn set_tab(&mut self, tab: ProviderFormTab) {
        self.active_tab = tab;
        self.focused_field = tab.fields()[0];
        self.device_scroll = 0;
    }

    pub fn cycle_tab(&mut self, forward: bool) {
        let idx = ProviderFormTab::ALL
            .iter()
            .position(|&t| t == self.active_tab)
            .unwrap_or(0);
        let len = ProviderFormTab::ALL.len();
        let next = if forward {
            (idx + 1) % len
        } else {
            idx.checked_sub(1).unwrap_or(len - 1)
        };
        self.set_tab(ProviderFormTab::ALL[next]);
    }

    pub fn apply_selected_preset_defaults(&mut self) {
        let defs = self.device_preset.defaults();
        replace_text(&mut self.stb_type_input, defs.stb_type);
        replace_text(&mut self.portal_ua_input, defs.portal_user_agent);
        replace_text(&mut self.x_ua_input, defs.x_user_agent.unwrap_or(""));
        replace_text(&mut self.firmware_ver_input, defs.firmware_ver);
        replace_text(&mut self.hw_version_input, defs.hw_version);
        replace_text(&mut self.image_version_input, defs.image_version);
        self.refresh_validation();
    }

    pub fn toggle_mac_reveal(&mut self) {
        self.mac_masked = !self.mac_masked;
        toggle_mask(&mut self.mac_input, self.mac_masked);
    }

    pub fn toggle_password_reveal(&mut self) {
        self.password_masked = !self.password_masked;
        toggle_mask(&mut self.password_input, self.password_masked);
    }

    pub fn toggle_device_secrets_reveal(&mut self) {
        self.device_secrets_masked = !self.device_secrets_masked;
        for area in [
            &mut self.sn_input,
            &mut self.device_id_input,
            &mut self.device_id2_input,
            &mut self.signature_input,
        ] {
            toggle_mask(area, self.device_secrets_masked);
        }
    }

    pub fn clear_focused_optional_secret(&mut self) {
        match self.focused_field {
            ProviderFormField::Password => {
                self.clear_password = !self.clear_password;
                replace_text(&mut self.password_input, "");
            }
            ProviderFormField::SerialNumber => {
                self.clear_sn = !self.clear_sn;
                replace_text(&mut self.sn_input, "");
            }
            ProviderFormField::DeviceId => {
                self.clear_device_id = !self.clear_device_id;
                replace_text(&mut self.device_id_input, "");
            }
            ProviderFormField::DeviceId2 => {
                self.clear_device_id2 = !self.clear_device_id2;
                replace_text(&mut self.device_id2_input, "");
            }
            ProviderFormField::Signature => {
                self.clear_signature = !self.clear_signature;
                replace_text(&mut self.signature_input, "");
            }
            _ => {}
        }
    }

    pub fn refresh_validation(&mut self) {
        self.validation_errors = self.validate();
        self.soft_hints = self.collect_soft_hints();
    }

    pub fn build_device_profile(&self) -> Result<DeviceProfile, String> {
        let media_referer = match opt_text(&self.media_referer_input) {
            Some(raw) => Some(MediaUrl::parse(&raw).map_err(|e| e.to_string())?),
            None => None,
        };
        let profile = DeviceProfile {
            preset: self.device_preset,
            stb_type: opt_text(&self.stb_type_input),
            portal_user_agent: opt_text(&self.portal_ua_input),
            x_user_agent: opt_text(&self.x_ua_input),
            media_user_agent: opt_text(&self.media_ua_input),
            firmware_ver: opt_text(&self.firmware_ver_input),
            hw_version: opt_text(&self.hw_version_input),
            hw_version_2: opt_text(&self.hw_version2_input),
            image_version: opt_text(&self.image_version_input),
            api_signature: opt_text(&self.api_signature_input),
            stb_lang: opt_text(&self.stb_lang_input),
            timezone: opt_text(&self.timezone_input),
            client_type: opt_text(&self.client_type_input),
            num_banks: opt_text(&self.num_banks_input),
            video_out: opt_text(&self.video_out_input),
            hd: self.hd,
            media_referer,
        };
        profile.validate().map_err(|e| e.to_string())?;
        Ok(profile)
    }

    #[must_use]
    pub fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if text_val(&self.name_input).trim().is_empty() {
            errors.push("Name is required".to_owned());
        }
        if let Err(err) = PortalUrl::parse(text_val(&self.url_input), self.allow_insecure_http) {
            errors.push(err.to_string());
        }
        let mac_raw = text_val(&self.mac_input).trim();
        if (!mac_raw.is_empty() || self.edit_id.is_none()) && MacAddress::parse(mac_raw).is_err() {
            errors.push("Valid MAC address required (XX:XX:XX:XX:XX:XX)".to_owned());
        }
        if let Err(err) = self.build_device_profile() {
            errors.push(err);
        }
        for (input, kind) in [
            (&self.sn_input, DeviceSecretKind::SerialNumber),
            (&self.device_id_input, DeviceSecretKind::DeviceId),
            (&self.device_id2_input, DeviceSecretKind::DeviceId2),
            (&self.signature_input, DeviceSecretKind::Signature),
        ] {
            if let Some(raw) = opt_text(input) {
                if let Err(err) = DeviceSecretId::parse(&raw, kind.max_len()) {
                    errors.push(err.to_string());
                }
            }
        }
        if let Err(err) = validate_provider_concurrency(
            self.max_connections,
            self.max_concurrent_jobs,
            self.chunk_size_mb,
        ) {
            errors.push(err.to_string());
        }
        errors
    }

    #[must_use]
    pub fn collect_soft_hints(&self) -> Vec<String> {
        let mut hints = Vec::new();
        for (input, kind) in [
            (&self.sn_input, DeviceSecretKind::SerialNumber),
            (&self.device_id_input, DeviceSecretKind::DeviceId),
            (&self.device_id2_input, DeviceSecretKind::DeviceId2),
            (&self.signature_input, DeviceSecretKind::Signature),
        ] {
            if let Some(raw) = opt_text(input) {
                if let Ok(parsed) = DeviceSecretId::parse(&raw, kind.max_len()) {
                    if let Some(hint) = parsed.format_hint(kind) {
                        hints.push(hint.to_owned());
                    }
                }
            }
        }
        hints
    }

    #[must_use]
    pub fn to_draft(&self) -> Option<ProviderDraft> {
        if !self.validate().is_empty() {
            return None;
        }
        let portal_url =
            PortalUrl::parse(text_val(&self.url_input), self.allow_insecure_http).ok()?;
        let mac = MacAddress::parse(text_val(&self.mac_input)).ok()?;
        let default_quality = QualityHeight::new(self.quality).ok()?;
        let device_profile = self.build_device_profile().ok()?;
        let device_secrets = DeviceSecrets {
            serial_number: opt_text(&self.sn_input).map(SecretString::from),
            device_id: opt_text(&self.device_id_input).map(SecretString::from),
            device_id2: opt_text(&self.device_id2_input).map(SecretString::from),
            signature: opt_text(&self.signature_input).map(SecretString::from),
        };
        Some(ProviderDraft {
            name: text_val(&self.name_input).trim().to_owned(),
            portal_url,
            allow_insecure_http: self.allow_insecure_http,
            secret_backend: self.secret_backend,
            mac,
            portal_username: opt_text(&self.username_input),
            portal_password: opt_text(&self.password_input).map(SecretString::from),
            default_language: opt_text(&self.language_input),
            default_quality,
            default_output_dir: opt_text(&self.output_dir_input).map(PathBuf::from),
            max_connections: self.max_connections,
            max_concurrent_jobs: self.max_concurrent_jobs,
            chunk_size_mb: self.chunk_size_mb,
            device_profile,
            device_secrets,
        })
    }

    #[must_use]
    pub fn to_patch(&self) -> Option<ProviderPatch> {
        if !self.validate().is_empty() {
            return None;
        }
        let portal_url =
            PortalUrl::parse(text_val(&self.url_input), self.allow_insecure_http).ok()?;
        let default_quality = QualityHeight::new(self.quality).ok()?;
        let device_profile = self.build_device_profile().ok()?;
        Some(ProviderPatch {
            name: Some(text_val(&self.name_input).trim().to_owned()),
            portal_url: Some(portal_url),
            allow_insecure_http: Some(self.allow_insecure_http),
            portal_username: Some(opt_text(&self.username_input)),
            has_portal_auth: None,
            default_language: Some(opt_text(&self.language_input)),
            default_quality: Some(default_quality),
            default_output_dir: Some(opt_text(&self.output_dir_input).map(PathBuf::from)),
            max_connections: Some(self.max_connections),
            max_concurrent_jobs: Some(self.max_concurrent_jobs),
            chunk_size_mb: Some(self.chunk_size_mb),
            device_profile: Some(device_profile),
            identity_summary: None,
            mac: secret_patch(&self.mac_input, false),
            portal_password: secret_patch(&self.password_input, self.clear_password),
            serial_number: secret_patch(&self.sn_input, self.clear_sn),
            device_id: secret_patch(&self.device_id_input, self.clear_device_id),
            device_id2: secret_patch(&self.device_id2_input, self.clear_device_id2),
            signature: secret_patch(&self.signature_input, self.clear_signature),
        })
    }

    pub fn active_textarea_mut(&mut self) -> Option<&mut TextArea<'static>> {
        match self.focused_field {
            ProviderFormField::Name => Some(&mut self.name_input),
            ProviderFormField::PortalUrl => Some(&mut self.url_input),
            ProviderFormField::Mac => Some(&mut self.mac_input),
            ProviderFormField::StbType => Some(&mut self.stb_type_input),
            ProviderFormField::SerialNumber => Some(&mut self.sn_input),
            ProviderFormField::DeviceId => Some(&mut self.device_id_input),
            ProviderFormField::DeviceId2 => Some(&mut self.device_id2_input),
            ProviderFormField::Signature => Some(&mut self.signature_input),
            ProviderFormField::PortalUserAgent => Some(&mut self.portal_ua_input),
            ProviderFormField::XUserAgent => Some(&mut self.x_ua_input),
            ProviderFormField::MediaUserAgent => Some(&mut self.media_ua_input),
            ProviderFormField::FirmwareVer => Some(&mut self.firmware_ver_input),
            ProviderFormField::HwVersion => Some(&mut self.hw_version_input),
            ProviderFormField::HwVersion2 => Some(&mut self.hw_version2_input),
            ProviderFormField::ImageVersion => Some(&mut self.image_version_input),
            ProviderFormField::ApiSignature => Some(&mut self.api_signature_input),
            ProviderFormField::MediaReferer => Some(&mut self.media_referer_input),
            ProviderFormField::Username => Some(&mut self.username_input),
            ProviderFormField::Password => Some(&mut self.password_input),
            ProviderFormField::StbLang => Some(&mut self.stb_lang_input),
            ProviderFormField::Timezone => Some(&mut self.timezone_input),
            ProviderFormField::ClientType => Some(&mut self.client_type_input),
            ProviderFormField::NumBanks => Some(&mut self.num_banks_input),
            ProviderFormField::VideoOut => Some(&mut self.video_out_input),
            ProviderFormField::Language => Some(&mut self.language_input),
            ProviderFormField::OutputDir => Some(&mut self.output_dir_input),
            ProviderFormField::AllowInsecureHttp
            | ProviderFormField::SecretBackend
            | ProviderFormField::DevicePreset
            | ProviderFormField::Hd
            | ProviderFormField::Quality
            | ProviderFormField::MaxConnections
            | ProviderFormField::MaxConcurrentJobs
            | ProviderFormField::ChunkSizeMb => None,
        }
    }

    pub fn cycle_preset(&mut self, forward: bool) {
        let idx = DevicePreset::ALL
            .iter()
            .position(|&p| p == self.device_preset)
            .unwrap_or(0);
        let len = DevicePreset::ALL.len();
        let next = if forward {
            (idx + 1) % len
        } else {
            idx.checked_sub(1).unwrap_or(len - 1)
        };
        self.device_preset = DevicePreset::ALL[next];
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
}

fn secret_patch(input: &TextArea<'_>, clear_flag: bool) -> SecretPatch {
    if clear_flag {
        SecretPatch::Clear
    } else if let Some(val) = opt_text(input) {
        SecretPatch::Replace(SecretString::from(val))
    } else {
        SecretPatch::Keep
    }
}

fn set_opt(area: &mut TextArea<'_>, value: Option<&str>) {
    if let Some(v) = value {
        area.insert_str(v);
    }
}

fn replace_text(area: &mut TextArea<'_>, value: &str) {
    area.select_all();
    area.delete_char();
    if !value.is_empty() {
        area.insert_str(value);
    }
}

fn toggle_mask(area: &mut TextArea<'_>, masked: bool) {
    if masked {
        area.set_mask_char('●');
    } else {
        area.clear_mask_char();
    }
}

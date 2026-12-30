//! WHAT: Pure form state for `SubtitleSettingsModal` with masked `OpenSubtitles` secrets.
//! WHY:  Keeps tri-state `SecretPatch` logic, quota pill formatting, and field nav unit-testable.
//! FLOW: `SubtitleSettings` -> Edited fields -> `to_settings_and_patches()` + live test overrides.

use app_domain::device_profile::SecretPatch;
use app_domain::subtitle::{
    parse_language_list_csv, OutputContainer, SubtitlePolicy, SubtitleSettings,
};
use ratatui_textarea::TextArea;
use secrecy::SecretString;

use crate::state::{opt_text, single_line, text_val};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleFormField {
    OpenSubtitlesEnabled,
    ApiKey,
    Username,
    Password,
    DefaultContainer,
    Policy,
    PreferredLanguages,
    DefaultTrackOn,
    ExcludeMachineTranslated,
    ExcludeHearingImpaired,
}

impl SubtitleFormField {
    pub const ALL: [Self; 10] = [
        Self::OpenSubtitlesEnabled,
        Self::ApiKey,
        Self::Username,
        Self::Password,
        Self::DefaultContainer,
        Self::Policy,
        Self::PreferredLanguages,
        Self::DefaultTrackOn,
        Self::ExcludeMachineTranslated,
        Self::ExcludeHearingImpaired,
    ];
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct SubtitleSettingsFormState {
    pub opensubtitles_enabled: bool,
    pub api_key_input: TextArea<'static>,
    pub has_saved_api_key: bool,
    pub clear_api_key: bool,
    pub reveal_api_key: bool,
    pub username_input: TextArea<'static>,
    pub password_input: TextArea<'static>,
    pub has_saved_password: bool,
    pub clear_password: bool,
    pub reveal_password: bool,
    pub default_container: OutputContainer,
    pub policy: SubtitlePolicy,
    pub languages_input: TextArea<'static>,
    pub default_track_on: bool,
    pub exclude_machine_translated: bool,
    pub exclude_hearing_impaired: bool,
    pub remaining_quota: Option<u32>,
    pub quota_reset_at: Option<String>,
    pub test_status: Option<String>,
    pub testing: bool,
    pub focused_field: SubtitleFormField,
    pub validation_error: Option<String>,
}

impl SubtitleSettingsFormState {
    #[must_use]
    pub fn from_settings(settings: &SubtitleSettings) -> Self {
        let mut username_input = single_line("Optional OpenSubtitles username");
        if let Some(u) = &settings.opensubtitles_username {
            username_input.insert_str(u);
        }
        let mut languages_input = single_line("eng, hin");
        let langs_csv: Vec<&str> = settings
            .preferred_languages
            .iter()
            .map(app_domain::subtitle::SubtitleLanguage::iso639_2)
            .collect();
        if !langs_csv.is_empty() {
            languages_input.insert_str(langs_csv.join(", "));
        }
        Self {
            opensubtitles_enabled: settings.opensubtitles_enabled,
            api_key_input: single_line(if settings.opensubtitles_has_api_key {
                "[Saved — leave blank to keep]"
            } else {
                "Paste OpenSubtitles API key"
            }),
            has_saved_api_key: settings.opensubtitles_has_api_key,
            clear_api_key: false,
            reveal_api_key: false,
            username_input,
            password_input: single_line(if settings.opensubtitles_has_password {
                "[Saved — leave blank to keep]"
            } else {
                "Optional password"
            }),
            has_saved_password: settings.opensubtitles_has_password,
            clear_password: false,
            reveal_password: false,
            default_container: settings.default_container,
            policy: settings.policy,
            languages_input,
            default_track_on: settings.default_track_on,
            exclude_machine_translated: settings.exclude_machine_translated,
            exclude_hearing_impaired: settings.exclude_hearing_impaired,
            remaining_quota: settings.opensubtitles_remaining_quota,
            quota_reset_at: settings.opensubtitles_quota_reset_at.clone(),
            test_status: None,
            testing: false,
            focused_field: SubtitleFormField::OpenSubtitlesEnabled,
            validation_error: None,
        }
    }

    pub fn advance_field(&mut self, forward: bool) {
        let all = SubtitleFormField::ALL;
        let idx = all
            .iter()
            .position(|&f| f == self.focused_field)
            .unwrap_or(0);
        let next = if forward {
            (idx + 1) % all.len()
        } else {
            idx.checked_sub(1).unwrap_or(all.len() - 1)
        };
        self.focused_field = all[next];
    }

    pub fn cycle_policy(&mut self, forward: bool) {
        let all = SubtitlePolicy::ALL;
        let idx = all.iter().position(|&p| p == self.policy).unwrap_or(0);
        let next = if forward {
            (idx + 1) % all.len()
        } else {
            idx.checked_sub(1).unwrap_or(all.len() - 1)
        };
        self.policy = all[next];
    }

    pub fn toggle_container(&mut self) {
        self.default_container = match self.default_container {
            OutputContainer::Mp4 => OutputContainer::Mkv,
            OutputContainer::Mkv => OutputContainer::Mp4,
        };
    }

    pub fn active_textarea_mut(&mut self) -> Option<&mut TextArea<'static>> {
        match self.focused_field {
            SubtitleFormField::ApiKey => {
                self.clear_api_key = false;
                Some(&mut self.api_key_input)
            }
            SubtitleFormField::Username => Some(&mut self.username_input),
            SubtitleFormField::Password => {
                self.clear_password = false;
                Some(&mut self.password_input)
            }
            SubtitleFormField::PreferredLanguages => Some(&mut self.languages_input),
            _ => None,
        }
    }

    pub fn clear_focused_secret(&mut self) {
        match self.focused_field {
            SubtitleFormField::ApiKey if self.has_saved_api_key => {
                self.api_key_input.select_all();
                self.api_key_input.delete_char();
                self.clear_api_key = true;
            }
            SubtitleFormField::Password if self.has_saved_password => {
                self.password_input.select_all();
                self.password_input.delete_char();
                self.clear_password = true;
            }
            _ => {}
        }
    }

    #[must_use]
    pub fn quota_pill(&self) -> Option<String> {
        self.remaining_quota.map(|rem| format!("{rem} left today"))
    }

    pub fn refresh_validation(&mut self) {
        self.validation_error = parse_language_list_csv(text_val(&self.languages_input))
            .err()
            .map(|e| e.to_string());
    }

    pub fn to_settings_and_patches(
        &self,
    ) -> Result<(SubtitleSettings, SecretPatch, SecretPatch), String> {
        let preferred_languages =
            parse_language_list_csv(text_val(&self.languages_input)).map_err(|e| e.to_string())?;
        let api_key_patch = build_secret_patch(&self.api_key_input, self.clear_api_key);
        let password_patch = build_secret_patch(&self.password_input, self.clear_password);
        let settings = SubtitleSettings {
            default_container: self.default_container,
            policy: self.policy,
            preferred_languages,
            max_opensubtitles_per_video: 1,
            default_track_on: self.default_track_on,
            exclude_hearing_impaired: self.exclude_hearing_impaired,
            exclude_machine_translated: self.exclude_machine_translated,
            opensubtitles_enabled: self.opensubtitles_enabled,
            opensubtitles_username: opt_text(&self.username_input),
            opensubtitles_has_api_key: match &api_key_patch {
                SecretPatch::Keep => self.has_saved_api_key,
                SecretPatch::Replace(_) => true,
                SecretPatch::Clear => false,
            },
            opensubtitles_has_password: match &password_patch {
                SecretPatch::Keep => self.has_saved_password,
                SecretPatch::Replace(_) => true,
                SecretPatch::Clear => false,
            },
            opensubtitles_remaining_quota: self.remaining_quota,
            opensubtitles_quota_reset_at: self.quota_reset_at.clone(),
        };
        Ok((settings, api_key_patch, password_patch))
    }

    #[must_use]
    pub fn test_overrides(&self) -> (Option<SecretString>, Option<String>, Option<SecretString>) {
        let key = opt_text(&self.api_key_input).map(SecretString::from);
        let user = opt_text(&self.username_input);
        let pass = opt_text(&self.password_input).map(SecretString::from);
        (key, user, pass)
    }
}

fn build_secret_patch(input: &TextArea<'static>, clear: bool) -> SecretPatch {
    if clear {
        SecretPatch::Clear
    } else if let Some(val) = opt_text(input) {
        SecretPatch::Replace(SecretString::from(val))
    } else {
        SecretPatch::Keep
    }
}

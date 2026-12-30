//! WHAT: Pure reducer handlers for `SubtitleSettingsModal` and post-hoc `[ + Embed Subs ]`.
//! WHY:  Isolates `OpenSubtitles` vault patches, key testing, and embed dispatch from `reducer.rs`.
//! FLOW: Modal key / Inspector click -> `PendingSubtitleEffect` -> `Effect`.

use app_domain::vod::VodItem;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::action::{Effect, PendingSubtitleEffect};
use crate::input_adapter::crossterm_to_textarea_input;
use crate::state::{AppState, ModalState, ToastLevel};
use crate::subtitle_form::{SubtitleFormField, SubtitleSettingsFormState};

pub fn open_subtitle_settings_modal(state: &mut AppState) -> Vec<Effect> {
    state.modal = Some(ModalState::SubtitleSettings(Box::new(
        SubtitleSettingsFormState::from_settings(&state.subtitle_settings),
    )));
    vec![Effect::LoadSubtitleSettings]
}

pub fn handle_subtitle_settings_key(
    state: &mut AppState,
    mut form: SubtitleSettingsFormState,
    key: KeyEvent,
) -> Vec<Effect> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if key.code == KeyCode::Esc {
        return Vec::new();
    }
    if ctrl && matches!(key.code, KeyCode::Char('s' | 'S')) {
        return submit_subtitle_settings(state, form);
    }
    if ctrl && matches!(key.code, KeyCode::Char('t' | 'T')) {
        let (key_ov, user_ov, pass_ov) = form.test_overrides();
        form.testing = true;
        form.test_status = None;
        state
            .pending_subtitles
            .push_back(PendingSubtitleEffect::TestOpenSubtitles {
                api_key_override: key_ov,
                username_override: user_ov,
                password_override: pass_ov,
            });
        state.modal = Some(ModalState::SubtitleSettings(Box::new(form)));
        return vec![Effect::TestOpenSubtitles];
    }
    if ctrl && matches!(key.code, KeyCode::Char('r' | 'R')) {
        match form.focused_field {
            SubtitleFormField::Password => form.reveal_password = !form.reveal_password,
            _ => form.reveal_api_key = !form.reveal_api_key,
        }
        state.modal = Some(ModalState::SubtitleSettings(Box::new(form)));
        return Vec::new();
    }
    if ctrl && matches!(key.code, KeyCode::Char('x' | 'X')) {
        form.clear_focused_secret();
        state.modal = Some(ModalState::SubtitleSettings(Box::new(form)));
        return Vec::new();
    }
    match key.code {
        KeyCode::Tab | KeyCode::Down => form.advance_field(true),
        KeyCode::BackTab | KeyCode::Up => form.advance_field(false),
        _ if handle_toggle(&mut form, key.code) => {}
        _ => {
            if let Some(area) = form.active_textarea_mut() {
                area.input(crossterm_to_textarea_input(key));
            }
            form.refresh_validation();
        }
    }
    state.modal = Some(ModalState::SubtitleSettings(Box::new(form)));
    Vec::new()
}

pub fn submit_subtitle_settings(
    state: &mut AppState,
    mut form: SubtitleSettingsFormState,
) -> Vec<Effect> {
    match form.to_settings_and_patches() {
        Ok((settings, api_key_patch, password_patch)) => {
            state
                .pending_subtitles
                .push_back(PendingSubtitleEffect::Save {
                    settings,
                    api_key_patch,
                    password_patch,
                });
            vec![Effect::SaveSubtitleSettings]
        }
        Err(err) => {
            form.validation_error = Some(err);
            state.modal = Some(ModalState::SubtitleSettings(Box::new(form)));
            Vec::new()
        }
    }
}

pub fn trigger_embed_subs_for_selected(state: &mut AppState) -> Vec<Effect> {
    let Some(item): Option<VodItem> = state.library.selected_item().cloned() else {
        return Vec::new();
    };
    let Some(job) = state.downloads.verified_job_for_vod(&item.id).cloned() else {
        state.push_toast(
            ToastLevel::Warning,
            "Download this title first before embedding subtitles",
        );
        return Vec::new();
    };
    state
        .pending_subtitles
        .push_back(PendingSubtitleEffect::Attach {
            video_path: job.output_path,
            title: item.name,
            year: item.year,
            season_number: job.season_number,
            episode_number: job.episode_number,
            imdb_id: item.imdb_id,
            tmdb_id: item.tmdb_id,
            languages: state.subtitle_settings.preferred_languages.clone(),
            container: job.container,
        });
    state.push_toast(ToastLevel::Info, "Embedding soft subtitles…");
    vec![Effect::AttachSubtitles]
}

fn handle_toggle(form: &mut SubtitleSettingsFormState, code: KeyCode) -> bool {
    match (form.focused_field, code) {
        (
            SubtitleFormField::OpenSubtitlesEnabled,
            KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right,
        ) => {
            form.opensubtitles_enabled = !form.opensubtitles_enabled;
            true
        }
        (
            SubtitleFormField::DefaultTrackOn,
            KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right,
        ) => {
            form.default_track_on = !form.default_track_on;
            true
        }
        (
            SubtitleFormField::ExcludeMachineTranslated,
            KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right,
        ) => {
            form.exclude_machine_translated = !form.exclude_machine_translated;
            true
        }
        (
            SubtitleFormField::ExcludeHearingImpaired,
            KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right,
        ) => {
            form.exclude_hearing_impaired = !form.exclude_hearing_impaired;
            true
        }
        (
            SubtitleFormField::DefaultContainer,
            KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right,
        ) => {
            form.toggle_container();
            true
        }
        (SubtitleFormField::Policy, KeyCode::Left) => {
            form.cycle_policy(false);
            true
        }
        (SubtitleFormField::Policy, KeyCode::Right | KeyCode::Char(' ')) => {
            form.cycle_policy(true);
            true
        }
        _ => false,
    }
}

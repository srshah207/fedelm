//! WHAT: Reducer handlers for `DownloadOptionsModal` submission and `DownloadsView` actions.
//! WHY:  Keeps queue validation, cancel/retry/clear dispatch, and focus logic out of `reducer.rs`.
//! FLOW: Key/Click event -> Options validation or job action -> `Effect::Enqueue/Cancel/Retry`.

use app_domain::download::DownloadStatus;
use app_domain::vod::VodKind;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::action::Effect;
use crate::download_options::{DownloadOptionField, DownloadOptionsState};
use crate::input_adapter::crossterm_to_textarea_input;
use crate::layout_map::DownloadTabButton;
use crate::state::{AppState, ModalState, ToastLevel};

pub fn open_download_modal(state: &mut AppState) -> Vec<Effect> {
    let Some(provider) = state.active_provider().cloned() else {
        state.push_toast(ToastLevel::Warning, "Select an active provider first");
        return Vec::new();
    };

    if let Some(drill) = &state.library.drill_down {
        let selected_season = drill
            .tree_state
            .selected()
            .first()
            .and_then(|key| key.strip_prefix("s:"))
            .and_then(|sid| drill.seasons.iter().find(|s| s.id == sid))
            .or_else(|| drill.seasons.first());
        let Some(season) = selected_season else {
            state.push_toast(ToastLevel::Warning, "Wait for seasons to load first");
            return Vec::new();
        };
        let candidates = if drill.selected_episode_ids.is_empty() {
            drill
                .episodes_by_season
                .get(&season.id)
                .into_iter()
                .flatten()
                .map(|ep| {
                    let file = drill
                        .files_by_episode
                        .get(&ep.id)
                        .and_then(|files| files.first().cloned());
                    (season.number, ep.number, file)
                })
                .collect()
        } else {
            let mut out = Vec::new();
            for s in &drill.seasons {
                if let Some(eps) = drill.episodes_by_season.get(&s.id) {
                    for ep in eps {
                        if drill.selected_episode_ids.contains(&ep.id) {
                            let file = drill
                                .files_by_episode
                                .get(&ep.id)
                                .and_then(|files| files.first().cloned());
                            out.push((s.number, ep.number, file));
                        }
                    }
                }
            }
            out
        };
        let opts = DownloadOptionsState::for_series(
            &provider,
            drill.vod.clone(),
            season.number,
            candidates,
        )
        .with_subtitle_settings(&state.subtitle_settings);
        state.modal = Some(ModalState::DownloadOptions(Box::new(opts)));
        return Vec::new();
    }

    let Some(item) = state.library.items.get(state.library.selected_row).cloned() else {
        return Vec::new();
    };
    let opts = if item.kind == VodKind::Series {
        DownloadOptionsState::for_series(&provider, item, 1, Vec::new())
    } else {
        DownloadOptionsState::for_movie(&provider, item)
    }
    .with_subtitle_settings(&state.subtitle_settings);
    state.modal = Some(ModalState::DownloadOptions(Box::new(opts)));
    Vec::new()
}

pub fn handle_download_options_key(
    state: &mut AppState,
    mut opts: DownloadOptionsState,
    key: KeyEvent,
) -> Vec<Effect> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if key.code == KeyCode::Esc {
        return Vec::new();
    }
    if (ctrl && matches!(key.code, KeyCode::Char('s' | 'S'))) || key.code == KeyCode::Enter {
        return submit_download_options(state, opts);
    }
    match key.code {
        KeyCode::Tab | KeyCode::Down => opts.advance_field(true),
        KeyCode::BackTab | KeyCode::Up => opts.advance_field(false),
        KeyCode::Left if opts.focused_field == DownloadOptionField::Quality => {
            opts.cycle_quality(false);
        }
        KeyCode::Right | KeyCode::Char(' ')
            if opts.focused_field == DownloadOptionField::Quality =>
        {
            opts.cycle_quality(true);
        }
        KeyCode::Left if opts.focused_field == DownloadOptionField::MaxConnections => {
            opts.adjust_connections(-1);
        }
        KeyCode::Right if opts.focused_field == DownloadOptionField::MaxConnections => {
            opts.adjust_connections(1);
        }
        KeyCode::Left | KeyCode::Right | KeyCode::Char(' ')
            if opts.focused_field == DownloadOptionField::Container =>
        {
            opts.toggle_container();
        }
        KeyCode::Left if opts.focused_field == DownloadOptionField::SubtitlePolicy => {
            opts.cycle_subtitle_policy(false);
        }
        KeyCode::Right | KeyCode::Char(' ')
            if opts.focused_field == DownloadOptionField::SubtitlePolicy =>
        {
            opts.cycle_subtitle_policy(true);
        }
        _ => {
            if let Some(area) = opts.active_textarea_mut() {
                area.input(crossterm_to_textarea_input(key));
            }
            opts.refresh_validation();
        }
    }
    state.modal = Some(ModalState::DownloadOptions(Box::new(opts)));
    Vec::new()
}

pub fn submit_download_options(
    state: &mut AppState,
    mut opts: DownloadOptionsState,
) -> Vec<Effect> {
    let ffmpeg_ready = state
        .ffmpeg_caps
        .as_ref()
        .is_some_and(app_domain::download::FfmpegCapabilities::is_ready);
    match opts.build_requests(ffmpeg_ready) {
        Ok(requests) => {
            state.pending_downloads.push_back(requests);
            vec![Effect::EnqueueDownloads]
        }
        Err(err) => {
            opts.validation_error = Some(err);
            state.modal = Some(ModalState::DownloadOptions(Box::new(opts)));
            Vec::new()
        }
    }
}

pub fn handle_downloads_tab_key(state: &mut AppState, key: KeyEvent) -> Vec<Effect> {
    match key.code {
        KeyCode::Down | KeyCode::Char('j') => {
            if !state.downloads.jobs.is_empty() {
                state.downloads.selected_job_idx =
                    (state.downloads.selected_job_idx + 1).min(state.downloads.jobs.len() - 1);
            }
            Vec::new()
        }
        KeyCode::Up | KeyCode::Char('k') => {
            state.downloads.selected_job_idx = state.downloads.selected_job_idx.saturating_sub(1);
            Vec::new()
        }
        KeyCode::Char('p') => handle_download_button(state, DownloadTabButton::Pause),
        KeyCode::Char('c') => handle_download_button(state, DownloadTabButton::Cancel),
        KeyCode::Char('r') => handle_download_button(state, DownloadTabButton::Resume),
        KeyCode::Char('X') => handle_download_button(state, DownloadTabButton::Discard),
        KeyCode::Char('C') => handle_download_button(state, DownloadTabButton::ClearCompleted),
        _ => Vec::new(),
    }
}

pub fn handle_download_button(state: &mut AppState, btn: DownloadTabButton) -> Vec<Effect> {
    match btn {
        DownloadTabButton::Pause => state
            .downloads
            .jobs
            .get(state.downloads.selected_job_idx)
            .filter(|j| {
                matches!(
                    j.status,
                    DownloadStatus::Queued
                        | DownloadStatus::Downloading
                        | DownloadStatus::FetchingSubtitles
                        | DownloadStatus::Muxing
                        | DownloadStatus::Verifying
                )
            })
            .map(|j| vec![Effect::PauseDownload(j.id)])
            .unwrap_or_default(),
        DownloadTabButton::Cancel => state
            .downloads
            .jobs
            .get(state.downloads.selected_job_idx)
            .filter(|j| {
                matches!(
                    j.status,
                    DownloadStatus::Queued
                        | DownloadStatus::Downloading
                        | DownloadStatus::FetchingSubtitles
                        | DownloadStatus::Muxing
                        | DownloadStatus::Verifying
                )
            })
            .map(|j| {
                vec![Effect::CancelDownload {
                    job_id: j.id,
                    discard: false,
                }]
            })
            .unwrap_or_default(),
        DownloadTabButton::Discard => {
            if let Some(j) = state.downloads.jobs.get(state.downloads.selected_job_idx) {
                if !matches!(j.status, DownloadStatus::Completed) {
                    state.modal = Some(ModalState::ConfirmDiscardDownload {
                        job_id: j.id,
                        title: j.title.clone(),
                    });
                }
            }
            Vec::new()
        }
        DownloadTabButton::Resume => state
            .downloads
            .jobs
            .get(state.downloads.selected_job_idx)
            .filter(|j| {
                matches!(
                    j.status,
                    DownloadStatus::Paused | DownloadStatus::Failed | DownloadStatus::Cancelled
                )
            })
            .map(|j| vec![Effect::ResumeDownload(j.id)])
            .unwrap_or_default(),
        DownloadTabButton::ClearCompleted => vec![Effect::ClearCompletedDownloads],
    }
}

pub fn handle_confirm_discard_key(
    state: &mut AppState,
    job_id: uuid::Uuid,
    title: String,
    key: KeyEvent,
) -> Vec<Effect> {
    match key.code {
        KeyCode::Char('y' | 'Y') | KeyCode::Enter => vec![Effect::CancelDownload {
            job_id,
            discard: true,
        }],
        KeyCode::Esc | KeyCode::Char('n' | 'N') => Vec::new(),
        _ => {
            state.modal = Some(ModalState::ConfirmDiscardDownload { job_id, title });
            Vec::new()
        }
    }
}

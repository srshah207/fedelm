//! WHAT: Reducer handlers for `DownloadOptionsModal` submission and `DownloadsView` actions.
//! WHY:  Keeps queue validation, cancel/retry/clear dispatch, and focus logic out of `reducer.rs`.
//! FLOW: Key/Click event -> Options validation or job action -> `Effect::Enqueue/Cancel/Retry`.

use app_domain::download::DownloadStatus;
use app_domain::vod::VodKind;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::action::Effect;
use crate::download_options::{
    CandidateEpisode, DownloadOptionField, DownloadOptionsState, DownloadScope,
};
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
        let has_checked = !drill.selected_episode_ids.is_empty();
        let candidates: Vec<CandidateEpisode> = if has_checked {
            let mut out = Vec::new();
            for s in &drill.seasons {
                if let Some(eps) = drill.episodes_by_season.get(&s.id) {
                    for ep in eps {
                        if drill.selected_episode_ids.contains(&ep.id) {
                            out.push(CandidateEpisode {
                                season_number: s.number,
                                episode_number: ep.number,
                                file: drill
                                    .files_by_episode
                                    .get(&ep.id)
                                    .and_then(|files| files.first().cloned()),
                                lazy_ids: Some((s.id.clone(), ep.id.clone())),
                            });
                        }
                    }
                }
            }
            out
        } else {
            drill
                .episodes_by_season
                .get(&season.id)
                .into_iter()
                .flatten()
                .map(|ep| CandidateEpisode {
                    season_number: season.number,
                    episode_number: ep.number,
                    file: drill
                        .files_by_episode
                        .get(&ep.id)
                        .and_then(|files| files.first().cloned()),
                    lazy_ids: Some((season.id.clone(), ep.id.clone())),
                })
                .collect()
        };
        let scope = if has_checked {
            DownloadScope::Episodes
        } else {
            DownloadScope::WholeSeason
        };
        let opts = DownloadOptionsState::for_series_candidates(
            &provider,
            drill.vod.clone(),
            season.number,
            scope,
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
        KeyCode::Left if opts.focused_field == DownloadOptionField::Scope => {
            opts.cycle_scope(false);
        }
        KeyCode::Right | KeyCode::Char(' ') if opts.focused_field == DownloadOptionField::Scope => {
            opts.cycle_scope(true);
        }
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
            state.push_toast(ToastLevel::Info, format!("Queueing {}…", opts.vod.name));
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
        KeyCode::PageDown => {
            if !state.downloads.jobs.is_empty() {
                state.downloads.selected_job_idx =
                    (state.downloads.selected_job_idx + 5).min(state.downloads.jobs.len() - 1);
            }
            Vec::new()
        }
        KeyCode::PageUp => {
            state.downloads.selected_job_idx = state.downloads.selected_job_idx.saturating_sub(5);
            Vec::new()
        }
        KeyCode::Home => {
            state.downloads.selected_job_idx = 0;
            Vec::new()
        }
        KeyCode::End => {
            if !state.downloads.jobs.is_empty() {
                state.downloads.selected_job_idx = state.downloads.jobs.len() - 1;
            }
            Vec::new()
        }
        KeyCode::Char(' ') => {
            if let Some(id) = state
                .downloads
                .jobs
                .get(state.downloads.selected_job_idx)
                .map(|j| j.id)
            {
                if !state.downloads.selected_job_ids.insert(id) {
                    state.downloads.selected_job_ids.remove(&id);
                }
            }
            Vec::new()
        }
        KeyCode::Char('a') => handle_download_button(state, DownloadTabButton::ToggleAll),
        KeyCode::Delete => open_delete_selected_downloads(state),
        KeyCode::Char('p') => handle_download_button(state, DownloadTabButton::Pause),
        KeyCode::Char('c') => handle_download_button(state, DownloadTabButton::Cancel),
        KeyCode::Char('r') => handle_download_button(state, DownloadTabButton::Resume),
        KeyCode::Char('X') => handle_download_button(state, DownloadTabButton::Discard),
        KeyCode::Char('C') => handle_download_button(state, DownloadTabButton::ClearCompleted),
        KeyCode::Char('F') => handle_download_button(state, DownloadTabButton::ClearFailed),
        _ => Vec::new(),
    }
}

fn target_jobs(state: &AppState) -> Vec<&app_domain::download::DownloadJobRecord> {
    if !state.downloads.selected_job_ids.is_empty() {
        return state
            .downloads
            .jobs
            .iter()
            .filter(|j| state.downloads.selected_job_ids.contains(&j.id))
            .collect();
    }
    state
        .downloads
        .jobs
        .get(state.downloads.selected_job_idx)
        .into_iter()
        .collect()
}

fn open_delete_selected_downloads(state: &mut AppState) -> Vec<Effect> {
    let ids: Vec<uuid::Uuid> = target_jobs(state).into_iter().map(|j| j.id).collect();
    if !ids.is_empty() {
        state.modal = Some(ModalState::ConfirmDeleteDownloads { ids });
    }
    Vec::new()
}

fn is_active_status(status: DownloadStatus) -> bool {
    matches!(
        status,
        DownloadStatus::Queued
            | DownloadStatus::Downloading
            | DownloadStatus::FetchingSubtitles
            | DownloadStatus::Muxing
            | DownloadStatus::Verifying
    )
}

pub fn handle_download_button(state: &mut AppState, btn: DownloadTabButton) -> Vec<Effect> {
    match btn {
        DownloadTabButton::ToggleAll => {
            let all_selected = !state.downloads.jobs.is_empty()
                && state
                    .downloads
                    .jobs
                    .iter()
                    .all(|j| state.downloads.selected_job_ids.contains(&j.id));
            if all_selected {
                state.downloads.selected_job_ids.clear();
            } else {
                state.downloads.selected_job_ids =
                    state.downloads.jobs.iter().map(|j| j.id).collect();
            }
            Vec::new()
        }
        DownloadTabButton::Pause => target_jobs(state)
            .into_iter()
            .filter(|j| is_active_status(j.status))
            .map(|j| Effect::PauseDownload(j.id))
            .collect(),
        DownloadTabButton::Cancel => target_jobs(state)
            .into_iter()
            .filter(|j| is_active_status(j.status))
            .map(|j| Effect::CancelDownload {
                job_id: j.id,
                discard: false,
            })
            .collect(),
        DownloadTabButton::Discard => {
            if !state.downloads.selected_job_ids.is_empty() {
                return open_delete_selected_downloads(state);
            }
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
        DownloadTabButton::Resume => target_jobs(state)
            .into_iter()
            .filter(|j| {
                matches!(
                    j.status,
                    DownloadStatus::Paused | DownloadStatus::Failed | DownloadStatus::Cancelled
                )
            })
            .map(|j| Effect::ResumeDownload(j.id))
            .collect(),
        DownloadTabButton::ClearCompleted => vec![Effect::ClearCompletedDownloads],
        DownloadTabButton::ClearFailed => {
            state.push_toast(ToastLevel::Info, "Clearing failed downloads…");
            vec![Effect::ClearFailedDownloads]
        }
    }
}

pub fn handle_confirm_delete_downloads_key(
    state: &mut AppState,
    ids: Vec<uuid::Uuid>,
    key: KeyEvent,
) -> Vec<Effect> {
    match key.code {
        KeyCode::Char('y' | 'Y') | KeyCode::Enter => {
            for id in &ids {
                state.downloads.selected_job_ids.remove(id);
            }
            vec![Effect::DeleteDownloads(ids)]
        }
        KeyCode::Esc | KeyCode::Char('n' | 'N') => Vec::new(),
        _ => {
            state.modal = Some(ModalState::ConfirmDeleteDownloads { ids });
            Vec::new()
        }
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

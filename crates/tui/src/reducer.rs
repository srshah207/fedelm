//! WHAT: Pure synchronous TEA reducer mapping `Action` values to state updates and `Effect`s.
//! WHY:  Zero IO inside state transitions enables fast, exhaustive unit testing.
//! FLOW: `(&mut AppState, Action)` -> State mutation + `Vec<Effect>`.

use app_domain::vod::{SortDirection, SortField};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use crate::action::{Action, Effect};
use crate::input_adapter::{crossterm_to_textarea_input, translate_key_event};
use crate::layout::Breakpoint;
use crate::layout_map::{HitTarget, ProviderTabButton, ScrollTarget};
use crate::reducer_downloads::{
    handle_confirm_delete_downloads_key, handle_confirm_discard_key, handle_download_button,
    handle_download_options_key, handle_downloads_tab_key, open_download_modal,
    submit_download_options,
};
use crate::reducer_library::{
    enter_selected_item, handle_library_key, move_selection, toggle_or_set_sort,
    trigger_catalog_reload, trigger_play_selected,
};
use crate::reducer_providers::{
    handle_confirm_delete_key, handle_provider_form_key, handle_providers_tab_key,
    handle_test_conn_key, open_test_for_selected_provider,
};
use crate::reducer_subtitles::{
    handle_subtitle_settings_key, open_subtitle_settings_modal, submit_subtitle_settings,
    trigger_embed_subs_for_selected,
};
use crate::spotlight::SpotlightCommandId;
use crate::state::{
    ActiveTab, AppState, FocusPane, ModalState, ProviderFormState, SpotlightState, ToastLevel,
};

/// Applies one event/result to `state` and returns asynchronous effects to execute.
pub fn reduce(state: &mut AppState, action: Action) -> Vec<Effect> {
    match action {
        Action::Key(raw) => {
            let Some(key) = translate_key_event(raw) else {
                return Vec::new();
            };
            handle_key(state, key)
        }
        Action::Mouse(mouse) => handle_mouse(state, mouse),
        Action::Resize(width, _height) => {
            state.breakpoint = Breakpoint::from_width(width);
            Vec::new()
        }
        Action::Tick => {
            state.tick_count = state.tick_count.saturating_add(1);
            state.throbber_state.calc_next();
            for toast in &mut state.toasts {
                toast.remaining_ticks = toast.remaining_ticks.saturating_sub(1);
            }
            state.toasts.retain(|t| t.remaining_ticks > 0);
            Vec::new()
        }
        _ => reduce_backend_action(state, action),
    }
}

#[allow(clippy::too_many_lines)]
fn reduce_backend_action(state: &mut AppState, action: Action) -> Vec<Effect> {
    match action {
        Action::ProvidersLoaded(Ok(providers)) => return apply_providers_loaded(state, providers),
        Action::ProviderSaved(Ok(profile)) => {
            state.modal = None;
            state.push_toast(
                ToastLevel::Success,
                format!("Saved provider {}", profile.name),
            );
            return vec![Effect::LoadProviders];
        }
        Action::ProviderDeleted(Ok(_)) => {
            state.modal = None;
            state.push_toast(ToastLevel::Info, "Provider deleted");
            return vec![Effect::LoadProviders];
        }
        Action::CategoriesLoaded {
            result: Ok(cats), ..
        } => state.library.categories = cats,
        Action::CategoriesLoaded {
            result: Err(err), ..
        }
        | Action::PlayStarted(Err(err)) => state.push_toast(ToastLevel::Danger, err.to_string()),
        Action::CatalogPageLoaded {
            seq,
            append,
            result: Ok(page),
        } if seq == state.request_seq => apply_catalog_page(state, append, page),
        Action::CatalogPageLoaded {
            seq,
            result: Err(err),
            ..
        } if seq == state.request_seq => {
            state.library.is_loading = false;
            state.push_toast(ToastLevel::Danger, err.to_string());
        }
        Action::SeasonsLoaded {
            vod_id,
            result: Ok(seasons),
            ..
        } => apply_seasons(state, &vod_id, seasons),
        Action::SeasonsLoaded {
            vod_id,
            result: Err(err),
            ..
        } => {
            if let Some(drill) = state
                .library
                .drill_down
                .as_mut()
                .filter(|d| d.vod.id == vod_id)
            {
                drill.is_loading = false;
                drill.last_error = Some(err.to_string());
            }
            state.push_toast(ToastLevel::Danger, err.to_string());
        }
        Action::EpisodesLoaded {
            season_id,
            result: Ok(episodes),
            ..
        } => apply_episodes(state, season_id, episodes),
        Action::FilesLoaded {
            episode_id,
            result: Ok(files),
            ..
        } => apply_files(state, episode_id, files),
        Action::EpisodesLoaded {
            result: Err(err), ..
        }
        | Action::FilesLoaded {
            result: Err(err), ..
        } => {
            if let Some(drill) = &mut state.library.drill_down {
                drill.is_loading = false;
                drill.last_error = Some(err.to_string());
            }
            state.push_toast(ToastLevel::Danger, err.to_string());
        }
        Action::TestConnStep(step) => {
            if let Some(ModalState::TestConnection(modal)) = &mut state.modal {
                modal.apply_step(step);
            }
        }
        Action::TestConnFinished(Ok(report)) => {
            if let Some(ModalState::TestConnection(modal)) = &mut state.modal {
                modal.finished = true;
                modal.overall_status = Some(report.overall_status);
                modal.summary = Some(report.summary);
            }
        }
        Action::DownloadsLoaded(Ok(jobs)) => {
            state
                .downloads
                .speed_history
                .retain(|id, _| jobs.iter().any(|j| j.id == *id));
            state
                .downloads
                .selected_job_ids
                .retain(|id| jobs.iter().any(|j| j.id == *id));
            if state.downloads.selected_job_idx >= jobs.len() {
                state.downloads.selected_job_idx = jobs.len().saturating_sub(1);
            }
            state.downloads.jobs = jobs;
        }
        Action::DownloadsEnqueued(Ok(jobs)) => {
            state.push_toast(
                ToastLevel::Success,
                format!("Queued {} download(s)", jobs.len()),
            );
            return vec![Effect::LoadDownloads];
        }
        Action::DownloadEvent(ev) => apply_download_event(state, ev),
        Action::DownloadStreamLagged(_) => return vec![Effect::LoadDownloads],
        Action::DownloadActionFailed(msg) | Action::Error(msg) => {
            state.push_toast(ToastLevel::Danger, msg);
        }
        Action::PosterLoaded {
            url,
            result: Ok(poster),
        } => apply_poster_loaded(state, &url, poster),
        Action::PosterLoaded {
            url,
            result: Err(_),
        } => state.poster_cache.mark_failed(&url),
        Action::FfmpegChecked(caps) => state.ffmpeg_caps = Some(caps),
        Action::UpdateChecked(update) => state.available_update = update,
        Action::SubtitleSettingsLoaded(Ok(settings)) => {
            state.subtitle_settings = settings.clone();
            if let Some(ModalState::SubtitleSettings(form)) = &mut state.modal {
                **form = crate::subtitle_form::SubtitleSettingsFormState::from_settings(&settings);
            }
        }
        Action::SubtitleSettingsSaved(Ok(settings)) => {
            state.subtitle_settings = settings;
            state.modal = None;
            state.push_toast(ToastLevel::Success, "Saved subtitle settings");
        }
        Action::OpenSubtitlesTested(Ok(status)) => {
            if let Some(ModalState::SubtitleSettings(form)) = &mut state.modal {
                form.testing = false;
                form.remaining_quota = status.remaining_quota.or(form.remaining_quota);
                form.quota_reset_at = status.reset_at.or_else(|| form.quota_reset_at.clone());
                form.test_status = Some(status.message.clone());
            }
            state.push_toast(ToastLevel::Success, status.message);
        }
        Action::OpenSubtitlesTested(Err(err)) => {
            if let Some(ModalState::SubtitleSettings(form)) = &mut state.modal {
                form.testing = false;
                form.test_status = Some(err.to_string());
            }
            state.push_toast(ToastLevel::Danger, err.to_string());
        }
        Action::SubtitlesAttached(Ok(summary)) => {
            state.push_toast(
                ToastLevel::Success,
                format!("Embedded subtitles: {summary}"),
            );
            return vec![Effect::LoadDownloads];
        }
        Action::PlayStarted(Ok(msg)) => state.push_toast(ToastLevel::Success, msg),
        Action::SubtitleSettingsLoaded(Err(err))
        | Action::SubtitleSettingsSaved(Err(err))
        | Action::SubtitlesAttached(Err(err)) => {
            state.push_toast(ToastLevel::Danger, err.to_string());
        }
        Action::ProvidersLoaded(Err(err))
        | Action::ProviderSaved(Err(err))
        | Action::ProviderDeleted(Err(err))
        | Action::DownloadsLoaded(Err(err))
        | Action::DownloadsEnqueued(Err(err))
        | Action::TestConnFinished(Err(err)) => {
            if let Some(ModalState::TestConnection(modal)) = &mut state.modal {
                modal.finished = true;
                modal.summary = Some(err.to_string());
            }
            state.push_toast(ToastLevel::Danger, err.to_string());
        }
        _ => {}
    }
    Vec::new()
}

fn apply_providers_loaded(
    state: &mut AppState,
    providers: Vec<app_domain::provider::ProviderProfile>,
) -> Vec<Effect> {
    state.active_provider_id = providers.iter().find(|p| p.is_active).map(|p| p.id);
    state.providers = providers;
    if state.selected_provider_idx >= state.providers.len() {
        state.selected_provider_idx = 0;
    }
    if state.active_provider_id.is_some()
        && state.library.categories.is_empty()
        && !state.library.is_loading
    {
        let cat_seq = state.next_seq();
        let mut effects = vec![Effect::LoadCategories { seq: cat_seq }];
        effects.extend(trigger_catalog_reload(state));
        return effects;
    }
    Vec::new()
}

fn apply_episodes(
    state: &mut AppState,
    season_id: String,
    episodes: Vec<app_domain::vod::Episode>,
) {
    if let Some(drill) = &mut state.library.drill_down {
        drill.is_loading = false;
        drill.last_error = None;
        drill.episodes_by_season.insert(season_id, episodes);
    }
}

fn apply_files(state: &mut AppState, episode_id: String, files: Vec<app_domain::vod::MediaFile>) {
    if let Some(drill) = &mut state.library.drill_down {
        drill.is_loading = false;
        drill.last_error = None;
        drill.files_by_episode.insert(episode_id, files);
    }
}

fn apply_poster_loaded(
    state: &mut AppState,
    url: &app_domain::value_objects::MediaUrl,
    poster: crate::poster_cache::DecodedPoster,
) {
    #[cfg(feature = "poster-preview")]
    state.poster_cache.insert_decoded(url, poster.into_image());
    #[cfg(not(feature = "poster-preview"))]
    let _ = (state, url, poster);
}

fn apply_catalog_page(state: &mut AppState, append: bool, page: app_domain::vod::CatalogPage) {
    if append {
        state.library.items.extend(page.items);
    } else {
        state.library.items = page.items;
        state.library.selected_row = 0;
    }
    state.library.total_items = page.total_items;
    state.library.current_page = page.page;
    state.library.has_more = page.has_more;
    state.library.is_loading = false;
}

fn apply_download_event(state: &mut AppState, event: app_domain::download::DownloadEvent) {
    use app_domain::download::{DownloadEvent, DownloadStatus};

    match event {
        DownloadEvent::Queued(job) => {
            if !state.downloads.jobs.iter().any(|j| j.id == job.id) {
                state.downloads.jobs.insert(0, *job);
            }
        }
        DownloadEvent::StageChanged { job_id, status } => {
            if let Some(job) = state.downloads.jobs.iter_mut().find(|j| j.id == job_id) {
                job.status = status;
            }
        }
        DownloadEvent::Progress(progress) => {
            state
                .downloads
                .record_speed_sample(progress.job_id, progress.speed_bytes_per_sec);
            state
                .downloads
                .live_progress
                .insert(progress.job_id, progress);
        }
        DownloadEvent::Completed {
            job_id,
            output_path,
            duration_secs,
            ..
        } => {
            state.downloads.clear_job_metrics(&job_id);
            if let Some(job) = state.downloads.jobs.iter_mut().find(|j| j.id == job_id) {
                job.status = DownloadStatus::Completed;
                job.output_path = output_path;
                job.duration_secs = Some(duration_secs);
                job.error_message = None;
            }
        }
        DownloadEvent::Failed { job_id, error } => {
            state.downloads.clear_job_metrics(&job_id);
            if let Some(job) = state.downloads.jobs.iter_mut().find(|j| j.id == job_id) {
                job.status = DownloadStatus::Failed;
                job.error_message = Some(error);
            }
        }
        DownloadEvent::Paused {
            job_id,
            downloaded_bytes,
            total_bytes,
            resumable,
        } => {
            state.downloads.clear_job_metrics(&job_id);
            if let Some(job) = state.downloads.jobs.iter_mut().find(|j| j.id == job_id) {
                job.status = DownloadStatus::Paused;
                job.downloaded_bytes = downloaded_bytes;
                job.total_bytes = total_bytes;
                job.resumable = resumable;
            }
        }
        DownloadEvent::Cancelled { job_id } => {
            state.downloads.clear_job_metrics(&job_id);
            if let Some(job) = state.downloads.jobs.iter_mut().find(|j| j.id == job_id) {
                job.status = DownloadStatus::Cancelled;
            }
        }
    }
}

fn apply_seasons(state: &mut AppState, vod_id: &str, seasons: Vec<app_domain::vod::Season>) {
    if let Some(drill) = state
        .library
        .drill_down
        .as_mut()
        .filter(|d| d.vod.id == vod_id)
    {
        drill.is_loading = false;
        drill.last_error = None;
        drill.seasons = seasons;
        if let Some(first) = drill.seasons.first() {
            drill.tree_state.select(vec![format!("s:{}", first.id)]);
        }
    }
}

fn handle_key(state: &mut AppState, key: KeyEvent) -> Vec<Effect> {
    if let Some(modal) = state.modal.take() {
        return handle_modal_key(state, modal, key);
    }

    if state.active_tab == ActiveTab::Library && state.library.search_focused {
        return handle_library_key(state, key);
    }

    if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c')) {
        return request_quit(state, true);
    }
    if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('k')) {
        state.modal = Some(ModalState::Spotlight(Box::default()));
        return Vec::new();
    }
    if key.modifiers.contains(KeyModifiers::ALT) && matches!(key.code, KeyCode::Char('t' | 'T')) {
        toggle_theme(state);
        return Vec::new();
    }

    match key.code {
        KeyCode::Char('1') => {
            switch_tab(state, ActiveTab::Library);
            return Vec::new();
        }
        KeyCode::Char('2') => {
            switch_tab(state, ActiveTab::Downloads);
            return Vec::new();
        }
        KeyCode::Char('3') => {
            switch_tab(state, ActiveTab::Providers);
            return Vec::new();
        }
        KeyCode::Tab => {
            cycle_focus(state, true);
            return Vec::new();
        }
        KeyCode::BackTab => {
            cycle_focus(state, false);
            return Vec::new();
        }
        KeyCode::Char('i') => {
            if state.active_tab == ActiveTab::Library {
                state.inspector_open = !state.inspector_open;
                if !state.inspector_open && state.focus == FocusPane::Inspector {
                    state.focus = FocusPane::Main;
                }
            }
            return Vec::new();
        }
        KeyCode::Char('?') => {
            state.modal = Some(ModalState::Help);
            return Vec::new();
        }
        KeyCode::Char('q') => return request_quit(state, false),
        KeyCode::Char('s') => return cycle_sort(state),
        KeyCode::Char('[') => {
            let show_insp = state.inspector_open
                && state.active_tab == ActiveTab::Library
                && state.breakpoint == Breakpoint::Wide;
            state.pane_resize.widths.nudge(
                crate::pane_resize::DividerId::SidebarMain,
                -2,
                state.last_area.width,
                show_insp,
            );
            return Vec::new();
        }
        KeyCode::Char(']') => {
            let show_insp = state.inspector_open
                && state.active_tab == ActiveTab::Library
                && state.breakpoint == Breakpoint::Wide;
            state.pane_resize.widths.nudge(
                crate::pane_resize::DividerId::SidebarMain,
                2,
                state.last_area.width,
                show_insp,
            );
            return Vec::new();
        }
        KeyCode::Char('S') => {
            if state.active_tab == ActiveTab::Providers {
                return open_subtitle_settings_modal(state);
            }
            state.library.sort.direction = match state.library.sort.direction {
                SortDirection::Asc => SortDirection::Desc,
                SortDirection::Desc => SortDirection::Asc,
            };
            return trigger_catalog_reload(state);
        }
        _ => {}
    }

    if state.focus == FocusPane::Sidebar {
        return handle_sidebar_key(state, key);
    }
    if state.focus == FocusPane::Inspector && state.active_tab == ActiveTab::Library {
        return handle_inspector_key(state, key);
    }

    match state.active_tab {
        ActiveTab::Library => handle_library_key(state, key),
        ActiveTab::Providers => handle_providers_tab_key(state, key),
        ActiveTab::Downloads => handle_downloads_tab_key(state, key),
    }
}

fn handle_modal_key(state: &mut AppState, modal: ModalState, key: KeyEvent) -> Vec<Effect> {
    match modal {
        ModalState::Spotlight(spot) => handle_spotlight_key(state, *spot, key),
        ModalState::ProviderForm(form) => handle_provider_form_key(state, *form, key),
        ModalState::TestConnection(modal) => handle_test_conn_key(state, *modal, key),
        ModalState::DownloadOptions(opts) => handle_download_options_key(state, *opts, key),
        ModalState::SubtitleSettings(form) => handle_subtitle_settings_key(state, *form, key),
        ModalState::ConfirmDeleteProvider { id, name } => {
            handle_confirm_delete_key(state, id, name, key)
        }
        ModalState::ConfirmDiscardDownload { job_id, title } => {
            handle_confirm_discard_key(state, job_id, title, key)
        }
        ModalState::ConfirmDeleteDownloads { ids } => {
            handle_confirm_delete_downloads_key(state, ids, key)
        }
        ModalState::Help => {
            if !matches!(key.code, KeyCode::Esc | KeyCode::Char('?') | KeyCode::Enter) {
                state.modal = Some(ModalState::Help);
            }
            Vec::new()
        }
        ModalState::QuitConfirm => {
            if matches!(key.code, KeyCode::Char('p' | 'P') | KeyCode::Enter) {
                state.should_quit = true;
                return vec![Effect::PauseAllAndQuit];
            }
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && matches!(key.code, KeyCode::Char('c'))
                || matches!(key.code, KeyCode::Char('y' | 'Y' | 'q'))
            {
                state.should_quit = true;
                return vec![Effect::Quit];
            }
            if !matches!(key.code, KeyCode::Esc | KeyCode::Char('n' | 'N')) {
                state.modal = Some(ModalState::QuitConfirm);
            }
            Vec::new()
        }
    }
}

fn handle_spotlight_key(
    state: &mut AppState,
    mut spot: SpotlightState,
    key: KeyEvent,
) -> Vec<Effect> {
    match key.code {
        KeyCode::Esc => Vec::new(),
        KeyCode::Down => {
            if !spot.filtered.is_empty() {
                spot.selected = (spot.selected + 1) % spot.filtered.len();
            }
            state.modal = Some(ModalState::Spotlight(Box::new(spot)));
            Vec::new()
        }
        KeyCode::Up => {
            if !spot.filtered.is_empty() {
                spot.selected = spot
                    .selected
                    .checked_sub(1)
                    .unwrap_or(spot.filtered.len() - 1);
            }
            state.modal = Some(ModalState::Spotlight(Box::new(spot)));
            Vec::new()
        }
        KeyCode::Enter => spot
            .filtered
            .get(spot.selected)
            .map(|m| execute_spotlight_command(state, m.command.id))
            .unwrap_or_default(),
        _ => {
            spot.input.input(crossterm_to_textarea_input(key));
            spot.refresh();
            state.modal = Some(ModalState::Spotlight(Box::new(spot)));
            Vec::new()
        }
    }
}

fn handle_mouse(state: &mut AppState, mouse: MouseEvent) -> Vec<Effect> {
    if handle_resize_mouse(state, mouse)
        || !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
    {
        return Vec::new();
    }
    let Some(target) = state.layout_map.hit_test_click(mouse.column, mouse.row) else {
        return Vec::new();
    };
    match target {
        HitTarget::Tab(tab) => {
            switch_tab(state, tab);
            Vec::new()
        }
        HitTarget::SpotlightPill => {
            state.modal = Some(ModalState::Spotlight(Box::default()));
            Vec::new()
        }
        HitTarget::UpdatePill => {
            if let Some((ver, cmd)) = &state.available_update {
                let msg = format!("Run '{cmd}' to upgrade to v{ver}");
                state.push_toast(ToastLevel::Info, msg);
            }
            Vec::new()
        }
        HitTarget::AddProvider => {
            state.modal = Some(ModalState::ProviderForm(Box::new(
                ProviderFormState::new_empty(),
            )));
            Vec::new()
        }
        HitTarget::KindFilter(filter) => {
            state.library.kind_filter = filter;
            focus_library_main(state, true);
            trigger_catalog_reload(state)
        }
        HitTarget::CategoryRow(idx) if idx < state.library.categories.len() => {
            state.library.selected_category_idx = idx;
            focus_library_main(state, true);
            trigger_catalog_reload(state)
        }
        HitTarget::ProviderRow(idx) => handle_provider_row_click(state, idx),
        HitTarget::ProviderTabRow(idx) if idx < state.providers.len() => {
            state.selected_provider_idx = idx;
            state.focus = FocusPane::Main;
            Vec::new()
        }
        HitTarget::ProviderTabAction(btn) => handle_provider_tab_button(state, btn),
        HitTarget::DownloadTabRow(idx) if idx < state.downloads.jobs.len() => {
            state.downloads.selected_job_idx = idx;
            state.focus = FocusPane::Main;
            Vec::new()
        }
        HitTarget::DownloadCheck(idx) => {
            toggle_download_check(state, idx);
            Vec::new()
        }
        HitTarget::DownloadTabAction(btn) => handle_download_button(state, btn),
        HitTarget::CatalogHeader(field) => toggle_or_set_sort(state, field),
        HitTarget::SortPill => cycle_sort(state),
        HitTarget::SearchBar => {
            state.library.search_focused = true;
            Vec::new()
        }
        HitTarget::CatalogRow(idx) if idx < state.library.items.len() => {
            state.library.selected_row = idx;
            state.library.inspector_scroll = 0;
            focus_library_main(state, false);
            Vec::new()
        }
        HitTarget::BackToCatalog => {
            focus_library_main(state, true);
            Vec::new()
        }
        HitTarget::InspectorSeasonsBtn => enter_selected_item(state),
        HitTarget::InspectorPlayBtn => trigger_play_selected(state),
        HitTarget::InspectorDownloadBtn => open_download_modal(state),
        HitTarget::InspectorEmbedSubsBtn => trigger_embed_subs_for_selected(state),
        HitTarget::OpenSubtitleSettings => open_subtitle_settings_modal(state),
        HitTarget::OpenHelp => {
            state.modal = Some(ModalState::Help);
            Vec::new()
        }
        HitTarget::InspectorToggle => {
            state.inspector_open = !state.inspector_open;
            Vec::new()
        }
        HitTarget::ActivityBar => {
            switch_tab(state, ActiveTab::Downloads);
            Vec::new()
        }
        HitTarget::ModalCancel => handle_modal_cancel_click(state),
        HitTarget::ModalConfirm => handle_modal_confirm_click(state),
        _ => Vec::new(),
    }
}

fn handle_modal_cancel_click(state: &mut AppState) -> Vec<Effect> {
    let was_test = matches!(state.modal, Some(ModalState::TestConnection(_)));
    state.modal = None;
    if was_test {
        vec![Effect::CancelTestConnection]
    } else {
        Vec::new()
    }
}

fn handle_resize_mouse(state: &mut AppState, mouse: MouseEvent) -> bool {
    let show_insp = state.inspector_open
        && state.active_tab == ActiveTab::Library
        && state.breakpoint == Breakpoint::Wide;
    match mouse.kind {
        MouseEventKind::Moved => {
            let _ = state
                .pane_resize
                .on_mouse_move(&state.layout_map, mouse.column, mouse.row);
            true
        }
        MouseEventKind::Drag(MouseButton::Left) => {
            let _ = state
                .pane_resize
                .on_mouse_drag(state.last_area, show_insp, mouse.column);
            true
        }
        MouseEventKind::Up(MouseButton::Left) => {
            let _ = state.pane_resize.on_mouse_up();
            true
        }
        MouseEventKind::Down(MouseButton::Left) if state.modal.is_none() => state
            .pane_resize
            .on_mouse_down(&state.layout_map, mouse.column, mouse.row, state.tick_count),
        MouseEventKind::ScrollUp => {
            let _ = handle_scroll_mouse(state, mouse.column, mouse.row, -3);
            true
        }
        MouseEventKind::ScrollDown => {
            let _ = handle_scroll_mouse(state, mouse.column, mouse.row, 3);
            true
        }
        _ => false,
    }
}

fn handle_scroll_mouse(state: &mut AppState, col: u16, row: u16, delta: isize) -> Vec<Effect> {
    let Some(target) = state.layout_map.hit_test_scroll(col, row) else {
        return Vec::new();
    };
    match target {
        ScrollTarget::Sidebar => {
            state.sidebar_auto_scroll = false;
            let next = (isize::try_from(state.sidebar_scroll).unwrap_or(0) + delta)
                .clamp(0, isize::try_from(state.sidebar_max_scroll).unwrap_or(0));
            state.sidebar_scroll = usize::try_from(next).unwrap_or(0);
            Vec::new()
        }
        ScrollTarget::Inspector => {
            let delta_i32 = i32::try_from(delta).unwrap_or(0);
            let next = (i32::from(state.library.inspector_scroll) + delta_i32)
                .clamp(0, i32::from(u16::MAX));
            state.library.inspector_scroll = u16::try_from(next).unwrap_or(u16::MAX);
            Vec::new()
        }
        ScrollTarget::MainList => match state.active_tab {
            ActiveTab::Library => {
                if let Some(drill) = &mut state.library.drill_down {
                    if delta > 0 {
                        drill.tree_state.key_down();
                    } else {
                        drill.tree_state.key_up();
                    }
                    Vec::new()
                } else {
                    move_selection(state, delta)
                }
            }
            ActiveTab::Providers => {
                if !state.providers.is_empty() {
                    let step = delta.signum();
                    let next = (isize::try_from(state.selected_provider_idx).unwrap_or(0) + step)
                        .clamp(0, isize::try_from(state.providers.len() - 1).unwrap_or(0));
                    state.selected_provider_idx = usize::try_from(next).unwrap_or(0);
                }
                Vec::new()
            }
            ActiveTab::Downloads => {
                if !state.downloads.jobs.is_empty() {
                    let step = delta.signum();
                    let next = (isize::try_from(state.downloads.selected_job_idx).unwrap_or(0)
                        + step)
                        .clamp(
                            0,
                            isize::try_from(state.downloads.jobs.len() - 1).unwrap_or(0),
                        );
                    state.downloads.selected_job_idx = usize::try_from(next).unwrap_or(0);
                }
                Vec::new()
            }
        },
    }
}

fn handle_sidebar_key(state: &mut AppState, key: KeyEvent) -> Vec<Effect> {
    if state.active_tab == ActiveTab::Providers {
        return match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                if !state.providers.is_empty() {
                    state.selected_provider_idx =
                        (state.selected_provider_idx + 1).min(state.providers.len() - 1);
                    state.sidebar_auto_scroll = true;
                }
                Vec::new()
            }
            KeyCode::Up | KeyCode::Char('k') => {
                state.selected_provider_idx = state.selected_provider_idx.saturating_sub(1);
                state.sidebar_auto_scroll = true;
                Vec::new()
            }
            KeyCode::Enter | KeyCode::Right => state
                .providers
                .get(state.selected_provider_idx)
                .map(|p| p.id)
                .map_or_else(Vec::new, |id| {
                    state.focus = FocusPane::Main;
                    vec![Effect::ActivateProvider(id)]
                }),
            _ => Vec::new(),
        };
    }
    if state.active_tab == ActiveTab::Downloads {
        state.sidebar_auto_scroll = false;
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                state.sidebar_scroll = state
                    .sidebar_scroll
                    .saturating_add(1)
                    .min(state.sidebar_max_scroll);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                state.sidebar_scroll = state.sidebar_scroll.saturating_sub(1);
            }
            _ => {}
        }
        return Vec::new();
    }
    let cat_len = state.library.categories.len();
    match key.code {
        KeyCode::Down | KeyCode::Char('j') if cat_len > 0 => {
            state.library.selected_category_idx =
                (state.library.selected_category_idx + 1).min(cat_len - 1);
            state.sidebar_auto_scroll = true;
            Vec::new()
        }
        KeyCode::Up | KeyCode::Char('k') => {
            state.library.selected_category_idx =
                state.library.selected_category_idx.saturating_sub(1);
            state.sidebar_auto_scroll = true;
            Vec::new()
        }
        KeyCode::PageDown if cat_len > 0 => {
            state.library.selected_category_idx =
                (state.library.selected_category_idx + 10).min(cat_len - 1);
            state.sidebar_auto_scroll = true;
            Vec::new()
        }
        KeyCode::PageUp => {
            state.library.selected_category_idx =
                state.library.selected_category_idx.saturating_sub(10);
            state.sidebar_auto_scroll = true;
            Vec::new()
        }
        KeyCode::Home => {
            state.library.selected_category_idx = 0;
            state.sidebar_auto_scroll = true;
            Vec::new()
        }
        KeyCode::End if cat_len > 0 => {
            state.library.selected_category_idx = cat_len - 1;
            state.sidebar_auto_scroll = true;
            Vec::new()
        }
        KeyCode::Enter | KeyCode::Right | KeyCode::Char(' ') => {
            focus_library_main(state, true);
            trigger_catalog_reload(state)
        }
        _ => Vec::new(),
    }
}

fn handle_inspector_key(state: &mut AppState, key: KeyEvent) -> Vec<Effect> {
    match key.code {
        KeyCode::Down | KeyCode::Char('j') => {
            state.library.inspector_scroll = state.library.inspector_scroll.saturating_add(1);
            Vec::new()
        }
        KeyCode::Up | KeyCode::Char('k') => {
            state.library.inspector_scroll = state.library.inspector_scroll.saturating_sub(1);
            Vec::new()
        }
        KeyCode::PageDown => {
            state.library.inspector_scroll = state.library.inspector_scroll.saturating_add(5);
            Vec::new()
        }
        KeyCode::PageUp => {
            state.library.inspector_scroll = state.library.inspector_scroll.saturating_sub(5);
            Vec::new()
        }
        KeyCode::Home => {
            state.library.inspector_scroll = 0;
            Vec::new()
        }
        KeyCode::Char('p') => trigger_play_selected(state),
        KeyCode::Char('d') => open_download_modal(state),
        KeyCode::Enter => enter_selected_item(state),
        _ => Vec::new(),
    }
}

fn handle_provider_row_click(state: &mut AppState, idx: usize) -> Vec<Effect> {
    if let Some(id) = state.providers.get(idx).map(|p| p.id) {
        state.selected_provider_idx = idx;
        focus_library_main(state, true);
        return vec![Effect::ActivateProvider(id)];
    }
    Vec::new()
}

fn toggle_download_check(state: &mut AppState, idx: usize) {
    if let Some(id) = state.downloads.jobs.get(idx).map(|j| j.id) {
        state.downloads.selected_job_idx = idx;
        state.focus = FocusPane::Main;
        if !state.downloads.selected_job_ids.insert(id) {
            state.downloads.selected_job_ids.remove(&id);
        }
    }
}

fn switch_tab(state: &mut AppState, tab: ActiveTab) {
    state.active_tab = tab;
    state.library.search_focused = false;
    state.focus = FocusPane::Main;
}

fn focus_library_main(state: &mut AppState, clear_drill_down: bool) {
    if clear_drill_down {
        state.library.drill_down = None;
    }
    state.library.search_focused = false;
    state.active_tab = ActiveTab::Library;
    state.focus = FocusPane::Main;
}

fn handle_provider_tab_button(state: &mut AppState, btn: ProviderTabButton) -> Vec<Effect> {
    match btn {
        ProviderTabButton::Add => {
            state.modal = Some(ModalState::ProviderForm(Box::new(
                ProviderFormState::new_empty(),
            )));
            Vec::new()
        }
        ProviderTabButton::Edit => {
            if let Some(p) = state.providers.get(state.selected_provider_idx) {
                state.modal = Some(ModalState::ProviderForm(Box::new(
                    ProviderFormState::for_edit(p),
                )));
            }
            Vec::new()
        }
        ProviderTabButton::Test => open_test_for_selected_provider(state),
        ProviderTabButton::Activate => state
            .providers
            .get(state.selected_provider_idx)
            .map(|p| vec![Effect::ActivateProvider(p.id)])
            .unwrap_or_default(),
        ProviderTabButton::Delete => {
            if let Some(p) = state.providers.get(state.selected_provider_idx) {
                state.modal = Some(ModalState::ConfirmDeleteProvider {
                    id: p.id,
                    name: p.name.clone(),
                });
            }
            Vec::new()
        }
    }
}

fn handle_modal_confirm_click(state: &mut AppState) -> Vec<Effect> {
    match state.modal.take() {
        Some(ModalState::QuitConfirm) => {
            state.should_quit = true;
            vec![Effect::PauseAllAndQuit]
        }
        Some(ModalState::ConfirmDeleteProvider { id, .. }) => vec![Effect::DeleteProvider(id)],
        Some(ModalState::ConfirmDiscardDownload { job_id, .. }) => {
            vec![Effect::CancelDownload {
                job_id,
                discard: true,
            }]
        }
        Some(ModalState::ConfirmDeleteDownloads { ids }) => {
            for id in &ids {
                state.downloads.selected_job_ids.remove(id);
            }
            vec![Effect::DeleteDownloads(ids)]
        }
        Some(ModalState::DownloadOptions(opts)) => submit_download_options(state, *opts),
        Some(ModalState::SubtitleSettings(form)) => submit_subtitle_settings(state, *form),
        other => {
            state.modal = other;
            Vec::new()
        }
    }
}

fn execute_spotlight_command(state: &mut AppState, cmd: SpotlightCommandId) -> Vec<Effect> {
    match cmd {
        SpotlightCommandId::SwitchLibrary => switch_tab(state, ActiveTab::Library),
        SpotlightCommandId::SwitchDownloads => switch_tab(state, ActiveTab::Downloads),
        SpotlightCommandId::SwitchProviders => switch_tab(state, ActiveTab::Providers),
        SpotlightCommandId::AddProvider => {
            state.active_tab = ActiveTab::Providers;
            state.modal = Some(ModalState::ProviderForm(Box::new(
                ProviderFormState::new_empty(),
            )));
        }
        SpotlightCommandId::TestActiveConnection => return open_test_for_selected_provider(state),
        SpotlightCommandId::OpenSubtitleSettings => return open_subtitle_settings_modal(state),
        SpotlightCommandId::ToggleInspector => state.inspector_open = !state.inspector_open,
        SpotlightCommandId::ToggleTheme => toggle_theme(state),
        SpotlightCommandId::SortByAdded => return toggle_or_set_sort(state, SortField::Added),
        SpotlightCommandId::SortByName => return toggle_or_set_sort(state, SortField::Name),
        SpotlightCommandId::SortByRating => return toggle_or_set_sort(state, SortField::Rating),
        SpotlightCommandId::SortByYear => return toggle_or_set_sort(state, SortField::Year),
        SpotlightCommandId::ClearCompletedDownloads => {
            return vec![Effect::ClearCompletedDownloads];
        }
        SpotlightCommandId::OpenHelp => state.modal = Some(ModalState::Help),
        SpotlightCommandId::RequestQuit => return request_quit(state, false),
    }
    Vec::new()
}

fn toggle_theme(state: &mut AppState) {
    state.theme = state.theme.toggle_dark_light();
    let label = match state.theme.mode {
        crate::theme::ThemeMode::Dark => "Switched to Studio Dark theme",
        crate::theme::ThemeMode::Light => "Switched to Studio Light theme",
        crate::theme::ThemeMode::AnsiBasic => "NO_COLOR active (ANSI Basic theme)",
    };
    state.push_toast(ToastLevel::Info, label);
}

fn cycle_sort(state: &mut AppState) -> Vec<Effect> {
    let next = match state.library.sort.field {
        SortField::Added => SortField::Name,
        SortField::Name => SortField::Rating,
        SortField::Rating => SortField::Year,
        SortField::Year => SortField::Added,
    };
    toggle_or_set_sort(state, next)
}

fn cycle_focus(state: &mut AppState, forward: bool) {
    let order: &[FocusPane] = match (state.breakpoint, state.inspector_open) {
        (Breakpoint::Wide | Breakpoint::Compact, true) => {
            &[FocusPane::Sidebar, FocusPane::Main, FocusPane::Inspector]
        }
        _ => &[FocusPane::Sidebar, FocusPane::Main],
    };
    let current = order.iter().position(|&p| p == state.focus).unwrap_or(0);
    let next = if forward {
        (current + 1) % order.len()
    } else {
        current.checked_sub(1).unwrap_or(order.len() - 1)
    };
    state.focus = order[next];
}

fn request_quit(state: &mut AppState, is_ctrl_c: bool) -> Vec<Effect> {
    if state.downloads.has_active_jobs()
        && !(is_ctrl_c && matches!(state.modal, Some(ModalState::QuitConfirm)))
    {
        state.modal = Some(ModalState::QuitConfirm);
        return Vec::new();
    }
    state.should_quit = true;
    vec![Effect::Quit]
}

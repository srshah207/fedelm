//! WHAT: Library catalog, search, sorting, lazy pagination, and series tree reducer logic.
//! WHY:  Keeps `reducer.rs` concise while isolating VOD navigation and stale-sequence guards.
//! FLOW: `KeyEvent` / `HitTarget` -> `LibraryState` update -> `Effect::Load*`.

use app_domain::vod::{SortDirection, SortField, VodKind};
use crossterm::event::{KeyCode, KeyEvent};

use crate::action::Effect;
use crate::input_adapter::crossterm_to_textarea_input;
use crate::reducer_downloads::open_download_modal;
use crate::state::{AppState, SeriesDrillDown, ToastLevel};

pub fn handle_library_key(state: &mut AppState, key: KeyEvent) -> Vec<Effect> {
    if state.library.search_focused {
        return handle_search_key(state, key);
    }
    if state.library.drill_down.is_some() {
        return handle_tree_key(state, key);
    }
    handle_catalog_key(state, key)
}

pub fn trigger_catalog_reload(state: &mut AppState) -> Vec<Effect> {
    let seq = state.next_seq();
    state.library.is_loading = true;
    state.library.current_page = 1;
    let query = state.library.build_query(1);
    vec![Effect::LoadCatalogPage {
        seq,
        query,
        append: false,
    }]
}

pub fn toggle_or_set_sort(state: &mut AppState, field: SortField) -> Vec<Effect> {
    if state.library.sort.field == field {
        state.library.sort.direction = match state.library.sort.direction {
            SortDirection::Asc => SortDirection::Desc,
            SortDirection::Desc => SortDirection::Asc,
        };
    } else {
        state.library.sort.field = field;
        state.library.sort.direction = if matches!(field, SortField::Name) {
            SortDirection::Asc
        } else {
            SortDirection::Desc
        };
    }
    state.push_toast(
        ToastLevel::Info,
        format!(
            "Sorted by {} ({})",
            field.sortby_param(),
            match state.library.sort.direction {
                SortDirection::Asc => "asc",
                SortDirection::Desc => "desc",
            }
        ),
    );
    trigger_catalog_reload(state)
}

pub fn enter_selected_item(state: &mut AppState) -> Vec<Effect> {
    let Some(item) = state.library.items.get(state.library.selected_row).cloned() else {
        return Vec::new();
    };
    if item.kind == VodKind::Series {
        let mut drill = SeriesDrillDown::new(item.clone());
        drill.is_loading = true;
        state.library.drill_down = Some(drill);
        let seq = state.next_seq();
        return vec![Effect::LoadSeasons {
            seq,
            vod: Box::new(item),
        }];
    }
    open_download_modal(state)
}

fn handle_search_key(state: &mut AppState, key: KeyEvent) -> Vec<Effect> {
    match key.code {
        KeyCode::Esc => {
            state.library.search_focused = false;
            Vec::new()
        }
        KeyCode::Enter => {
            state.library.search_focused = false;
            trigger_catalog_reload(state)
        }
        _ => {
            state
                .library
                .search_input
                .input(crossterm_to_textarea_input(key));
            Vec::new()
        }
    }
}

fn handle_catalog_key(state: &mut AppState, key: KeyEvent) -> Vec<Effect> {
    match key.code {
        KeyCode::Char('/') => {
            state.library.search_focused = true;
            Vec::new()
        }
        KeyCode::Down | KeyCode::Char('j') => move_selection(state, 1),
        KeyCode::Up | KeyCode::Char('k') => move_selection(state, -1),
        KeyCode::PageDown => move_selection(state, 10),
        KeyCode::PageUp => move_selection(state, -10),
        KeyCode::Home => {
            state.library.selected_row = 0;
            state.library.inspector_scroll = 0;
            Vec::new()
        }
        KeyCode::End => {
            if !state.library.items.is_empty() {
                state.library.selected_row = state.library.items.len() - 1;
            }
            maybe_prefetch_next_page(state)
        }
        KeyCode::Enter | KeyCode::Right => enter_selected_item(state),
        KeyCode::Char('p') => trigger_play_selected(state),
        KeyCode::Char('d') => open_download_modal(state),
        _ => Vec::new(),
    }
}

pub fn move_selection(state: &mut AppState, delta: isize) -> Vec<Effect> {
    if state.library.items.is_empty() {
        return Vec::new();
    }
    let max_idx = state.library.items.len() - 1;
    let current = isize::try_from(state.library.selected_row).unwrap_or(0);
    let next = (current + delta).clamp(0, isize::try_from(max_idx).unwrap_or(0));
    state.library.selected_row = usize::try_from(next).unwrap_or(0);
    state.library.inspector_scroll = 0;
    maybe_prefetch_next_page(state)
}

fn maybe_prefetch_next_page(state: &mut AppState) -> Vec<Effect> {
    let remaining = state
        .library
        .items
        .len()
        .saturating_sub(state.library.selected_row.saturating_add(1));
    if remaining <= 5 && state.library.has_more && !state.library.is_loading {
        let next_page = state.library.current_page.saturating_add(1);
        let seq = state.next_seq();
        state.library.is_loading = true;
        let query = state.library.build_query(next_page);
        return vec![Effect::LoadCatalogPage {
            seq,
            query,
            append: true,
        }];
    }
    Vec::new()
}

fn handle_tree_key(state: &mut AppState, key: KeyEvent) -> Vec<Effect> {
    match key.code {
        KeyCode::Esc | KeyCode::Backspace => {
            state.library.drill_down = None;
            Vec::new()
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if let Some(drill) = &mut state.library.drill_down {
                drill.tree_state.key_down();
            }
            Vec::new()
        }
        KeyCode::Up | KeyCode::Char('k') => {
            if let Some(drill) = &mut state.library.drill_down {
                drill.tree_state.key_up();
            }
            Vec::new()
        }
        KeyCode::Left => {
            if let Some(drill) = &mut state.library.drill_down {
                drill.tree_state.key_left();
            }
            Vec::new()
        }
        KeyCode::Right | KeyCode::Enter => expand_selected_tree_node(state),
        KeyCode::Char(' ') => {
            toggle_selected_episode_checkbox(state);
            Vec::new()
        }
        KeyCode::Char('a') => {
            select_all_episodes_in_current_season(state);
            Vec::new()
        }
        KeyCode::Char('p') => trigger_play_selected(state),
        KeyCode::Char('d') => open_download_modal(state),
        _ => Vec::new(),
    }
}

fn expand_selected_tree_node(state: &mut AppState) -> Vec<Effect> {
    let seq = state.next_seq();
    let Some(drill) = &mut state.library.drill_down else {
        return Vec::new();
    };
    let selected = drill.tree_state.selected().to_vec();
    if selected.is_empty() {
        if let Some(first) = drill.seasons.first() {
            let sid = format!("s:{}", first.id);
            drill.tree_state.select(vec![sid.clone()]);
            drill.tree_state.open(vec![sid]);
            if !drill.episodes_by_season.contains_key(&first.id) {
                drill.is_loading = true;
                return vec![Effect::LoadEpisodes {
                    seq,
                    vod: Box::new(drill.vod.clone()),
                    season: first.clone(),
                }];
            }
        }
        return Vec::new();
    }

    drill.tree_state.open(selected.clone());
    if selected.len() == 1 {
        if let Some(season_id) = selected[0].strip_prefix("s:") {
            if !drill.episodes_by_season.contains_key(season_id) {
                if let Some(season) = drill.seasons.iter().find(|s| s.id == season_id).cloned() {
                    drill.is_loading = true;
                    return vec![Effect::LoadEpisodes {
                        seq,
                        vod: Box::new(drill.vod.clone()),
                        season,
                    }];
                }
            }
        }
    } else if selected.len() == 2 {
        if let (Some(season_id), Some(ep_id)) = (
            selected[0].strip_prefix("s:"),
            selected[1].strip_prefix("e:"),
        ) {
            if !drill.files_by_episode.contains_key(ep_id) {
                let season = drill.seasons.iter().find(|s| s.id == season_id).cloned();
                let episode = drill
                    .episodes_by_season
                    .get(season_id)
                    .and_then(|eps| eps.iter().find(|e| e.id == ep_id))
                    .cloned();
                if let (Some(season), Some(episode)) = (season, episode) {
                    drill.is_loading = true;
                    return vec![Effect::LoadFiles {
                        seq,
                        season,
                        episode,
                    }];
                }
            }
        }
    }
    Vec::new()
}

fn toggle_selected_episode_checkbox(state: &mut AppState) {
    let Some(drill) = &mut state.library.drill_down else {
        return;
    };
    let selected = drill.tree_state.selected();
    if let Some(ep_key) = selected.get(1) {
        if let Some(ep_id) = ep_key.strip_prefix("e:") {
            if !drill.selected_episode_ids.insert(ep_id.to_owned()) {
                drill.selected_episode_ids.remove(ep_id);
            }
        }
    }
}

/// Launches local verified file (if downloaded) or live stream URL in external media player.
pub fn trigger_play_selected(state: &mut AppState) -> Vec<Effect> {
    if let Some(drill) = &state.library.drill_down {
        let selected = drill.tree_state.selected();
        if let (Some(s_key), Some(e_key)) = (selected.first(), selected.get(1)) {
            if let (Some(season_id), Some(ep_id)) =
                (s_key.strip_prefix("s:"), e_key.strip_prefix("e:"))
            {
                let season = drill.seasons.iter().find(|s| s.id == season_id).cloned();
                let episode = drill
                    .episodes_by_season
                    .get(season_id)
                    .and_then(|eps| eps.iter().find(|e| e.id == ep_id))
                    .cloned();
                if let (Some(season), Some(episode)) = (season, episode) {
                    let local_path = state
                        .downloads
                        .verified_job_for_vod(&drill.vod.id)
                        .map(|j| j.output_path.clone());
                    return vec![Effect::PlayVod {
                        vod: Box::new(drill.vod.clone()),
                        season: Some(season),
                        episode: Some(episode),
                        local_path,
                    }];
                }
            }
        }
        state.push_toast(
            ToastLevel::Info,
            "Select an episode and press p to play live",
        );
        return Vec::new();
    }

    let Some(item) = state.library.items.get(state.library.selected_row).cloned() else {
        return Vec::new();
    };
    let local_path = state
        .downloads
        .verified_job_for_vod(&item.id)
        .map(|j| j.output_path.clone());
    if item.kind == VodKind::Series && local_path.is_none() {
        return enter_selected_item(state);
    }
    vec![Effect::PlayVod {
        vod: Box::new(item),
        season: None,
        episode: None,
        local_path,
    }]
}

fn select_all_episodes_in_current_season(state: &mut AppState) {
    let Some(drill) = &mut state.library.drill_down else {
        return;
    };
    let season_id = drill
        .tree_state
        .selected()
        .first()
        .and_then(|k| k.strip_prefix("s:"))
        .or_else(|| drill.seasons.first().map(|s| s.id.as_str()));
    if let Some(season_id) = season_id {
        if let Some(eps) = drill.episodes_by_season.get(season_id) {
            for ep in eps {
                drill.selected_episode_ids.insert(ep.id.clone());
            }
        }
    }
}

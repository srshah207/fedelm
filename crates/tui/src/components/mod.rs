//! WHAT: Top-level frame composition and shared Apple-style floating modal helpers.
//! WHY:  Centralizes layout orchestration and rounded sheet chrome across all components.
//! FLOW: `AppState` -> `LayoutMap::clear()` -> Shell panes -> Modals -> Toasts.

mod activity_strip;
mod catalog_table;
mod confirm_modal;
mod download_bar;
mod download_modal;
mod downloads_view;
mod help_modal;
mod inspector;
mod provider_modal;
mod providers_view;
pub mod series_tree;
mod sidebar;
mod spotlight;
mod subtitle_modal;
mod test_conn_modal;
mod titlebar;
mod toast;

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Borders, Clear};
use ratatui::Frame;

use crate::layout::compute_shell_areas_with_widths;
use crate::pane_resize::{render_handles, DividerId};
use crate::state::{ActiveTab, AppState, FocusPane, ModalState};
use crate::theme::Theme;

/// Renders the entire terminal UI frame and refreshes `state.layout_map`.
pub fn render(frame: &mut Frame<'_>, state: &mut AppState) {
    let area = frame.area();
    state.last_area = area;
    state.layout_map.clear();
    let show_inspector = state.inspector_open && state.active_tab == ActiveTab::Library;
    let areas = compute_shell_areas_with_widths(
        area,
        show_inspector,
        state.focus,
        state.pane_resize.widths,
    );
    state.breakpoint = areas.breakpoint;

    if let (Some(sb), Some(main)) = (areas.sidebar, areas.main) {
        state.layout_map.register_divider(
            DividerId::SidebarMain,
            main.x,
            sb.y.saturating_add(1),
            sb.bottom().saturating_sub(1),
        );
    }
    if let (Some(main), Some(insp)) = (areas.main, areas.inspector) {
        state.layout_map.register_divider(
            DividerId::MainInspector,
            insp.x,
            main.y.saturating_add(1),
            main.bottom().saturating_sub(1),
        );
    }

    frame.render_widget(Block::default().style(state.theme.base_style()), area);

    titlebar::render(frame, areas.titlebar, state);
    if let Some(breadcrumb) = areas.breadcrumb {
        render_breadcrumb(frame, breadcrumb, state);
    }
    if let Some(sidebar_area) = areas.sidebar {
        sidebar::render(frame, sidebar_area, state);
    }
    if let Some(main_area) = areas.main {
        match state.active_tab {
            ActiveTab::Library => {
                if state.library.drill_down.is_some() {
                    series_tree::render(frame, main_area, state);
                } else {
                    catalog_table::render(frame, main_area, state);
                }
            }
            ActiveTab::Providers => providers_view::render(frame, main_area, state),
            ActiveTab::Downloads => downloads_view::render(frame, main_area, state),
        }
    }
    if let Some(inspector_area) = areas.inspector {
        inspector::render(frame, inspector_area, state);
    }
    download_bar::render_activity(frame, areas.activity, state);
    activity_strip::render_hints(frame, areas.hints, state);
    render_handles(frame, &state.layout_map, &state.pane_resize, state.theme);

    render_modal(frame, area, state);
    toast::render(frame, area, state);
}

fn render_breadcrumb(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let pane_label = match state.focus {
        FocusPane::Sidebar => "Sidebar",
        FocusPane::Main => match state.active_tab {
            ActiveTab::Library => "Catalog",
            ActiveTab::Downloads => "Queue",
            ActiveTab::Providers => "Providers",
        },
        FocusPane::Inspector => "Inspector",
    };
    let text = format!(
        " {} › {}  (Tab to switch)",
        state.active_tab.label(),
        pane_label
    );
    let widget = ratatui::widgets::Paragraph::new(text).style(state.theme.sidebar_style());
    frame.render_widget(widget, area);
}

fn render_modal(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let Some(modal) = state.modal.clone() else {
        return;
    };
    match modal {
        ModalState::Spotlight(spot) => spotlight::render(frame, area, state, &spot),
        ModalState::ProviderForm(form) => provider_modal::render(frame, area, state, &form),
        ModalState::TestConnection(conn) => test_conn_modal::render(frame, area, state, &conn),
        ModalState::DownloadOptions(opts) => download_modal::render(frame, area, state, &opts),
        ModalState::SubtitleSettings(form) => subtitle_modal::render(frame, area, state, &form),
        ModalState::ConfirmDeleteProvider { name, .. } => confirm_modal::render_confirm(
            frame,
            area,
            state,
            "Delete Provider",
            &format!("Remove '{name}' and its stored credentials?"),
            "Delete (y)",
        ),
        ModalState::ConfirmDiscardDownload { title, .. } => confirm_modal::render_confirm(
            frame,
            area,
            state,
            "Discard Download",
            &format!("Delete partial files for '{title}'?"),
            "Discard (y)",
        ),
        ModalState::ConfirmDeleteDownloads { ids } => confirm_modal::render_confirm(
            frame,
            area,
            state,
            "Delete Downloads",
            &format!("Remove {} selected download(s) from history?", ids.len()),
            "Delete (y)",
        ),
        ModalState::Help => help_modal::render(frame, area, state),
        ModalState::QuitConfirm => {
            let active = state.downloads.active_count() + state.downloads.queued_count();
            confirm_modal::render_confirm(
                frame,
                area,
                state,
                "Active Downloads",
                &format!("{active} download(s) active. Pause all & quit safely?"),
                "Pause&Quit(p)",
            );
        }
    }
}

/// Computes a centered floating sheet bounded safely to terminal dimensions.
#[must_use]
pub fn centered_rect(area: Rect, max_width: u16, max_height: u16) -> Rect {
    let width = max_width.min(area.width.saturating_sub(4)).max(24);
    let height = max_height.min(area.height.saturating_sub(4)).max(7);
    let [_, vertical, _] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(height),
        Constraint::Fill(1),
    ])
    .areas(area);
    let [_, horizontal, _] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(width),
        Constraint::Fill(1),
    ])
    .areas(vertical);
    horizontal
}

/// Clears underlying cells and renders a rounded elevated sheet block.
pub fn render_sheet_block<'a>(
    frame: &mut Frame<'_>,
    rect: Rect,
    title: impl Into<Line<'a>>,
    theme: Theme,
) -> Rect {
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style(true))
        .style(theme.sheet_style())
        .title(title);
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    inner
}

//! WHAT: Providers management tab displaying saved portals, health badges, and action pills.
//! WHY:  Centralizes multi-provider switching, concurrency visibility, and live diagnostics.
//! FLOW: `AppState::providers` -> Master `Table` + action buttons -> `LayoutMap` click regions.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table, TableState};
use ratatui::Frame;

use crate::layout_map::{HitTarget, ProviderTabButton, ScrollTarget};
use crate::state::{AppState, FocusPane};

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let theme = state.theme;
    let focused = state.focus == FocusPane::Main;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style(focused))
        .style(theme.base_style())
        .title(Span::styled(
            " Providers ",
            Style::new()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 4 || inner.width < 20 {
        return;
    }

    let [table_area, action_bar] =
        Layout::vertical([Constraint::Min(2), Constraint::Length(1)]).areas(inner);

    render_provider_table(frame, table_area, state, focused);
    render_action_bar(frame, action_bar, state);
}

fn render_provider_table(
    frame: &mut Frame<'_>,
    table_area: Rect,
    state: &mut AppState,
    focused: bool,
) {
    let theme = state.theme;
    if state.providers.is_empty() {
        frame.render_widget(
            Paragraph::new(" No providers saved yet. Press n to add your first portal.")
                .style(Style::new().fg(theme.text_secondary)),
            table_area,
        );
        return;
    }

    let header = Row::new(vec![
        Cell::from("State"),
        Cell::from("Name"),
        Cell::from("Portal URL"),
        Cell::from("Conns"),
        Cell::from("Last Test"),
    ])
    .style(
        Style::new()
            .fg(theme.text_secondary)
            .add_modifier(Modifier::BOLD),
    );
    let rows: Vec<Row<'_>> = state
        .providers
        .iter()
        .enumerate()
        .map(|(idx, p)| {
            let selected = idx == state.selected_provider_idx;
            let active_dot = if state.active_provider_id == Some(p.id) {
                "● Act"
            } else {
                "○"
            };
            let (dot, _) = theme.status_dot(p.last_test_status);
            let test_summary = match (p.last_test_status, p.last_test_latency_ms) {
                (Some(status), Some(ms)) => format!("{dot} {} ({ms}ms)", status.as_str()),
                (Some(status), None) => format!("{dot} {}", status.as_str()),
                (None, _) => "○ untested".to_owned(),
            };
            let url_display =
                if p.allow_insecure_http || p.portal_url.as_str().starts_with("http://") {
                    format!("⚠ HTTP {}", p.portal_url.as_str())
                } else {
                    p.portal_url.as_str().to_owned()
                };
            Row::new(vec![
                Cell::from(active_dot),
                Cell::from(p.name.clone()),
                Cell::from(url_display),
                Cell::from(format!("{}c/{}M", p.max_connections, p.chunk_size_mb)),
                Cell::from(test_summary),
            ])
            .style(theme.row_style(selected, focused))
        })
        .collect();

    let widths = [
        Constraint::Length(7),
        Constraint::Length(18),
        Constraint::Min(28),
        Constraint::Length(8),
        Constraint::Length(18),
    ];
    let mut table_state = TableState::default().with_selected(Some(state.selected_provider_idx));
    state
        .layout_map
        .register_scroll_zone(ScrollTarget::MainList, table_area);
    frame.render_stateful_widget(
        Table::new(rows, widths).header(header),
        table_area,
        &mut table_state,
    );
    let offset = table_state.offset();
    let visible = usize::from(table_area.height.saturating_sub(1));
    for row_idx in 0..visible {
        let data_idx = offset + row_idx;
        if data_idx >= state.providers.len() {
            break;
        }
        let y = table_area
            .y
            .saturating_add(1 + u16::try_from(row_idx).unwrap_or(0));
        state.layout_map.register_click(
            Rect::new(table_area.x, y, table_area.width, 1),
            HitTarget::ProviderTabRow(data_idx),
        );
    }
}

fn render_action_bar(frame: &mut Frame<'_>, action_bar: Rect, state: &mut AppState) {
    let theme = state.theme;
    let buttons = [
        (
            " + Add (n) ",
            HitTarget::ProviderTabAction(ProviderTabButton::Add),
            false,
        ),
        (
            " Edit (e) ",
            HitTarget::ProviderTabAction(ProviderTabButton::Edit),
            false,
        ),
        (
            " Test (t) ",
            HitTarget::ProviderTabAction(ProviderTabButton::Test),
            true,
        ),
        (
            " Active (u) ",
            HitTarget::ProviderTabAction(ProviderTabButton::Activate),
            false,
        ),
        (" Subs (S) ", HitTarget::OpenSubtitleSettings, false),
        (
            " Delete (x) ",
            HitTarget::ProviderTabAction(ProviderTabButton::Delete),
            false,
        ),
    ];
    let mut x = action_bar.x;
    for (label, target, primary) in buttons {
        let w = u16::try_from(label.chars().count()).unwrap_or(10);
        if x.saturating_add(w) > action_bar.right() {
            break;
        }
        let rect = Rect::new(x, action_bar.y, w, 1);
        frame.render_widget(
            Paragraph::new(Span::styled(label, theme.pill_style(primary))),
            rect,
        );
        state.layout_map.register_click(rect, target);
        x = x.saturating_add(w.saturating_add(1));
    }
}

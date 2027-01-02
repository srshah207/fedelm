//! WHAT: Scrollable sidebar listing providers, smart library filters, and categories.
//! WHY:  Keeps long provider/category lists navigable by both keyboard arrows and mouse wheel.
//! FLOW: `AppState` -> Flattened `SidebarRow`s -> Viewport slice + `LayoutMap` targets.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use ratatui::Frame;

use crate::layout_map::{HitTarget, ScrollTarget};
use crate::state::{ActiveTab, AppState, FocusPane, KindFilter};

#[derive(Debug, Clone, Copy)]
enum SidebarRow {
    Header(&'static str),
    Provider(usize),
    AddProvider,
    Spacer,
    Kind(KindFilter),
    Category(usize),
    EmptyCategories,
}

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let theme = state.theme;
    let focused = state.focus == FocusPane::Sidebar;
    let rows = build_rows(state);
    let view_h = usize::from(area.height.saturating_sub(2));
    let max_scroll = rows.len().saturating_sub(view_h);
    state.sidebar_max_scroll = max_scroll;
    if state.sidebar_auto_scroll {
        if let Some(target_idx) = selected_row_index(&rows, state) {
            if target_idx < state.sidebar_scroll {
                state.sidebar_scroll = target_idx;
            } else if view_h > 0 && target_idx >= state.sidebar_scroll + view_h {
                state.sidebar_scroll = target_idx + 1 - view_h;
            }
        }
        state.sidebar_auto_scroll = false;
    }
    state.sidebar_scroll = state.sidebar_scroll.min(max_scroll);

    let title = if max_scroll == 0 {
        " Browse ".to_owned()
    } else {
        let up = if state.sidebar_scroll > 0 { "▲" } else { " " };
        let dn = if state.sidebar_scroll < max_scroll {
            "▼"
        } else {
            " "
        };
        format!(" Browse {up}{dn} ")
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style(focused))
        .style(theme.sidebar_style())
        .title(Span::styled(
            title,
            Style::new()
                .fg(theme.text_secondary)
                .add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    state
        .layout_map
        .register_scroll_zone(ScrollTarget::Sidebar, inner);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let start = state.sidebar_scroll;
    let end = (start + usize::from(inner.height)).min(rows.len());
    for (offset, row) in rows[start..end].iter().enumerate() {
        let y = inner.y.saturating_add(u16::try_from(offset).unwrap_or(0));
        let rect = Rect::new(inner.x, y, inner.width, 1);
        render_row(frame, rect, *row, state, focused);
    }
}

fn build_rows(state: &AppState) -> Vec<SidebarRow> {
    let mut rows = Vec::with_capacity(state.providers.len() + state.library.categories.len() + 10);
    rows.push(SidebarRow::Header("PROVIDERS"));
    for idx in 0..state.providers.len() {
        rows.push(SidebarRow::Provider(idx));
    }
    rows.push(SidebarRow::AddProvider);
    rows.push(SidebarRow::Spacer);
    rows.push(SidebarRow::Header("LIBRARY"));
    for filter in KindFilter::ALL {
        rows.push(SidebarRow::Kind(filter));
    }
    rows.push(SidebarRow::Spacer);
    rows.push(SidebarRow::Header("CATEGORIES"));
    if state.library.categories.is_empty() {
        rows.push(SidebarRow::EmptyCategories);
    } else {
        for idx in 0..state.library.categories.len() {
            rows.push(SidebarRow::Category(idx));
        }
    }
    rows
}

fn selected_row_index(rows: &[SidebarRow], state: &AppState) -> Option<usize> {
    match state.active_tab {
        ActiveTab::Providers => rows.iter().position(
            |r| matches!(r, SidebarRow::Provider(i) if *i == state.selected_provider_idx),
        ),
        _ => rows.iter().position(
            |r| matches!(r, SidebarRow::Category(i) if *i == state.library.selected_category_idx),
        ),
    }
}

fn render_row(
    frame: &mut Frame<'_>,
    rect: Rect,
    row: SidebarRow,
    state: &mut AppState,
    focused: bool,
) {
    let theme = state.theme;
    match row {
        SidebarRow::Header(title) => {
            frame.render_widget(
                Paragraph::new(format!(" {title}")).style(
                    Style::new()
                        .fg(theme.text_muted)
                        .add_modifier(Modifier::BOLD),
                ),
                rect,
            );
        }
        SidebarRow::Provider(idx) => {
            let Some(provider) = state.providers.get(idx) else {
                return;
            };
            let is_active = state.active_provider_id == Some(provider.id);
            let is_selected = state.active_tab == ActiveTab::Providers
                && idx == state.selected_provider_idx
                && focused;
            let (dot, dot_style) = theme.status_dot(provider.last_test_status);
            let row_style = if is_active || is_selected {
                theme.row_style(true, focused)
            } else {
                Style::new().fg(theme.text_primary)
            };
            let line = Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    dot,
                    if (is_active || is_selected) && focused {
                        row_style
                    } else {
                        dot_style
                    },
                ),
                Span::styled(
                    format!(
                        " {}",
                        truncate(&provider.name, rect.width.saturating_sub(4))
                    ),
                    row_style,
                ),
            ]);
            frame.render_widget(Paragraph::new(line).style(row_style), rect);
            state
                .layout_map
                .register_click(rect, HitTarget::ProviderRow(idx));
        }
        SidebarRow::AddProvider => {
            frame.render_widget(
                Paragraph::new(" + Add Provider").style(Style::new().fg(theme.accent)),
                rect,
            );
            state
                .layout_map
                .register_click(rect, HitTarget::AddProvider);
        }
        SidebarRow::Spacer => {}
        SidebarRow::Kind(filter) => {
            let selected = state.library.kind_filter == filter;
            let marker = if selected { "▸" } else { " " };
            let style = theme.row_style(selected, focused);
            frame.render_widget(
                Paragraph::new(format!(" {marker} {}", filter.label())).style(style),
                rect,
            );
            state.layout_map.register_kind_filter(filter, rect);
        }
        SidebarRow::EmptyCategories => {
            frame.render_widget(
                Paragraph::new("  No categories loaded").style(Style::new().fg(theme.text_muted)),
                rect,
            );
        }
        SidebarRow::Category(idx) => {
            let Some(cat) = state.library.categories.get(idx) else {
                return;
            };
            let selected = state.library.selected_category_idx == idx;
            let style = theme.row_style(selected, focused);
            let text = format!("  {}", truncate(&cat.title, rect.width.saturating_sub(3)));
            frame.render_widget(Paragraph::new(text).style(style), rect);
            state.layout_map.register_sidebar_category(idx, rect);
        }
    }
}

fn truncate(s: &str, max_chars: u16) -> String {
    let limit = usize::from(max_chars);
    if s.chars().count() <= limit {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(limit.saturating_sub(1)).collect();
    out.push('…');
    out
}

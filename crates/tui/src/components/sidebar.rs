//! WHAT: Finder-style sidebar listing providers, smart library filters, and categories.
//! WHY:  Gives instant mouse + keyboard context switching with restrained macOS hierarchy.
//! FLOW: `AppState` -> Section rows -> Registered `LayoutMap` click and scroll zones.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use ratatui::Frame;

use crate::layout_map::{HitTarget, ScrollTarget};
use crate::state::{AppState, FocusPane, KindFilter};

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let theme = state.theme;
    let focused = state.focus == FocusPane::Sidebar;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style(focused))
        .style(theme.sidebar_style())
        .title(Span::styled(
            " Browse ",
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

    let mut y = inner.y;
    let bottom = inner.bottom();

    y = render_providers_section(frame, inner, y, bottom, state);
    if y < bottom {
        y = draw_section_header(
            frame,
            Rect::new(inner.x, y, inner.width, 1),
            "LIBRARY",
            theme,
        );
    }
    for filter in KindFilter::ALL {
        if y >= bottom {
            return;
        }
        let selected = state.library.kind_filter == filter;
        let marker = if selected { "▸" } else { " " };
        let style = theme.row_style(selected, focused);
        let rect = Rect::new(inner.x, y, inner.width, 1);
        frame.render_widget(
            Paragraph::new(format!(" {marker} {}", filter.label())).style(style),
            rect,
        );
        state.layout_map.register_kind_filter(filter, rect);
        y = y.saturating_add(1);
    }

    y = y.saturating_add(1);
    if y < bottom {
        y = draw_section_header(
            frame,
            Rect::new(inner.x, y, inner.width, 1),
            "CATEGORIES",
            theme,
        );
    }
    if state.library.categories.is_empty() && y < bottom {
        frame.render_widget(
            Paragraph::new("  No categories loaded").style(Style::new().fg(theme.text_muted)),
            Rect::new(inner.x, y, inner.width, 1),
        );
        return;
    }

    for (idx, cat) in state.library.categories.iter().enumerate() {
        if y >= bottom {
            return;
        }
        let selected = state.library.selected_category_idx == idx;
        let style = theme.row_style(selected, focused);
        let rect = Rect::new(inner.x, y, inner.width, 1);
        let text = format!("  {}", truncate(&cat.title, inner.width.saturating_sub(3)));
        frame.render_widget(Paragraph::new(text).style(style), rect);
        state.layout_map.register_sidebar_category(idx, rect);
        y = y.saturating_add(1);
    }
}

fn render_providers_section(
    frame: &mut Frame<'_>,
    inner: Rect,
    mut y: u16,
    bottom: u16,
    state: &mut AppState,
) -> u16 {
    let theme = state.theme;
    let focused = state.focus == FocusPane::Sidebar;
    y = draw_section_header(
        frame,
        Rect::new(inner.x, y, inner.width, 1),
        "PROVIDERS",
        theme,
    );
    for (idx, provider) in state.providers.iter().enumerate() {
        if y >= bottom {
            return y;
        }
        let is_active = state.active_provider_id == Some(provider.id);
        let (dot, dot_style) = theme.status_dot(provider.last_test_status);
        let row_style = if is_active {
            theme.row_style(true, focused)
        } else {
            Style::new().fg(theme.text_primary)
        };
        let rect = Rect::new(inner.x, y, inner.width, 1);
        let line = Line::from(vec![
            Span::raw(" "),
            Span::styled(
                dot,
                if is_active && focused {
                    row_style
                } else {
                    dot_style
                },
            ),
            Span::styled(
                format!(
                    " {}",
                    truncate(&provider.name, inner.width.saturating_sub(4))
                ),
                row_style,
            ),
        ]);
        frame.render_widget(Paragraph::new(line).style(row_style), rect);
        state
            .layout_map
            .register_click(rect, HitTarget::ProviderRow(idx));
        y = y.saturating_add(1);
    }

    if y < bottom {
        let rect = Rect::new(inner.x, y, inner.width, 1);
        frame.render_widget(
            Paragraph::new(" + Add Provider").style(Style::new().fg(theme.accent)),
            rect,
        );
        state
            .layout_map
            .register_click(rect, HitTarget::AddProvider);
        y = y.saturating_add(2);
    }
    y
}

fn draw_section_header(
    frame: &mut Frame<'_>,
    rect: Rect,
    title: &str,
    theme: crate::theme::Theme,
) -> u16 {
    frame.render_widget(
        Paragraph::new(format!(" {title}")).style(
            Style::new()
                .fg(theme.text_muted)
                .add_modifier(Modifier::BOLD),
        ),
        rect,
    );
    rect.y.saturating_add(1)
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

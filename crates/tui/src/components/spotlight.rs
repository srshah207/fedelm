//! WHAT: Floating Spotlight (`Ctrl+K`) fuzzy command palette sheet.
//! WHY:  Delivers instant macOS Spotlight discoverability for every command and shortcut.
//! FLOW: `SpotlightState` -> `TextArea` query + highlighted `nucleo-matcher` command rows.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::components::{centered_rect, render_sheet_block};
use crate::state::{AppState, SpotlightState};

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState, spot: &SpotlightState) {
    let theme = state.theme;
    let rect = centered_rect(area, 64, 16);
    let inner = render_sheet_block(
        frame,
        rect,
        Span::styled(
            " Command Palette  (Ctrl+K) ",
            Style::new()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        ),
        theme,
    );

    let [input_area, sep_area, list_area, footer_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    let mut input_widget = spot.input.clone();
    input_widget.set_style(Style::new().fg(theme.text_primary).bg(theme.sheet_bg));
    input_widget.set_cursor_line_style(Style::new().bg(theme.sheet_bg));
    input_widget.set_placeholder_style(Style::new().fg(theme.text_muted));
    frame.render_widget(&input_widget, input_area);

    let sep = "─".repeat(usize::from(sep_area.width));
    frame.render_widget(
        Paragraph::new(sep).style(Style::new().fg(theme.border_unfocused)),
        sep_area,
    );

    if spot.filtered.is_empty() {
        frame.render_widget(
            Paragraph::new("  No matching commands").style(Style::new().fg(theme.text_muted)),
            list_area,
        );
    } else {
        let max_rows = usize::from(list_area.height);
        for (idx, matched) in spot.filtered.iter().take(max_rows).enumerate() {
            let row_rect = Rect::new(
                list_area.x,
                list_area.y.saturating_add(u16::try_from(idx).unwrap_or(0)),
                list_area.width,
                1,
            );
            let selected = idx == spot.selected;
            let base = if selected {
                Style::new()
                    .bg(theme.accent)
                    .fg(theme.accent_fg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::new().bg(theme.sheet_bg).fg(theme.text_primary)
            };
            let match_style = if selected {
                base.add_modifier(Modifier::UNDERLINED)
            } else {
                Style::new()
                    .bg(theme.sheet_bg)
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            };
            let mut spans = vec![Span::styled(" ", base)];
            for (ci, ch) in matched.command.title.chars().enumerate() {
                let ci_u32 = u32::try_from(ci).unwrap_or(u32::MAX);
                let style = if matched.indices.contains(&ci_u32) {
                    match_style
                } else {
                    base
                };
                spans.push(Span::styled(ch.to_string(), style));
            }
            let badge = format!(" [{}]", matched.command.shortcut);
            let used = 1 + matched.command.title.chars().count() + badge.len();
            let gap = usize::from(row_rect.width).saturating_sub(used);
            spans.push(Span::styled(" ".repeat(gap), base));
            let badge_style = if selected {
                base
            } else {
                Style::new().bg(theme.sheet_bg).fg(theme.text_muted)
            };
            spans.push(Span::styled(badge, badge_style));
            frame.render_widget(Paragraph::new(Line::from(spans)).style(base), row_rect);
        }
    }

    frame.render_widget(
        Paragraph::new(" ↑/↓ Move · Enter Run · Esc Close")
            .style(Style::new().fg(theme.text_muted)),
        footer_area,
    );
}

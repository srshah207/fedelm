//! WHAT: Unified Apple-style top titlebar with traffic lights, provider pill, tabs, and Spotlight.
//! WHY:  Single compact chrome row mirrors macOS Sequoia toolbars without wasting vertical space.
//! FLOW: `AppState` -> `Line` spans + `LayoutMap` click regions for tabs and Spotlight pill.

use app_domain::brand::APP_NAME;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::state::{ActiveTab, AppState};

#[allow(clippy::too_many_lines)]
pub fn render(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let theme = state.theme;
    let bar_bg = Style::new().bg(theme.sidebar_bg).fg(theme.text_primary);
    frame.render_widget(Paragraph::new("").style(bar_bg), area);

    let mut x = area.x;
    let left_spans = vec![
        Span::styled(
            " ●",
            Style::new().fg(theme.traffic_red).bg(theme.sidebar_bg),
        ),
        Span::styled(
            " ●",
            Style::new().fg(theme.traffic_yellow).bg(theme.sidebar_bg),
        ),
        Span::styled(
            " ●  ",
            Style::new().fg(theme.traffic_green).bg(theme.sidebar_bg),
        ),
        Span::styled(
            APP_NAME,
            Style::new()
                .fg(theme.text_primary)
                .bg(theme.sidebar_bg)
                .add_modifier(Modifier::BOLD),
        ),
    ];
    let left_line = Line::from(left_spans);
    let left_width = u16::try_from(left_line.width()).unwrap_or(area.width);
    frame.render_widget(
        Paragraph::new(left_line),
        Rect::new(x, area.y, left_width.min(area.width), 1),
    );
    x = x.saturating_add(left_width);

    // Active provider status pill (hidden on compact widths to prevent collision).
    if area.width >= 96 {
        let (dot, dot_style, label) = if let Some(provider) = state.active_provider() {
            let (d, s) = theme.status_dot(provider.last_test_status);
            (d, s.bg(theme.surface_subtle), provider.name.as_str())
        } else {
            (
                "○",
                Style::new().fg(theme.text_muted).bg(theme.surface_subtle),
                "No Provider",
            )
        };
        let pill = Line::from(vec![
            Span::styled(" ", bar_bg),
            Span::styled(" ", Style::new().bg(theme.surface_subtle)),
            Span::styled(dot, dot_style),
            Span::styled(
                format!(" {label} "),
                Style::new()
                    .fg(theme.text_secondary)
                    .bg(theme.surface_subtle),
            ),
        ]);
        let pill_w = u16::try_from(pill.width()).unwrap_or(0).min(24);
        if x.saturating_add(pill_w) < area.right() {
            frame.render_widget(Paragraph::new(pill), Rect::new(x, area.y, pill_w, 1));
            x = x.saturating_add(pill_w);
        }
    }

    // Right-anchored Command Palette pill.
    let spot_label = if area.width >= 80 {
        " Ctrl+K Search "
    } else {
        " ^K "
    };
    let spot_w = u16::try_from(spot_label.chars().count()).unwrap_or(0);
    let spot_x = area.right().saturating_sub(spot_w.saturating_add(1));
    let mut right_edge = spot_x;
    if spot_x > x {
        let spot_rect = Rect::new(spot_x, area.y, spot_w, 1);
        frame.render_widget(
            Paragraph::new(Span::styled(spot_label, theme.pill_style(false))),
            spot_rect,
        );
        state.layout_map.register_spotlight_pill(spot_rect);
    }

    // Subtle update pill shown only when background 24h check detects a newer release.
    if area.width >= 104 {
        if let Some((latest, _)) = &state.available_update {
            let label = format!(" ↑ v{latest} ");
            let uw = u16::try_from(label.chars().count()).unwrap_or(0);
            let ux = right_edge.saturating_sub(uw.saturating_add(1));
            if ux > x {
                let rect = Rect::new(ux, area.y, uw, 1);
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        label,
                        Style::new()
                            .fg(theme.success)
                            .bg(theme.surface_subtle)
                            .add_modifier(Modifier::BOLD),
                    )),
                    rect,
                );
                state
                    .layout_map
                    .register_click(rect, crate::layout_map::HitTarget::UpdatePill);
                right_edge = ux;
            }
        }
    }

    // Centered segmented tab control.
    let labels: Vec<(&str, ActiveTab)> = ActiveTab::ALL
        .into_iter()
        .map(|tab| (tab.label(), tab))
        .collect();
    let total_tabs_w: u16 = labels
        .iter()
        .map(|(l, _)| u16::try_from(l.len()).unwrap_or(0).saturating_add(3))
        .sum();
    let ideal_start = area
        .x
        .saturating_add(area.width.saturating_sub(total_tabs_w) / 2);
    let mut tab_x = ideal_start.max(x.saturating_add(2));

    if tab_x.saturating_add(total_tabs_w) <= right_edge {
        for (label, tab) in labels {
            let text = format!(" {label} ");
            let w = u16::try_from(text.len()).unwrap_or(0);
            let rect = Rect::new(tab_x, area.y, w, 1);
            let style = theme.pill_style(state.active_tab == tab);
            frame.render_widget(Paragraph::new(Span::styled(text, style)), rect);
            state.layout_map.register_tab(tab, rect);
            tab_x = tab_x.saturating_add(w.saturating_add(1));
        }
    }
}

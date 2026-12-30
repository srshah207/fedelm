//! WHAT: Live 5-stage connection diagnostic modal with `throbber-widgets-tui` spinners.
//! WHY:  Replaces opaque portal errors with real-time per-stage status, latency, and hints.
//! FLOW: `TestConnectionModalState` -> 5 stage rows + wrapped remediation + contextual buttons.

use app_domain::provider::{DiagnosticStatus, TestStatus};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;
use throbber_widgets_tui::{Throbber, WhichUse};

use crate::components::{centered_rect, render_sheet_block};
use crate::layout_map::HitTarget;
use crate::state::{AppState, TestConnectionModalState};
use crate::theme::Theme;

pub fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &mut AppState,
    modal: &TestConnectionModalState,
) {
    let theme = state.theme;
    let rect = centered_rect(area, 86, 15);
    let inner = render_sheet_block(
        frame,
        rect,
        Span::styled(
            format!(" Test Connection · {} ", modal.label),
            Style::new()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        ),
        theme,
    );

    let [stages_area, callout_area, footer_area] = Layout::vertical([
        Constraint::Length(6),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(inner);

    render_stages(frame, stages_area, state, modal);
    render_callout(frame, callout_area, theme, modal);
    render_footer(frame, footer_area, state, modal);
}

fn render_stages(
    frame: &mut Frame<'_>,
    stages_area: Rect,
    state: &mut AppState,
    modal: &TestConnectionModalState,
) {
    let theme = state.theme;
    for (idx, step) in modal.steps.iter().enumerate() {
        let y = stages_area
            .y
            .saturating_add(u16::try_from(idx).unwrap_or(0));
        if y >= stages_area.bottom() {
            break;
        }
        let row = Rect::new(stages_area.x, y, stages_area.width, 1);
        let latency = step
            .latency_ms
            .map_or_else(String::new, |ms| format!("{ms} ms"));
        if step.status == DiagnosticStatus::Running {
            let throbber = Throbber::default()
                .label(format!(" {}  running...", step.stage.label()))
                .style(Style::new().fg(theme.text_primary))
                .throbber_style(Style::new().fg(theme.accent))
                .throbber_set(throbber_widgets_tui::BRAILLE_SIX)
                .use_type(WhichUse::Spin);
            frame.render_stateful_widget(throbber, row, &mut state.throbber_state);
            continue;
        }
        let (icon, color) = match step.status {
            DiagnosticStatus::Pending => ("○", theme.text_muted),
            DiagnosticStatus::Running => ("◌", theme.accent),
            DiagnosticStatus::Passed => ("✓", theme.success),
            DiagnosticStatus::Failed => ("✗", theme.danger),
            DiagnosticStatus::Skipped => ("–", theme.text_muted),
        };
        // 3 (icon) + 38 (label) + 10 (latency + gap) = 51 cols fixed prefix
        let detail_budget = usize::from(stages_area.width).saturating_sub(52);
        let detail = truncate_with_ellipsis(step.detail.as_deref().unwrap_or(""), detail_budget);
        let line = Line::from(vec![
            Span::styled(format!(" {icon} "), Style::new().fg(color)),
            Span::styled(
                format!("{:<38}", step.stage.label()),
                Style::new().fg(theme.text_primary),
            ),
            Span::styled(
                format!("{latency:>8}  "),
                Style::new().fg(theme.text_secondary),
            ),
            Span::styled(detail, Style::new().fg(theme.text_muted)),
        ]);
        frame.render_widget(Paragraph::new(line), row);
    }
}

fn render_callout(
    frame: &mut Frame<'_>,
    callout_area: Rect,
    theme: Theme,
    modal: &TestConnectionModalState,
) {
    if let Some(failed) = modal.failed_detail() {
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(Span::styled(
                    " Remediation Hint:",
                    Style::new().fg(theme.warning).add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    failed.to_owned(),
                    Style::new().fg(theme.text_primary),
                )),
            ])
            .wrap(Wrap { trim: true }),
            callout_area,
        );
    } else if let Some(summary) = &modal.summary {
        let color = if modal.overall_status == Some(TestStatus::Ok) {
            theme.success
        } else {
            theme.warning
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" {summary}"),
                Style::new().fg(color).add_modifier(Modifier::BOLD),
            ))),
            callout_area,
        );
    }
}

fn render_footer(
    frame: &mut Frame<'_>,
    footer_area: Rect,
    state: &mut AppState,
    modal: &TestConnectionModalState,
) {
    let theme = state.theme;
    if !modal.finished {
        let btn = Rect::new(footer_area.right().saturating_sub(16), footer_area.y, 15, 1);
        frame.render_widget(
            Paragraph::new(" Cancel (Esc) ").style(theme.pill_style(false)),
            btn,
        );
        state.layout_map.register_click(btn, HitTarget::ModalCancel);
    } else if modal.overall_status == Some(TestStatus::Ok) {
        let btn = Rect::new(footer_area.right().saturating_sub(14), footer_area.y, 13, 1);
        frame.render_widget(
            Paragraph::new(" Done (Esc) ").style(theme.pill_style(true)),
            btn,
        );
        state.layout_map.register_click(btn, HitTarget::ModalCancel);
    } else {
        let close_btn = Rect::new(footer_area.right().saturating_sub(14), footer_area.y, 13, 1);
        let retry_btn = Rect::new(close_btn.x.saturating_sub(13), footer_area.y, 12, 1);
        frame.render_widget(
            Paragraph::new(" Retry (r) ").style(theme.pill_style(true)),
            retry_btn,
        );
        frame.render_widget(
            Paragraph::new(" Close (Esc) ").style(theme.pill_style(false)),
            close_btn,
        );
        state
            .layout_map
            .register_click(close_btn, HitTarget::ModalCancel);
    }
}

fn truncate_with_ellipsis(text: &str, max_chars: usize) -> String {
    if max_chars == 0 || text.is_empty() {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

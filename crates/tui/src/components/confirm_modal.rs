//! WHAT: Reusable destructive confirmation modal sheet (Delete Provider, Quit Active Downloads).
//! WHY:  Follows macOS alert grammar with `Cancel` default and destructive CTA styled in red.
//! FLOW: Title + message -> Centered rounded sheet -> `ModalCancel` / `ModalConfirm` buttons.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::components::{centered_rect, render_sheet_block};
use crate::layout_map::HitTarget;
use crate::state::AppState;

pub fn render_confirm(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &mut AppState,
    title: &str,
    message: &str,
    confirm_label: &str,
) {
    let theme = state.theme;
    let rect = centered_rect(area, 54, 8);
    let inner = render_sheet_block(
        frame,
        rect,
        Span::styled(
            format!(" {title} "),
            Style::new().fg(theme.warning).add_modifier(Modifier::BOLD),
        ),
        theme,
    );

    let lines = vec![
        Line::raw(""),
        Line::from(Span::styled(
            format!(" {message}"),
            Style::new().fg(theme.text_primary),
        )),
        Line::raw(""),
    ];
    frame.render_widget(Paragraph::new(lines), inner);

    let btn_y = inner.bottom().saturating_sub(1);
    let cancel_rect = Rect::new(inner.x.saturating_add(2), btn_y, 14, 1);
    let confirm_rect = Rect::new(inner.right().saturating_sub(16), btn_y, 14, 1);
    frame.render_widget(
        Paragraph::new(" Cancel (Esc) ").style(theme.pill_style(false)),
        cancel_rect,
    );
    frame.render_widget(
        Paragraph::new(format!(" {confirm_label:^12} ")).style(
            Style::new()
                .fg(theme.accent_fg)
                .bg(theme.danger)
                .add_modifier(Modifier::BOLD),
        ),
        confirm_rect,
    );
    state
        .layout_map
        .register_click(cancel_rect, HitTarget::ModalCancel);
    state
        .layout_map
        .register_click(confirm_rect, HitTarget::ModalConfirm);
}

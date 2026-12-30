//! WHAT: Floating Keyboard Shortcuts help sheet.
//! WHY:  Keeps keybindings discoverable on demand without cluttering the main canvas.
//! FLOW: `ModalState::Help` -> Centered rounded sheet.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::components::{centered_rect, render_sheet_block};
use crate::state::AppState;

const SHORTCUTS: &[(&str, &str)] = &[
    ("1 / 2 / 3", "Switch Library / Downloads / Providers"),
    ("Tab / Shift+Tab", "Cycle focus pane"),
    ("Ctrl+K", "Open Spotlight command palette"),
    ("Alt+T", "Toggle Apple Dark / Light theme"),
    ("i", "Toggle Inspector drawer"),
    ("s / S", "Cycle sort field / toggle direction"),
    ("?", "Toggle this help sheet"),
    ("q / Ctrl+C", "Quit (confirms if downloads active)"),
];

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let theme = state.theme;
    let rect = centered_rect(area, 58, 13);
    let inner = render_sheet_block(
        frame,
        rect,
        Span::styled(
            " Keyboard Shortcuts ",
            Style::new()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        ),
        theme,
    );

    let mut lines: Vec<Line<'_>> = SHORTCUTS
        .iter()
        .map(|(keys, desc)| {
            Line::from(vec![
                Span::styled(
                    format!(" {keys:<16}"),
                    Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
                ),
                Span::styled(*desc, Style::new().fg(theme.text_primary)),
            ])
        })
        .collect();
    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        " Press Esc, Enter, or ? to close",
        Style::new().fg(theme.text_muted),
    )));
    frame.render_widget(Paragraph::new(lines), inner);
}

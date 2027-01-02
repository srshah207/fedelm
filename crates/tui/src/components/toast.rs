//! WHAT: Non-blocking bottom-center notification toast stack.
//! WHY:  Reports transient feedback without overlapping the Inspector poster graphics layer.
//! FLOW: `AppState::toasts` -> Semantic rounded toast cards stacked above the footer bars.

use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;

use crate::state::{AppState, ToastLevel};

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    if state.toasts.is_empty() || area.width < 32 {
        return;
    }

    let theme = state.theme;
    let width = 48u16.min(area.width.saturating_sub(4));
    let x = area.x.saturating_add(area.width.saturating_sub(width) / 2);
    // Keep toasts strictly below the Inspector poster so Kitty/iTerm2/Sixel layers never clip them.
    let mut y = area.bottom().saturating_sub(5);
    let min_y = area.y.saturating_add(2);

    for toast in state.toasts.iter().rev() {
        if y < min_y {
            break;
        }
        let (icon, color) = match toast.level {
            ToastLevel::Info => ("ℹ", theme.accent),
            ToastLevel::Success => ("✓", theme.success),
            ToastLevel::Warning => ("▲", theme.warning),
            ToastLevel::Danger => ("✗", theme.danger),
        };
        let rect = Rect::new(x, y, width, 3);
        frame.render_widget(Clear, rect);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(color))
            .style(theme.sheet_style());
        let inner = block.inner(rect);
        frame.render_widget(block, rect);

        let max_msg = usize::from(inner.width.saturating_sub(3));
        let msg = if toast.message.chars().count() > max_msg {
            let mut s: String = toast
                .message
                .chars()
                .take(max_msg.saturating_sub(1))
                .collect();
            s.push('…');
            s
        } else {
            toast.message.clone()
        };
        let line = Line::from(vec![
            Span::styled(format!(" {icon} "), Style::new().fg(color)),
            Span::styled(msg, Style::new().fg(theme.text_primary)),
        ]);
        frame.render_widget(Paragraph::new(line), inner);
        if y < min_y.saturating_add(3) {
            break;
        }
        y = y.saturating_sub(3);
    }
}

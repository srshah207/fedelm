//! WHAT: Context-sensitive bottom key-hint bar across tabs and terminal widths.
//! WHY:  Keeps active navigation cues concise without cluttering the main canvas (ADHD-friendly).
//! FLOW: `AppState` -> Compact or wide 6-item shortcut hint line.

use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::state::{ActiveTab, AppState};

pub fn render_hints(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let theme = state.theme;
    let text = if area.width < 80 {
        " Tab Pane · 1-3 Tabs · s Sort · Ctrl+K · ? Help · q Quit"
    } else {
        match state.active_tab {
            ActiveTab::Library => {
                " Tab Pane · 1-3 Tabs · s Sort · i Inspector · Ctrl+K Spotlight · ? Help"
            }
            ActiveTab::Downloads => " p Pause · r Resume · c Cancel · X Discard · C Clear · ? Help",
            ActiveTab::Providers => {
                " Tab Pane · 1-3 Tabs · Alt+T Theme · Ctrl+K Spotlight · ? Help · q Quit"
            }
        }
    };
    frame.render_widget(
        Paragraph::new(text).style(Style::new().fg(theme.text_muted).bg(theme.canvas_bg)),
        area,
    );
}

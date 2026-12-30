//! WHAT: Smoke tests for the pure-Rust macOS-framed SVG screenshot exporter.
//! WHY:  Guarantees valid XML structure, escaped entities, and non-empty rendered cells.
//! FLOW: `TestBackend` frame -> `buffer_to_macos_svg` -> XML sanity assertions.

use app_tui::svg_export::buffer_to_macos_svg;
use ratatui::backend::TestBackend;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::Paragraph;
use ratatui::Terminal;

#[test]
fn svg_export_produces_valid_escaped_macos_svg() {
    let backend = TestBackend::new(40, 6);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(|f| {
            let p = Paragraph::new(Span::styled(
                "Fedelm <v0.2> & \"Fast\"",
                Style::new()
                    .fg(Color::Rgb(0x0A, 0x84, 0xFF))
                    .add_modifier(Modifier::BOLD),
            ));
            f.render_widget(p, f.area());
        })
        .expect("draw");

    let svg = buffer_to_macos_svg(terminal.backend().buffer(), "Test <Window> & Demo", false);
    assert!(svg.starts_with("<svg "));
    assert!(svg.trim_end().ends_with("</svg>"));
    assert!(svg.contains("#FF5F57"));
    assert!(svg.contains("#0A84FF"));
    assert!(svg.contains("&lt;v0.2&gt; &amp; &quot;Fast&quot;"));
    assert!(svg.contains("Test &lt;Window&gt; &amp; Demo"));
}

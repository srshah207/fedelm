//! WHAT: Pure-Rust macOS-framed SVG renderer for `ratatui::buffer::Buffer` frames.
//! WHY:  Exports crisp, zero-dep, retina-sharp showcase screenshots straight from real UI renders.
//! FLOW: `TestBackend::buffer()` -> Background/text run coalescing -> Valid macOS-framed SVG XML.

use std::fmt::Write as _;

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};

const CELL_W: f64 = 8.4;
const CELL_H: f64 = 17.5;
const TITLEBAR_H: f64 = 32.0;
const PAD_X: f64 = 14.0;
const PAD_Y: f64 = 10.0;
const SHADOW_PAD: f64 = 20.0;

#[allow(clippy::too_many_lines)]
#[must_use]
pub fn buffer_to_macos_svg(buf: &Buffer, title: &str, theme_is_light: bool) -> String {
    let area = buf.area();
    let cols = f64::from(area.width);
    let rows = f64::from(area.height);
    let inner_w = cols * CELL_W + PAD_X * 2.0;
    let inner_h = TITLEBAR_H + rows * CELL_H + PAD_Y * 2.0;
    let total_w = inner_w + SHADOW_PAD * 2.0;
    let total_h = inner_h + SHADOW_PAD * 2.0;

    let (win_bg, bar_bg, border_col, title_col, ink_hex, canvas_hex) = if theme_is_light {
        (
            "#FFFFFF", "#F2F2F7", "#D1D1D6", "#6C6C70", "#1C1C1E", "#FFFFFF",
        )
    } else {
        (
            "#1C1C1E", "#252528", "#3A3A3C", "#98989D", "#F5F5F7", "#1C1C1E",
        )
    };

    let mut svg = String::with_capacity(64 * 1024);
    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {total_w:.1} {total_h:.1}\" width=\"{total_w:.0}\" height=\"{total_h:.0}\" role=\"img\" aria-label=\"{}\">",
        xml_escape(title)
    );
    let _ = writeln!(
        svg,
        "  <defs><filter id=\"mac-shadow\" x=\"-8%\" y=\"-8%\" width=\"116%\" height=\"120%\"><feDropShadow dx=\"0\" dy=\"10\" stdDeviation=\"10\" flood-color=\"#000000\" flood-opacity=\"{}\"/></filter></defs>",
        if theme_is_light { "0.18" } else { "0.48" }
    );
    let _ = writeln!(
        svg,
        "  <rect x=\"{SHADOW_PAD:.1}\" y=\"{SHADOW_PAD:.1}\" width=\"{inner_w:.1}\" height=\"{inner_h:.1}\" rx=\"12\" fill=\"{win_bg}\" stroke=\"{border_col}\" stroke-width=\"1.2\" filter=\"url(#mac-shadow)\"/>"
    );
    let _ = writeln!(
        svg,
        "  <path d=\"M{x:.1} {y_r:.1} a12 12 0 0 1 12 -12 h{w_r:.1} a12 12 0 0 1 12 12 v{h_r:.1} h-{inner_w:.1} z\" fill=\"{bar_bg}\"/>",
        x = SHADOW_PAD,
        y_r = SHADOW_PAD + 12.0,
        w_r = inner_w - 24.0,
        h_r = TITLEBAR_H - 12.0,
    );
    let cy = SHADOW_PAD + TITLEBAR_H / 2.0;
    let _ = writeln!(
        svg,
        "  <circle cx=\"{:.1}\" cy=\"{cy:.1}\" r=\"6\" fill=\"#FF5F57\"/>\n  <circle cx=\"{:.1}\" cy=\"{cy:.1}\" r=\"6\" fill=\"#FEBC2E\"/>\n  <circle cx=\"{:.1}\" cy=\"{cy:.1}\" r=\"6\" fill=\"#28C840\"/>",
        SHADOW_PAD + 20.0,
        SHADOW_PAD + 40.0,
        SHADOW_PAD + 60.0
    );
    let _ = writeln!(
        svg,
        "  <text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-family=\"-apple-system, BlinkMacSystemFont, 'SF Pro Text', 'Inter', sans-serif\" font-size=\"12.5\" font-weight=\"500\" fill=\"{title_col}\">{}</text>",
        SHADOW_PAD + inner_w / 2.0,
        cy + 4.5,
        xml_escape(title)
    );

    let origin_x = SHADOW_PAD + PAD_X;
    let origin_y = SHADOW_PAD + TITLEBAR_H + PAD_Y;

    // Pass 1: coalesced background rectangles (skip cells matching the window base bg).
    svg.push_str("  <g>\n");
    for y in 0..area.height {
        let mut x = 0_u16;
        while x < area.width {
            let bg = color_to_hex(buf[(x, y)].bg, canvas_hex);
            let start_x = x;
            while x < area.width && color_to_hex(buf[(x, y)].bg, canvas_hex) == bg {
                x += 1;
            }
            if !bg.eq_ignore_ascii_case(canvas_hex) {
                let rx = origin_x + f64::from(start_x) * CELL_W;
                let ry = origin_y + f64::from(y) * CELL_H;
                let rw = f64::from(x - start_x) * CELL_W + 0.3;
                let _ = writeln!(
                    svg,
                    "    <rect x=\"{rx:.1}\" y=\"{ry:.1}\" width=\"{rw:.1}\" height=\"{:.1}\" fill=\"{bg}\"/>",
                    CELL_H + 0.4
                );
            }
        }
    }
    svg.push_str("  </g>\n");

    // Pass 2: coalesced text spans preserving bold/italic/dim modifiers.
    svg.push_str(
        "  <g font-family=\"'JetBrains Mono', 'SF Mono', 'Cascadia Code', Menlo, Consolas, monospace\" font-size=\"14\" xml:space=\"preserve\">\n",
    );
    for y in 0..area.height {
        let mut x = 0_u16;
        let baseline = origin_y + f64::from(y) * CELL_H + 13.4;
        while x < area.width {
            let cell = &buf[(x, y)];
            let fg = color_to_hex(cell.fg, ink_hex);
            let mods = cell.modifier;
            let bold = mods.contains(Modifier::BOLD);
            let italic = mods.contains(Modifier::ITALIC);
            let dim = mods.contains(Modifier::DIM);
            let start_x = x;
            let mut text = String::new();
            while x < area.width {
                let c = &buf[(x, y)];
                if color_to_hex(c.fg, ink_hex) != fg
                    || c.modifier.contains(Modifier::BOLD) != bold
                    || c.modifier.contains(Modifier::ITALIC) != italic
                    || c.modifier.contains(Modifier::DIM) != dim
                {
                    break;
                }
                text.push_str(c.symbol());
                x += 1;
            }
            if text.trim().is_empty() {
                continue;
            }
            let tx = origin_x + f64::from(start_x) * CELL_W;
            let weight = if bold { " font-weight=\"700\"" } else { "" };
            let slant = if italic { " font-style=\"italic\"" } else { "" };
            let opacity = if dim { " fill-opacity=\"0.65\"" } else { "" };
            let _ = writeln!(
                svg,
                "    <text x=\"{tx:.1}\" y=\"{baseline:.1}\" fill=\"{fg}\"{weight}{slant}{opacity}>{}</text>",
                xml_escape(&text)
            );
        }
    }
    svg.push_str("  </g>\n</svg>\n");
    svg
}

fn color_to_hex(color: Color, default_hex: &str) -> String {
    match color {
        Color::Rgb(r, g, b) => format!("#{r:02X}{g:02X}{b:02X}"),
        Color::Black => "#000000".to_owned(),
        Color::Red => "#FF453A".to_owned(),
        Color::Green => "#30D158".to_owned(),
        Color::Yellow => "#FF9F0A".to_owned(),
        Color::Blue => "#0A84FF".to_owned(),
        Color::Magenta => "#BF5AF2".to_owned(),
        Color::Cyan => "#5AC8FA".to_owned(),
        Color::Gray => "#98989D".to_owned(),
        Color::DarkGray => "#636366".to_owned(),
        Color::LightRed => "#FF6961".to_owned(),
        Color::LightGreen => "#4CD964".to_owned(),
        Color::LightYellow => "#FFD60A".to_owned(),
        Color::LightBlue => "#64D2FF".to_owned(),
        Color::LightMagenta => "#DA8FFF".to_owned(),
        Color::LightCyan => "#70D7FF".to_owned(),
        Color::White => "#FFFFFF".to_owned(),
        Color::Indexed(idx) => format!("#{idx:02X}{idx:02X}{idx:02X}"),
        Color::Reset => default_hex.to_owned(),
    }
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

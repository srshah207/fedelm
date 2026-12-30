//! WHAT: Apple macOS Sequoia semantic color palettes and reusable widget style helpers.
//! WHY:  Keeps every widget free of hardcoded colors and supports Light, Dark, and `NO_COLOR`.
//! FLOW: `ThemeMode` / `NO_COLOR` env -> `Theme` tokens -> Styled borders, pills, and rows.

use app_domain::provider::TestStatus;
use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    AnsiBasic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub mode: ThemeMode,
    pub canvas_bg: Color,
    pub sidebar_bg: Color,
    pub sheet_bg: Color,
    pub surface_subtle: Color,
    pub border_unfocused: Color,
    pub accent: Color,
    pub accent_fg: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub success: Color,
    pub warning: Color,
    pub danger: Color,
    pub traffic_red: Color,
    pub traffic_yellow: Color,
    pub traffic_green: Color,
}

impl Theme {
    #[must_use]
    pub fn detect() -> Self {
        if std::env::var_os("NO_COLOR").is_some() {
            Self::ansi_basic()
        } else {
            Self::apple_dark()
        }
    }

    #[must_use]
    pub const fn from_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::apple_dark(),
            ThemeMode::Light => Self::apple_light(),
            ThemeMode::AnsiBasic => Self::ansi_basic(),
        }
    }

    #[must_use]
    pub const fn apple_dark() -> Self {
        Self {
            mode: ThemeMode::Dark,
            canvas_bg: Color::Rgb(0x1C, 0x1C, 0x1E),
            sidebar_bg: Color::Rgb(0x25, 0x25, 0x28),
            sheet_bg: Color::Rgb(0x2C, 0x2C, 0x2E),
            surface_subtle: Color::Rgb(0x32, 0x32, 0x36),
            border_unfocused: Color::Rgb(0x3A, 0x3A, 0x3C),
            accent: Color::Rgb(0x0A, 0x84, 0xFF),
            accent_fg: Color::Rgb(0xFF, 0xFF, 0xFF),
            text_primary: Color::Rgb(0xF5, 0xF5, 0xF7),
            text_secondary: Color::Rgb(0x98, 0x98, 0x9D),
            text_muted: Color::Rgb(0x63, 0x63, 0x66),
            success: Color::Rgb(0x30, 0xD1, 0x58),
            warning: Color::Rgb(0xFF, 0x9F, 0x0A),
            danger: Color::Rgb(0xFF, 0x45, 0x3A),
            traffic_red: Color::Rgb(0xFF, 0x5F, 0x57),
            traffic_yellow: Color::Rgb(0xFE, 0xBC, 0x2E),
            traffic_green: Color::Rgb(0x28, 0xC8, 0x40),
        }
    }

    #[must_use]
    pub const fn apple_light() -> Self {
        Self {
            mode: ThemeMode::Light,
            canvas_bg: Color::Rgb(0xFF, 0xFF, 0xFF),
            sidebar_bg: Color::Rgb(0xF2, 0xF2, 0xF7),
            sheet_bg: Color::Rgb(0xFF, 0xFF, 0xFF),
            surface_subtle: Color::Rgb(0xE5, 0xE5, 0xEA),
            border_unfocused: Color::Rgb(0xD1, 0xD1, 0xD6),
            accent: Color::Rgb(0x00, 0x7A, 0xFF),
            accent_fg: Color::Rgb(0xFF, 0xFF, 0xFF),
            text_primary: Color::Rgb(0x1C, 0x1C, 0x1E),
            text_secondary: Color::Rgb(0x6C, 0x6C, 0x70),
            text_muted: Color::Rgb(0x8E, 0x8E, 0x93),
            success: Color::Rgb(0x34, 0xC7, 0x59),
            warning: Color::Rgb(0xFF, 0x95, 0x00),
            danger: Color::Rgb(0xFF, 0x3B, 0x30),
            traffic_red: Color::Rgb(0xFF, 0x5F, 0x57),
            traffic_yellow: Color::Rgb(0xFE, 0xBC, 0x2E),
            traffic_green: Color::Rgb(0x28, 0xC8, 0x40),
        }
    }

    #[must_use]
    pub const fn ansi_basic() -> Self {
        Self {
            mode: ThemeMode::AnsiBasic,
            canvas_bg: Color::Reset,
            sidebar_bg: Color::Reset,
            sheet_bg: Color::Reset,
            surface_subtle: Color::DarkGray,
            border_unfocused: Color::DarkGray,
            accent: Color::Blue,
            accent_fg: Color::White,
            text_primary: Color::Reset,
            text_secondary: Color::Gray,
            text_muted: Color::DarkGray,
            success: Color::Green,
            warning: Color::Yellow,
            danger: Color::Red,
            traffic_red: Color::Gray,
            traffic_yellow: Color::Gray,
            traffic_green: Color::Gray,
        }
    }

    #[must_use]
    pub const fn toggle_dark_light(self) -> Self {
        match self.mode {
            ThemeMode::Dark => Self::apple_light(),
            ThemeMode::Light => Self::apple_dark(),
            ThemeMode::AnsiBasic => self,
        }
    }

    #[must_use]
    pub const fn base_style(self) -> Style {
        Style::new().fg(self.text_primary).bg(self.canvas_bg)
    }

    #[must_use]
    pub const fn sidebar_style(self) -> Style {
        Style::new().fg(self.text_primary).bg(self.sidebar_bg)
    }

    #[must_use]
    pub const fn sheet_style(self) -> Style {
        Style::new().fg(self.text_primary).bg(self.sheet_bg)
    }

    #[must_use]
    pub const fn border_style(self, focused: bool) -> Style {
        let color = if focused {
            self.accent
        } else {
            self.border_unfocused
        };
        Style::new().fg(color)
    }

    #[must_use]
    pub const fn row_style(self, selected: bool, focused: bool) -> Style {
        if selected && focused {
            Style::new()
                .fg(self.accent_fg)
                .bg(self.accent)
                .add_modifier(Modifier::BOLD)
        } else if selected {
            Style::new().fg(self.text_primary).bg(self.surface_subtle)
        } else {
            Style::new().fg(self.text_primary)
        }
    }

    #[must_use]
    pub const fn pill_style(self, active: bool) -> Style {
        if active {
            Style::new()
                .fg(self.accent_fg)
                .bg(self.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(self.text_secondary).bg(self.surface_subtle)
        }
    }

    #[must_use]
    pub const fn status_dot(self, status: Option<TestStatus>) -> (&'static str, Style) {
        match status {
            Some(TestStatus::Ok) => ("●", Style::new().fg(self.success)),
            Some(TestStatus::Failed) => ("●", Style::new().fg(self.danger)),
            None => ("○", Style::new().fg(self.text_muted)),
        }
    }
}

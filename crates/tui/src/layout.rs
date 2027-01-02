//! WHAT: Responsive breakpoints and Finder-style shell area calculation.
//! WHY:  Keeps the layout legible on wide 3-pane, medium 2-pane, and narrow 1-pane terminals.
//! FLOW: Terminal `Rect` + inspector toggle -> `Breakpoint` -> `ShellAreas`.

use ratatui::layout::{Constraint, Layout, Rect};

use crate::pane_resize::PaneWidths;
use crate::state::FocusPane;

pub const WIDE_MIN_WIDTH: u16 = 120;
pub const MEDIUM_MIN_WIDTH: u16 = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Breakpoint {
    #[default]
    Wide,
    Medium,
    Compact,
}

impl Breakpoint {
    #[must_use]
    pub const fn from_width(width: u16) -> Self {
        if width >= WIDE_MIN_WIDTH {
            Self::Wide
        } else if width >= MEDIUM_MIN_WIDTH {
            Self::Medium
        } else {
            Self::Compact
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellAreas {
    pub breakpoint: Breakpoint,
    pub titlebar: Rect,
    pub breadcrumb: Option<Rect>,
    pub sidebar: Option<Rect>,
    pub main: Option<Rect>,
    pub inspector: Option<Rect>,
    pub activity: Rect,
    pub hints: Rect,
}

#[must_use]
pub fn compute_shell_areas(
    area: Rect,
    inspector_open: bool,
    compact_focus: FocusPane,
) -> ShellAreas {
    compute_shell_areas_with_widths(area, inspector_open, compact_focus, PaneWidths::default())
}

#[must_use]
pub fn compute_shell_areas_with_widths(
    area: Rect,
    inspector_open: bool,
    compact_focus: FocusPane,
    widths: PaneWidths,
) -> ShellAreas {
    let breakpoint = Breakpoint::from_width(area.width);
    let [titlebar, body, activity, hints] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);

    match breakpoint {
        Breakpoint::Wide => {
            if inspector_open {
                let (sb_w, insp_w) = widths.resolved_wide(area.width, true);
                let [sidebar, main, inspector] = Layout::horizontal([
                    Constraint::Length(sb_w),
                    Constraint::Min(30),
                    Constraint::Length(insp_w),
                ])
                .areas(body);
                ShellAreas {
                    breakpoint,
                    titlebar,
                    breadcrumb: None,
                    sidebar: Some(sidebar),
                    main: Some(main),
                    inspector: Some(inspector),
                    activity,
                    hints,
                }
            } else {
                let (sb_w, _) = widths.resolved_wide(area.width, false);
                let [sidebar, main] =
                    Layout::horizontal([Constraint::Length(sb_w), Constraint::Min(30)]).areas(body);
                ShellAreas {
                    breakpoint,
                    titlebar,
                    breadcrumb: None,
                    sidebar: Some(sidebar),
                    main: Some(main),
                    inspector: None,
                    activity,
                    hints,
                }
            }
        }
        Breakpoint::Medium => {
            let sb_w = widths.resolved_medium(area.width);
            let [sidebar, main] =
                Layout::horizontal([Constraint::Length(sb_w), Constraint::Min(30)]).areas(body);
            ShellAreas {
                breakpoint,
                titlebar,
                breadcrumb: None,
                sidebar: Some(sidebar),
                main: Some(main),
                inspector: None,
                activity,
                hints,
            }
        }
        Breakpoint::Compact => {
            let [breadcrumb, single] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(2)]).areas(body);
            let (sidebar, main, inspector) = match compact_focus {
                FocusPane::Sidebar => (Some(single), None, None),
                FocusPane::Main => (None, Some(single), None),
                FocusPane::Inspector => (None, None, Some(single)),
            };
            ShellAreas {
                breakpoint,
                titlebar,
                breadcrumb: Some(breadcrumb),
                sidebar,
                main,
                inspector,
                activity,
                hints,
            }
        }
    }
}
